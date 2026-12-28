//! Rebuildable SQLite index stored in app data, never inside the Vault.

use crate::fsops::{self, EntryKind};
use rusqlite::{params, Connection, OptionalExtension};
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use thiserror::Error;

pub const SCHEMA_VERSION: i32 = 3;

pub const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS files (
  id INTEGER PRIMARY KEY,
  vault_rel_path TEXT NOT NULL UNIQUE,
  sha256 TEXT NOT NULL,
  bytes INTEGER NOT NULL, mtime_ms INTEGER NOT NULL,
  ext TEXT NOT NULL, shelf TEXT, year INTEGER,
  date_text TEXT, store_text TEXT, item_text TEXT,
  due_date TEXT, reminder_note TEXT,
  state TEXT,
  snoozed_until TEXT,
  ocr_state TEXT NOT NULL,
  ocr_engine TEXT, rotated_deg INTEGER NOT NULL DEFAULT 0,
  filed_at_us INTEGER
);
CREATE INDEX IF NOT EXISTS files_sha ON files(sha256);
CREATE TABLE IF NOT EXISTS reminders (
  id INTEGER PRIMARY KEY,
  sha256 TEXT NOT NULL, due_date TEXT NOT NULL, note TEXT,
  state TEXT NOT NULL, snoozed_until TEXT,
  UNIQUE(sha256, due_date)
);
CREATE VIRTUAL TABLE IF NOT EXISTS files_fts USING fts5(
  file_id UNINDEXED, name, ocr_text,
  tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TABLE IF NOT EXISTS record_stamps (
  sha256 TEXT PRIMARY KEY,
  metadata_mtime_ns INTEGER, metadata_size INTEGER, metadata_valid INTEGER NOT NULL DEFAULT 1,
  metadata_rel_path TEXT, metadata_has_rotation INTEGER NOT NULL DEFAULT 0,
  ocr_mtime_ns INTEGER, ocr_size INTEGER, ocr_valid INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS file_id_highwater (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  last_id INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS ocr_code_marks (
  sha256 TEXT PRIMARY KEY,
  ocr_mtime_ns INTEGER NOT NULL,
  ocr_size INTEGER NOT NULL,
  code_check INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS qr_record_stamps (
  sha256 TEXT PRIMARY KEY,
  mtime_ns INTEGER NOT NULL,
  size INTEGER NOT NULL,
  search_text TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS qr_search_marks_2 (
  sha256 TEXT PRIMARY KEY,
  mtime_ns INTEGER NOT NULL,
  size INTEGER NOT NULL
);
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecordStamp {
    pub sha256: String,
    pub metadata_mtime_ns: Option<i64>,
    pub metadata_size: Option<i64>,
    pub metadata_valid: bool,
    pub metadata_rel_path: Option<String>,
    pub metadata_has_rotation: bool,
    pub ocr_mtime_ns: Option<i64>,
    pub ocr_size: Option<i64>,
    pub ocr_valid: bool,
}

impl RecordStamp {
    pub(crate) fn empty(sha256: &str) -> Self {
        Self {
            sha256: sha256.to_string(),
            metadata_mtime_ns: None,
            metadata_size: None,
            metadata_valid: true,
            metadata_rel_path: None,
            metadata_has_rotation: false,
            ocr_mtime_ns: None,
            ocr_size: None,
            ocr_valid: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OcrCodeMark {
    pub sha256: String,
    pub ocr_mtime_ns: i64,
    pub ocr_size: i64,
    pub code_check: i64,
}

pub(crate) fn write_ocr_code_marks(
    conn: &Connection,
    marks: &[OcrCodeMark],
) -> Result<(), rusqlite::Error> {
    if marks.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(
        "INSERT INTO ocr_code_marks (sha256, ocr_mtime_ns, ocr_size, code_check)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(sha256) DO UPDATE SET
            ocr_mtime_ns = excluded.ocr_mtime_ns,
            ocr_size = excluded.ocr_size,
            code_check = excluded.code_check",
    )?;
    for mark in marks {
        stmt.execute(params![
            mark.sha256,
            mark.ocr_mtime_ns,
            mark.ocr_size,
            mark.code_check,
        ])?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QrRecordStamp {
    pub sha256: String,
    pub mtime_ns: i64,
    pub size: i64,
    pub search_text: String,
}

pub(crate) fn write_qr_record_stamps(
    conn: &Connection,
    stamps: &[QrRecordStamp],
) -> Result<(), rusqlite::Error> {
    if stamps.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(
        "INSERT INTO qr_record_stamps (sha256, mtime_ns, size, search_text)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(sha256) DO UPDATE SET
            mtime_ns = excluded.mtime_ns,
            size = excluded.size,
            search_text = excluded.search_text",
    )?;
    let mut mark_stmt = conn.prepare_cached(
        "INSERT INTO qr_search_marks_2 (sha256, mtime_ns, size)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(sha256) DO UPDATE SET
            mtime_ns = excluded.mtime_ns,
            size = excluded.size",
    )?;
    for stamp in stamps {
        stmt.execute(params![
            stamp.sha256,
            stamp.mtime_ns,
            stamp.size,
            stamp.search_text,
        ])?;
        mark_stmt.execute(params![stamp.sha256, stamp.mtime_ns, stamp.size])?;
    }
    Ok(())
}

pub(crate) fn write_record_stamps(
    conn: &Connection,
    stamps: &[RecordStamp],
) -> Result<(), rusqlite::Error> {
    if stamps.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(
        "INSERT INTO record_stamps (
            sha256, metadata_mtime_ns, metadata_size, metadata_valid,
            metadata_rel_path, metadata_has_rotation, ocr_mtime_ns, ocr_size, ocr_valid
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(sha256) DO UPDATE SET
            metadata_mtime_ns = excluded.metadata_mtime_ns,
            metadata_size = excluded.metadata_size,
            metadata_valid = excluded.metadata_valid,
            metadata_rel_path = excluded.metadata_rel_path,
            metadata_has_rotation = excluded.metadata_has_rotation,
            ocr_mtime_ns = excluded.ocr_mtime_ns,
            ocr_size = excluded.ocr_size,
            ocr_valid = excluded.ocr_valid",
    )?;
    for stamp in stamps {
        stmt.execute(params![
            stamp.sha256,
            stamp.metadata_mtime_ns,
            stamp.metadata_size,
            i64::from(stamp.metadata_valid),
            stamp.metadata_rel_path,
            i64::from(stamp.metadata_has_rotation),
            stamp.ocr_mtime_ns,
            stamp.ocr_size,
            i64::from(stamp.ocr_valid),
        ])?;
    }
    Ok(())
}

fn delete_helper_rows(conn: &Connection, sha256: &str) -> Result<(), rusqlite::Error> {
    conn.execute("DELETE FROM record_stamps WHERE sha256 = ?1", [sha256])?;
    conn.execute("DELETE FROM ocr_code_marks WHERE sha256 = ?1", [sha256])?;
    conn.execute("DELETE FROM qr_record_stamps WHERE sha256 = ?1", [sha256])?;
    Ok(())
}

#[derive(Debug, Error)]
pub enum DbError {
    #[error("cannot access index {}: {}", path.display(), source)]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("index path is a symbolic link or junction: {}", path.display())]
    Link { path: PathBuf },
    #[error("index is not a directory entry of the expected kind: {}", path.display())]
    NotAFile { path: PathBuf },
    #[error("index is from a newer schema version {version} (supported {supported})")]
    NewerSchema { version: i32, supported: i32 },
    #[error("index has an unexpected schema: {detail}")]
    WrongSchema { detail: String },
    #[error("index error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("the Vault changed")]
    Closed,
    #[error("index lock was poisoned")]
    Poisoned,
}

pub(crate) const FILE_ROW_COLUMNS: &str = "id, vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year, date_text, store_text, item_text, due_date, reminder_note, state, snoozed_until, ocr_state, ocr_engine, rotated_deg, filed_at_us";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShelfSummaryRow {
    pub shelf: Option<String>,
    pub vault_rel_path: String,
    pub year: Option<i32>,
    pub date_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub id: i64,
    pub vault_rel_path: String,
    pub sha256: String,
    pub bytes: i64,
    pub mtime_ms: i64,
    pub ext: String,
    pub shelf: Option<String>,
    pub year: Option<i32>,
    pub date_text: Option<String>,
    pub store_text: Option<String>,
    pub item_text: Option<String>,
    pub due_date: Option<String>,
    pub reminder_note: Option<String>,
    pub state: Option<String>,
    pub snoozed_until: Option<String>,
    pub ocr_state: String,
    pub ocr_engine: Option<String>,
    pub rotated_deg: i32,
    pub filed_at_us: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderIndexRow {
    pub sha256: String,
    pub vault_rel_path: String,
    pub bytes: u64,
    pub due_date: String,
    pub state: String,
    pub snoozed_until: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderRow {
    pub id: i64,
    pub sha256: String,
    pub due_date: String,
    pub note: Option<String>,
    pub state: String,
    pub snoozed_until: Option<String>,
}

pub struct Db {
    path: PathBuf,
    conn: Mutex<Option<Connection>>,
    index_generation: AtomicU64,
    search_vocabulary: Mutex<Option<(u64, Arc<Vec<crate::search::VocabWord>>)>>,
}

pub(crate) struct DbConnGuard<'a> {
    slot: MutexGuard<'a, Option<Connection>>,
}

impl Deref for DbConnGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.slot
            .as_ref()
            .expect("lock_conn checked that the connection is open")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexOpenStatus {
    /// An existing index was opened and checked without changes.
    Reused,
    /// No index existed yet, so a new empty one was created.
    Created,
    /// An unusable index was set aside and replaced with an empty one.
    Recovered,
}

pub(crate) fn file_row_from_row(row: &rusqlite::Row<'_>) -> Result<FileRow, rusqlite::Error> {
    Ok(FileRow {
        id: row.get(0)?,
        vault_rel_path: row.get(1)?,
        sha256: row.get(2)?,
        bytes: row.get(3)?,
        mtime_ms: row.get(4)?,
        ext: row.get(5)?,
        shelf: row.get(6)?,
        year: row.get(7)?,
        date_text: row.get(8)?,
        store_text: row.get(9)?,
        item_text: row.get(10)?,
        due_date: row.get(11)?,
        reminder_note: row.get(12)?,
        state: row.get(13)?,
        snoozed_until: row.get(14)?,
        ocr_state: row.get(15)?,
        ocr_engine: row.get(16)?,
        rotated_deg: row.get(17)?,
        filed_at_us: row.get(18)?,
    })
}

pub fn index_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("index.sqlite3")
}

fn configure(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(Duration::from_secs(5))?;
    Ok(())
}

fn migrate(conn: &mut Connection) -> Result<(), DbError> {
    let version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(DbError::NewerSchema {
            version,
            supported: SCHEMA_VERSION,
        });
    }
    if version < SCHEMA_VERSION {
        let tx = conn.transaction()?;
        if version < 1 {
            if let Err(error) = tx.execute_batch(SCHEMA_SQL) {
                if looks_like_wrong_schema(&error) {
                    return Err(DbError::WrongSchema {
                        detail: error.to_string(),
                    });
                }
                return Err(DbError::Sqlite(error));
            }
        }
        if version == 1 {
            if let Err(error) = tx.execute("ALTER TABLE files ADD COLUMN filed_at_us INTEGER", []) {
                if looks_like_wrong_schema(&error) {
                    return Err(DbError::WrongSchema {
                        detail: error.to_string(),
                    });
                }
                return Err(DbError::Sqlite(error));
            }
        }
        if version < 3 {
            if let Err(error) = tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS record_stamps (
                  sha256 TEXT PRIMARY KEY,
                  metadata_mtime_ns INTEGER, metadata_size INTEGER, metadata_valid INTEGER NOT NULL DEFAULT 1,
                  metadata_rel_path TEXT, metadata_has_rotation INTEGER NOT NULL DEFAULT 0,
                  ocr_mtime_ns INTEGER, ocr_size INTEGER, ocr_valid INTEGER NOT NULL DEFAULT 1
                );",
            ) {
                if looks_like_wrong_schema(&error) {
                    return Err(DbError::WrongSchema {
                        detail: error.to_string(),
                    });
                }
                return Err(DbError::Sqlite(error));
            }
        }
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
    }
    // Auxiliary tables can be rebuilt from the Vault, so a missing one is
    // created again even when the main schema version is already current.
    if let Err(error) = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS record_stamps (
          sha256 TEXT PRIMARY KEY,
          metadata_mtime_ns INTEGER, metadata_size INTEGER, metadata_valid INTEGER NOT NULL DEFAULT 1,
          metadata_rel_path TEXT, metadata_has_rotation INTEGER NOT NULL DEFAULT 0,
          ocr_mtime_ns INTEGER, ocr_size INTEGER, ocr_valid INTEGER NOT NULL DEFAULT 1
        );
        CREATE TABLE IF NOT EXISTS file_id_highwater (
          id INTEGER PRIMARY KEY CHECK (id = 1),
          last_id INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS ocr_code_marks (
          sha256 TEXT PRIMARY KEY,
          ocr_mtime_ns INTEGER NOT NULL,
          ocr_size INTEGER NOT NULL,
          code_check INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS qr_record_stamps (
          sha256 TEXT PRIMARY KEY,
          mtime_ns INTEGER NOT NULL,
          size INTEGER NOT NULL,
          search_text TEXT NOT NULL
        );
        DROP TABLE IF EXISTS qr_search_marks;
        CREATE TABLE IF NOT EXISTS qr_search_marks_2 (
          sha256 TEXT PRIMARY KEY,
          mtime_ns INTEGER NOT NULL,
          size INTEGER NOT NULL
        );",
    ) {
        if looks_like_wrong_schema(&error) {
            return Err(DbError::WrongSchema {
                detail: error.to_string(),
            });
        }
        return Err(DbError::Sqlite(error));
    }
    Ok(())
}

fn sqlite_looks_like_wrong_schema(sqlite: &rusqlite::ffi::Error, message: &str) -> bool {
    if matches!(
        sqlite.code,
        rusqlite::ErrorCode::DatabaseCorrupt
            | rusqlite::ErrorCode::NotADatabase
            | rusqlite::ErrorCode::DatabaseBusy
            | rusqlite::ErrorCode::DatabaseLocked
            | rusqlite::ErrorCode::ReadOnly
            | rusqlite::ErrorCode::DiskFull
            | rusqlite::ErrorCode::SystemIoFailure
            | rusqlite::ErrorCode::CannotOpen
            | rusqlite::ErrorCode::PermissionDenied
    ) {
        return false;
    }
    message.contains("no such table")
        || message.contains("no such column")
        || message.contains("already exists")
        || message.contains("vtable")
        || message.contains("malformed")
        || message.contains("schema")
}

fn looks_like_wrong_schema(error: &rusqlite::Error) -> bool {
    match error {
        rusqlite::Error::SqliteFailure(sqlite, message) => {
            sqlite_looks_like_wrong_schema(sqlite, message.as_deref().unwrap_or(""))
        }
        rusqlite::Error::SqlInputError { error, msg, .. } => {
            sqlite_looks_like_wrong_schema(error, msg)
        }
        _ => false,
    }
}

fn verify_schema(conn: &Connection) -> Result<(), DbError> {
    let files_query = format!("SELECT {FILE_ROW_COLUMNS} FROM files LIMIT 0");
    let queries = [
        files_query.as_str(),
        "SELECT id, sha256, due_date, note, state, snoozed_until FROM reminders LIMIT 0",
        "SELECT file_id, name, ocr_text FROM files_fts LIMIT 0",
        "SELECT sha256, metadata_mtime_ns, metadata_size, metadata_valid, metadata_rel_path, metadata_has_rotation, ocr_mtime_ns, ocr_size, ocr_valid FROM record_stamps LIMIT 0",
        "SELECT id, last_id FROM file_id_highwater LIMIT 0",
        "SELECT sha256, ocr_mtime_ns, ocr_size, code_check FROM ocr_code_marks LIMIT 0",
        "SELECT sha256, mtime_ns, size, search_text FROM qr_record_stamps LIMIT 0",
        "SELECT sha256, mtime_ns, size FROM qr_search_marks_2 LIMIT 0",
    ];
    for query in queries {
        if let Err(error) = conn.prepare(query) {
            if looks_like_wrong_schema(&error) {
                return Err(DbError::WrongSchema {
                    detail: error.to_string(),
                });
            }
            return Err(DbError::Sqlite(error));
        }
    }
    Ok(())
}

pub(crate) fn is_index_corruption(error: &DbError) -> bool {
    match error {
        DbError::WrongSchema { .. } => true,
        DbError::Sqlite(rusqlite::Error::SqliteFailure(sqlite, message)) => {
            matches!(
                sqlite.code,
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
            ) || message.as_deref().is_some_and(|message| {
                let message = message.to_lowercase();
                message.contains("malformed")
                    || message.contains("not a database")
                    || message.contains("corrupt")
            })
        }
        DbError::Sqlite(error) => {
            let message = error.to_string().to_lowercase();
            message.contains("malformed")
                || message.contains("not a database")
                || message.contains("corrupt")
        }
        _ => false,
    }
}

fn should_set_aside(error: &DbError) -> bool {
    matches!(error, DbError::NewerSchema { .. }) || is_index_corruption(error)
}

fn verify_fts_integrity(conn: &Connection) -> Result<(), DbError> {
    match conn.execute(
        "INSERT INTO files_fts(files_fts) VALUES('integrity-check')",
        [],
    ) {
        Ok(_) => Ok(()),
        Err(error) => {
            if looks_like_wrong_schema(&error) {
                return Err(DbError::WrongSchema {
                    detail: error.to_string(),
                });
            }
            Err(DbError::Sqlite(error))
        }
    }
}

fn open_connection(path: &Path) -> Result<Connection, DbError> {
    let mut conn = Connection::open(path)?;
    let _ = fsops::set_private_file_permissions(path);
    configure(&conn)?;
    migrate(&mut conn)?;
    verify_schema(&conn)?;
    verify_fts_integrity(&conn)?;
    Ok(conn)
}

fn next_backup_path(app_data_dir: &Path) -> PathBuf {
    for attempt in 0..64u32 {
        let nonce: u64 = rand::random();
        let suffix = if attempt == 0 {
            format!("{nonce:08x}")
        } else {
            format!("{nonce:08x}-{attempt}")
        };
        let candidate = app_data_dir.join(format!("index.sqlite3.corrupt-{suffix}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    app_data_dir.join("index.sqlite3.corrupt")
}

pub(crate) fn set_aside_index(app_data_dir: &Path, index_path: &Path) -> Result<PathBuf, DbError> {
    let target = next_backup_path(app_data_dir);
    fs::rename(index_path, &target).map_err(|source| DbError::Io {
        path: index_path.to_path_buf(),
        source,
    })?;
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", index_path.display()));
        if fs::symlink_metadata(&sidecar).is_ok() {
            let sidecar_target = PathBuf::from(format!("{}{suffix}", target.display()));
            if fs::rename(&sidecar, &sidecar_target).is_err() {
                // Never leave an old sidecar where a fresh index could join it.
                fs::remove_file(&sidecar).map_err(|source| DbError::Io {
                    path: sidecar,
                    source,
                })?;
            }
        }
    }
    Ok(target)
}

impl Db {
    pub fn open(app_data_dir: impl AsRef<Path>) -> Result<Self, DbError> {
        Ok(Self::open_with_status(app_data_dir)?.0)
    }

    /// Opens the index and reports whether it was created, reused or set aside and recreated.
    pub fn open_with_status(
        app_data_dir: impl AsRef<Path>,
    ) -> Result<(Self, IndexOpenStatus), DbError> {
        let app_data_dir = app_data_dir.as_ref();
        match fsops::entry_kind_no_follow(app_data_dir) {
            Ok(Some(EntryKind::Dir)) => {}
            Ok(Some(EntryKind::Link)) => {
                return Err(DbError::Link {
                    path: app_data_dir.to_path_buf(),
                })
            }
            Ok(Some(_)) => {
                return Err(DbError::NotAFile {
                    path: app_data_dir.to_path_buf(),
                })
            }
            Ok(None) => {
                fs::create_dir_all(app_data_dir).map_err(|source| DbError::Io {
                    path: app_data_dir.to_path_buf(),
                    source,
                })?;
            }
            Err(source) => {
                return Err(DbError::Io {
                    path: app_data_dir.to_path_buf(),
                    source,
                })
            }
        }
        let _ = fsops::set_private_dir_permissions(app_data_dir);

        let path = index_path(app_data_dir);
        let mut status = IndexOpenStatus::Reused;
        match fsops::entry_kind_no_follow(&path) {
            Ok(Some(EntryKind::Link)) => {
                return Err(DbError::Link { path });
            }
            Ok(Some(EntryKind::File)) => {}
            Ok(None) => {
                status = IndexOpenStatus::Created;
                for suffix in ["-wal", "-shm"] {
                    let sidecar = PathBuf::from(format!("{}{suffix}", path.display()));
                    let _ = fs::remove_file(sidecar);
                }
            }
            Ok(Some(_)) => {
                return Err(DbError::NotAFile { path });
            }
            Err(source) => {
                return Err(DbError::Io {
                    path: path.clone(),
                    source,
                })
            }
        }

        let conn = match open_connection(&path) {
            Ok(conn) => conn,
            Err(error) if fs::symlink_metadata(&path).is_ok() && should_set_aside(&error) => {
                set_aside_index(app_data_dir, &path)?;
                status = IndexOpenStatus::Recovered;
                open_connection(&path)?
            }
            Err(error) => return Err(error),
        };
        #[cfg(debug_assertions)]
        testing::record_open(&path);
        Ok((
            Self {
                path,
                conn: Mutex::new(Some(conn)),
                index_generation: AtomicU64::new(0),
                search_vocabulary: Mutex::new(None),
            },
            status,
        ))
    }

    /// Opens an index at an explicit path, creating it when missing. Used to
    /// stage a Vault switch before replacing the current index.
    pub fn open_at(path: impl AsRef<Path>) -> Result<Self, DbError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && fs::symlink_metadata(parent).is_err() {
                fs::create_dir_all(parent).map_err(|source| DbError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
                let _ = fsops::set_private_dir_permissions(parent);
            }
        }
        let conn = open_connection(path)?;
        #[cfg(debug_assertions)]
        testing::record_open(path);
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(Some(conn)),
            index_generation: AtomicU64::new(0),
            search_vocabulary: Mutex::new(None),
        })
    }

    /// Flushes the write-ahead log into the main database file.
    pub fn checkpoint_wal(&self) -> Result<(), DbError> {
        let conn = self.lock_conn()?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn index_generation(&self) -> u64 {
        self.index_generation.load(Ordering::SeqCst)
    }

    pub(crate) fn bump_index_generation(&self) {
        self.index_generation.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn cached_vocabulary(
        &self,
        generation: u64,
    ) -> Option<Arc<Vec<crate::search::VocabWord>>> {
        let cache = self
            .search_vocabulary
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match cache.as_ref() {
            Some((cached_generation, words)) if *cached_generation == generation => {
                Some(Arc::clone(words))
            }
            _ => None,
        }
    }

    pub(crate) fn cache_vocabulary(
        &self,
        generation: u64,
        words: Arc<Vec<crate::search::VocabWord>>,
    ) {
        let mut cache = self
            .search_vocabulary
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *cache = Some((generation, words));
    }

    pub(crate) fn lock_conn(&self) -> Result<DbConnGuard<'_>, DbError> {
        let slot = self.conn.lock().map_err(|_| DbError::Poisoned)?;
        if slot.is_none() {
            return Err(DbError::Closed);
        }
        Ok(DbConnGuard { slot })
    }

    /// Closes the SQLite connection even while other callers still hold this
    /// `Db` in an `Arc`. Later calls return [`DbError::Closed`].
    pub fn close(&self) {
        let connection = {
            let mut slot = self
                .conn
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            slot.take()
        };
        if let Some(connection) = connection {
            #[cfg(debug_assertions)]
            testing::record_close(&self.path);
            let _ = connection.close();
        }
    }

    pub fn files(&self) -> Result<Vec<FileRow>, DbError> {
        #[cfg(debug_assertions)]
        testing::record_full_files_load();
        let conn = self.lock_conn()?;
        let sql = format!("SELECT {FILE_ROW_COLUMNS} FROM files ORDER BY vault_rel_path");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], file_row_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Filed papers ordered newest filing first for the recent list. One
    /// query with a limit; unknown times sort after known times, then by
    /// modified time and path so the result is deterministic.
    pub fn recent_filed_rows(&self, limit: usize, offset: usize) -> Result<Vec<FileRow>, DbError> {
        let conn = self.lock_conn()?;
        let sql = format!(
            "SELECT {FILE_ROW_COLUMNS} FROM files
             WHERE shelf IS NOT NULL
             ORDER BY (filed_at_us IS NULL) ASC, filed_at_us DESC, mtime_ms DESC, vault_rel_path DESC
             LIMIT ?1 OFFSET ?2"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![limit as i64, offset as i64], file_row_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn file_by_id(&self, id: i64) -> Result<Option<FileRow>, DbError> {
        let conn = self.lock_conn()?;
        let sql = format!("SELECT {FILE_ROW_COLUMNS} FROM files WHERE id = ?1");
        let row = conn.query_row(&sql, [id], file_row_from_row).optional()?;
        Ok(row)
    }

    /// Inserts one file row and its search entry inside one transaction.
    pub fn insert_file_row(&self, row: &FileRow) -> Result<i64, DbError> {
        let conn = self.lock_conn()?;
        let tx = conn.unchecked_transaction()?;
        let id = insert_file_row_in(&tx, row)?;
        tx.commit()?;
        self.bump_index_generation();
        Ok(id)
    }

    /// Inserts many file rows and their search entries in one transaction.
    pub fn insert_file_rows(&self, rows: &[FileRow]) -> Result<(), DbError> {
        self.insert_file_rows_with_ids(rows).map(|_| ())
    }

    /// Inserts many file rows and their search entries in one transaction and
    /// answers the ids given to them, in the same order.
    pub fn insert_file_rows_with_ids(&self, rows: &[FileRow]) -> Result<Vec<i64>, DbError> {
        let conn = self.lock_conn()?;
        let tx = conn.unchecked_transaction()?;
        let mut ids = Vec::with_capacity(rows.len());
        for row in rows {
            ids.push(insert_file_row_in(&tx, row)?);
        }
        tx.commit()?;
        self.bump_index_generation();
        Ok(ids)
    }

    /// Updates the path and user fields of one row after filing, keeping OCR
    /// state and rotation untouched so a reading in progress is not lost.
    pub fn update_filed_row(&self, id: i64, row: &FileRow) -> Result<bool, DbError> {
        let conn = self.lock_conn()?;
        let tx = conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE files SET
                vault_rel_path = ?2, shelf = ?3, year = ?4,
                date_text = ?5, store_text = ?6, item_text = ?7,
                due_date = ?8, reminder_note = ?9, state = ?10, snoozed_until = ?11,
                filed_at_us = ?12
             WHERE id = ?1",
            params![
                id,
                row.vault_rel_path,
                row.shelf,
                row.year,
                row.date_text,
                row.store_text,
                row.item_text,
                row.due_date,
                row.reminder_note,
                row.state,
                row.snoozed_until,
                row.filed_at_us,
            ],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        let existing_ocr: Option<String> = tx
            .query_row(
                "SELECT ocr_text FROM files_fts WHERE rowid = ?1",
                [id],
                |result| result.get(0),
            )
            .optional()?;
        tx.execute("DELETE FROM files_fts WHERE rowid = ?1", [id])?;
        let name = crate::search::index_text(basename(&row.vault_rel_path));
        tx.execute(
            "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
            params![id, name, existing_ocr.unwrap_or_default()],
        )?;
        tx.execute("DELETE FROM reminders WHERE sha256 = ?1", [&row.sha256])?;
        if let Some(due_date) = &row.due_date {
            tx.execute(
                "INSERT OR IGNORE INTO reminders (sha256, due_date, note, state, snoozed_until)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    row.sha256,
                    due_date,
                    row.reminder_note,
                    row.state.as_deref().unwrap_or("none"),
                    row.snoozed_until,
                ],
            )?;
        }
        tx.commit()?;
        self.bump_index_generation();
        Ok(true)
    }

    /// Replaces only the searchable name of one row, keeping OCR text.
    /// Used for QR labels and safe details; no schema change.
    pub fn set_search_name_if_changed(&self, id: i64, name: &str) -> Result<bool, DbError> {
        let indexed = crate::search::index_text(name);
        let conn = self.lock_conn()?;
        let current: Option<Option<String>> = conn
            .query_row(
                "SELECT files_fts.name FROM files
                 LEFT JOIN files_fts ON files_fts.rowid = files.id
                 WHERE files.id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(current_name) = current else {
            return Ok(false);
        };
        if current_name.as_deref() == Some(indexed.as_str()) {
            return Ok(false);
        }
        let tx = conn.unchecked_transaction()?;
        let existing_ocr: Option<String> = tx
            .query_row(
                "SELECT ocr_text FROM files_fts WHERE rowid = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        tx.execute("DELETE FROM files_fts WHERE rowid = ?1", [id])?;
        tx.execute(
            "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
            params![id, indexed, existing_ocr.unwrap_or_default()],
        )?;
        tx.commit()?;
        self.bump_index_generation();
        Ok(true)
    }

    /// Stores new content for an Inbox row after the file changed outside
    /// Ligpit, keeping the saved fields and clearing the old search text.
    #[allow(clippy::too_many_arguments)]
    pub fn replace_inbox_content(
        &self,
        id: i64,
        old_sha: &str,
        new_sha: &str,
        bytes: i64,
        mtime_ms: i64,
        ext: &str,
        rel_path: &str,
        record: &crate::metadata::Metadata,
    ) -> Result<bool, DbError> {
        let conn = self.lock_conn()?;
        let tx = conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE files SET
                sha256 = ?2, bytes = ?3, mtime_ms = ?4, ext = ?5,
                date_text = ?6, store_text = ?7, item_text = ?8,
                due_date = ?9, reminder_note = ?10, state = ?11,
                snoozed_until = ?12, rotated_deg = ?13,
                ocr_state = 'queued', ocr_engine = NULL
             WHERE id = ?1",
            params![
                id,
                new_sha,
                bytes,
                mtime_ms,
                ext,
                record.date,
                record.store,
                record.item,
                record.due_date,
                record.reminder_note,
                record.state,
                record.snoozed_until,
                record.rotated_deg.unwrap_or(0),
            ],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        tx.execute("DELETE FROM files_fts WHERE rowid = ?1", [id])?;
        let name = crate::search::index_text(basename(rel_path));
        tx.execute(
            "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, '')",
            params![id, name],
        )?;
        let other_old: i64 = tx.query_row(
            "SELECT COUNT(*) FROM files WHERE sha256 = ?1 AND id != ?2",
            params![old_sha, id],
            |row| row.get(0),
        )?;
        if other_old == 0 {
            tx.execute("DELETE FROM reminders WHERE sha256 = ?1", [old_sha])?;
            delete_helper_rows(&tx, old_sha)?;
        }
        tx.execute("DELETE FROM reminders WHERE sha256 = ?1", [new_sha])?;
        if let Some(due_date) = record.due_date.as_deref() {
            tx.execute(
                "INSERT OR IGNORE INTO reminders (sha256, due_date, note, state, snoozed_until)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    new_sha,
                    due_date,
                    record.reminder_note,
                    record.state,
                    record.snoozed_until,
                ],
            )?;
        }
        tx.commit()?;
        self.bump_index_generation();
        Ok(true)
    }

    pub fn reminders(&self) -> Result<Vec<ReminderRow>, DbError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, sha256, due_date, note, state, snoozed_until
             FROM reminders ORDER BY due_date, sha256",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ReminderRow {
                id: row.get(0)?,
                sha256: row.get(1)?,
                due_date: row.get(2)?,
                note: row.get(3)?,
                state: row.get(4)?,
                snoozed_until: row.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub(crate) fn record_stamps(
        &self,
    ) -> Result<std::collections::HashMap<String, RecordStamp>, DbError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT sha256, metadata_mtime_ns, metadata_size, metadata_valid,
                    metadata_rel_path, metadata_has_rotation, ocr_mtime_ns, ocr_size, ocr_valid
             FROM record_stamps",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(RecordStamp {
                sha256: row.get(0)?,
                metadata_mtime_ns: row.get(1)?,
                metadata_size: row.get(2)?,
                metadata_valid: row.get::<_, i64>(3)? != 0,
                metadata_rel_path: row.get(4)?,
                metadata_has_rotation: row.get::<_, i64>(5)? != 0,
                ocr_mtime_ns: row.get(6)?,
                ocr_size: row.get(7)?,
                ocr_valid: row.get::<_, i64>(8)? != 0,
            })
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let stamp = row?;
            out.insert(stamp.sha256.clone(), stamp);
        }
        Ok(out)
    }

    pub(crate) fn ocr_code_marks(
        &self,
    ) -> Result<std::collections::HashMap<String, OcrCodeMark>, DbError> {
        let conn = self.lock_conn()?;
        let mut stmt =
            conn.prepare("SELECT sha256, ocr_mtime_ns, ocr_size, code_check FROM ocr_code_marks")?;
        let rows = stmt.query_map([], |row| {
            Ok(OcrCodeMark {
                sha256: row.get(0)?,
                ocr_mtime_ns: row.get(1)?,
                ocr_size: row.get(2)?,
                code_check: row.get(3)?,
            })
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let mark = row?;
            out.insert(mark.sha256.clone(), mark);
        }
        Ok(out)
    }

    pub(crate) fn write_ocr_code_marks_batch(&self, marks: &[OcrCodeMark]) -> Result<(), DbError> {
        let conn = self.lock_conn()?;
        write_ocr_code_marks(&conn, marks)?;
        if !marks.is_empty() {
            self.bump_index_generation();
        }
        Ok(())
    }

    pub(crate) fn ocr_record_stamp(&self, sha256: &str) -> Result<Option<(i64, i64)>, DbError> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "SELECT ocr_mtime_ns, ocr_size FROM record_stamps
                 WHERE sha256 = ?1 AND ocr_mtime_ns IS NOT NULL AND ocr_size IS NOT NULL",
                [sha256],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(row)
    }

    pub(crate) fn qr_record_stamps(
        &self,
    ) -> Result<std::collections::HashMap<String, QrRecordStamp>, DbError> {
        let conn = self.lock_conn()?;
        let mut stmt =
            conn.prepare("SELECT sha256, mtime_ns, size, search_text FROM qr_record_stamps")?;
        let rows = stmt.query_map([], |row| {
            Ok(QrRecordStamp {
                sha256: row.get(0)?,
                mtime_ns: row.get(1)?,
                size: row.get(2)?,
                search_text: row.get(3)?,
            })
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let stamp = row?;
            out.insert(stamp.sha256.clone(), stamp);
        }
        Ok(out)
    }

    pub(crate) fn write_qr_record_stamps_batch(
        &self,
        stamps: &[QrRecordStamp],
    ) -> Result<(), DbError> {
        let conn = self.lock_conn()?;
        write_qr_record_stamps(&conn, stamps)?;
        if !stamps.is_empty() {
            self.bump_index_generation();
        }
        Ok(())
    }

    pub(crate) fn qr_search_marks(
        &self,
    ) -> Result<std::collections::HashMap<String, (i64, i64)>, DbError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare("SELECT sha256, mtime_ns, size FROM qr_search_marks_2")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (sha256, mtime_ns, size) = row?;
            out.insert(sha256, (mtime_ns, size));
        }
        Ok(out)
    }

    pub(crate) fn clear_qr_record_stamp(&self, sha256: &str) -> Result<(), DbError> {
        let conn = self.lock_conn()?;
        let changed = conn.execute("DELETE FROM qr_record_stamps WHERE sha256 = ?1", [sha256])?
            + conn.execute("DELETE FROM qr_search_marks_2 WHERE sha256 = ?1", [sha256])?;
        if changed > 0 {
            self.bump_index_generation();
        }
        Ok(())
    }

    pub(crate) fn ocr_rows_needing_code_check(
        &self,
        current_version: u32,
    ) -> Result<Vec<(FileRow, bool)>, DbError> {
        let conn = self.lock_conn()?;
        let sql = format!(
            "SELECT {FILE_ROW_COLUMNS},
                    CASE WHEN COALESCE(fts.ocr_text, '') != '' THEN 1 ELSE 0 END
             FROM files
             LEFT JOIN files_fts fts ON fts.rowid = files.id
             WHERE id IN (
                SELECT f.id FROM files f
                LEFT JOIN record_stamps s ON s.sha256 = f.sha256
                LEFT JOIN ocr_code_marks m ON m.sha256 = f.sha256
                LEFT JOIN files_fts mf ON mf.rowid = f.id
                WHERE f.ocr_state IN ('done', 'partial', 'no_text', 'needs_password', 'queued')
                  AND (
                    m.sha256 IS NULL
                    OR (m.code_check < ?1
                        AND NOT (m.code_check = 1 AND COALESCE(mf.ocr_text, '') != ''))
                    OR (s.sha256 IS NOT NULL
                        AND s.ocr_mtime_ns IS NOT NULL
                        AND (m.ocr_mtime_ns != s.ocr_mtime_ns
                             OR m.ocr_size != s.ocr_size))
                  )
             ) ORDER BY vault_rel_path"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([i64::from(current_version)], |row| {
            let file = file_row_from_row(row)?;
            let has_words = row.get::<_, i64>(19)? != 0;
            Ok((file, has_words))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub(crate) fn fts_ocr_by_id(&self) -> Result<std::collections::HashMap<i64, String>, DbError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare("SELECT rowid, ocr_text FROM files_fts")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (id, text) = row?;
            out.insert(id, text);
        }
        Ok(out)
    }

    /// Open reminders as projected in the index, with their current paths and
    /// dates, so ticks can choose candidates without reading every metadata file.
    pub fn reminder_index_rows(&self) -> Result<Vec<ReminderIndexRow>, DbError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT sha256, vault_rel_path, bytes, due_date, state, snoozed_until
             FROM files
             WHERE due_date IS NOT NULL AND state IN ('pending', 'snoozed')
             ORDER BY due_date, sha256, vault_rel_path",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ReminderIndexRow {
                sha256: row.get(0)?,
                vault_rel_path: row.get(1)?,
                bytes: row.get::<_, i64>(2)?.max(0) as u64,
                due_date: row.get(3)?,
                state: row.get(4)?,
                snoozed_until: row.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Rows that might have QR Codes as their top folder (SQL narrows the
    /// scan; callers still apply the exact collision-key check). Matches
    /// trailing spaces or dots the folder-name key accepts as well.
    pub fn files_for_qr_prefix(&self) -> Result<Vec<FileRow>, DbError> {
        let conn = self.lock_conn()?;
        let sql = format!(
            "SELECT {FILE_ROW_COLUMNS} FROM files
             WHERE lower(vault_rel_path) LIKE 'qr codes%'
             ORDER BY vault_rel_path"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], file_row_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Small fields needed to draw the six shelf cards without loading all
    /// of each row and without sorting every shelf in memory.
    pub(crate) fn shelf_summary_rows(&self) -> Result<Vec<ShelfSummaryRow>, DbError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT shelf, vault_rel_path, year, date_text FROM files WHERE shelf IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ShelfSummaryRow {
                shelf: row.get(0)?,
                vault_rel_path: row.get(1)?,
                year: row.get(2)?,
                date_text: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Path, hash, byte size and modified time for every indexed paper, used
    /// when checking whether another copy of one paper exists in the Vault.
    pub fn copy_fingerprints(
        &self,
    ) -> Result<std::collections::HashMap<String, (String, u64, i64)>, DbError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare("SELECT vault_rel_path, sha256, bytes, mtime_ms FROM files")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?.max(0) as u64,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (path, sha, bytes, mtime) = row?;
            out.insert(path, (sha, bytes, mtime));
        }
        Ok(out)
    }

    pub fn files_for_shelf(&self, shelf: &str) -> Result<Vec<FileRow>, DbError> {
        let conn = self.lock_conn()?;
        let sql = format!(
            "SELECT {FILE_ROW_COLUMNS} FROM files
             WHERE shelf = ?1
                OR lower(CASE WHEN instr(vault_rel_path, '/') > 0
                    THEN substr(vault_rel_path, 1, instr(vault_rel_path, '/') - 1)
                    ELSE vault_rel_path END) = lower(?1)
             ORDER BY vault_rel_path"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([shelf], file_row_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn files_for_inbox(&self) -> Result<Vec<FileRow>, DbError> {
        let conn = self.lock_conn()?;
        let sql = format!(
            "SELECT {FILE_ROW_COLUMNS} FROM files
             WHERE lower(CASE WHEN instr(vault_rel_path, '/') > 0
                    THEN substr(vault_rel_path, 1, instr(vault_rel_path, '/') - 1)
                    ELSE vault_rel_path END) = 'inbox'
             ORDER BY vault_rel_path"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], file_row_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn has_other_row_with_sha(&self, sha256: &str, excluding_id: i64) -> Result<bool, DbError> {
        let conn = self.lock_conn()?;
        let exists: i64 = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE sha256 = ?1 AND id != ?2)",
            params![sha256, excluding_id],
            |row| row.get(0),
        )?;
        Ok(exists != 0)
    }

    /// Removes one paper from the index, its search entry and, when no other
    /// row shares the content hash, its reminders. Returns whether a row was
    /// present.
    pub fn remove_file_row(&self, id: i64) -> Result<bool, DbError> {
        let conn = self.lock_conn()?;
        let tx = conn.unchecked_transaction()?;
        let sha256: Option<String> = tx
            .query_row("SELECT sha256 FROM files WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(sha256) = sha256 else {
            return Ok(false);
        };
        ensure_file_id_highwater(&tx)?;
        tx.execute(
            "UPDATE file_id_highwater SET last_id = MAX(last_id, ?1) WHERE id = 1",
            params![id],
        )?;
        tx.execute("DELETE FROM files_fts WHERE rowid = ?1", [id])?;
        let changed = tx.execute("DELETE FROM files WHERE id = ?1", [id])?;
        let other: i64 = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE sha256 = ?1)",
            [&sha256],
            |row| row.get(0),
        )?;
        if other == 0 {
            tx.execute("DELETE FROM reminders WHERE sha256 = ?1", [&sha256])?;
            delete_helper_rows(&tx, &sha256)?;
        }
        tx.commit()?;
        if changed > 0 {
            self.bump_index_generation();
        }
        Ok(changed > 0)
    }

    /// Re-inserts a paper brought back from the Trash with its old id, fields
    /// and saved OCR words. Any stale row at the same id or path is replaced.
    pub fn restore_removed_row(&self, row: &FileRow, ocr_text: &str) -> Result<bool, DbError> {
        let conn = self.lock_conn()?;
        let tx = conn.unchecked_transaction()?;
        let conflicting: Vec<i64> = {
            let mut stmt =
                tx.prepare("SELECT id FROM files WHERE id = ?1 OR vault_rel_path = ?2")?;
            let mapped = stmt.query_map(params![row.id, row.vault_rel_path], |result| {
                result.get::<_, i64>(0)
            })?;
            let mut ids = Vec::new();
            for id in mapped {
                ids.push(id?);
            }
            ids
        };
        for id in conflicting {
            tx.execute("DELETE FROM files_fts WHERE rowid = ?1", [id])?;
            tx.execute("DELETE FROM files WHERE id = ?1", [id])?;
        }
        ensure_file_id_highwater(&tx)?;
        tx.execute(
            "UPDATE file_id_highwater SET last_id = MAX(last_id, ?1) WHERE id = 1",
            params![row.id],
        )?;
        tx.execute(
            "INSERT INTO files (
                id, vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year,
                date_text, store_text, item_text, due_date, reminder_note,
                state, snoozed_until, ocr_state, ocr_engine, rotated_deg, filed_at_us
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            params![
                row.id,
                row.vault_rel_path,
                row.sha256,
                row.bytes,
                row.mtime_ms,
                row.ext,
                row.shelf,
                row.year,
                row.date_text,
                row.store_text,
                row.item_text,
                row.due_date,
                row.reminder_note,
                row.state,
                row.snoozed_until,
                row.ocr_state,
                row.ocr_engine,
                row.rotated_deg,
                row.filed_at_us,
            ],
        )?;
        let name = crate::search::index_text(basename(&row.vault_rel_path));
        let ocr_text = crate::search::index_text(ocr_text);
        tx.execute(
            "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
            params![row.id, name, ocr_text],
        )?;
        if let Some(due_date) = row.due_date.as_deref() {
            tx.execute("DELETE FROM reminders WHERE sha256 = ?1", [&row.sha256])?;
            tx.execute(
                "INSERT OR IGNORE INTO reminders (sha256, due_date, note, state, snoozed_until)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    row.sha256,
                    due_date,
                    row.reminder_note,
                    row.state.as_deref().unwrap_or("none"),
                    row.snoozed_until,
                ],
            )?;
        } else {
            let other: i64 = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM files WHERE sha256 = ?1 AND id != ?2)",
                params![row.sha256, row.id],
                |result| result.get(0),
            )?;
            if other == 0 {
                tx.execute("DELETE FROM reminders WHERE sha256 = ?1", [&row.sha256])?;
            }
        }
        tx.commit()?;
        self.bump_index_generation();
        Ok(true)
    }

    /// Copies the shared content record's saved details to every other row with
    /// the same hash, leaving each row's path, shelf and year alone.
    pub fn update_shared_metadata_fields(
        &self,
        sha256: &str,
        excluding_id: i64,
        record: &crate::metadata::Metadata,
    ) -> Result<usize, DbError> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "UPDATE files SET
                date_text = ?2, store_text = ?3, item_text = ?4,
                due_date = ?5, reminder_note = ?6, state = ?7,
                snoozed_until = ?8, rotated_deg = ?9,
                filed_at_us = CASE WHEN shelf IS NOT NULL THEN ?10 ELSE NULL END
             WHERE sha256 = ?1 AND id != ?11",
            params![
                sha256,
                record.date,
                record.store,
                record.item,
                record.due_date,
                record.reminder_note,
                record.state,
                record.snoozed_until,
                record.rotated_deg.unwrap_or(0),
                record.filed_at_us,
                excluding_id,
            ],
        )?;
        if changed > 0 {
            self.bump_index_generation();
        }
        Ok(changed)
    }

    /// Gives a found paper its new path in the index. Only rows whose path is
    /// one of the paths we knew were missing are changed.
    pub fn relocate_file_path(
        &self,
        sha256: &str,
        old_paths: &[String],
        new_path: &str,
        shelf: Option<&str>,
        year: Option<i32>,
    ) -> Result<bool, DbError> {
        let conn = self.lock_conn()?;
        let tx = conn.unchecked_transaction()?;
        let mut stmt =
            tx.prepare("SELECT id, vault_rel_path FROM files WHERE sha256 = ?1 ORDER BY id ASC")?;
        let rows: Vec<(i64, String)> = stmt
            .query_map([sha256], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        let mut changed = false;
        for (id, current_path) in rows {
            if current_path == new_path {
                continue;
            }
            if !old_paths
                .iter()
                .any(|old| crate::metadata::same_rel_path(old, &current_path))
            {
                continue;
            }
            let taken: Option<i64> = tx
                .query_row(
                    "SELECT id FROM files WHERE vault_rel_path = ?1 AND id != ?2",
                    params![new_path, id],
                    |row| row.get(0),
                )
                .optional()?;
            if taken.is_some() {
                continue;
            }
            let updated = tx.execute(
                "UPDATE files SET vault_rel_path = ?2, shelf = ?3, year = ?4 WHERE id = ?1",
                params![id, new_path, shelf, year],
            )?;
            if updated == 0 {
                continue;
            }
            let name = crate::search::index_text(basename(new_path));
            let _ = tx.execute("DELETE FROM files_fts WHERE rowid = ?1", [id]);
            let _ = tx.execute(
                "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, '')",
                params![id, name],
            );
            changed = true;
        }
        tx.commit()?;
        if changed {
            self.bump_index_generation();
        }
        Ok(changed)
    }

    pub fn files_by_sha(&self, sha256: &str) -> Result<Vec<FileRow>, DbError> {
        let conn = self.lock_conn()?;
        let sql = format!("SELECT {FILE_ROW_COLUMNS} FROM files WHERE sha256 = ?1 ORDER BY id ASC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([sha256], file_row_from_row)?;
        let mut files = Vec::new();
        for row in rows {
            files.push(row?);
        }
        Ok(files)
    }

    pub fn find_file_by_sha(&self, sha256: &str) -> Result<Option<FileRow>, DbError> {
        let conn = self.lock_conn()?;
        let sql = format!(
            "SELECT {FILE_ROW_COLUMNS} FROM files WHERE sha256 = ?1 ORDER BY vault_rel_path LIMIT 1"
        );
        let row = conn
            .query_row(&sql, [sha256], file_row_from_row)
            .optional()?;
        Ok(row)
    }

    pub fn ocr_row_by_path(&self, rel_path: &str) -> Result<Option<FileRow>, DbError> {
        let conn = self.lock_conn()?;
        let sql = format!("SELECT {FILE_ROW_COLUMNS} FROM files WHERE vault_rel_path = ?1 LIMIT 1");
        let exact = conn
            .query_row(&sql, [rel_path], file_row_from_row)
            .optional()?;
        if exact.is_some() {
            return Ok(exact);
        }
        let all_sql = format!("SELECT {FILE_ROW_COLUMNS} FROM files ORDER BY vault_rel_path");
        let mut stmt = conn.prepare(&all_sql)?;
        let rows = stmt.query_map([], file_row_from_row)?;
        for row in rows {
            let row = row?;
            if crate::metadata::same_rel_path(&row.vault_rel_path, rel_path) {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    /// Queues rows left `running` by a crashed worker.
    pub fn reset_running_ocr(&self) -> Result<usize, DbError> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "UPDATE files SET ocr_state = 'queued', ocr_engine = NULL WHERE ocr_state = 'running'",
            [],
        )?;
        if changed > 0 {
            self.bump_index_generation();
        }
        Ok(changed)
    }

    pub fn queued_ocr_paths(&self) -> Result<Vec<String>, DbError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT vault_rel_path FROM files WHERE ocr_state = 'queued' ORDER BY vault_rel_path",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut paths = Vec::new();
        for row in rows {
            paths.push(row?);
        }
        Ok(paths)
    }

    pub fn queued_ocr_rows(&self) -> Result<Vec<FileRow>, DbError> {
        let conn = self.lock_conn()?;
        let sql = format!(
            "SELECT {FILE_ROW_COLUMNS} FROM files WHERE ocr_state = 'queued'
             ORDER BY vault_rel_path"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], file_row_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn mark_ocr_running(&self, sha256: &str, rel_path: &str) -> Result<bool, DbError> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "UPDATE files SET ocr_state = 'running', ocr_engine = NULL
             WHERE sha256 = ?1 AND vault_rel_path = ?2",
            params![sha256, rel_path],
        )?;
        if changed > 0 {
            self.bump_index_generation();
        }
        Ok(changed > 0)
    }

    /// Marks rows for this content hash that are still pending as running.
    pub fn mark_ocr_running_hash(&self, sha256: &str) -> Result<usize, DbError> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "UPDATE files SET ocr_state = 'running', ocr_engine = NULL
             WHERE sha256 = ?1 AND ocr_state IN ('queued', 'failed', 'partial')",
            params![sha256],
        )?;
        if changed > 0 {
            self.bump_index_generation();
        }
        Ok(changed)
    }

    pub fn requeue_running_identity(&self, sha256: &str, rel_path: &str) -> Result<bool, DbError> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "UPDATE files SET ocr_state = 'queued', ocr_engine = NULL
             WHERE sha256 = ?1 AND vault_rel_path = ?2 AND ocr_state = 'running'",
            params![sha256, rel_path],
        )?;
        if changed > 0 {
            self.bump_index_generation();
        }
        Ok(changed > 0)
    }

    pub fn requeue_running_hash(&self, sha256: &str) -> Result<usize, DbError> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "UPDATE files SET ocr_state = 'queued', ocr_engine = NULL
             WHERE sha256 = ?1 AND ocr_state = 'running'",
            params![sha256],
        )?;
        if changed > 0 {
            self.bump_index_generation();
        }
        Ok(changed)
    }

    /// Updates every row with this content hash and its search text in one
    /// transaction. Rows are identified by content hash, never by a path or
    /// old row id, so a move or index rebuild still lands on the right row.
    /// A failed result never overwrites a row that already holds a reading.
    pub fn complete_ocr_hash(
        &self,
        sha256: &str,
        state: &str,
        engine: Option<&str>,
        text: &str,
    ) -> Result<usize, DbError> {
        let conn = self.lock_conn()?;
        let tx = conn.unchecked_transaction()?;
        let rows: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, vault_rel_path FROM files
                 WHERE sha256 = ?1 AND (?2 != 'failed' OR ocr_state != 'done')
                 ORDER BY id",
            )?;
            let mapped = stmt.query_map(params![sha256, state], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            let mut rows = Vec::new();
            for row in mapped {
                rows.push(row?);
            }
            rows
        };
        if rows.is_empty() {
            return Ok(0);
        }
        if state == "failed" {
            tx.execute(
                "UPDATE files SET ocr_state = ?2, ocr_engine = ?3
                 WHERE sha256 = ?1 AND ocr_state != 'done'",
                params![sha256, state, engine],
            )?;
        } else {
            tx.execute(
                "UPDATE files SET ocr_state = ?2, ocr_engine = ?3 WHERE sha256 = ?1",
                params![sha256, state, engine],
            )?;
        }
        let ocr_text = if matches!(state, "done" | "partial") {
            crate::search::index_text(text)
        } else {
            String::new()
        };
        for (row_id, rel_path) in &rows {
            // Keep the current searchable name (QR labels/kind are added by
            // the QR update paths); only the OCR text changed here.
            let existing_name: Option<String> = tx
                .query_row(
                    "SELECT name FROM files_fts WHERE rowid = ?1",
                    params![row_id],
                    |row| row.get(0),
                )
                .optional()?;
            let name =
                existing_name.unwrap_or_else(|| crate::search::index_text(basename(rel_path)));
            tx.execute("DELETE FROM files_fts WHERE rowid = ?1", params![row_id])?;
            tx.execute(
                "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
                params![row_id, name, ocr_text],
            )?;
        }
        tx.commit()?;
        self.bump_index_generation();
        Ok(rows.len())
    }

    /// Updates the OCR state and search text for one content hash and path
    /// inside one transaction. Kept for callers that already hold a path.
    pub fn complete_ocr_identity(
        &self,
        sha256: &str,
        rel_path: &str,
        state: &str,
        engine: Option<&str>,
        text: &str,
    ) -> Result<bool, DbError> {
        let conn = self.lock_conn()?;
        let tx = conn.unchecked_transaction()?;
        let row_id: Option<i64> = tx
            .query_row(
                "SELECT id FROM files WHERE sha256 = ?1 AND vault_rel_path = ?2",
                params![sha256, rel_path],
                |row| row.get(0),
            )
            .optional()?;
        let Some(row_id) = row_id else {
            return Ok(false);
        };
        tx.execute(
            "UPDATE files SET ocr_state = ?3, ocr_engine = ?4
             WHERE sha256 = ?1 AND vault_rel_path = ?2",
            params![sha256, rel_path, state, engine],
        )?;
        let existing_name: Option<String> = tx
            .query_row(
                "SELECT name FROM files_fts WHERE rowid = ?1",
                params![row_id],
                |row| row.get(0),
            )
            .optional()?;
        let name = existing_name.unwrap_or_else(|| crate::search::index_text(basename(rel_path)));
        let ocr_text = if matches!(state, "done" | "partial") {
            crate::search::index_text(text)
        } else {
            String::new()
        };
        tx.execute("DELETE FROM files_fts WHERE rowid = ?1", params![row_id])?;
        tx.execute(
            "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
            params![row_id, name, ocr_text],
        )?;
        tx.commit()?;
        self.bump_index_generation();
        Ok(true)
    }

    /// Saves the turn for every row with this content hash, because identical
    /// bytes share one saved record and one turn.
    pub fn set_rotation_for_sha(&self, sha256: &str, degrees: i32) -> Result<usize, DbError> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "UPDATE files SET rotated_deg = ?2 WHERE sha256 = ?1",
            params![sha256, degrees],
        )?;
        if changed > 0 {
            self.bump_index_generation();
        }
        Ok(changed)
    }

    /// Marks every readable copy of this content as queued so an explicit
    /// read again or a turn runs the text reader again.
    pub fn requeue_for_reading(&self, sha256: &str) -> Result<usize, DbError> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "UPDATE files SET ocr_state = 'queued', ocr_engine = NULL
             WHERE sha256 = ?1 AND ocr_state NOT IN ('needs_password', 'unsupported')",
            params![sha256],
        )?;
        if changed > 0 {
            self.bump_index_generation();
        }
        Ok(changed)
    }

    pub fn reset_failed_ocr(&self) -> Result<Vec<String>, DbError> {
        let conn = self.lock_conn()?;
        let tx = conn.unchecked_transaction()?;
        let paths = {
            let mut stmt = tx.prepare(
                "SELECT vault_rel_path FROM files WHERE ocr_state IN ('failed', 'partial')
                 ORDER BY vault_rel_path",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            let mut paths = Vec::new();
            for row in rows {
                paths.push(row?);
            }
            paths
        };
        tx.execute(
            "UPDATE files SET ocr_state = 'queued', ocr_engine = NULL
             WHERE ocr_state IN ('failed', 'partial')",
            [],
        )?;
        tx.commit()?;
        if !paths.is_empty() {
            self.bump_index_generation();
        }
        Ok(paths)
    }

    pub fn reset_failed_ocr_path(&self, rel_path: &str) -> Result<bool, DbError> {
        let conn = self.lock_conn()?;
        let sql = "SELECT vault_rel_path FROM files
                   WHERE ocr_state IN ('failed', 'partial')
                   ORDER BY vault_rel_path";
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut matched = Vec::new();
        for candidate in rows {
            let candidate = candidate?;
            if crate::metadata::same_rel_path(&candidate, rel_path) {
                matched.push(candidate);
            }
        }
        drop(stmt);
        let mut changed = false;
        for stored_path in matched {
            let updated = conn.execute(
                "UPDATE files SET ocr_state = 'queued', ocr_engine = NULL
                 WHERE vault_rel_path = ?1 AND ocr_state IN ('failed', 'partial')",
                params![stored_path],
            )?;
            changed |= updated > 0;
        }
        if changed {
            self.bump_index_generation();
        }
        Ok(changed)
    }
}
impl Drop for Db {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(debug_assertions)]
pub mod testing {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    static FULL_FILES_LOADS: AtomicUsize = AtomicUsize::new(0);

    pub(crate) fn record_full_files_load() {
        FULL_FILES_LOADS.fetch_add(1, Ordering::SeqCst);
    }

    pub fn reset_full_files_loads() {
        FULL_FILES_LOADS.store(0, Ordering::SeqCst);
    }

    pub fn full_files_loads() -> usize {
        FULL_FILES_LOADS.load(Ordering::SeqCst)
    }

    fn open_indexes() -> &'static Mutex<HashMap<PathBuf, usize>> {
        static OPEN_INDEXES: OnceLock<Mutex<HashMap<PathBuf, usize>>> = OnceLock::new();
        OPEN_INDEXES.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub(super) fn record_open(path: &Path) {
        *open_indexes()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(path.to_path_buf())
            .or_insert(0) += 1;
    }

    pub(super) fn record_close(path: &Path) {
        let mut map = open_indexes()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(count) = map.get_mut(path) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                map.remove(path);
            }
        }
    }

    /// Number of open connections for one index path in this test process.
    pub fn open_count_for(path: &Path) -> usize {
        open_indexes()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(path)
            .copied()
            .unwrap_or(0)
    }
}

pub(crate) fn ensure_file_id_highwater(
    tx: &rusqlite::Transaction<'_>,
) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS file_id_highwater (
           id INTEGER PRIMARY KEY CHECK (id = 1),
           last_id INTEGER NOT NULL
         );",
    )?;
    let max_files: i64 = tx.query_row("SELECT COALESCE(MAX(id), 0) FROM files", [], |row| {
        row.get(0)
    })?;
    tx.execute(
        "INSERT INTO file_id_highwater (id, last_id) VALUES (1, ?1)
         ON CONFLICT(id) DO UPDATE SET last_id = MAX(last_id, excluded.last_id)",
        params![max_files],
    )?;
    Ok(())
}

pub(crate) fn allocate_file_id(tx: &rusqlite::Transaction<'_>) -> Result<i64, rusqlite::Error> {
    ensure_file_id_highwater(tx)?;
    let stored: i64 = tx.query_row(
        "SELECT last_id FROM file_id_highwater WHERE id = 1",
        [],
        |row| row.get(0),
    )?;
    let id = stored.saturating_add(1).max(1);
    tx.execute(
        "UPDATE file_id_highwater SET last_id = ?1 WHERE id = 1",
        params![id],
    )?;
    Ok(id)
}

fn insert_file_row_in(
    tx: &rusqlite::Transaction<'_>,
    row: &FileRow,
) -> Result<i64, rusqlite::Error> {
    let id = allocate_file_id(tx)?;
    tx.execute(
        "INSERT INTO files (
            id, vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year,
            date_text, store_text, item_text, due_date, reminder_note,
            state, snoozed_until, ocr_state, ocr_engine, rotated_deg, filed_at_us
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
        params![
            id,
            row.vault_rel_path,
            row.sha256,
            row.bytes,
            row.mtime_ms,
            row.ext,
            row.shelf,
            row.year,
            row.date_text,
            row.store_text,
            row.item_text,
            row.due_date,
            row.reminder_note,
            row.state,
            row.snoozed_until,
            row.ocr_state,
            row.ocr_engine,
            row.rotated_deg,
            row.filed_at_us,
        ],
    )?;
    let name = crate::search::index_text(basename(&row.vault_rel_path));
    tx.execute(
        "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
        params![id, name, ""],
    )?;
    Ok(id)
}

fn basename(rel_path: &str) -> &str {
    rel_path.rsplit('/').next().unwrap_or(rel_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_aside_index_moves_wal_and_shm_with_it() {
        let dir = std::env::temp_dir().join(format!(
            "ligpit-db-set-aside-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        fs::create_dir_all(&dir).expect("temp app data");
        let index = index_path(&dir);
        let wal = PathBuf::from(format!("{}-wal", index.display()));
        let shm = PathBuf::from(format!("{}-shm", index.display()));
        fs::write(&index, b"damaged index").expect("write index");
        fs::write(&wal, b"old wal").expect("write wal");
        fs::write(&shm, b"old shm").expect("write shm");

        let target = set_aside_index(&dir, &index).expect("set aside index");
        assert!(!index.exists());
        assert_eq!(
            fs::read(&target).expect("read set-aside index"),
            b"damaged index"
        );
        assert_eq!(
            fs::read(format!("{}-wal", target.display())).expect("read set-aside wal"),
            b"old wal"
        );
        assert_eq!(
            fs::read(format!("{}-shm", target.display())).expect("read set-aside shm"),
            b"old shm"
        );
        assert!(!wal.exists());
        assert!(!shm.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
