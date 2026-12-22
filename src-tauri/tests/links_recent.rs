//! Integration tests for the two About links and recent filings.

mod common;

use common::{temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::links::{link_url, open_named_link, SOURCE_URL, SUPPORT_URL};
#[cfg(debug_assertions)]
use ligpit_lib::commands::testing as commands_testing;
use ligpit_lib::commands::{AppState, FileEdits, VaultState};
use ligpit_lib::db;
use ligpit_lib::metadata::{self, Metadata, OcrRecord};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::vault;
use serde_json::{json, Value};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const SUPPORT: &str = "https://github.com/sponsors/daydreamingprince";
const SOURCE: &str = "https://github.com/daydreamingprince/ligpit";

fn synthetic_png(seed: u8) -> Vec<u8> {
    let image = RgbImage::from_fn(16, 16, |x, y| {
        Rgb([
            seed,
            seed.wrapping_add((x * 3) as u8),
            seed.wrapping_add((y * 5) as u8),
        ])
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("synthetic PNG encodes");
    cursor.into_inner()
}

struct MockEngine {
    text: &'static str,
}

impl OcrEngine for MockEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        let text = self.text.to_string();
        Ok(OcrOutput {
            text: text.clone(),
            lines: vec![OcrLine {
                text,
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

fn engine() -> Arc<MockEngine> {
    Arc::new(MockEngine {
        text: "LINK RECENT TOKEN 4242",
    })
}

fn choose_vault(state: &AppState, root: &Path) {
    state.vault_choose(root).expect("vault should be chosen");
}

fn vault_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn import_ready(state: &AppState, temp: &Path, name: &str, seed: u8) -> i64 {
    let source = temp.join(name);
    write_file(&source, &synthetic_png(seed));
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import should succeed");
    assert_eq!(imports.len(), 1);
    assert_eq!(
        imports[0].status,
        ligpit_lib::intake::ImportStatus::Imported
    );
    let id = imports[0].id.expect("imported id");
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "OCR should finish before the test continues"
    );
    id
}

fn file_as(state: &AppState, id: i64, shelf: &str, date: &str, filename: &str) -> String {
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some(shelf.to_string()),
                date: Some(date.to_string()),
                store: Some("Acme".to_string()),
                item: Some("Item".to_string()),
                filename: Some(filename.to_string()),
                ..FileEdits::default()
            },
        )
        .expect("filing should succeed")
        .file
        .path
}

fn copy_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("copy dir");
    for entry in fs::read_dir(src).expect("read source dir") {
        let entry = entry.expect("entry");
        let target = dst.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

#[test]
fn open_link_maps_only_support_and_source() {
    assert_eq!(SUPPORT_URL, SUPPORT);
    assert_eq!(SOURCE_URL, SOURCE);
    assert_eq!(link_url("support"), Some(SUPPORT));
    assert_eq!(link_url("source"), Some(SOURCE));
    for bad in [
        SUPPORT,
        SOURCE,
        "Support",
        "SUPPORT",
        "source ",
        "about",
        "",
        "https://example.com",
        "mailto:someone@example.com",
    ] {
        assert_eq!(link_url(bad), None, "{bad:?} must not be a link name");
    }

    let mut opened = Vec::new();
    open_named_link("support", |url| {
        opened.push(url.to_string());
        Ok::<(), ()>(())
    })
    .expect("support opens");
    open_named_link("source", |url| {
        opened.push(url.to_string());
        Ok::<(), ()>(())
    })
    .expect("source opens");
    assert_eq!(opened, vec![SUPPORT, SOURCE]);

    let mut called = false;
    let error = open_named_link(SUPPORT, |_| {
        called = true;
        Ok::<(), ()>(())
    })
    .expect_err("an address must be refused");
    assert_eq!(error.code, "invalidLink");
    assert!(!called, "an unknown name must never reach the opener");
}

#[test]
fn open_link_failure_has_the_plain_copyable_address_message() {
    let error = open_named_link("support", |_| Err::<(), ()>(()))
        .expect_err("opener failure must be reported");
    assert_eq!(error.code, "openFailed");
    assert_eq!(
        error.message,
        "Couldn't open your browser. You can copy the address."
    );
}

#[test]
fn recent_filings_are_newest_first_capped_and_skip_missing_files() {
    let temp = temp_dir("ligpit-recent-order");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);

    let mut ids = Vec::new();
    let mut paths = Vec::new();
    for index in 0..23u8 {
        let name = format!("recent-{index:02}.png");
        let id = import_ready(&state, temp.path(), &name, index);
        let filed = file_as(
            &state,
            id,
            if index % 2 == 0 { "Receipts" } else { "Bills" },
            "2026-03-14",
            &format!("filed-{index:02}.png"),
        );
        ids.push(id);
        paths.push(filed);
    }

    let capped = state.recent_filings(50).expect("recent filings");
    assert_eq!(capped.len(), 20, "limit is capped at 20");
    let expected: Vec<i64> = ids.iter().rev().take(20).copied().collect();
    let actual: Vec<i64> = capped.iter().map(|file| file.id).collect();
    assert_eq!(actual, expected, "newest filed paper comes first");
    assert!(capped.iter().all(|file| file.shelf.is_some()));
    let expected_paths: Vec<String> = paths.iter().rev().take(20).cloned().collect();
    assert_eq!(
        capped
            .iter()
            .map(|file| file.path.clone())
            .collect::<Vec<_>>(),
        expected_paths
    );

    let five = state.recent_filings(5).expect("five recent");
    assert_eq!(
        five.iter().map(|file| file.id).collect::<Vec<_>>(),
        ids.iter().rev().take(5).copied().collect::<Vec<_>>()
    );
    assert!(state.recent_filings(0).expect("zero limit").is_empty());

    let newest_path = vault_path(&vault_root, &paths[22]);
    fs::remove_file(&newest_path).expect("delete newest filed paper");
    let after_delete = state.recent_filings(3).expect("recent after delete");
    assert_eq!(
        after_delete.iter().map(|file| file.id).collect::<Vec<_>>(),
        vec![ids[21], ids[20], ids[19]],
        "a filed file that no longer exists is left out"
    );
}

#[test]
fn recent_filings_survive_restart_rebuild_and_a_sync_copy() {
    let temp = temp_dir("ligpit-recent-persist");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);

    let mut expected = Vec::new();
    for (index, name) in ["first.png", "second.png", "third.png"]
        .into_iter()
        .enumerate()
    {
        let id = import_ready(&state, temp.path(), name, 30 + index as u8);
        expected.push(file_as(
            &state,
            id,
            "Receipts",
            "2026-03-14",
            &format!("filed-{index}.png"),
        ));
    }
    expected.reverse();
    let order = |state: &AppState| -> Vec<String> {
        state
            .recent_filings(10)
            .expect("recent filings")
            .into_iter()
            .map(|file| file.path)
            .collect()
    };
    assert_eq!(order(&state), expected);

    state.rebuild_index().expect("rebuild index");
    assert_eq!(order(&state), expected, "rebuild keeps the filing order");
    assert_eq!(state.vault_status().state, VaultState::Ready);

    drop(state);
    let restarted = AppState::new(&app_data, engine());
    assert_eq!(
        order(&restarted),
        expected,
        "restart keeps the filing order"
    );
    drop(restarted);

    let index = ligpit_lib::db::index_path(&app_data);
    fs::remove_file(&index).expect("remove index");
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", index.display()));
        if fs::symlink_metadata(&sidecar).is_ok() {
            fs::remove_file(sidecar).expect("remove sidecar");
        }
    }
    let rebuilt = AppState::new(&app_data, engine());
    assert_eq!(
        order(&rebuilt),
        expected,
        "a rebuilt index reads filing times from the Vault metadata"
    );
    drop(rebuilt);

    let synced_root = temp.path().join("Synced Vault");
    copy_tree(&vault_root, &synced_root);
    let synced_data = temp.path().join("synced-app-data");
    let synced = AppState::new(&synced_data, engine());
    synced
        .vault_use_existing(&synced_root)
        .expect("use synced vault");
    assert_eq!(
        order(&synced),
        expected,
        "a synced copy keeps the filing order in its metadata"
    );
}

#[test]
fn recent_filings_leave_out_inbox_papers_and_undone_filings() {
    let temp = temp_dir("ligpit-recent-undo");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);

    let first_id = import_ready(&state, temp.path(), "first.png", 40);
    let first_path = file_as(&state, first_id, "Receipts", "2026-03-14", "first.png");
    let _unfiled_id = import_ready(&state, temp.path(), "still-waiting.png", 41);
    assert_eq!(
        state
            .recent_filings(10)
            .expect("recent")
            .into_iter()
            .map(|file| file.path)
            .collect::<Vec<_>>(),
        vec![first_path.clone()]
    );

    let second_id = import_ready(&state, temp.path(), "second.png", 42);
    let second_path = file_as(&state, second_id, "Receipts", "2026-03-15", "second.png");
    let state = std::sync::Arc::new(state);
    state.undo_filing(second_id).expect("undo second filing");
    let after_undo = state.recent_filings(10).expect("recent after undo");
    assert_eq!(
        after_undo
            .iter()
            .map(|file| file.path.clone())
            .collect::<Vec<_>>(),
        vec![first_path.clone()]
    );
    assert!(!vault_path(&vault_root, &second_path).exists());

    let refiled = file_as(&state, second_id, "Bills", "2026-03-16", "second-again.png");
    assert_eq!(
        state
            .recent_filings(10)
            .expect("recent after refile")
            .into_iter()
            .map(|file| file.path)
            .collect::<Vec<_>>(),
        vec![refiled, first_path]
    );
}

#[test]
fn recent_filings_include_an_older_filed_paper_without_a_recorded_time() {
    let temp = temp_dir("ligpit-recent-legacy");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    drop(state);
    let legacy = vault_root.join("Receipts").join("2025").join("legacy.pdf");
    write_file(&legacy, b"legacy filed paper");
    let legacy_hash = ligpit_lib::fsops::sha256_file(&legacy).expect("hash");
    metadata::write_metadata(
        &vault_root,
        &metadata::Metadata::new(&legacy_hash, "Receipts/2025/legacy.pdf"),
    )
    .expect("legacy metadata");
    let restarted = AppState::new(&app_data, engine());
    let _ = restarted.wait_until_ocr_idle(WAIT_TIMEOUT);
    let recent = restarted.recent_filings(10).expect("recent with legacy");
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].path, "Receipts/2025/legacy.pdf");
}

fn write_raw_metadata(vault_root: &Path, sha: &str, rel_path: &str, filed_at: Value) {
    let mut record = json!({
        "version": 1,
        "sha256": sha,
        "last_known_rel_path": rel_path,
        "store": null,
        "item": null,
        "date": "2026-03-14",
        "due_date": null,
        "reminder_note": null,
        "state": "none",
        "snoozed_until": null,
    });
    record["filed_at_us"] = filed_at;
    let path = metadata::metadata_path(vault_root, sha);
    fs::create_dir_all(path.parent().expect("metadata parent")).expect("metadata dir");
    fs::write(path, serde_json::to_vec_pretty(&record).expect("json")).expect("metadata file");
}

fn insert_filed_rows(app_data: &Path, base: usize, count: usize) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(db::index_path(app_data)).expect("index");
    conn.busy_timeout(std::time::Duration::from_secs(30))
        .expect("busy timeout");
    conn.execute_batch("BEGIN IMMEDIATE").expect("begin");
    for index in 0..count {
        let number = base + index;
        let sha = format!("{number:064x}");
        let rel = format!("Receipts/2026/paper-{number:05}.pdf");
        conn.execute(
            "INSERT INTO files (vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year, date_text, store_text, item_text, due_date, reminder_note, state, snoozed_until, ocr_state, ocr_engine, rotated_deg, filed_at_us) VALUES (?1, ?2, 1, 0, 'pdf', 'Receipts', 2026, '2026-03-14', NULL, NULL, NULL, NULL, 'none', NULL, 'done', NULL, 0, ?3)",
            rusqlite::params![rel, sha, 1_000_000i64 + number as i64],
        )
        .expect("insert row");
    }
    conn.execute_batch("COMMIT").expect("commit");
    conn
}

fn old_schema_sql() -> &'static str {
    r#"
CREATE TABLE files (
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
CREATE INDEX files_sha ON files(sha256);
CREATE TABLE reminders (
  id INTEGER PRIMARY KEY,
  sha256 TEXT NOT NULL, due_date TEXT NOT NULL, note TEXT,
  state TEXT NOT NULL, snoozed_until TEXT,
  UNIQUE(sha256, due_date)
);
CREATE VIRTUAL TABLE files_fts USING fts5(
  file_id UNINDEXED, name, ocr_text,
  tokenize = 'unicode61 remove_diacritics 2'
);
"#
}

#[test]
fn older_index_schema_upgrades_itself_and_keeps_rows() {
    let temp = temp_dir("ligpit-recent-schema");
    let app_data = temp.path().join("app-data");
    fs::create_dir_all(&app_data).expect("app data");
    let index = db::index_path(&app_data);
    {
        let conn = rusqlite::Connection::open(&index).expect("old index");
        conn.execute_batch(old_schema_sql()).expect("old schema");
        conn.execute(
            "INSERT INTO files (vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year, date_text, store_text, item_text, due_date, reminder_note, state, snoozed_until, ocr_state, ocr_engine, rotated_deg) VALUES ('Receipts/2026/kept.pdf', ?1, 1, 0, 'pdf', 'Receipts', 2026, '2026-03-14', NULL, NULL, NULL, NULL, 'none', NULL, 'done', NULL, 0)",
            rusqlite::params!["a".repeat(64)],
        )
        .expect("old row");
        conn.execute_batch("PRAGMA user_version = 1;").expect("v1");
    }

    let opened = db::Db::open(&app_data).expect("upgrade should open");
    let rows = opened.files().expect("rows after upgrade");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].vault_rel_path, "Receipts/2026/kept.pdf");
    assert!(rows[0].filed_at_us.is_none());
    drop(opened);

    let conn = rusqlite::Connection::open(&index).expect("upgraded index");
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, db::SCHEMA_VERSION);
    let mut stmt = conn
        .prepare("PRAGMA table_info(files)")
        .expect("table info");
    let columns: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .expect("columns")
        .map(|row| row.expect("column"))
        .collect();
    assert!(columns.iter().any(|column| column == "filed_at_us"));
}

#[test]
fn damaged_filed_at_values_are_unknown_and_never_stop_filing_listing_or_migration() {
    let temp = temp_dir("ligpit-recent-damaged");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let now_us = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_micros() as i64;
    let damaged = vec![
        json!("not-a-number"),
        json!(-5),
        json!(0),
        json!(18446744073709551615u64),
        json!(now_us + 10 * 365 * 24 * 3600 * 1_000_000i64),
        json!(1.5),
        json!(null),
        json!(true),
        json!({"seconds": 1}),
    ];
    let mut damaged_hashes = Vec::new();
    for (index, value) in damaged.into_iter().enumerate() {
        let rel = format!("Receipts/2026/paper-{index}.txt");
        let path = vault_path(&vault_root, &rel);
        write_file(&path, format!("paper {index}").as_bytes());
        let sha = ligpit_lib::fsops::sha256_file(&path).expect("hash");
        write_raw_metadata(&vault_root, &sha, &rel, value);
        let read = metadata::read_metadata(&vault_root, &sha)
            .expect("damaged metadata still loads")
            .expect("record exists");
        assert!(
            read.filed_at_us.is_none(),
            "record {index} should be unknown"
        );
        damaged_hashes.push(sha);
    }
    let valid_rel = "Receipts/2026/paper-valid.txt";
    let valid_path = vault_path(&vault_root, valid_rel);
    write_file(&valid_path, b"valid paper");
    let valid_sha = ligpit_lib::fsops::sha256_file(&valid_path).expect("hash");
    write_raw_metadata(&vault_root, &valid_sha, valid_rel, json!(now_us - 5_000));

    for (index, old_sha) in damaged_hashes.iter().enumerate() {
        let new_sha = format!("{:064x}", 0xfeed_0000u64 + index as u64);
        let new_rel = format!("Receipts/2026/migrated-{index}.txt");
        let migrated = metadata::migrate_metadata(&vault_root, old_sha, &new_sha, &new_rel)
            .expect("damaged metadata migrates");
        assert!(migrated.filed_at_us.is_none());
        let read = metadata::read_metadata(&vault_root, &new_sha)
            .expect("migrated read")
            .expect("migrated exists");
        assert!(read.filed_at_us.is_none());
    }

    let state = AppState::new(&app_data, engine());
    state
        .vault_use_existing(&vault_root)
        .expect("damaged records do not stop listing");
    let listed = state.list_shelf("Receipts").expect("shelf list");
    assert!(listed.len() >= damaged_hashes.len());
    let recent = state
        .recent_filings(20)
        .expect("recent with damaged values");
    assert!(!recent.is_empty());
    assert_eq!(
        recent[0].path, valid_rel,
        "a damaged or far-future time is treated as unknown, not newest"
    );

    let write_hash = "b".repeat(64);
    let mut written = Metadata::new(&write_hash, "Receipts/2026/written.txt");
    written.filed_at_us = Some(i64::MAX);
    metadata::write_metadata(&vault_root, &written).expect("writing a damaged value is harmless");
    assert!(metadata::read_metadata(&vault_root, &write_hash)
        .expect("read written")
        .expect("written exists")
        .filed_at_us
        .is_none());

    let inbox_vault = temp.path().join("Inbox Vault");
    let inbox_data = temp.path().join("inbox-app-data");
    vault::create_vault(&inbox_vault).expect("inbox vault");
    let inbox_bytes = synthetic_png(93);
    let inbox_rel = "Inbox/photo.png";
    write_file(&vault_path(&inbox_vault, inbox_rel), &inbox_bytes);
    let inbox_sha =
        ligpit_lib::fsops::sha256_file(&vault_path(&inbox_vault, inbox_rel)).expect("hash");
    metadata::write_ocr_record(
        &inbox_vault,
        &inbox_sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "TOKEN".to_string(),
        },
    )
    .expect("ocr record");
    write_raw_metadata(&inbox_vault, &inbox_sha, inbox_rel, json!("damaged"));
    let inbox_state = AppState::new(&inbox_data, engine());
    inbox_state
        .vault_use_existing(&inbox_vault)
        .expect("vault with damaged inbox metadata opens");
    let inbox = inbox_state.list_inbox().expect("inbox listed");
    assert_eq!(inbox.len(), 1);
    let id = inbox[0].id;
    let filed = inbox_state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("a damaged previous value does not stop filing");
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    inbox_state.undo_filing(id).expect("undo still works");
    assert_eq!(
        inbox_state.list_inbox().expect("inbox after undo")[0].path,
        inbox_rel
    );
    let restored = metadata::read_metadata(&inbox_vault, &inbox_sha)
        .expect("metadata after undo")
        .expect("record exists");
    assert!(restored.filed_at_us.is_none());
}

#[cfg(debug_assertions)]
#[test]
fn clock_changes_do_not_reorder_new_filings_within_a_session() {
    let temp = temp_dir("ligpit-recent-clock");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);

    let first_id = import_ready(&state, temp.path(), "first.png", 60);
    let first = file_as(&state, first_id, "Receipts", "2026-03-14", "first.png");
    commands_testing::set_filed_at_clock_offset_us(-24 * 3600 * 1_000_000);
    let second_id = import_ready(&state, temp.path(), "second.png", 61);
    let second = file_as(&state, second_id, "Receipts", "2026-03-14", "second.png");
    commands_testing::set_filed_at_clock_offset_us(10 * 365 * 24 * 3600 * 1_000_000);
    let third_id = import_ready(&state, temp.path(), "third.png", 62);
    let third = file_as(&state, third_id, "Receipts", "2026-03-14", "third.png");
    commands_testing::set_filed_at_clock_offset_us(0);
    let fourth_id = import_ready(&state, temp.path(), "fourth.png", 63);
    let fourth = file_as(&state, fourth_id, "Receipts", "2026-03-14", "fourth.png");
    commands_testing::set_filed_at_clock_offset_us(0);

    let order = |state: &AppState| -> Vec<String> {
        state
            .recent_filings(10)
            .expect("recent")
            .into_iter()
            .map(|file| file.path)
            .collect()
    };
    assert_eq!(
        order(&state),
        vec![fourth.clone(), third.clone(), second.clone(), first.clone()]
    );
    drop(state);

    let restarted = AppState::new(&app_data, engine());
    let after_restart = order(&restarted);
    assert_eq!(
        &after_restart[..2],
        &[second.clone(), first.clone()],
        "far-future values from the bad clock do not stay on top"
    );
    assert_eq!(after_restart.len(), 4);
    assert!(after_restart[2..]
        .iter()
        .all(|path| path == &third || path == &fourth));
}

#[test]
fn duplicate_content_in_two_drawers_shares_the_latest_filing_time() {
    let temp = temp_dir("ligpit-recent-duplicate");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let bytes = synthetic_png(94);
    let first_rel = "Inbox/copy-one.png";
    let second_rel = "Inbox/copy-two.png";
    write_file(&vault_path(&vault_root, first_rel), &bytes);
    write_file(&vault_path(&vault_root, second_rel), &bytes);
    let sha = ligpit_lib::fsops::sha256_file(&vault_path(&vault_root, first_rel)).expect("hash");
    metadata::write_ocr_record(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "TOKEN".to_string(),
        },
    )
    .expect("ocr");
    let state = AppState::new(&app_data, engine());
    state.vault_use_existing(&vault_root).expect("vault");
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 2);
    let first_id = inbox
        .iter()
        .find(|file| file.path == first_rel)
        .expect("first id")
        .id;
    let second_id = inbox
        .iter()
        .find(|file| file.path == second_rel)
        .expect("second id")
        .id;
    let first_path = file_as(&state, first_id, "Receipts", "2026-03-14", "copy-one.png");
    let second_path = file_as(&state, second_id, "Bills", "2026-03-15", "copy-two.png");
    let metadata_files = fs::read_dir(metadata::metadata_dir(&vault_root))
        .expect("metadata dir")
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().and_then(|ext| ext.to_str()) == Some("json"))
        .count();
    assert_eq!(
        metadata_files, 1,
        "identical content shares one metadata record"
    );
    let shared_time = metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .expect("metadata exists")
        .filed_at_us;
    assert!(shared_time.is_some());
    let recent = state.recent_filings(10).expect("recent duplicate");
    let recent_paths: Vec<String> = recent.into_iter().map(|file| file.path).collect();
    assert!(recent_paths.contains(&first_path));
    assert!(recent_paths.contains(&second_path));
    assert_eq!(recent_paths.len(), 2);

    state.rebuild_index().expect("rebuild");
    let rows = db::Db::open(&app_data).expect("db").files().expect("rows");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.sha256 == sha));
    assert!(rows
        .iter()
        .all(|row| row.filed_at_us.is_some() && row.filed_at_us == shared_time));
    let after_rebuild: Vec<String> = state
        .recent_filings(10)
        .expect("recent after rebuild")
        .into_iter()
        .map(|file| file.path)
        .collect();
    assert_eq!(after_rebuild.len(), 2);
    assert!(after_rebuild.contains(&first_path));
    assert!(after_rebuild.contains(&second_path));
}

#[cfg(debug_assertions)]
#[test]
fn recent_filings_metadata_reads_do_not_grow_with_paper_count() {
    let temp = temp_dir("ligpit-recent-reads");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let year_dir = vault_root.join("Receipts").join("2026");
    fs::create_dir_all(&year_dir).expect("year");

    let add_rows = |start: usize, count: usize| {
        let conn = insert_filed_rows(&app_data, start, count);
        for index in 0..count {
            let number = start + index;
            let filename = format!("paper-{number:05}.pdf");
            fs::write(year_dir.join(&filename), b"x").expect("file");
            let sha = format!("{number:064x}");
            write_raw_metadata(
                &vault_root,
                &sha,
                &format!("Receipts/2026/{filename}"),
                json!(1_000_000i64 + number as i64),
            );
        }
        drop(conn);
    };

    add_rows(0, 40);
    metadata::testing::reset_reads();
    assert_eq!(state.recent_filings(5).expect("recent small").len(), 5);
    let small_reads = metadata::testing::read_count();
    assert_eq!(
        small_reads, 0,
        "recent filings must not read metadata files"
    );

    add_rows(40, 400);
    metadata::testing::reset_reads();
    assert_eq!(state.recent_filings(5).expect("recent large").len(), 5);
    let large_reads = metadata::testing::read_count();
    assert_eq!(
        large_reads, 0,
        "recent filings must not read metadata files"
    );
    assert_eq!(small_reads, large_reads);
}
