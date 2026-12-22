//! Rebuildable SQLite index stored in app data, never inside the Vault.

use crate::fsops::{self, EntryKind};
use rusqlite::{params, Connection, OptionalExtension};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use thiserror::Error;

pub const SCHEMA_VERSION: i32 = 1;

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
  ocr_engine TEXT, rotated_deg INTEGER NOT NULL DEFAULT 0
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
"#;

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
    #[error("index lock was poisoned")]
    Poisoned,
}

pub(crate) const FILE_ROW_COLUMNS: &str = "id, vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year, date_text, store_text, item_text, due_date, reminder_note, state, snoozed_until, ocr_state, ocr_engine, rotated_deg";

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
    conn: Mutex<Connection>,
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
        if let Err(error) = tx.execute_batch(SCHEMA_SQL) {
            if looks_like_wrong_schema(&error) {
                return Err(DbError::WrongSchema {
                    detail: error.to_string(),
                });
            }
            return Err(DbError::Sqlite(error));
        }
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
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

fn should_set_aside(error: &DbError) -> bool {
    match error {
        DbError::NewerSchema { .. } | DbError::WrongSchema { .. } => true,
        DbError::Sqlite(rusqlite::Error::SqliteFailure(sqlite, _)) => matches!(
            sqlite.code,
            rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
        ),
        _ => false,
    }
}

fn open_connection(path: &Path) -> Result<Connection, DbError> {
    let mut conn = Connection::open(path)?;
    configure(&conn)?;
    migrate(&mut conn)?;
    verify_schema(&conn)?;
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

fn set_aside_index(app_data_dir: &Path, index_path: &Path) -> Result<PathBuf, DbError> {
    let target = next_backup_path(app_data_dir);
    fs::rename(index_path, &target).map_err(|source| DbError::Io {
        path: index_path.to_path_buf(),
        source,
    })?;
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", index_path.display()));
        if fs::symlink_metadata(&sidecar).is_ok() {
            let sidecar_target = PathBuf::from(format!("{}{suffix}", target.display()));
            let _ = fs::rename(&sidecar, sidecar_target);
        }
    }
    Ok(target)
}

impl Db {
    pub fn open(app_data_dir: impl AsRef<Path>) -> Result<Self, DbError> {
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

        let path = index_path(app_data_dir);
        match fsops::entry_kind_no_follow(&path) {
            Ok(Some(EntryKind::Link)) => {
                return Err(DbError::Link { path });
            }
            Ok(Some(EntryKind::File)) => {}
            Ok(None) => {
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
                open_connection(&path)?
            }
            Err(error) => return Err(error),
        };
        Ok(Self {
            path,
            conn: Mutex::new(conn),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn lock_conn(&self) -> Result<MutexGuard<'_, Connection>, DbError> {
        self.conn.lock().map_err(|_| DbError::Poisoned)
    }

    pub fn files(&self) -> Result<Vec<FileRow>, DbError> {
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
        Ok(changed)
    }

    pub fn requeue_running_identity(&self, sha256: &str, rel_path: &str) -> Result<bool, DbError> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "UPDATE files SET ocr_state = 'queued', ocr_engine = NULL
             WHERE sha256 = ?1 AND vault_rel_path = ?2 AND ocr_state = 'running'",
            params![sha256, rel_path],
        )?;
        Ok(changed > 0)
    }

    pub fn requeue_running_hash(&self, sha256: &str) -> Result<usize, DbError> {
        let conn = self.lock_conn()?;
        let changed = conn.execute(
            "UPDATE files SET ocr_state = 'queued', ocr_engine = NULL
             WHERE sha256 = ?1 AND ocr_state = 'running'",
            params![sha256],
        )?;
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
            let name = crate::search::index_text(basename(rel_path));
            tx.execute("DELETE FROM files_fts WHERE rowid = ?1", params![row_id])?;
            tx.execute(
                "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
                params![row_id, name, ocr_text],
            )?;
        }
        tx.commit()?;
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
        let name = crate::search::index_text(basename(rel_path));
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
        Ok(true)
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
        Ok(changed)
    }
}
fn basename(rel_path: &str) -> &str {
    rel_path.rsplit('/').next().unwrap_or(rel_path)
}
