mod common;

use common::{entry_names, read_file, sorted_tree, temp_dir, write_file};
use ligpit_lib::db::{self, Db, SCHEMA_VERSION};
use ligpit_lib::fsops;
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::money::{self, DocKind, MoneyDirection, MoneyRecord, MoneySource};
use ligpit_lib::qr::{self, Marks, QrKind, QrRecord, QR_RECORD_VERSION};
use ligpit_lib::search;
use ligpit_lib::vault::{self, IssueKind};
use std::fs;
use std::path::{Path, PathBuf};

struct Fixture {
    _temp: tempfile::TempDir,
    vault: PathBuf,
    app_data: PathBuf,
}

fn fixture(prefix: &str) -> Fixture {
    let temp = temp_dir(prefix);
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    vault::create_vault(&vault).expect("vault");
    Fixture {
        _temp: temp,
        vault,
        app_data,
    }
}

fn hash_file(path: &Path) -> String {
    fsops::sha256_file(path).expect("hash")
}

fn metadata_for(hash: &str, rel_path: &str) -> Metadata {
    Metadata {
        version: 1,
        sha256: hash.to_string(),
        last_known_rel_path: rel_path.to_string(),
        store: Some("Acme Hardware".to_string()),
        item: Some("Receipt".to_string()),
        date: Some("2026-03-14".to_string()),
        due_date: Some("2026-04-01".to_string()),
        reminder_note: Some("Return by".to_string()),
        state: "pending".to_string(),
        snoozed_until: None,
        filed_at_us: None,
        rotated_deg: None,
        extra: Default::default(),
    }
}

fn open_db(fixture: &Fixture) -> Db {
    Db::open(&fixture.app_data).expect("db open")
}

fn delete_index(db: Db, _app_data: &Path) {
    let path = db.path().to_path_buf();
    drop(db);
    fs::remove_file(&path).expect("delete index");
    assert!(!path.exists());
}

#[test]
fn schema_has_exact_fields_wal_and_migrations() {
    let fixture = fixture("ligpit-index-schema");
    let db = open_db(&fixture);
    let conn = rusqlite::Connection::open(db.path()).expect("inspect connection");

    let journal: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("journal mode");
    assert_eq!(journal.to_lowercase(), "wal");
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user version");
    assert_eq!(version, SCHEMA_VERSION);

    let mut stmt = conn
        .prepare("PRAGMA table_info(files)")
        .expect("files table info");
    let file_columns: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .expect("columns")
        .map(|row| row.expect("column"))
        .collect();
    for expected in [
        "id",
        "vault_rel_path",
        "sha256",
        "bytes",
        "mtime_ms",
        "ext",
        "shelf",
        "year",
        "date_text",
        "store_text",
        "item_text",
        "due_date",
        "reminder_note",
        "state",
        "snoozed_until",
        "ocr_state",
        "ocr_engine",
        "rotated_deg",
    ] {
        assert!(
            file_columns.iter().any(|name| name == expected),
            "missing {expected}"
        );
    }

    let mut stmt = conn
        .prepare("PRAGMA table_info(reminders)")
        .expect("reminders table info");
    let reminder_columns: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .expect("columns")
        .map(|row| row.expect("column"))
        .collect();
    for expected in ["id", "sha256", "due_date", "note", "state", "snoozed_until"] {
        assert!(
            reminder_columns.iter().any(|name| name == expected),
            "missing {expected}"
        );
    }

    let mut stmt = conn
        .prepare("PRAGMA table_info(files_fts)")
        .expect("fts table info");
    let fts_columns: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .expect("columns")
        .map(|row| row.expect("column"))
        .collect();
    assert_eq!(fts_columns, vec!["file_id", "name", "ocr_text"]);

    let index_in_vault = sorted_tree(&fixture.vault)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("index.sqlite3"))
        })
        .count();
    assert_eq!(index_in_vault, 0);
}

const V010_SCHEMA_SQL: &str = r#"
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
"#;

#[test]
fn index_opened_by_this_build_stays_at_version_3_for_v010() {
    let fixture = fixture("ligpit-index-v010-going-back");
    write_file(
        &fixture
            .vault
            .join("Receipts")
            .join("2026")
            .join("2026-03-14_acme.pdf"),
        b"synthetic receipt bytes",
    );
    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild index");
    let conn = rusqlite::Connection::open(db.path()).expect("inspect connection");

    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user version");
    assert_eq!(SCHEMA_VERSION, 3);
    assert_eq!(
        version, 3,
        "an index opened by this build must stay at version 3"
    );
    let old_table: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'qr_search_marks'",
            [],
            |row| row.get(0),
        )
        .expect("count old marks table");
    assert_eq!(old_table, 0, "the old marks table is not kept");
    let new_table: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'qr_search_marks_2'",
            [],
            |row| row.get(0),
        )
        .expect("count new marks table");
    assert_eq!(new_table, 1, "the new marks table exists");

    // Exact v0.1.0 schema creation and opening checks
    // (`git show v0.1.0:src-tauri/src/db.rs`).
    conn.execute_batch(V010_SCHEMA_SQL)
        .expect("v0.1.0 schema creation statements still succeed");
    let files_query = "SELECT id, vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year, date_text, store_text, item_text, due_date, reminder_note, state, snoozed_until, ocr_state, ocr_engine, rotated_deg, filed_at_us FROM files LIMIT 0";
    for query in [
        files_query,
        "SELECT id, sha256, due_date, note, state, snoozed_until FROM reminders LIMIT 0",
        "SELECT file_id, name, ocr_text FROM files_fts LIMIT 0",
    ] {
        conn.prepare(query)
            .unwrap_or_else(|error| panic!("v0.1.0 check failed for {query}: {error}"));
    }
    conn.execute(
        "INSERT INTO files_fts(files_fts) VALUES('integrity-check')",
        [],
    )
    .expect("v0.1.0 FTS integrity check still succeeds");
    let version_after: i32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user version after v0.1.0 checks");
    assert_eq!(version_after, 3);
}

#[test]
fn rebuild_restores_rows_metadata_ocr_and_reminders_after_deleting_index() {
    let fixture = fixture("ligpit-index-rebuild");
    let rel = "Receipts/2026/2026-03-14_acme.pdf";
    let document = fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("2026-03-14_acme.pdf");
    write_file(&document, b"synthetic receipt bytes");
    let hash = hash_file(&document);
    let mut meta = metadata_for(&hash, rel);
    meta.snoozed_until = Some("2026-03-18".to_string());
    metadata::write_metadata(&fixture.vault, &meta).expect("metadata");
    metadata::write_ocr_text_with_engine(
        &fixture.vault,
        &hash,
        "vision",
        "ACME HARDWARE TOTAL 42.10",
    )
    .expect("ocr");

    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    assert_eq!(report.files_indexed, 1);
    assert_eq!(report.reminders, 1);
    assert_eq!(report.requeued_ocr, 0);
    assert!(report.complete);
    assert!(report.issues.is_empty(), "issues: {:?}", report.issues);

    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.vault_rel_path, rel);
    assert_eq!(row.sha256, hash);
    assert_eq!(row.bytes, "synthetic receipt bytes".len() as i64);
    assert_eq!(row.ext, "pdf");
    assert_eq!(row.shelf.as_deref(), Some("Receipts"));
    assert_eq!(row.year, Some(2026));
    assert_eq!(row.date_text.as_deref(), Some("2026-03-14"));
    assert_eq!(row.store_text.as_deref(), Some("Acme Hardware"));
    assert_eq!(row.item_text.as_deref(), Some("Receipt"));
    assert_eq!(row.due_date.as_deref(), Some("2026-04-01"));
    assert_eq!(row.reminder_note.as_deref(), Some("Return by"));
    assert_eq!(row.state.as_deref(), Some("pending"));
    assert_eq!(row.snoozed_until.as_deref(), Some("2026-03-18"));
    assert_eq!(row.ocr_state, "done");
    assert_eq!(row.ocr_engine.as_deref(), Some("vision"));
    assert_eq!(row.rotated_deg, 0);

    let reminders = db.reminders().expect("reminders");
    assert_eq!(reminders.len(), 1);
    assert_eq!(reminders[0].sha256, hash);
    assert_eq!(reminders[0].due_date, "2026-04-01");
    assert_eq!(reminders[0].note.as_deref(), Some("Return by"));
    assert_eq!(reminders[0].state, "pending");
    assert_eq!(reminders[0].snoozed_until.as_deref(), Some("2026-03-18"));

    let hits = search::search(&db, "HARDWARE").expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].vault_rel_path, rel);

    delete_index(db, &fixture.app_data);
    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild after delete");
    assert_eq!(report.files_indexed, 1);
    assert_eq!(report.reminders, 1);
    assert_eq!(db.files().expect("files").len(), 1);
    assert_eq!(db.reminders().expect("reminders").len(), 1);
    assert_eq!(search::search(&db, "HARDWARE").expect("search").len(), 1);

    fs::remove_dir_all(fixture.vault.join(".ligpit").join("ocr")).expect("missing ocr dir");
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild missing ocr");
    assert_eq!(report.requeued_ocr, 1);
    let rows = db.files().expect("files");
    assert_eq!(rows[0].ocr_state, "queued");
    assert_eq!(rows[0].ocr_engine, None);
    assert!(search::search(&db, "HARDWARE").expect("search").is_empty());
    assert_eq!(search::search(&db, "acme").expect("search").len(), 1);
}

#[test]
fn legacy_code_check_cache_is_ignored_and_removed() {
    let fixture = fixture("ligpit-index-legacy-check-cache");
    let rel = "Inbox/old-reading.png";
    let document = fixture.vault.join(rel);
    write_file(&document, b"synthetic old reading bytes");
    let hash = hash_file(&document);
    metadata::write_ocr_state(
        &fixture.vault,
        &hash,
        "done",
        Some("vision"),
        "Wi-Fi password: OLDSTALEPASS 8842\nSafe old words",
    )
    .expect("unmarked old record");
    let cache_path = fixture
        .vault
        .join(".ligpit")
        .join("ocr")
        .join(".code-checks");
    write_file(&cache_path, format!("{hash} 1\n").as_bytes());

    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    assert!(report.requeued_ocr >= 1, "{report:?}");
    assert!(
        !cache_path.exists(),
        "the shared code-check cache file must be removed"
    );
    let rows = db.files().expect("files");
    assert_eq!(rows[0].ocr_state, "queued");
    assert!(
        search::search(&db, "OLDSTALEPASS")
            .expect("search")
            .is_empty(),
        "the old cache must not make an unmarked record trusted"
    );
}

#[test]
fn needs_password_and_no_text_states_survive_rebuild() {
    let fixture = fixture("ligpit-index-states");
    let locked = fixture.vault.join("Inbox").join("locked.pdf");
    write_file(&locked, b"synthetic locked pdf bytes");
    let locked_hash = hash_file(&locked);
    metadata::write_ocr_state(&fixture.vault, &locked_hash, "needs_password", None, "")
        .expect("needs_password marker");
    let blank = fixture.vault.join("Inbox").join("blank.jpg");
    write_file(&blank, b"synthetic blank image bytes");
    let blank_hash = hash_file(&blank);
    metadata::write_ocr_state(&fixture.vault, &blank_hash, "no_text", Some("vision"), "")
        .expect("no_text marker");

    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    let rows = db.files().expect("files");
    let locked_row = rows
        .iter()
        .find(|row| row.vault_rel_path == "Inbox/locked.pdf")
        .expect("locked row");
    assert_eq!(locked_row.ocr_state, "needs_password");
    assert_eq!(locked_row.ocr_engine, None);
    let blank_row = rows
        .iter()
        .find(|row| row.vault_rel_path == "Inbox/blank.jpg")
        .expect("blank row");
    assert_eq!(blank_row.ocr_state, "no_text");

    delete_index(db, &fixture.app_data);
    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild after delete");
    let rows = db.files().expect("files");
    let locked_row = rows
        .iter()
        .find(|row| row.vault_rel_path == "Inbox/locked.pdf")
        .expect("locked row");
    assert_eq!(locked_row.ocr_state, "needs_password");
    assert_ne!(locked_row.ocr_state, "failed");
    let blank_row = rows
        .iter()
        .find(|row| row.vault_rel_path == "Inbox/blank.jpg")
        .expect("blank row");
    assert_eq!(blank_row.ocr_state, "no_text");
}

#[test]
fn finder_rename_reconnects_by_hash_and_updates_last_known_path() {
    let fixture = fixture("ligpit-index-rename");
    let old_rel = "Receipts/2025/receipt.pdf";
    let new_rel = "Receipts/2026/renamed receipt.pdf";
    let old_path = fixture
        .vault
        .join("Receipts")
        .join("2025")
        .join("receipt.pdf");
    let new_path = fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("renamed receipt.pdf");
    write_file(&old_path, b"synthetic renamed document");
    let hash = hash_file(&old_path);
    let meta = metadata_for(&hash, old_rel);
    metadata::write_metadata(&fixture.vault, &meta).expect("metadata");
    metadata::write_ocr_text_with_engine(&fixture.vault, &hash, "vision", "RENAMED TOKEN")
        .expect("ocr");
    fs::create_dir_all(new_path.parent().expect("parent")).expect("new year");
    fs::rename(&old_path, &new_path).expect("finder rename");

    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].vault_rel_path, new_rel);
    assert_eq!(rows[0].sha256, hash);
    assert_eq!(rows[0].ocr_state, "done");
    let updated = metadata::read_metadata(&fixture.vault, &hash)
        .expect("read")
        .expect("metadata exists");
    assert_eq!(updated.last_known_rel_path, new_rel);
    assert_eq!(updated.due_date.as_deref(), Some("2026-04-01"));
    assert_eq!(updated.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(db.reminders().expect("reminders").len(), 1);
    assert_eq!(search::search(&db, "RENAMED").expect("search").len(), 1);
}

#[test]
fn reconcile_queues_a_turned_page_whose_saved_text_is_sideways() {
    let fixture = fixture("ligpit-index-turn-queue");
    let rel = "Receipts/2026/2026-03-14_acme.pdf";
    let document = fixture.vault.join(rel);
    write_file(&document, b"turned synthetic receipt bytes");
    let hash = hash_file(&document);
    let mut meta = metadata_for(&hash, rel);
    meta.rotated_deg = Some(90);
    metadata::write_metadata(&fixture.vault, &meta).expect("metadata");
    metadata::write_ocr_text_with_engine(&fixture.vault, &hash, "vision", "SIDEWAYS OLD WORDS")
        .expect("ocr");

    let db = open_db(&fixture);
    let report = vault::reconcile_index(&fixture.vault, &db).expect("reconcile");
    assert_eq!(report.requeued_ocr, 1);
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].ocr_state, "queued");
    assert_eq!(rows[0].rotated_deg, 90);
    assert_eq!(rows[0].ocr_engine.as_deref(), Some("vision"));
    assert_eq!(search::search(&db, "SIDEWAYS").expect("search").len(), 1);
    let record = metadata::read_ocr_record(&fixture.vault, &hash)
        .expect("record")
        .expect("saved text is kept");
    assert_eq!(record.text, "SIDEWAYS OLD WORDS");
}

#[cfg(unix)]
#[test]
fn reconcile_keeps_details_when_the_record_cannot_be_read() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = fixture("ligpit-index-record-locked");
    let rel = "Receipts/2026/2026-03-14_acme.pdf";
    let document = fixture.vault.join(rel);
    write_file(&document, b"synthetic receipt bytes");
    let hash = hash_file(&document);
    metadata::write_metadata(&fixture.vault, &metadata_for(&hash, rel)).expect("metadata");
    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    assert_eq!(db.reminders().expect("reminders").len(), 1);

    let record = metadata::metadata_path(&fixture.vault, &hash);
    // A newer time makes the cached stamp miss; no read permission makes the read fail.
    fs::File::options()
        .write(true)
        .open(&record)
        .expect("open record")
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
        .expect("touch");
    fs::set_permissions(&record, fs::Permissions::from_mode(0o000)).expect("deny");
    let result = vault::reconcile_index(&fixture.vault, &db);
    fs::set_permissions(&record, fs::Permissions::from_mode(0o644)).expect("restore");
    result.expect("reconcile");

    let rows = db.files().expect("files");
    assert_eq!(rows[0].store_text.as_deref(), Some("Acme Hardware"));
    assert_eq!(rows[0].due_date.as_deref(), Some("2026-04-01"));
    assert_eq!(db.reminders().expect("reminders").len(), 1);
}

#[test]
fn edited_file_migrates_metadata_only_when_old_hash_is_gone_and_never_reuses_ocr() {
    let migrate_fixture = fixture("ligpit-index-migrate");
    let rel = "Receipts/2026/statement.pdf";
    let path = migrate_fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("statement.pdf");
    write_file(&path, b"old statement bytes");
    let old_hash = hash_file(&path);
    let mut meta = metadata_for(&old_hash, rel);
    meta.item = Some("Statement".to_string());
    metadata::write_metadata(&migrate_fixture.vault, &meta).expect("metadata");
    metadata::write_ocr_text_with_engine(
        &migrate_fixture.vault,
        &old_hash,
        "vision",
        "OLDOCRTOKEN",
    )
    .expect("old ocr");

    write_file(&path, b"edited statement bytes");
    let new_hash = hash_file(&path);
    assert_ne!(old_hash, new_hash);

    let db = open_db(&migrate_fixture);
    let report = vault::rebuild_index(&migrate_fixture.vault, &db).expect("rebuild");
    assert_eq!(report.migrations.len(), 1);
    assert_eq!(report.migrations[0].old_sha256, old_hash);
    assert_eq!(report.migrations[0].new_sha256, new_hash);
    assert_eq!(report.migrations[0].rel_path, rel);

    let kept_old = metadata::read_metadata(&migrate_fixture.vault, &old_hash)
        .expect("old read")
        .expect("the old record stays so putting the old paper back restores it");
    assert_eq!(kept_old.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(kept_old.last_known_rel_path, rel);
    let migrated = metadata::read_metadata(&migrate_fixture.vault, &new_hash)
        .expect("new read")
        .expect("migrated metadata");
    assert_eq!(migrated.sha256, new_hash);
    assert_eq!(migrated.last_known_rel_path, rel);
    assert_eq!(migrated.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(migrated.item.as_deref(), Some("Statement"));
    assert_eq!(migrated.due_date.as_deref(), Some("2026-04-01"));
    assert_eq!(migrated.state, "pending");
    assert_eq!(
        metadata::read_ocr_text(&migrate_fixture.vault, &new_hash).expect("ocr read"),
        None
    );

    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, new_hash);
    assert_eq!(rows[0].ocr_state, "queued");
    assert_eq!(rows[0].ocr_engine, None);
    assert!(search::search(&db, "OLDOCRTOKEN")
        .expect("search")
        .is_empty());
    let reminders = db.reminders().expect("reminders");
    assert_eq!(reminders.len(), 1);
    assert_eq!(reminders[0].sha256, new_hash);

    // The old hash still present branch.
    let present_fixture = fixture("ligpit-index-old-present");
    let rel = "Receipts/2026/statement.pdf";
    let main_path = present_fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("statement.pdf");
    let copy_path = present_fixture
        .vault
        .join("Receipts")
        .join("2025")
        .join("copy.pdf");
    write_file(&main_path, b"old shared bytes");
    write_file(&copy_path, b"old shared bytes");
    let old_hash = hash_file(&main_path);
    let meta = metadata_for(&old_hash, rel);
    metadata::write_metadata(&present_fixture.vault, &meta).expect("metadata");
    metadata::write_ocr_text_with_engine(
        &present_fixture.vault,
        &old_hash,
        "vision",
        "OLDOCRTOKEN",
    )
    .expect("old ocr");
    write_file(&main_path, b"edited bytes at old path");
    let new_hash = hash_file(&main_path);
    assert_ne!(old_hash, new_hash);

    let db = open_db(&present_fixture);
    let report = vault::rebuild_index(&present_fixture.vault, &db).expect("rebuild");
    assert!(report.migrations.is_empty());
    assert!(report.recovery.iter().any(|issue| {
        issue.kind == IssueKind::MigrationDeferred
            && issue.rel_path.as_deref() == Some("Receipts/2026/statement.pdf")
    }));
    let old_meta = metadata::read_metadata(&present_fixture.vault, &old_hash)
        .expect("old read")
        .expect("old metadata stays");
    assert_eq!(old_meta.sha256, old_hash);
    assert_eq!(old_meta.last_known_rel_path, "Receipts/2025/copy.pdf");
    assert!(metadata::read_metadata(&present_fixture.vault, &new_hash)
        .expect("new read")
        .is_none());

    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 2);
    let old_row = rows
        .iter()
        .find(|row| row.sha256 == old_hash)
        .expect("old row");
    assert_eq!(old_row.vault_rel_path, "Receipts/2025/copy.pdf");
    assert_eq!(old_row.store_text.as_deref(), Some("Acme Hardware"));
    assert_eq!(old_row.ocr_state, "done");
    let new_row = rows
        .iter()
        .find(|row| row.sha256 == new_hash)
        .expect("new row");
    assert_eq!(new_row.vault_rel_path, rel);
    assert_eq!(new_row.store_text, None);
    assert_eq!(new_row.date_text, None);
    assert_eq!(new_row.due_date, None);
    assert_eq!(new_row.state.as_deref(), Some("none"));
    assert_eq!(new_row.ocr_state, "queued");
    let hits = search::search(&db, "OLDOCRTOKEN").expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].sha256, old_hash);
}

#[test]
fn identical_bytes_share_one_metadata_record_and_reminder_for_both_paths() {
    let fixture = fixture("ligpit-index-identical");
    let first_rel = "Receipts/2026/a.pdf";
    let second_rel = "Receipts/2026/b.pdf";
    let first = fixture.vault.join("Receipts").join("2026").join("a.pdf");
    let second = fixture.vault.join("Receipts").join("2026").join("b.pdf");
    write_file(&first, b"identical synthetic bytes");
    write_file(&second, b"identical synthetic bytes");
    let hash = hash_file(&first);
    metadata::write_metadata(&fixture.vault, &metadata_for(&hash, first_rel)).expect("metadata");
    metadata::write_ocr_text_with_engine(&fixture.vault, &hash, "vision", "SHARED TOKEN")
        .expect("ocr");

    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.sha256 == hash));
    assert!(rows.iter().any(|row| row.vault_rel_path == first_rel));
    assert!(rows.iter().any(|row| row.vault_rel_path == second_rel));
    assert!(rows
        .iter()
        .all(|row| row.due_date.as_deref() == Some("2026-04-01")));
    assert_eq!(db.reminders().expect("reminders").len(), 1);
    assert_eq!(
        entry_names(&fixture.vault.join(".ligpit").join("metadata")),
        vec![format!("{hash}.json")]
    );
    let meta = metadata::read_metadata(&fixture.vault, &hash)
        .expect("read")
        .expect("exists");
    assert_eq!(meta.last_known_rel_path, first_rel);
    assert_eq!(search::search(&db, "SHARED").expect("search").len(), 2);

    write_file(&first, b"edited copy bytes");
    let edited_hash = hash_file(&first);
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild edited copy");
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 2);
    let old_row = rows.iter().find(|row| row.sha256 == hash).expect("old row");
    assert_eq!(old_row.vault_rel_path, second_rel);
    assert_eq!(old_row.store_text.as_deref(), Some("Acme Hardware"));
    let edited_row = rows
        .iter()
        .find(|row| row.sha256 == edited_hash)
        .expect("edited row");
    assert_eq!(edited_row.vault_rel_path, first_rel);
    assert_eq!(edited_row.store_text, None);
    assert!(metadata::read_metadata(&fixture.vault, &edited_hash)
        .expect("read")
        .is_none());
}

#[test]
fn ambiguous_path_matches_report_recovery_and_do_not_merge() {
    let fixture = fixture("ligpit-index-ambiguous");
    let rel = "Receipts/2026/doc.pdf";
    let doc = fixture.vault.join("Receipts").join("2026").join("doc.pdf");
    write_file(&doc, b"new ambiguous bytes");
    let new_hash = hash_file(&doc);
    let first_hash = "1".repeat(64);
    let second_hash = "2".repeat(64);
    let first = metadata_for(&first_hash, rel);
    let second = metadata_for(&second_hash, rel);
    metadata::write_metadata(&fixture.vault, &first).expect("first metadata");
    metadata::write_metadata(&fixture.vault, &second).expect("second metadata");

    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    assert!(
        report
            .recovery
            .iter()
            .any(|issue| issue.kind == IssueKind::AmbiguousMetadata),
        "recovery: {:?}",
        report.recovery
    );
    assert!(report
        .issues
        .iter()
        .any(|issue| issue.kind == IssueKind::AmbiguousMetadata));
    assert_eq!(report.migrations.len(), 0);
    assert_eq!(
        metadata::read_metadata(&fixture.vault, &first_hash)
            .expect("first read")
            .expect("first still present"),
        first
    );
    assert_eq!(
        metadata::read_metadata(&fixture.vault, &second_hash)
            .expect("second read")
            .expect("second still present"),
        second
    );
    assert!(metadata::read_metadata(&fixture.vault, &new_hash)
        .expect("new read")
        .is_none());
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, new_hash);
    assert_eq!(rows[0].store_text, None);
}

#[test]
fn unreadable_vanished_and_cloud_files_are_reported_and_block_migration() {
    let cases = [
        (std::io::ErrorKind::PermissionDenied, IssueKind::Unreadable),
        (std::io::ErrorKind::NotFound, IssueKind::Vanished),
        (std::io::ErrorKind::WouldBlock, IssueKind::Unavailable),
    ];
    for (index, (error_kind, expected_issue)) in cases.into_iter().enumerate() {
        let fixture = fixture(&format!("ligpit-index-unreadable-{index}"));
        let rel = "Receipts/2026/statement.pdf";
        let path = fixture
            .vault
            .join("Receipts")
            .join("2026")
            .join("statement.pdf");
        write_file(&path, b"old bytes before edit");
        let old_hash = hash_file(&path);
        metadata::write_metadata(&fixture.vault, &metadata_for(&old_hash, rel)).expect("metadata");
        write_file(&path, b"new bytes after edit");
        let new_hash = hash_file(&path);
        assert_ne!(old_hash, new_hash);

        let blocked = fixture.vault.join("Inbox").join("blocked.pdf");
        write_file(&blocked, b"cloud or unreadable bytes");
        let readable = fixture.vault.join("Inbox").join("readable.pdf");
        write_file(&readable, b"readable bytes");
        let readable_hash = hash_file(&readable);

        #[cfg(debug_assertions)]
        vault::testing::fail_hash_for(&blocked, error_kind);

        let db = open_db(&fixture);
        let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild should carry on");
        #[cfg(debug_assertions)]
        vault::testing::clear();

        assert!(!report.complete, "incomplete flagged");
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue.kind == expected_issue),
            "expected {expected_issue:?} in {:?}",
            report.issues
        );
        assert!(report.migrations.is_empty());
        assert!(report.recovery.iter().any(|issue| {
            issue.kind == IssueKind::MigrationDeferred && issue.rel_path.as_deref() == Some(rel)
        }));
        let old_meta = metadata::read_metadata(&fixture.vault, &old_hash)
            .expect("old read")
            .expect("old metadata must be kept");
        assert_eq!(old_meta.last_known_rel_path, rel);
        assert_eq!(old_meta.store.as_deref(), Some("Acme Hardware"));
        assert!(metadata::read_metadata(&fixture.vault, &new_hash)
            .expect("new read")
            .is_none());
        let rows = db.files().expect("files");
        assert!(rows.iter().any(|row| row.sha256 == readable_hash));
        assert!(rows.iter().any(|row| row.sha256 == new_hash));
        assert!(!rows
            .iter()
            .any(|row| row.vault_rel_path == "Inbox/blocked.pdf"));

        // Once the scan is complete the migration can happen.
        let report = vault::rebuild_index(&fixture.vault, &db).expect("complete rebuild");
        assert!(report.complete);
        assert_eq!(report.migrations.len(), 1);
        let kept_old = metadata::read_metadata(&fixture.vault, &old_hash)
            .expect("old read")
            .expect("the old record stays");
        assert_eq!(kept_old.store.as_deref(), Some("Acme Hardware"));
        assert!(metadata::read_metadata(&fixture.vault, &new_hash)
            .expect("new read")
            .is_some());
    }
}

#[test]
fn corrupt_newer_and_invalid_metadata_are_reported_and_kept() {
    let fixture = fixture("ligpit-index-bad-metadata");
    let doc = fixture.vault.join("Receipts").join("2026").join("doc.pdf");
    write_file(&doc, b"document with corrupt metadata");
    let hash = hash_file(&doc);
    let corrupt_path = metadata::metadata_path(&fixture.vault, &hash);
    write_file(&corrupt_path, b"not json at all");

    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    assert!(report
        .issues
        .iter()
        .any(|issue| issue.kind == IssueKind::CorruptMetadata));
    assert!(report
        .recovery
        .iter()
        .any(|issue| issue.kind == IssueKind::CorruptMetadata));
    assert_eq!(read_file(&corrupt_path), b"not json at all");
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, hash);
    assert_eq!(rows[0].store_text, None);

    let newer_hash = "d".repeat(64);
    let newer_path = metadata::metadata_path(&fixture.vault, &newer_hash);
    let newer_body = serde_json::to_vec(&serde_json::json!({
        "version": 7,
        "sha256": newer_hash,
        "last_known_rel_path": "Receipts/2026/other.pdf",
        "store": "Newer",
        "item": null,
        "date": null,
        "due_date": null,
        "reminder_note": null,
        "state": "none",
        "snoozed_until": null
    }))
    .expect("json");
    write_file(&newer_path, &newer_body);
    let invalid_hash = "e".repeat(64);
    let invalid_path = metadata::metadata_path(&fixture.vault, &invalid_hash);
    let invalid_body = serde_json::to_vec(&serde_json::json!({
        "version": 1,
        "sha256": invalid_hash,
        "last_known_rel_path": "../escape.pdf",
        "store": null,
        "item": null,
        "date": "not-a-date",
        "due_date": null,
        "reminder_note": null,
        "state": "bogus",
        "snoozed_until": null
    }))
    .expect("json");
    write_file(&invalid_path, &invalid_body);

    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    assert!(report
        .issues
        .iter()
        .any(|issue| issue.kind == IssueKind::NewerMetadata));
    assert!(report
        .issues
        .iter()
        .any(|issue| issue.kind == IssueKind::InvalidMetadata));
    assert_eq!(read_file(&newer_path), newer_body);
    assert_eq!(read_file(&invalid_path), invalid_body);
}

#[test]
fn deleting_ligpit_rebuilds_from_file_names_and_requeues_ocr() {
    let fixture = fixture("ligpit-index-no-ligpit");
    let doc = fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("2026-03-14_acme.pdf");
    write_file(&doc, b"document without metadata");
    let hash = hash_file(&doc);
    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("initial rebuild");
    fs::remove_dir_all(fixture.vault.join(".ligpit")).expect("remove ligpit");
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild without ligpit");
    assert_eq!(report.files_indexed, 1);
    assert!(report.issues.is_empty(), "issues: {:?}", report.issues);
    let rows = db.files().expect("files");
    assert_eq!(rows[0].sha256, hash);
    assert_eq!(rows[0].ocr_state, "queued");
    assert_eq!(rows[0].store_text, None);
    assert_eq!(search::search(&db, "acme").expect("search").len(), 1);
}

#[test]
fn losing_ligpit_keeps_papers_but_loses_details_amounts_reminders_qr_and_turn() {
    let fixture = fixture("ligpit-index-lose-ligpit");
    let rel = "Receipts/2026/2026-03-14_acme.pdf";
    let document = fixture.vault.join(rel);
    write_file(&document, b"synthetic receipt bytes");
    let hash = hash_file(&document);
    let mut meta = metadata_for(&hash, rel);
    meta.rotated_deg = Some(90);
    metadata::write_metadata(&fixture.vault, &meta).expect("metadata");
    metadata::write_ocr_record_with_rotation(
        &fixture.vault,
        &hash,
        &metadata::OcrRecord {
            engine: Some("vision".to_string()),
            state: "done".to_string(),
            text: "ACME HARDWARE TOTAL 42.10".to_string(),
        },
        Some(90),
    )
    .expect("ocr");
    let mut money_record = MoneyRecord::new(&hash, rel, DocKind::Receipt, MoneySource::Typed);
    money_record.total_minor = Some("124000".to_string());
    money_record.places = 2;
    money_record.currency = Some("PHP".to_string());
    money_record.money_direction = Some(MoneyDirection::Out);
    money::write(&fixture.vault, &money_record).expect("money");
    let qr_record = QrRecord {
        version: QR_RECORD_VERSION,
        sha256: hash.clone(),
        last_known_rel_path: rel.to_string(),
        kind: QrKind::Link,
        person_label: None,
        app_label: None,
        masked_details: vec!["invented.example".to_string()],
        marks: Marks::default(),
        contains_sign_in_code: Some(false),
    };
    qr::write_record(&fixture.vault, &qr_record).expect("qr");

    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("initial rebuild");
    assert_eq!(report.files_indexed, 1);
    assert_eq!(report.reminders, 1);
    assert_eq!(report.requeued_ocr, 0);
    assert_eq!(db.files().expect("files")[0].rotated_deg, 90);
    assert_eq!(db.reminders().expect("reminders").len(), 1);
    assert_eq!(search::search(&db, "HARDWARE").expect("search").len(), 1);
    assert!(money::read(&fixture.vault, &hash)
        .expect("money read")
        .is_some());
    assert!(qr::read_record(&fixture.vault, &hash)
        .expect("qr read")
        .is_some());
    assert!(metadata::read_metadata(&fixture.vault, &hash)
        .expect("metadata read")
        .is_some());

    fs::remove_dir_all(fixture.vault.join(".ligpit")).expect("remove ligpit");
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild without ligpit");
    assert_eq!(report.files_indexed, 1);
    assert_eq!(report.reminders, 0);
    assert!(report.complete);
    assert!(report.issues.is_empty(), "issues: {:?}", report.issues);
    assert_eq!(
        read_file(&document),
        b"synthetic receipt bytes",
        "the paper itself stays"
    );
    let rows = db.files().expect("files after ligpit lost");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.sha256, hash);
    assert_eq!(row.store_text, None);
    assert_eq!(row.due_date, None);
    assert_eq!(row.reminder_note, None);
    assert_eq!(row.snoozed_until, None);
    assert_eq!(row.rotated_deg, 0);
    assert_eq!(row.ocr_state, "queued");
    assert_eq!(row.ocr_engine, None);
    assert!(db
        .reminders()
        .expect("reminders after ligpit lost")
        .is_empty());
    assert!(metadata::read_metadata(&fixture.vault, &hash)
        .expect("metadata read")
        .is_none());
    assert!(money::read(&fixture.vault, &hash)
        .expect("money read")
        .is_none());
    assert!(qr::read_record(&fixture.vault, &hash)
        .expect("qr read")
        .is_none());
    assert!(search::search(&db, "HARDWARE")
        .expect("old words search")
        .is_empty());
    assert_eq!(
        search::search(&db, "acme").expect("file name search").len(),
        1
    );
}

#[test]
fn corrupt_index_is_set_aside_and_rebuilt() {
    let temp = temp_dir("ligpit-index-corrupt");
    let app_data = temp.path().join("app-data");
    fs::create_dir_all(&app_data).expect("app data");
    let index_path = db::index_path(&app_data);
    let garbage = b"this is not a sqlite database at all";
    write_file(&index_path, garbage);

    let db = Db::open(&app_data).expect("corrupt index must not be a startup failure");
    assert_eq!(db.path(), index_path.as_path());
    let j: String = rusqlite::Connection::open(db.path())
        .expect("fresh connection")
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("journal mode");
    assert_eq!(j.to_lowercase(), "wal");
    assert!(db.files().expect("files").is_empty());

    let names = entry_names(&app_data);
    let set_aside = names
        .iter()
        .find(|name| name.starts_with("index.sqlite3.corrupt"))
        .unwrap_or_else(|| panic!("set-aside file missing in {names:?}"));
    assert_eq!(read_file(&app_data.join(set_aside)), garbage);

    let vault = temp.path().join("Vault");
    vault::create_vault(&vault).expect("vault");
    write_file(&vault.join("Inbox").join("doc.pdf"), b"document bytes");
    let report = vault::rebuild_index(&vault, &db).expect("rebuild into fresh index");
    assert_eq!(report.files_indexed, 1);
}

#[test]
fn set_aside_corrupt_index_takes_its_wal_and_shm_sidecars() {
    let temp = temp_dir("ligpit-index-corrupt-sidecars");
    let app_data = temp.path().join("app-data");
    fs::create_dir_all(&app_data).expect("app data");
    let index_path = db::index_path(&app_data);
    write_file(&index_path, b"not a sqlite database at all");
    write_file(
        &PathBuf::from(format!("{}-wal", index_path.display())),
        b"old corrupt wal bytes",
    );
    write_file(
        &PathBuf::from(format!("{}-shm", index_path.display())),
        b"old corrupt shm bytes",
    );

    let db = Db::open(&app_data).expect("corrupt index opens fresh");
    assert!(db.files().expect("files").is_empty());
    let names = entry_names(&app_data);
    let set_aside = names
        .iter()
        .find(|name| {
            name.starts_with("index.sqlite3.corrupt")
                && !name.ends_with("-wal")
                && !name.ends_with("-shm")
        })
        .unwrap_or_else(|| panic!("set-aside file missing in {names:?}"));
    for (suffix, old) in [
        ("-wal", b"old corrupt wal bytes".as_slice()),
        ("-shm", b"old corrupt shm bytes".as_slice()),
    ] {
        let live = PathBuf::from(format!("{}{suffix}", index_path.display()));
        if let Ok(bytes) = fs::read(&live) {
            assert_ne!(
                bytes, old,
                "stale {suffix} bytes must not stay at the live index path"
            );
        }
        let saved = app_data.join(format!("{set_aside}{suffix}"));
        if saved.exists() {
            assert_eq!(read_file(&saved), old);
        }
    }
}

#[test]
fn deleting_only_index_sqlite3_with_stale_wal_sidecars_does_not_fail() {
    let fixture = fixture("ligpit-index-stale-wal");
    write_file(
        &fixture.vault.join("Inbox").join("doc.pdf"),
        b"wal document",
    );
    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    let path = db.path().to_path_buf();
    drop(db);
    fs::remove_file(&path).expect("delete main index only");
    let db = open_db(&fixture);
    let report =
        vault::rebuild_index(&fixture.vault, &db).expect("rebuild after deleting main file");
    assert_eq!(report.files_indexed, 1);
}

#[cfg(unix)]
#[test]
fn real_unreadable_file_is_reported_and_other_files_still_index() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture("ligpit-index-real-unreadable");
    let unreadable = fixture.vault.join("Inbox").join("unreadable.pdf");
    write_file(&unreadable, b"permission denied synthetic bytes");
    let good = fixture.vault.join("Inbox").join("good.pdf");
    write_file(&good, b"readable synthetic bytes");
    let good_hash = hash_file(&good);
    let original = fs::metadata(&unreadable).expect("metadata").permissions();
    let mut denied = original.clone();
    denied.set_mode(0o000);
    fs::set_permissions(&unreadable, denied).expect("make unreadable");
    if fs::read(&unreadable).is_ok() {
        fs::set_permissions(&unreadable, original).expect("restore permissions");
        eprintln!("skipping real unreadable assertion under a privileged user");
        return;
    }

    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    fs::set_permissions(&unreadable, original).expect("restore permissions");

    assert!(!report.complete);
    assert!(report
        .issues
        .iter()
        .any(|issue| issue.kind == IssueKind::Unreadable));
    let rows = db.files().expect("files");
    assert!(rows.iter().any(|row| row.sha256 == good_hash));
    assert!(!rows
        .iter()
        .any(|row| row.vault_rel_path == "Inbox/unreadable.pdf"));
}

#[test]
fn rebuild_keeps_previous_row_text_and_reminder_for_unreadable_file() {
    let fixture = fixture("ligpit-index-keep-unreadable");
    let rel = "Receipts/2026/passport.pdf";
    let doc = fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("passport.pdf");
    write_file(&doc, b"passport synthetic bytes");
    let hash = hash_file(&doc);
    let meta = metadata_for(&hash, rel);
    metadata::write_metadata(&fixture.vault, &meta).expect("metadata");
    metadata::write_ocr_text_with_engine(&fixture.vault, &hash, "vision", "PASSPORT SAVED TOKEN")
        .expect("ocr");

    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("initial rebuild");
    assert_eq!(search::search(&db, "PASSPORT").expect("search").len(), 1);

    #[cfg(debug_assertions)]
    vault::testing::fail_hash_for(&doc, std::io::ErrorKind::PermissionDenied);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    #[cfg(debug_assertions)]
    vault::testing::clear();

    assert!(!report.complete);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| issue.kind == IssueKind::Unreadable
                && issue.rel_path.as_deref() == Some(rel))
    );
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.vault_rel_path, rel);
    assert_eq!(row.sha256, hash);
    assert_eq!(row.due_date.as_deref(), Some("2026-04-01"));
    assert_eq!(row.ocr_state, "done");
    let hits = search::search(&db, "PASSPORT").expect("search");
    assert_eq!(hits.len(), 1);
    assert!(hits[0].snippet.contains("<mark>PASSPORT</mark>"));
    let reminders = db.reminders().expect("reminders");
    assert!(reminders
        .iter()
        .any(|reminder| reminder.sha256 == hash && reminder.due_date == "2026-04-01"));
}

#[test]
fn rebuild_after_deleted_index_indexes_unreadable_file_by_saved_path_and_details() {
    let fixture = fixture("ligpit-index-placeholder");
    let rel = "Receipts/2026/passport.pdf";
    let doc = fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("passport.pdf");
    write_file(&doc, b"passport placeholder bytes");
    let hash = hash_file(&doc);
    metadata::write_metadata(&fixture.vault, &metadata_for(&hash, rel)).expect("metadata");
    metadata::write_ocr_text_with_engine(&fixture.vault, &hash, "vision", "SAVED OCR TOKEN")
        .expect("ocr");

    #[cfg(debug_assertions)]
    vault::testing::fail_hash_for(&doc, std::io::ErrorKind::PermissionDenied);
    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    #[cfg(debug_assertions)]
    vault::testing::clear();

    assert!(!report.complete);
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.vault_rel_path, rel);
    assert_eq!(row.sha256, hash);
    assert_eq!(row.store_text.as_deref(), Some("Acme Hardware"));
    assert_eq!(row.date_text.as_deref(), Some("2026-03-14"));
    assert_eq!(row.due_date.as_deref(), Some("2026-04-01"));
    assert_eq!(row.state.as_deref(), Some("pending"));
    assert_eq!(row.ocr_state, "done");
    assert_eq!(row.ocr_engine.as_deref(), Some("vision"));
    assert_eq!(search::search(&db, "passport").expect("search").len(), 1);
    let hits = search::search(&db, "SAVED").expect("search");
    assert_eq!(hits.len(), 1);
    assert!(hits[0].snippet.contains("<mark>SAVED</mark>"));
    let reminders = db.reminders().expect("reminders");
    assert!(reminders.iter().any(|reminder| reminder.sha256 == hash));
}

#[test]
fn incomplete_scan_projects_reminders_from_valid_metadata_not_proved_gone() {
    let fixture = fixture("ligpit-index-reminders");
    let blocked = fixture.vault.join("Inbox").join("blocked.pdf");
    write_file(&blocked, b"blocked bytes");
    let blocked_hash = hash_file(&blocked);
    metadata::write_metadata(
        &fixture.vault,
        &metadata_for(&blocked_hash, "Inbox/blocked.pdf"),
    )
    .expect("blocked metadata");
    let missing_hash = "2".repeat(64);
    let mut missing_meta = metadata_for(&missing_hash, "Bills/2026/gone.pdf");
    missing_meta.due_date = Some("2026-06-01".to_string());
    missing_meta.reminder_note = Some("Missing file reminder".to_string());
    metadata::write_metadata(&fixture.vault, &missing_meta).expect("missing metadata");

    #[cfg(debug_assertions)]
    vault::testing::fail_hash_for(&blocked, std::io::ErrorKind::PermissionDenied);
    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("incomplete rebuild");
    #[cfg(debug_assertions)]
    vault::testing::clear();
    assert!(!report.complete);
    let reminders = db.reminders().expect("reminders");
    assert!(reminders
        .iter()
        .any(|reminder| reminder.sha256 == blocked_hash));
    assert!(reminders
        .iter()
        .any(|reminder| reminder.sha256 == missing_hash && reminder.due_date == "2026-06-01"));

    fs::create_dir_all(fixture.vault.join("Bills").join("2026")).expect("listed folder");
    let report = vault::rebuild_index(&fixture.vault, &db).expect("complete rebuild");
    assert!(report.complete);
    let reminders = db.reminders().expect("reminders");
    assert!(reminders
        .iter()
        .any(|reminder| reminder.sha256 == blocked_hash));
    assert!(!reminders
        .iter()
        .any(|reminder| reminder.sha256 == missing_hash));
}

#[cfg(debug_assertions)]
#[test]
fn cloud_placeholder_is_reported_unavailable_without_hashing() {
    let fixture = fixture("ligpit-index-cloud");
    let rel = "Receipts/2026/cloud.pdf";
    let doc = fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("cloud.pdf");
    write_file(&doc, b"cloud placeholder bytes");
    let hash = hash_file(&doc);
    metadata::write_metadata(&fixture.vault, &metadata_for(&hash, rel)).expect("metadata");
    metadata::write_ocr_text_with_engine(&fixture.vault, &hash, "vision", "CLOUD SAVED TEXT")
        .expect("ocr");

    vault::testing::mark_cloud_placeholder_for(&doc);
    vault::testing::fail_hash_for(&doc, std::io::ErrorKind::PermissionDenied);
    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    assert!(!report.complete);
    assert!(report.issues.iter().any(|issue| {
        issue.kind == IssueKind::Unavailable && issue.rel_path.as_deref() == Some(rel)
    }));
    assert!(!report.issues.iter().any(|issue| {
        issue.kind == IssueKind::Unreadable && issue.rel_path.as_deref() == Some(rel)
    }));
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, hash);
    assert_eq!(search::search(&db, "CLOUD").expect("search").len(), 1);

    delete_index(db, &fixture.app_data);
    let db = open_db(&fixture);
    vault::testing::mark_cloud_placeholder_for(&doc);
    vault::testing::fail_hash_for(&doc, std::io::ErrorKind::PermissionDenied);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild without old row");
    vault::testing::clear();
    assert!(!report.complete);
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].vault_rel_path, rel);
    assert_eq!(rows[0].sha256, hash);
    assert_eq!(rows[0].store_text.as_deref(), Some("Acme Hardware"));
    assert_eq!(rows[0].due_date.as_deref(), Some("2026-04-01"));
    let hits = search::search(&db, "CLOUD").expect("search");
    assert_eq!(hits.len(), 1);
    assert!(hits[0].snippet.contains("<mark>CLOUD</mark>"));
}

#[cfg(debug_assertions)]
#[test]
fn vanishing_folder_makes_scan_incomplete_and_reports() {
    let fixture = fixture("ligpit-index-vanish-dir");
    write_file(
        &fixture.vault.join("Inbox").join("sub").join("inside.pdf"),
        b"inside bytes",
    );
    write_file(
        &fixture.vault.join("Inbox").join("other.pdf"),
        b"other bytes",
    );
    let sub = fixture.vault.join("Inbox").join("sub");
    vault::testing::fail_read_dir_for(&sub, std::io::ErrorKind::NotFound);
    let scan = vault::scan_vault(&fixture.vault).expect("scan should carry on");
    vault::testing::clear();
    assert!(!scan.complete);
    assert!(scan.issues.iter().any(|issue| {
        (issue.kind == IssueKind::Vanished || issue.kind == IssueKind::DirectoryUnreadable)
            && issue.rel_path.as_deref() == Some("Inbox/sub")
    }));
    assert!(scan
        .files
        .iter()
        .any(|file| file.rel_path == "Inbox/other.pdf"));
}

#[cfg(all(unix, debug_assertions))]
#[test]
fn non_utf8_name_makes_scan_incomplete_and_reports() {
    let fixture = fixture("ligpit-index-nonutf8");
    write_file(&fixture.vault.join("Inbox").join("good.pdf"), b"good bytes");
    let inbox = fixture.vault.join("Inbox");
    vault::testing::inject_non_utf8_name_for(&inbox, b"bad-\xff.pdf");

    let scan = vault::scan_vault(&fixture.vault).expect("scan");
    vault::testing::clear();
    assert!(!scan.complete);
    assert!(scan
        .issues
        .iter()
        .any(|issue| issue.kind == IssueKind::UnsupportedEntry
            && issue
                .rel_path
                .as_deref()
                .is_some_and(|path| path.starts_with("Inbox/bad-"))));
    assert!(scan
        .files
        .iter()
        .any(|file| file.rel_path == "Inbox/good.pdf"));
}

#[test]
fn missing_shelf_holds_migration_until_complete() {
    let fixture = fixture("ligpit-index-missing-shelf");
    let rel = "Receipts/2026/statement.pdf";
    let path = fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("statement.pdf");
    write_file(&path, b"old bytes before edit");
    let old_hash = hash_file(&path);
    metadata::write_metadata(&fixture.vault, &metadata_for(&old_hash, rel)).expect("metadata");
    write_file(&path, b"new bytes after edit");
    let new_hash = hash_file(&path);
    fs::remove_dir_all(fixture.vault.join("Bills")).expect("remove shelf");

    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("held rebuild");
    assert!(report.migrations.is_empty());
    assert!(report.recovery.iter().any(|issue| {
        issue.kind == IssueKind::MigrationDeferred && issue.rel_path.as_deref() == Some(rel)
    }));
    assert!(metadata::read_metadata(&fixture.vault, &old_hash)
        .expect("old read")
        .is_some());
    assert!(metadata::read_metadata(&fixture.vault, &new_hash)
        .expect("new read")
        .is_none());
    assert!(db
        .reminders()
        .expect("reminders")
        .iter()
        .any(|reminder| reminder.sha256 == old_hash));

    fs::create_dir_all(fixture.vault.join("Bills")).expect("restore shelf");
    let report = vault::rebuild_index(&fixture.vault, &db).expect("complete rebuild");
    assert_eq!(report.migrations.len(), 1);
    assert!(metadata::read_metadata(&fixture.vault, &old_hash)
        .expect("old read")
        .is_some());
    let migrated = metadata::read_metadata(&fixture.vault, &new_hash)
        .expect("new read")
        .expect("migrated");
    assert_eq!(migrated.store.as_deref(), Some("Acme Hardware"));
}

#[test]
fn unrelated_root_folder_does_not_hold_migration() {
    let fixture = fixture("ligpit-index-extra-root");
    let rel = "Receipts/2026/statement.pdf";
    let path = fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("statement.pdf");
    write_file(&path, b"old bytes before edit");
    let old_hash = hash_file(&path);
    metadata::write_metadata(&fixture.vault, &metadata_for(&old_hash, rel)).expect("metadata");
    write_file(&path, b"new bytes after edit");
    let new_hash = hash_file(&path);
    write_file(
        &fixture.vault.join("Old Stuff").join("unscanned.pdf"),
        b"unscanned bytes",
    );

    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    assert_eq!(report.migrations.len(), 1);
    assert!(metadata::read_metadata(&fixture.vault, &old_hash)
        .expect("old read")
        .is_some());
    let migrated = metadata::read_metadata(&fixture.vault, &new_hash)
        .expect("new read")
        .expect("migrated");
    assert_eq!(migrated.store.as_deref(), Some("Acme Hardware"));
}

#[test]
fn repeated_edits_at_one_path_keep_migrated_details() {
    let fixture = fixture("ligpit-index-repeated-edit");
    let rel = "Receipts/2026/statement.pdf";
    let path = fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("statement.pdf");
    write_file(&path, b"first statement bytes");
    let first_hash = hash_file(&path);
    metadata::write_metadata(&fixture.vault, &metadata_for(&first_hash, rel)).expect("metadata");
    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("first rebuild");

    write_file(&path, b"second statement bytes");
    let second_hash = hash_file(&path);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("second rebuild");
    assert_eq!(report.migrations.len(), 1);
    assert_eq!(
        metadata::read_metadata(&fixture.vault, &second_hash)
            .expect("second read")
            .expect("second migrated")
            .store
            .as_deref(),
        Some("Acme Hardware")
    );

    write_file(&path, b"third statement bytes");
    let third_hash = hash_file(&path);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("third rebuild");
    assert!(
        !report
            .issues
            .iter()
            .any(|issue| issue.kind == IssueKind::AmbiguousMetadata),
        "issues: {:?}",
        report.issues
    );
    assert_eq!(
        report.migrations.len(),
        1,
        "issues: {:?}, recovery: {:?}",
        report.issues,
        report.recovery
    );
    let migrated = metadata::read_metadata(&fixture.vault, &third_hash)
        .expect("third read")
        .expect("third migrated");
    assert_eq!(migrated.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(migrated.item.as_deref(), Some("Receipt"));
    assert_eq!(migrated.due_date.as_deref(), Some("2026-04-01"));
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, third_hash);
    assert_eq!(rows[0].store_text.as_deref(), Some("Acme Hardware"));
    assert_eq!(rows[0].due_date.as_deref(), Some("2026-04-01"));
}

#[test]
fn another_paper_at_the_same_path_keeps_the_old_record_for_when_it_returns() {
    let fixture = fixture("ligpit-index-replaced-paper");
    let rel = "Receipts/2026/statement.pdf";
    let path = fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("statement.pdf");
    let old_bytes = b"old statement bytes";
    write_file(&path, old_bytes);
    let old_hash = hash_file(&path);
    metadata::write_metadata(&fixture.vault, &metadata_for(&old_hash, rel)).expect("metadata");
    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("first rebuild");

    fs::remove_file(&path).expect("delete old paper");
    write_file(&path, b"a different paper saved under the same name");
    let new_hash = hash_file(&path);
    assert_ne!(old_hash, new_hash);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild with new paper");
    assert_eq!(report.migrations.len(), 1);
    let kept_old = metadata::read_metadata(&fixture.vault, &old_hash)
        .expect("old record read")
        .expect("the old record is kept");
    assert_eq!(kept_old.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(kept_old.item.as_deref(), Some("Receipt"));
    assert_eq!(kept_old.due_date.as_deref(), Some("2026-04-01"));

    fs::remove_file(&path).expect("remove the other paper");
    write_file(&path, old_bytes);
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild with old paper back");
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.sha256 == old_hash)
        .expect("old paper row");
    assert_eq!(row.vault_rel_path, rel);
    assert_eq!(row.store_text.as_deref(), Some("Acme Hardware"));
    assert_eq!(row.item_text.as_deref(), Some("Receipt"));
    assert_eq!(row.due_date.as_deref(), Some("2026-04-01"));
    assert_eq!(row.state.as_deref(), Some("pending"));
    let reminders = db.reminders().expect("reminders");
    assert_eq!(reminders.len(), 1);
    assert_eq!(reminders[0].sha256, old_hash);
}

#[test]
fn complete_scan_migrates_into_existing_empty_new_record_after_held_scan() {
    let fixture = fixture("ligpit-index-empty-record");
    let rel = "Receipts/2026/statement.pdf";
    let path = fixture
        .vault
        .join("Receipts")
        .join("2026")
        .join("statement.pdf");
    write_file(&path, b"old record bytes");
    let old_hash = hash_file(&path);
    metadata::write_metadata(&fixture.vault, &metadata_for(&old_hash, rel)).expect("old metadata");
    write_file(&path, b"edited record bytes");
    let new_hash = hash_file(&path);
    let blocker = fixture.vault.join("Inbox").join("blocked.pdf");
    write_file(&blocker, b"blocker bytes");

    #[cfg(debug_assertions)]
    vault::testing::fail_hash_for(&blocker, std::io::ErrorKind::PermissionDenied);
    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("held rebuild");
    #[cfg(debug_assertions)]
    vault::testing::clear();
    assert!(report.migrations.is_empty());
    assert!(report
        .recovery
        .iter()
        .any(|issue| issue.kind == IssueKind::MigrationDeferred));

    let empty = Metadata::new(new_hash.clone(), rel);
    assert!(!empty.has_user_values());
    metadata::write_metadata(&fixture.vault, &empty).expect("fresh empty record");

    let report = vault::rebuild_index(&fixture.vault, &db).expect("complete rebuild");
    assert_eq!(report.migrations.len(), 1);
    assert!(metadata::read_metadata(&fixture.vault, &old_hash)
        .expect("old read")
        .is_some());
    let migrated = metadata::read_metadata(&fixture.vault, &new_hash)
        .expect("new read")
        .expect("migrated");
    assert_eq!(migrated.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(migrated.due_date.as_deref(), Some("2026-04-01"));
    assert_eq!(migrated.state, "pending");
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("statement row");
    assert_eq!(row.sha256, new_hash);
    assert_eq!(row.store_text.as_deref(), Some("Acme Hardware"));
    assert!(db
        .reminders()
        .expect("reminders")
        .iter()
        .any(|reminder| reminder.sha256 == new_hash && reminder.due_date == "2026-04-01"));
}

#[test]
fn identical_files_keep_recorded_path_and_second_scan_writes_nothing() {
    let fixture = fixture("ligpit-index-stable-path");
    let first_rel = "Receipts/2026/a.pdf";
    let second_rel = "Receipts/2026/b.pdf";
    let first = fixture.vault.join("Receipts").join("2026").join("a.pdf");
    let second = fixture.vault.join("Receipts").join("2026").join("b.pdf");
    write_file(&first, b"identical stable bytes");
    write_file(&second, b"identical stable bytes");
    let hash = hash_file(&first);
    metadata::write_metadata(&fixture.vault, &metadata_for(&hash, first_rel)).expect("metadata");
    let metadata_file = metadata::metadata_path(&fixture.vault, &hash);

    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("first rebuild");
    let before = fs::metadata(&metadata_file).expect("metadata metadata");
    let bytes_before = read_file(&metadata_file);
    let kept = metadata::read_metadata(&fixture.vault, &hash)
        .expect("read")
        .expect("exists");
    assert_eq!(kept.last_known_rel_path, first_rel);
    let _ = second_rel;

    let report = vault::rebuild_index(&fixture.vault, &db).expect("second rebuild");
    assert!(report.issues.is_empty(), "issues: {:?}", report.issues);
    let after = fs::metadata(&metadata_file).expect("metadata metadata after");
    assert_eq!(read_file(&metadata_file), bytes_before);
    assert_eq!(
        before.modified().expect("modified before"),
        after.modified().expect("modified after"),
        "second scan must not rewrite metadata"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(before.ino(), after.ino(), "metadata must not be replaced");
    }
    let kept = metadata::read_metadata(&fixture.vault, &hash)
        .expect("read")
        .expect("exists");
    assert_eq!(kept.last_known_rel_path, first_rel);
}

#[test]
fn db_open_set_aside_only_for_corruption_wrong_schema_or_newer_version() {
    // Wrong schema with an up-to-date user_version is set aside and rebuilt.
    let temp = temp_dir("ligpit-index-wrong-schema");
    let app = temp.path().join("app-data");
    fs::create_dir_all(&app).expect("app data");
    let path = db::index_path(&app);
    {
        let conn = rusqlite::Connection::open(&path).expect("sqlite file");
        conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))
            .expect("version");
    }
    let db = Db::open(&app).expect("wrong schema should be rebuilt");
    assert!(db.files().expect("files").is_empty());
    let names = entry_names(&app);
    assert!(names
        .iter()
        .any(|name| name.starts_with("index.sqlite3.corrupt")));
    drop(db);

    // A malformed schema with the old version is also set aside.
    let temp = temp_dir("ligpit-index-malformed-schema");
    let app = temp.path().join("app-data");
    fs::create_dir_all(&app).expect("app data");
    let path = db::index_path(&app);
    {
        let conn = rusqlite::Connection::open(&path).expect("sqlite file");
        conn.execute_batch("CREATE TABLE files (x TEXT);")
            .expect("malformed table");
    }
    let db = Db::open(&app).expect("malformed schema should be rebuilt");
    assert!(db.files().expect("files").is_empty());
    let names = entry_names(&app);
    assert!(names
        .iter()
        .any(|name| name.starts_with("index.sqlite3.corrupt")));
    drop(db);

    // A newer schema version is also set aside.
    let temp = temp_dir("ligpit-index-newer");
    let app = temp.path().join("app-data");
    fs::create_dir_all(&app).expect("app data");
    let path = db::index_path(&app);
    {
        let conn = rusqlite::Connection::open(&path).expect("sqlite file");
        conn.execute_batch(&format!("PRAGMA user_version = {};", SCHEMA_VERSION + 1))
            .expect("version");
    }
    let db = Db::open(&app).expect("newer index should be rebuilt");
    assert!(db.files().expect("files").is_empty());
    let names = entry_names(&app);
    assert!(names
        .iter()
        .any(|name| name.starts_with("index.sqlite3.corrupt")));
    drop(db);

    // A busy database is returned as an error and left untouched.
    let temp = temp_dir("ligpit-index-busy");
    let app = temp.path().join("app-data");
    {
        let db = Db::open(&app).expect("create index");
        drop(db);
    }
    let path = db::index_path(&app);
    let locker = rusqlite::Connection::open(&path).expect("locker");
    locker
        .execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE;")
        .expect("exclusive lock");
    let result = Db::open(&app);
    assert!(result.is_err(), "busy index must return an error");
    drop(locker);
    let names = entry_names(&app);
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("index.sqlite3.corrupt")),
        "busy index must not be set aside: {names:?}"
    );
    assert!(path.is_file());
    let db = Db::open(&app).expect("unlocked index opens again");
    assert!(db.files().expect("files").is_empty());
}

fn indexed_paths(db: &Db) -> Vec<String> {
    let mut paths: Vec<String> = db
        .files()
        .expect("files")
        .into_iter()
        .map(|row| row.vault_rel_path)
        .collect();
    paths.sort();
    paths
}

fn write_doc(vault: &Path, rel_path: &str, bytes: &[u8]) -> String {
    let path = vault.join(rel_path);
    write_file(&path, bytes);
    hash_file(&path)
}

#[test]
fn rebuild_keeps_unreadable_first_middle_last_and_several_files() {
    let scenarios: &[(&str, &[&str])] = &[
        ("first", &["Inbox/a.pdf"]),
        ("middle", &["Inbox/b.pdf"]),
        ("last", &["Inbox/c.pdf"]),
        ("several", &["Inbox/a.pdf", "Inbox/c.pdf"]),
    ];
    for (name, unreadable) in scenarios {
        let fixture = fixture(&format!("ligpit-index-unreadable-order-{name}"));
        let mut hashes = Vec::new();
        for file_name in ["a.pdf", "b.pdf", "c.pdf"] {
            let rel = format!("Inbox/{file_name}");
            let hash = write_doc(
                &fixture.vault,
                &rel,
                format!("synthetic bytes for {file_name}").as_bytes(),
            );
            metadata::write_metadata(&fixture.vault, &metadata_for(&hash, &rel)).expect("metadata");
            metadata::write_ocr_text_with_engine(
                &fixture.vault,
                &hash,
                "vision",
                &format!("TEXT TOKEN {file_name}"),
            )
            .expect("ocr");
            hashes.push((rel, hash));
        }
        let db = open_db(&fixture);
        vault::rebuild_index(&fixture.vault, &db).expect("initial rebuild");
        assert_eq!(
            indexed_paths(&db),
            vec!["Inbox/a.pdf", "Inbox/b.pdf", "Inbox/c.pdf"]
        );

        for path in *unreadable {
            #[cfg(debug_assertions)]
            vault::testing::fail_hash_for(
                &fixture.vault.join(path),
                std::io::ErrorKind::PermissionDenied,
            );
        }
        let report = vault::rebuild_index(&fixture.vault, &db).expect("existing index rebuild");
        assert!(!report.complete);
        for path in *unreadable {
            assert!(report.issues.iter().any(|issue| {
                issue.kind == IssueKind::Unreadable && issue.rel_path.as_deref() == Some(*path)
            }));
        }
        assert_eq!(
            indexed_paths(&db),
            vec!["Inbox/a.pdf", "Inbox/b.pdf", "Inbox/c.pdf"],
            "scenario {name}: existing index"
        );
        for (rel, hash) in &hashes {
            let row = db
                .files()
                .expect("files")
                .into_iter()
                .find(|row| row.vault_rel_path == *rel)
                .expect("row exists");
            assert_eq!(row.sha256, *hash);
            assert_eq!(row.due_date.as_deref(), Some("2026-04-01"));
        }
        for path in *unreadable {
            let file_name = path.rsplit('/').next().expect("name");
            assert_eq!(
                search::search(&db, file_name).expect("search").len(),
                1,
                "search by name for {path}"
            );
        }
        assert_eq!(
            search::search(&db, "TOKEN").expect("search").len(),
            3,
            "all OCR text remains searchable"
        );
        assert_eq!(db.reminders().expect("reminders").len(), 3);

        delete_index(db, &fixture.app_data);
        let db = open_db(&fixture);
        let report = vault::rebuild_index(&fixture.vault, &db).expect("deleted index rebuild");
        assert!(!report.complete);
        assert_eq!(
            indexed_paths(&db),
            vec!["Inbox/a.pdf", "Inbox/b.pdf", "Inbox/c.pdf"],
            "scenario {name}: deleted index"
        );
        assert_eq!(
            search::search(&db, "TOKEN").expect("search").len(),
            3,
            "saved OCR text is indexed after index loss"
        );
        assert_eq!(db.reminders().expect("reminders").len(), 3);
        #[cfg(debug_assertions)]
        vault::testing::clear();
    }
}

#[test]
fn ordinary_rename_leaves_one_new_row_and_keeps_reminder() {
    for delete_before_final in [false, true] {
        let fixture = fixture(if delete_before_final {
            "ligpit-index-rename-deleted"
        } else {
            "ligpit-index-rename-existing"
        });
        let old_rel = "Inbox/old.pdf";
        let new_rel = "Inbox/new.pdf";
        let old_path = fixture.vault.join("Inbox").join("old.pdf");
        let new_path = fixture.vault.join("Inbox").join("new.pdf");
        let hash = write_doc(&fixture.vault, old_rel, b"rename synthetic bytes");

        let db = open_db(&fixture);
        vault::rebuild_index(&fixture.vault, &db).expect("first rebuild");
        assert_eq!(indexed_paths(&db), vec![old_rel]);

        metadata::write_metadata(&fixture.vault, &metadata_for(&hash, old_rel)).expect("metadata");
        vault::rebuild_index(&fixture.vault, &db).expect("metadata rebuild");
        assert_eq!(indexed_paths(&db), vec![old_rel]);

        fs::rename(&old_path, &new_path).expect("rename");
        let db = if delete_before_final {
            let index = db.path().to_path_buf();
            drop(db);
            fs::remove_file(&index).expect("delete index");
            open_db(&fixture)
        } else {
            db
        };
        vault::rebuild_index(&fixture.vault, &db).expect("rename rebuild");
        assert_eq!(indexed_paths(&db), vec![new_rel]);
        let reminders = db.reminders().expect("reminders");
        assert_eq!(reminders.len(), 1);
        assert_eq!(reminders[0].sha256, hash);
        assert_eq!(reminders[0].due_date, "2026-04-01");
        assert!(search::search(&db, "old").expect("search").is_empty());
        assert_eq!(search::search(&db, "new").expect("search").len(), 1);
        let updated = metadata::read_metadata(&fixture.vault, &hash)
            .expect("read")
            .expect("metadata exists");
        assert_eq!(updated.last_known_rel_path, new_rel);
    }
}

#[test]
fn deleted_identical_copy_leaves_no_ghost_row() {
    for delete_before_final in [false, true] {
        let fixture = fixture(if delete_before_final {
            "ligpit-index-copy-ghost-deleted"
        } else {
            "ligpit-index-copy-ghost-existing"
        });
        let rel_a = "Inbox/a.pdf";
        let rel_b = "Inbox/b.pdf";
        let hash = write_doc(&fixture.vault, rel_a, b"identical copy bytes");
        write_doc(&fixture.vault, rel_b, b"identical copy bytes");
        metadata::write_metadata(&fixture.vault, &metadata_for(&hash, rel_a)).expect("metadata");

        let db = open_db(&fixture);
        vault::rebuild_index(&fixture.vault, &db).expect("first rebuild");
        assert_eq!(indexed_paths(&db), vec![rel_a, rel_b]);
        assert_eq!(db.reminders().expect("reminders").len(), 1);

        fs::remove_file(fixture.vault.join("Inbox").join("b.pdf")).expect("delete copy");
        let db = if delete_before_final {
            let index = db.path().to_path_buf();
            drop(db);
            fs::remove_file(&index).expect("delete index");
            open_db(&fixture)
        } else {
            db
        };
        let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild after delete");
        assert!(report.complete);
        assert_eq!(indexed_paths(&db), vec![rel_a]);
        let reminders = db.reminders().expect("reminders");
        assert_eq!(reminders.len(), 1);
        assert_eq!(reminders[0].sha256, hash);
    }
}

#[test]
fn rename_with_unreadable_file_keeps_both_rows_and_drops_only_old_path() {
    for delete_before_final in [false, true] {
        let fixture = fixture(if delete_before_final {
            "ligpit-index-rename-unreadable-deleted"
        } else {
            "ligpit-index-rename-unreadable-existing"
        });
        let broken_rel = "Inbox/broken.pdf";
        let old_rel = "Inbox/old.pdf";
        let new_rel = "Inbox/new.pdf";
        let broken_hash = write_doc(&fixture.vault, broken_rel, b"broken file bytes");
        metadata::write_metadata(&fixture.vault, &metadata_for(&broken_hash, broken_rel))
            .expect("broken metadata");
        metadata::write_ocr_text_with_engine(
            &fixture.vault,
            &broken_hash,
            "vision",
            "BROKEN SAVED TEXT",
        )
        .expect("broken ocr");
        let old_hash = write_doc(&fixture.vault, old_rel, b"renamed special bytes");
        metadata::write_metadata(&fixture.vault, &metadata_for(&old_hash, old_rel))
            .expect("old metadata");

        let db = open_db(&fixture);
        vault::rebuild_index(&fixture.vault, &db).expect("first rebuild");
        assert_eq!(indexed_paths(&db), vec![broken_rel, old_rel]);

        #[cfg(debug_assertions)]
        vault::testing::fail_hash_for(
            &fixture.vault.join(broken_rel),
            std::io::ErrorKind::PermissionDenied,
        );
        fs::rename(
            fixture.vault.join("Inbox").join("old.pdf"),
            fixture.vault.join("Inbox").join("new.pdf"),
        )
        .expect("rename");
        let db = if delete_before_final {
            let index = db.path().to_path_buf();
            drop(db);
            fs::remove_file(&index).expect("delete index");
            open_db(&fixture)
        } else {
            db
        };
        let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
        #[cfg(debug_assertions)]
        vault::testing::clear();
        assert!(!report.complete);
        assert_eq!(indexed_paths(&db), vec![broken_rel, new_rel]);
        assert_eq!(search::search(&db, "BROKEN").expect("search").len(), 1);
        assert!(search::search(&db, "old").expect("search").is_empty());
        assert_eq!(search::search(&db, "new").expect("search").len(), 1);
        let reminders = db.reminders().expect("reminders");
        assert_eq!(reminders.len(), 2);
    }
}

#[test]
fn move_from_inbox_to_shelf_leaves_only_the_filed_path() {
    for delete_before_final in [false, true] {
        let fixture = fixture(if delete_before_final {
            "ligpit-index-move-deleted"
        } else {
            "ligpit-index-move-existing"
        });
        let old_rel = "Inbox/move.pdf";
        let new_rel = "Receipts/2026/move.pdf";
        let hash = write_doc(&fixture.vault, old_rel, b"move synthetic bytes");
        metadata::write_metadata(&fixture.vault, &metadata_for(&hash, old_rel)).expect("metadata");
        let db = open_db(&fixture);
        vault::rebuild_index(&fixture.vault, &db).expect("first rebuild");
        assert_eq!(indexed_paths(&db), vec![old_rel]);

        fs::create_dir_all(fixture.vault.join("Receipts").join("2026")).expect("year");
        fs::rename(
            fixture.vault.join("Inbox").join("move.pdf"),
            fixture.vault.join("Receipts").join("2026").join("move.pdf"),
        )
        .expect("move");
        let db = if delete_before_final {
            let index = db.path().to_path_buf();
            drop(db);
            fs::remove_file(&index).expect("delete index");
            open_db(&fixture)
        } else {
            db
        };
        vault::rebuild_index(&fixture.vault, &db).expect("move rebuild");
        assert_eq!(indexed_paths(&db), vec![new_rel]);
        let row = db.files().expect("files").into_iter().next().expect("row");
        assert_eq!(row.shelf.as_deref(), Some("Receipts"));
        assert_eq!(row.year, Some(2026));
        assert_eq!(db.reminders().expect("reminders").len(), 1);
        let updated = metadata::read_metadata(&fixture.vault, &hash)
            .expect("read")
            .expect("metadata");
        assert_eq!(updated.last_known_rel_path, new_rel);
    }
}

#[cfg(debug_assertions)]
#[test]
fn folder_that_cannot_be_listed_keeps_previous_row() {
    for (name, kind) in [
        ("unreadable", std::io::ErrorKind::PermissionDenied),
        ("vanished", std::io::ErrorKind::NotFound),
    ] {
        for delete_before_final in [false, true] {
            let fixture = fixture(&format!(
                "ligpit-index-folder-{name}-{}",
                if delete_before_final {
                    "deleted"
                } else {
                    "existing"
                }
            ));
            let rel = "Inbox/sub/inside.pdf";
            let hash = write_doc(&fixture.vault, rel, b"inside folder bytes");
            metadata::write_metadata(&fixture.vault, &metadata_for(&hash, rel)).expect("metadata");
            metadata::write_ocr_text_with_engine(
                &fixture.vault,
                &hash,
                "vision",
                "FOLDER SAVED TOKEN",
            )
            .expect("ocr");
            let db = open_db(&fixture);
            vault::rebuild_index(&fixture.vault, &db).expect("first rebuild");
            assert_eq!(indexed_paths(&db), vec![rel]);

            vault::testing::fail_read_dir_for(&fixture.vault.join("Inbox").join("sub"), kind);
            let db = if delete_before_final {
                let index = db.path().to_path_buf();
                drop(db);
                fs::remove_file(&index).expect("delete index");
                open_db(&fixture)
            } else {
                db
            };
            let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
            vault::testing::clear();
            assert!(!report.complete);
            assert_eq!(indexed_paths(&db), vec![rel]);
            assert_eq!(search::search(&db, "FOLDER").expect("search").len(), 1);
            assert_eq!(db.reminders().expect("reminders").len(), 1);
        }
    }
}

#[test]
fn deleted_file_in_listed_folder_is_not_a_ghost_during_incomplete_scan() {
    let fixture = fixture("ligpit-index-deleted-incomplete");
    let blocked_rel = "Inbox/blocked.pdf";
    let gone_rel = "Inbox/gone.pdf";
    let blocked_hash = write_doc(&fixture.vault, blocked_rel, b"blocked bytes");
    let gone_hash = write_doc(&fixture.vault, gone_rel, b"gone bytes");
    metadata::write_metadata(&fixture.vault, &metadata_for(&blocked_hash, blocked_rel))
        .expect("blocked metadata");
    metadata::write_metadata(&fixture.vault, &metadata_for(&gone_hash, gone_rel))
        .expect("gone metadata");

    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("first rebuild");
    assert_eq!(indexed_paths(&db), vec![blocked_rel, gone_rel]);

    fs::remove_file(fixture.vault.join(gone_rel)).expect("delete gone file");
    #[cfg(debug_assertions)]
    vault::testing::fail_hash_for(
        &fixture.vault.join(blocked_rel),
        std::io::ErrorKind::PermissionDenied,
    );
    let report = vault::rebuild_index(&fixture.vault, &db).expect("incomplete rebuild");
    #[cfg(debug_assertions)]
    vault::testing::clear();
    assert!(!report.complete);
    assert_eq!(indexed_paths(&db), vec![blocked_rel]);
    let reminders = db.reminders().expect("reminders");
    assert_eq!(reminders.len(), 2);
    assert!(reminders
        .iter()
        .any(|reminder| reminder.sha256 == blocked_hash));
    assert!(reminders
        .iter()
        .any(|reminder| reminder.sha256 == gone_hash));

    let report = vault::rebuild_index(&fixture.vault, &db).expect("complete rebuild");
    assert!(report.complete);
    assert_eq!(indexed_paths(&db), vec![blocked_rel]);
    let reminders = db.reminders().expect("reminders");
    assert_eq!(reminders.len(), 1);
    assert_eq!(reminders[0].sha256, blocked_hash);
}

#[test]
fn deleted_folder_drops_rows_and_reminders_from_that_folder() {
    for delete_before_final in [false, true] {
        let fixture = fixture(if delete_before_final {
            "ligpit-index-deleted-folder-deleted"
        } else {
            "ligpit-index-deleted-folder-existing"
        });
        let a_rel = "Receipts/2026/a.pdf";
        let b_rel = "Bills/2026/b.pdf";
        let a_hash = write_doc(&fixture.vault, a_rel, b"deleted folder receipt");
        metadata::write_metadata(&fixture.vault, &metadata_for(&a_hash, a_rel))
            .expect("a metadata");
        write_doc(&fixture.vault, b_rel, b"surviving bill");

        let db = open_db(&fixture);
        vault::rebuild_index(&fixture.vault, &db).expect("first rebuild");
        assert_eq!(indexed_paths(&db), vec![b_rel, a_rel]);
        assert_eq!(db.reminders().expect("reminders").len(), 1);

        #[cfg(debug_assertions)]
        vault::testing::fail_read_dir_for(
            &fixture.vault.join("Receipts").join("2026"),
            std::io::ErrorKind::PermissionDenied,
        );
        if delete_before_final {
            let index = db.path().to_path_buf();
            drop(db);
            fs::remove_file(&index).expect("delete index");
            let db = open_db(&fixture);
            let report = vault::rebuild_index(&fixture.vault, &db).expect("uncertain rebuild");
            vault::testing::clear();
            assert!(!report.complete);
            assert_eq!(indexed_paths(&db), vec![b_rel, a_rel]);
            assert_eq!(db.reminders().expect("reminders").len(), 1);
        } else {
            let report = vault::rebuild_index(&fixture.vault, &db).expect("uncertain rebuild");
            vault::testing::clear();
            assert!(!report.complete);
            assert_eq!(indexed_paths(&db), vec![b_rel, a_rel]);
            assert_eq!(db.reminders().expect("reminders").len(), 1);
        }
        let db = open_db(&fixture);

        fs::remove_dir_all(fixture.vault.join("Receipts").join("2026"))
            .expect("delete year folder");
        if delete_before_final {
            let index = db.path().to_path_buf();
            drop(db);
            fs::remove_file(&index).expect("delete index");
        }
        let db = open_db(&fixture);
        let report = vault::rebuild_index(&fixture.vault, &db).expect("deleted folder rebuild");
        assert!(report.complete);
        assert_eq!(indexed_paths(&db), vec![b_rel]);
        assert!(
            db.reminders().expect("reminders").is_empty(),
            "reminder for deleted folder must go"
        );
    }
}

#[test]
fn renamed_shelf_drops_old_rows_and_keeps_reminder_when_scan_unscanned() {
    for with_metadata in [false, true] {
        for delete_before_final in [false, true] {
            let fixture = fixture(&format!(
                "ligpit-index-renamed-shelf-{}-{}",
                if with_metadata { "meta" } else { "plain" },
                if delete_before_final {
                    "deleted"
                } else {
                    "existing"
                }
            ));
            let a_rel = "Receipts/2026/a.pdf";
            let b_rel = "Bills/2026/b.pdf";
            let a_hash = write_doc(&fixture.vault, a_rel, b"renamed shelf receipt");
            if with_metadata {
                metadata::write_metadata(&fixture.vault, &metadata_for(&a_hash, a_rel))
                    .expect("a metadata");
            }
            write_doc(&fixture.vault, b_rel, b"rename shelf bill");

            let db = open_db(&fixture);
            vault::rebuild_index(&fixture.vault, &db).expect("first rebuild");
            assert_eq!(indexed_paths(&db), vec![b_rel, a_rel]);
            assert_eq!(
                db.reminders().expect("reminders").len(),
                usize::from(with_metadata)
            );

            fs::rename(fixture.vault.join("Receipts"), fixture.vault.join("Resibo"))
                .expect("rename shelf");
            if delete_before_final {
                let index = db.path().to_path_buf();
                drop(db);
                fs::remove_file(&index).expect("delete index");
            }
            let db = open_db(&fixture);
            let report = vault::rebuild_index(&fixture.vault, &db).expect("renamed shelf rebuild");
            assert!(report.complete);
            assert_eq!(indexed_paths(&db), vec![b_rel]);
            let reminders = db.reminders().expect("reminders");
            if with_metadata {
                assert_eq!(reminders.len(), 1);
                assert_eq!(reminders[0].sha256, a_hash);
                assert_eq!(reminders[0].due_date, "2026-04-01");
            } else {
                assert!(reminders.is_empty());
            }
        }
    }
}

#[test]
fn uncertain_scan_keeps_reminder_without_row_until_complete() {
    let fixture = fixture("ligpit-index-uncertain-reminder");
    let a_rel = "Inbox/a.pdf";
    let z_rel = "Inbox/z.pdf";
    let a_hash = write_doc(&fixture.vault, a_rel, b"deleted reminder file");
    metadata::write_metadata(&fixture.vault, &metadata_for(&a_hash, a_rel)).expect("a metadata");
    write_doc(&fixture.vault, z_rel, b"unreadable other file");

    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("first rebuild");
    assert_eq!(indexed_paths(&db), vec![a_rel, z_rel]);
    assert_eq!(db.reminders().expect("reminders").len(), 1);

    fs::remove_file(fixture.vault.join(a_rel)).expect("delete a");
    #[cfg(debug_assertions)]
    vault::testing::fail_hash_for(
        &fixture.vault.join(z_rel),
        std::io::ErrorKind::PermissionDenied,
    );
    let report = vault::rebuild_index(&fixture.vault, &db).expect("uncertain rebuild");
    #[cfg(debug_assertions)]
    vault::testing::clear();
    assert!(!report.complete);
    assert_eq!(indexed_paths(&db), vec![z_rel]);
    let reminders = db.reminders().expect("reminders");
    assert_eq!(reminders.len(), 1);
    assert_eq!(reminders[0].sha256, a_hash);

    let report = vault::rebuild_index(&fixture.vault, &db).expect("complete rebuild");
    assert!(report.complete);
    assert_eq!(indexed_paths(&db), vec![z_rel]);
    assert!(
        db.reminders().expect("reminders").is_empty(),
        "complete scan proves the reminder gone"
    );
}

#[test]
fn rebuilt_fts_rowids_match_file_ids() {
    let fixture = fixture("ligpit-index-fts-rowid");
    for index in 0..3 {
        write_doc(
            &fixture.vault,
            &format!("Inbox/doc-{index}.pdf"),
            format!("rowid bytes {index}").as_bytes(),
        );
    }
    let db = open_db(&fixture);
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    let conn = rusqlite::Connection::open(db.path()).expect("inspect connection");
    let files: i64 = conn
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .expect("files count");
    let matched: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM files f
             JOIN files_fts fts ON fts.rowid = f.id
             WHERE CAST(fts.file_id AS INTEGER) = f.id",
            [],
            |row| row.get(0),
        )
        .expect("matched count");
    assert_eq!(files, 3);
    assert_eq!(matched, files);
}

#[test]
fn conflict_copy_of_a_record_is_reported_and_kept_without_merging() {
    let fixture = fixture("ligpit-index-conflict-copy");
    let rel = "Receipts/2026/doc.pdf";
    let doc = fixture.vault.join("Receipts").join("2026").join("doc.pdf");
    write_file(&doc, b"conflict copy document");
    let hash = hash_file(&doc);
    let canonical = metadata_for(&hash, rel);
    metadata::write_metadata(&fixture.vault, &canonical).expect("canonical metadata");
    let conflict_path = fixture
        .vault
        .join(".ligpit")
        .join("metadata")
        .join(format!("{hash} (conflicted copy).json"));
    let mut other = canonical.clone();
    other.store = Some("Other Shop".to_string());
    other.item = Some("Other Item".to_string());
    other.due_date = Some("2029-09-09".to_string());
    let conflict_bytes = serde_json::to_vec_pretty(&other).expect("conflict json");
    write_file(&conflict_path, &conflict_bytes);

    let db = open_db(&fixture);
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild with conflict copy");
    assert!(
        report.recovery.iter().any(|issue| {
            issue.kind == IssueKind::AmbiguousMetadata
                && issue
                    .rel_path
                    .as_deref()
                    .is_some_and(|path| path.ends_with(&format!("{hash} (conflicted copy).json")))
        }),
        "expected a conflict-copy recovery warning, got: {:?}",
        report.recovery
    );
    assert!(
        report.issues.iter().any(|issue| {
            issue.kind == IssueKind::AmbiguousMetadata
                && issue
                    .rel_path
                    .as_deref()
                    .is_some_and(|path| path.ends_with("(conflicted copy).json"))
        }),
        "expected a conflict-copy issue, got: {:?}",
        report.issues
    );
    assert_eq!(
        read_file(&conflict_path),
        conflict_bytes,
        "the conflict copy is kept as it was"
    );
    let kept = metadata::read_metadata(&fixture.vault, &hash)
        .expect("read canonical")
        .expect("canonical metadata exists");
    assert_eq!(kept.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(kept.item.as_deref(), Some("Receipt"));
    assert_eq!(kept.due_date.as_deref(), Some("2026-04-01"));
    let rows = db.files().expect("files");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, hash);
    assert_eq!(rows[0].store_text.as_deref(), Some("Acme Hardware"));
    assert_eq!(rows[0].item_text.as_deref(), Some("Receipt"));
    assert_eq!(rows[0].due_date.as_deref(), Some("2026-04-01"));
    let reminders = db.reminders().expect("reminders");
    assert_eq!(reminders.len(), 1);
    assert_eq!(reminders[0].due_date, "2026-04-01");
}
