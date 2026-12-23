//! Details a newer Ligpit saved are kept when 0.1.0 rewrites a record.
//! All fixtures are invented.

mod common;

use common::{read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, FileView, OcrState};
use ligpit_lib::db::Db;
use ligpit_lib::fsops;
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::settings;
use ligpit_lib::vault;
use serde_json::{json, Value};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct FixedEngine;

impl OcrEngine for FixedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        let text = "KEEP TOKEN 4100".to_string();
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

fn vault_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn choose_vault(state: &AppState, root: &Path) {
    state.vault_choose(root).expect("vault should be chosen");
}

fn import_ready(state: &AppState, temp: &Path, name: &str, bytes: &[u8]) -> (i64, String, String) {
    let source = temp.join(name);
    write_file(&source, bytes);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    assert_eq!(
        imported[0].status,
        ligpit_lib::intake::ImportStatus::Imported,
        "{imported:?}"
    );
    let id = imported[0].id.expect("id");
    let path = imported[0].path.clone().expect("path");
    let sha = imported[0].sha256.clone().expect("sha");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    (id, path, sha)
}

fn read_raw_record(path: &Path) -> Value {
    serde_json::from_slice(&read_file(path)).expect("valid record json")
}

fn write_raw_record(path: &Path, record: &Value) {
    write_file(
        path,
        &serde_json::to_vec_pretty(record).expect("record json"),
    );
}

fn add_unknown_field(path: &Path, name: &str, value: Value) {
    let mut record = read_raw_record(path);
    record
        .as_object_mut()
        .expect("record object")
        .insert(name.to_string(), value);
    write_raw_record(path, &record);
}

const NEWER_MESSAGE: &str =
    "A newer Ligpit saved this paper's details. Update Ligpit to change it.";

fn write_newer_record(root: &Path, sha: &str, rel: &str) -> Vec<u8> {
    let bytes = serde_json::to_vec_pretty(&json!({
        "version": 2,
        "sha256": sha,
        "last_known_rel_path": rel,
        "store": {"name": "Newer Shop"},
        "tags": ["newer"]
    }))
    .expect("newer record json");
    write_file(&metadata::metadata_path(root, sha), &bytes);
    bytes
}

fn file_paper(state: &AppState, id: i64, shelf: &str, date: &str, filename: &str) -> FileView {
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some(shelf.to_string()),
                date: Some(date.to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Claw Hammer".to_string()),
                filename: Some(filename.to_string()),
                due_date: Some("2028-03-04".to_string()),
                reminder_note: Some("Keep the receipt".to_string()),
                total_minor: None,
                currency: None,
                money_direction: None,
            },
        )
        .expect("file")
        .file
}

fn assert_car_fields(path: &Path) {
    let saved = read_raw_record(path);
    assert_eq!(saved["tags"], json!(["car"]), "tags kept: {saved}");
    assert_eq!(saved["later"], json!({"n": 1}), "later kept: {saved}");
}

fn bare_record(sha: &str, rel_path: &str) -> Value {
    json!({
        "version": 1,
        "sha256": sha,
        "last_known_rel_path": rel_path,
        "store": null,
        "item": null,
        "date": null,
        "due_date": null,
        "reminder_note": null,
        "state": "none",
        "snoozed_until": null
    })
}

fn raw_record(sha: &str, rel_path: &str) -> Value {
    let mut record = bare_record(sha, rel_path);
    let object = record.as_object_mut().expect("record object");
    object.insert("tags".to_string(), json!(["car"]));
    object.insert("later".to_string(), json!({"n": 1}));
    record
}

#[test]
fn unknown_fields_survive_a_rewrite() {
    let temp = temp_dir("ligpit-unknown-rewrite");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let sha = "a".repeat(64);
    let path = metadata::metadata_path(&root, &sha);
    write_raw_record(&path, &raw_record(&sha, "Receipts/2026/paper.pdf"));

    let mut record = metadata::read_metadata(&root, &sha)
        .expect("read")
        .expect("record exists");
    record.store = Some("Acme Hardware".to_string());
    metadata::write_metadata(&root, &record).expect("write");

    assert_car_fields(&path);
    let saved = metadata::read_metadata(&root, &sha)
        .expect("read again")
        .expect("record exists");
    assert_eq!(saved.store.as_deref(), Some("Acme Hardware"));
}

#[test]
fn filing_moving_turning_keep_unknown_fields() {
    let temp = temp_dir("ligpit-unknown-actions");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    choose_vault(&state, &root);
    let (id, rel, sha) = import_ready(&state, temp.path(), "photo.png", &synthetic_png(1));
    let path = metadata::metadata_path(&root, &sha);
    write_raw_record(&path, &raw_record(&sha, &rel));

    let edits = || FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        store: Some("Acme Hardware".to_string()),
        item: Some("Receipt".to_string()),
        filename: Some("receipt.png".to_string()),
        ..FileEdits::default()
    };
    state.file_file(id, edits()).expect("file");
    assert_car_fields(&path);

    state
        .move_file(id, "Bills", Some("2026-04-01"))
        .expect("move");
    assert_car_fields(&path);

    state.rename_file(id, "renamed.png").expect("rename");
    assert_car_fields(&path);

    state.rotate_file(id, true).expect("turn");
    assert_car_fields(&path);

    let row = state.get_file(id).expect("row");
    assert_eq!(row.path, "Bills/2026/renamed.png");
    assert_eq!(row.store.as_deref(), Some("Acme Hardware"));
}

#[test]
fn undo_keeps_unknown_fields() {
    let temp = temp_dir("ligpit-unknown-undo");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    choose_vault(&state, &root);
    let (id, rel, sha) = import_ready(&state, temp.path(), "photo.png", &synthetic_png(2));
    let path = metadata::metadata_path(&root, &sha);
    let mut record = raw_record(&sha, &rel);
    record["tags"] = json!(null);
    record["later"] = json!(null);
    record
        .as_object_mut()
        .expect("object")
        .insert("before".to_string(), json!({"keep": 1}));
    write_raw_record(&path, &record);

    let edits = || FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        store: Some("Acme Hardware".to_string()),
        item: Some("Receipt".to_string()),
        filename: Some("paper.png".to_string()),
        ..FileEdits::default()
    };
    state.file_file(id, edits()).expect("file");
    assert_eq!(read_raw_record(&path)["before"], json!({"keep": 1}));

    state.undo_filing(id).expect("undo");
    let after_undo = read_raw_record(&path);
    assert_eq!(
        after_undo["before"],
        json!({"keep": 1}),
        "field present before filing survives Undo: {after_undo}"
    );

    state.file_file(id, edits()).expect("file again");
    add_unknown_field(&path, "after", json!({"keep": 2}));
    state.undo_filing(id).expect("undo again");
    let after_second = read_raw_record(&path);
    assert_eq!(
        after_second["before"],
        json!({"keep": 1}),
        "earlier field kept: {after_second}"
    );
    assert_eq!(
        after_second["after"],
        json!({"keep": 2}),
        "field added after filing survives Undo: {after_second}"
    );
}

#[test]
fn a_changed_inbox_paper_carries_unknown_fields() {
    let temp = temp_dir("ligpit-unknown-changed-inbox");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    choose_vault(&state, &root);
    let (id, rel, sha) = import_ready(&state, temp.path(), "photo.png", &synthetic_png(3));
    let path = metadata::metadata_path(&root, &sha);
    write_raw_record(&path, &raw_record(&sha, &rel));

    let inbox_path = vault_path(&root, &rel);
    write_file(&inbox_path, &synthetic_png(4));
    let new_sha = fsops::sha256_file(&inbox_path).expect("new hash");
    assert_ne!(new_sha, sha);
    let new_path = metadata::metadata_path(&root, &new_sha);
    let mut existing_new = bare_record(&new_sha, &rel);
    existing_new
        .as_object_mut()
        .expect("record object")
        .insert("from_newer".to_string(), json!({"keep": true}));
    write_raw_record(&new_path, &existing_new);
    let error = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("changed paper is taken in first");
    assert_eq!(error.code, "fileChanged");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    assert_car_fields(&new_path);
    let saved = read_raw_record(&new_path);
    assert_eq!(
        saved["from_newer"],
        json!({"keep": true}),
        "fields already on the record under the new hash stay: {saved}"
    );
}

#[test]
fn taking_in_changed_content_keeps_the_other_records_unknown_fields() {
    let temp = temp_dir("ligpit-unknown-changed-other");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    choose_vault(&state, &root);
    let (id, rel, old_sha) = import_ready(&state, temp.path(), "photo.png", &synthetic_png(13));
    let old_path = metadata::metadata_path(&root, &old_sha);
    let mut old_record = bare_record(&old_sha, &rel);
    old_record["store"] = json!("Acme Hardware");
    old_record["date"] = json!("2026-03-14");
    old_record["old_only"] = json!({"old": true});
    write_raw_record(&old_path, &old_record);

    let inbox_path = vault_path(&root, &rel);
    write_file(&inbox_path, &synthetic_png(14));
    let new_sha = fsops::sha256_file(&inbox_path).expect("new hash");
    assert_ne!(new_sha, old_sha);
    let new_path = metadata::metadata_path(&root, &new_sha);
    let mut existing_new = bare_record(&new_sha, &rel);
    let object = existing_new.as_object_mut().expect("record object");
    object.insert("tags".to_string(), json!(["newer"]));
    object.insert("newer_only".to_string(), json!({"keep": true}));
    write_raw_record(&new_path, &existing_new);

    let error = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("changed paper is taken in first");
    assert_eq!(error.code, "fileChanged");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let saved = read_raw_record(&new_path);
    assert_eq!(
        saved["tags"],
        json!(["newer"]),
        "the new record's own value stays: {saved}"
    );
    assert_eq!(
        saved["newer_only"],
        json!({"keep": true}),
        "keys only the new record had stay: {saved}"
    );
    assert_eq!(
        saved["old_only"],
        json!({"old": true}),
        "fields only the old record had are added: {saved}"
    );
    assert_eq!(saved["store"], json!("Acme Hardware"));
}

#[test]
fn equal_papers_keep_unknown_fields() {
    let temp = temp_dir("ligpit-unknown-equal-papers");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let bytes = synthetic_png(5);
    let first_path = vault_path(&root, "Receipts/2026/first.png");
    let second_path = vault_path(&root, "Receipts/2026/second.png");
    write_file(&first_path, &bytes);
    write_file(&second_path, &bytes);
    let sha = fsops::sha256_file(&first_path).expect("hash");
    let mut record = raw_record(&sha, "Receipts/2026/first.png");
    record["store"] = json!("Acme Hardware");
    record["date"] = json!("2026-03-14");
    let record_path = metadata::metadata_path(&root, &sha);
    write_raw_record(&record_path, &record);

    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&root).expect("open vault");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let papers = state.list_shelf("Receipts").expect("shelf");
    assert_eq!(papers.len(), 2);
    let first_id = papers
        .iter()
        .find(|paper| paper.path == "Receipts/2026/first.png")
        .expect("first paper")
        .id;

    state
        .move_file(first_id, "Bills", None)
        .expect("move one copy");
    assert_car_fields(&record_path);
    let bills = state.list_shelf("Bills").expect("bills");
    assert_eq!(bills.len(), 1);
    assert_eq!(bills[0].store.as_deref(), Some("Acme Hardware"));
    let receipts = state.list_shelf("Receipts").expect("receipts");
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].store.as_deref(), Some("Acme Hardware"));
}

#[test]
fn a_newer_record_with_other_types_is_newer_not_damaged() {
    let temp = temp_dir("ligpit-unknown-newer-types");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let sha = "b".repeat(64);
    let path = metadata::metadata_path(&root, &sha);
    let bytes = b"{\n  \"version\": 2,\n  \"store\": {\"name\": \"Acme\"}\n}\n".to_vec();
    write_file(&path, &bytes);

    let error = metadata::read_metadata(&root, &sha).expect_err("newer record is refused");
    assert!(
        matches!(error, metadata::MetadataError::UnsupportedVersion { .. }),
        "expected UnsupportedVersion, got {error:?}"
    );

    let db = Db::open(&app_data).expect("db");
    let report = vault::rebuild_index(&root, &db).expect("rebuild");
    let expected_path = format!(".ligpit/metadata/{sha}.json");
    assert!(
        report.issues.iter().any(|issue| {
            issue.kind == vault::IssueKind::NewerMetadata
                && issue.rel_path.as_deref() == Some(expected_path.as_str())
        }),
        "expected NewerMetadata, got {:?}",
        report.issues
    );
    assert!(
        !report
            .issues
            .iter()
            .any(|issue| issue.kind == vault::IssueKind::CorruptMetadata
                || issue.kind == vault::IssueKind::InvalidMetadata),
        "newer record must not be reported as damaged: {:?}",
        report.issues
    );
    assert_eq!(read_file(&path), bytes, "newer record stays untouched");
}

#[test]
fn filing_a_newer_record_answers_newer_ligpit() {
    let temp = temp_dir("ligpit-newer-filing");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    choose_vault(&state, &root);
    let (id, rel, sha) = import_ready(&state, temp.path(), "photo.png", &synthetic_png(31));
    let record_path = metadata::metadata_path(&root, &sha);
    let bytes = write_newer_record(&root, &sha, &rel);
    let error = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                filename: Some("filed.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("newer record is refused");
    assert_eq!(error.code, "newerLigpit");
    assert_eq!(error.message, NEWER_MESSAGE);
    assert_eq!(
        read_file(&record_path),
        bytes,
        "newer record stays untouched"
    );
    assert!(vault_path(&root, &rel).is_file(), "paper stays in Inbox");
    assert!(!vault_path(&root, "Receipts/2026/filed.png").exists());
    let row = state.get_file(id).expect("row");
    assert_eq!(row.path, rel);
    assert_eq!(row.shelf, None);
    assert_eq!(row.store, None);
}

#[test]
fn moving_a_newer_record_answers_newer_ligpit() {
    let temp = temp_dir("ligpit-newer-move");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    choose_vault(&state, &root);
    let (id, _, sha) = import_ready(&state, temp.path(), "photo.png", &synthetic_png(32));
    file_paper(&state, id, "Receipts", "2026-03-14", "receipt.png");
    let filed_rel = "Receipts/2026/receipt.png";
    let record_path = metadata::metadata_path(&root, &sha);
    let bytes = write_newer_record(&root, &sha, filed_rel);
    let error = state
        .move_file(id, "Bills", Some("2025-02-03"))
        .expect_err("newer record is refused");
    assert_eq!(error.code, "newerLigpit");
    assert_eq!(error.message, NEWER_MESSAGE);
    assert_eq!(
        read_file(&record_path),
        bytes,
        "newer record stays untouched"
    );
    assert!(vault_path(&root, filed_rel).is_file(), "paper stays put");
    assert!(!vault_path(&root, "Bills/2025/receipt.png").exists());
    let row = state.get_file(id).expect("row");
    assert_eq!(row.path, filed_rel);
    assert_eq!(row.shelf.as_deref(), Some("Receipts"));
    assert_eq!(row.date.as_deref(), Some("2026-03-14"));
}

#[test]
fn renaming_a_newer_record_answers_newer_ligpit() {
    let temp = temp_dir("ligpit-newer-rename");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    choose_vault(&state, &root);
    let (id, _, sha) = import_ready(&state, temp.path(), "photo.png", &synthetic_png(33));
    file_paper(&state, id, "Receipts", "2026-03-14", "receipt.png");
    let filed_rel = "Receipts/2026/receipt.png";
    let record_path = metadata::metadata_path(&root, &sha);
    let bytes = write_newer_record(&root, &sha, filed_rel);
    let error = state
        .rename_file(id, "renamed.png")
        .expect_err("newer record is refused");
    assert_eq!(error.code, "newerLigpit");
    assert_eq!(error.message, NEWER_MESSAGE);
    assert_eq!(
        read_file(&record_path),
        bytes,
        "newer record stays untouched"
    );
    assert!(
        vault_path(&root, filed_rel).is_file(),
        "paper keeps its name"
    );
    assert!(!vault_path(&root, "Receipts/2026/renamed.png").exists());
    let row = state.get_file(id).expect("row");
    assert_eq!(row.path, filed_rel);
    assert_eq!(row.filename, "receipt.png");
}

#[test]
fn turning_a_newer_record_answers_newer_ligpit() {
    let temp = temp_dir("ligpit-newer-turn");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    choose_vault(&state, &root);
    let (id, _, sha) = import_ready(&state, temp.path(), "photo.png", &synthetic_png(34));
    file_paper(&state, id, "Receipts", "2026-03-14", "receipt.png");
    let filed_rel = "Receipts/2026/receipt.png";
    let record_path = metadata::metadata_path(&root, &sha);
    let bytes = write_newer_record(&root, &sha, filed_rel);
    let error = state
        .rotate_file(id, true)
        .expect_err("newer record is refused");
    assert_eq!(error.code, "newerLigpit");
    assert_eq!(error.message, NEWER_MESSAGE);
    assert_eq!(
        read_file(&record_path),
        bytes,
        "newer record stays untouched"
    );
    let row = state.get_file(id).expect("row");
    assert_eq!(row.rotated_deg, 0);
    assert_eq!(
        state.get_preview_text(id).expect("text").text,
        "KEEP TOKEN 4100"
    );
}

#[test]
fn undoing_a_newer_record_answers_newer_ligpit() {
    let temp = temp_dir("ligpit-newer-undo");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    choose_vault(&state, &root);
    let (id, original_rel, sha) =
        import_ready(&state, temp.path(), "photo.png", &synthetic_png(35));
    file_paper(&state, id, "Receipts", "2026-03-14", "receipt.png");
    let filed_rel = "Receipts/2026/receipt.png";
    let record_path = metadata::metadata_path(&root, &sha);
    let bytes = write_newer_record(&root, &sha, filed_rel);
    let error = state.undo_filing(id).expect_err("newer record is refused");
    assert_eq!(error.code, "newerLigpit");
    assert_eq!(error.message, NEWER_MESSAGE);
    assert_eq!(
        read_file(&record_path),
        bytes,
        "newer record stays untouched"
    );
    assert!(vault_path(&root, filed_rel).is_file(), "paper stays filed");
    assert!(!vault_path(&root, &original_rel).exists());
    assert_eq!(state.get_file(id).expect("row").path, filed_rel);
}

#[test]
fn rereading_a_newer_record_answers_newer_ligpit() {
    let temp = temp_dir("ligpit-newer-reread");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    choose_vault(&state, &root);
    let (id, _, sha) = import_ready(&state, temp.path(), "photo.png", &synthetic_png(36));
    file_paper(&state, id, "Receipts", "2026-03-14", "receipt.png");
    let filed_rel = "Receipts/2026/receipt.png";
    let record_path = metadata::metadata_path(&root, &sha);
    let bytes = write_newer_record(&root, &sha, filed_rel);
    let error = state.read_again(id).expect_err("newer record is refused");
    assert_eq!(error.code, "newerLigpit");
    assert_eq!(error.message, NEWER_MESSAGE);
    assert_eq!(
        read_file(&record_path),
        bytes,
        "newer record stays untouched"
    );
    let row = state.get_file(id).expect("row");
    assert_eq!(row.ocr_state, OcrState::Done);
    assert_eq!(row.path, filed_rel);
}

#[test]
fn an_unknown_state_is_kept() {
    let temp = temp_dir("ligpit-unknown-state");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    choose_vault(&state, &root);
    let (id, rel, sha) = import_ready(&state, temp.path(), "photo.png", &synthetic_png(6));
    let path = metadata::metadata_path(&root, &sha);
    let mut record = raw_record(&sha, &rel);
    record["store"] = json!("Acme Hardware");
    record["item"] = json!("Warranty");
    record["date"] = json!("2026-03-14");
    record["state"] = json!("archived");
    write_raw_record(&path, &record);
    drop(state);

    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let row = state.get_file(id).expect("row");
    assert_eq!(row.state.as_deref(), Some("archived"));
    assert_eq!(row.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(row.item.as_deref(), Some("Warranty"));
    assert_eq!(row.date.as_deref(), Some("2026-03-14"));

    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file");
    assert_eq!(filed.file.state.as_deref(), Some("archived"));
    let saved = read_raw_record(&path);
    assert_eq!(saved["state"], json!("archived"));
    assert_eq!(saved["store"], json!("Acme Hardware"));

    state
        .move_file(id, "Bills", Some("2026-04-01"))
        .expect("move");
    let moved = state.get_file(id).expect("row after move");
    assert_eq!(moved.state.as_deref(), Some("archived"));
    assert_eq!(moved.store.as_deref(), Some("Acme Hardware"));
    let moved_record = read_raw_record(&path);
    assert_eq!(moved_record["state"], json!("archived"));
    assert_eq!(moved_record["store"], json!("Acme Hardware"));
}

#[test]
fn rebuild_and_reconcile_keep_unknown_fields() {
    let temp = temp_dir("ligpit-unknown-rebuild-reconcile");
    let app_data = temp.path().join("app");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let path_a = vault_path(&root, "Receipts/2026/renamed.png");
    let path_b = vault_path(&root, "Receipts/2026/edited.png");
    write_file(&path_a, &synthetic_png(20));
    write_file(&path_b, &synthetic_png(21));
    let sha_a = fsops::sha256_file(&path_a).expect("hash a");
    let sha_b_old = fsops::sha256_file(&path_b).expect("hash b old");
    let mut record_a = raw_record(&sha_a, "Receipts/2026/renamed.png");
    record_a["store"] = json!("Acme Hardware");
    record_a["date"] = json!("2026-03-14");
    write_raw_record(&metadata::metadata_path(&root, &sha_a), &record_a);
    let mut record_b = raw_record(&sha_b_old, "Receipts/2026/edited.png");
    record_b["store"] = json!("Acme Hardware");
    record_b["date"] = json!("2026-03-14");
    write_raw_record(&metadata::metadata_path(&root, &sha_b_old), &record_b);

    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    state.vault_use_existing(&root).expect("open");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    drop(state);

    let renamed_a = vault_path(&root, "Receipts/2025/renamed.png");
    fs::create_dir_all(renamed_a.parent().expect("parent")).expect("year dir");
    fs::rename(&path_a, &renamed_a).expect("rename outside");
    write_file(&path_b, &synthetic_png(22));
    let sha_b_new = fsops::sha256_file(&path_b).expect("hash b new");
    let mut existing_b = bare_record(&sha_b_new, "Receipts/2026/edited.png");
    let existing_object = existing_b.as_object_mut().expect("record object");
    existing_object.insert("tags".to_string(), json!(["newer"]));
    existing_object.insert("newer_only".to_string(), json!({"keep": true}));
    let b_new_path = metadata::metadata_path(&root, &sha_b_new);
    write_raw_record(&b_new_path, &existing_b);

    let reconciled = AppState::new(&app_data, Arc::new(FixedEngine));
    assert!(reconciled.wait_until_ocr_idle(WAIT_TIMEOUT));
    let saved_a = read_raw_record(&metadata::metadata_path(&root, &sha_a));
    assert_eq!(
        saved_a["last_known_rel_path"],
        json!("Receipts/2025/renamed.png")
    );
    assert_car_fields(&metadata::metadata_path(&root, &sha_a));
    let saved_b = read_raw_record(&b_new_path);
    assert_eq!(
        saved_b["tags"],
        json!(["car"]),
        "the migrated record keeps its own value: {saved_b}"
    );
    assert_eq!(saved_b["later"], json!({"n": 1}));
    assert_eq!(
        saved_b["newer_only"],
        json!({"keep": true}),
        "keys only the existing record had are carried over: {saved_b}"
    );
    assert_eq!(saved_b["store"], json!("Acme Hardware"));
    let rows = reconciled.list_shelf("Receipts").expect("shelf");
    assert!(rows.iter().any(|row| {
        row.path == "Receipts/2025/renamed.png" && row.store.as_deref() == Some("Acme Hardware")
    }));
    assert!(rows.iter().any(|row| {
        row.path == "Receipts/2026/edited.png"
            && row.sha256 == sha_b_new
            && row.store.as_deref() == Some("Acme Hardware")
    }));
    drop(reconciled);

    let renamed_again = vault_path(&root, "Receipts/2024/renamed.png");
    fs::create_dir_all(renamed_again.parent().expect("parent")).expect("year dir");
    fs::rename(&renamed_a, &renamed_again).expect("rename again outside");
    let path_c = vault_path(&root, "Receipts/2026/rebuilt.png");
    write_file(&path_c, &synthetic_png(24));
    let sha_c_old = fsops::sha256_file(&path_c).expect("hash c old");
    let mut record_c = raw_record(&sha_c_old, "Receipts/2026/rebuilt.png");
    record_c["store"] = json!("Acme Hardware");
    write_raw_record(&metadata::metadata_path(&root, &sha_c_old), &record_c);
    write_file(&path_c, &synthetic_png(25));
    let sha_c_new = fsops::sha256_file(&path_c).expect("hash c new");
    let mut existing_c = bare_record(&sha_c_new, "Receipts/2026/rebuilt.png");
    existing_c
        .as_object_mut()
        .expect("record object")
        .insert("rebuilt_only".to_string(), json!({"keep": 3}));
    let c_new_path = metadata::metadata_path(&root, &sha_c_new);
    write_raw_record(&c_new_path, &existing_c);

    let db = Db::open(&app_data).expect("db");
    let report = vault::rebuild_index(&root, &db).expect("rebuild");
    assert!(
        !report.issues.iter().any(|issue| matches!(
            issue.kind,
            vault::IssueKind::MetadataWriteFailed
                | vault::IssueKind::MigrationFailed
                | vault::IssueKind::MigrationDeferred
                | vault::IssueKind::AmbiguousMetadata
        )),
        "unexpected issues: {:?}",
        report.issues
    );
    let saved_a = read_raw_record(&metadata::metadata_path(&root, &sha_a));
    assert_eq!(
        saved_a["last_known_rel_path"],
        json!("Receipts/2024/renamed.png")
    );
    assert_car_fields(&metadata::metadata_path(&root, &sha_a));
    let saved_c = read_raw_record(&c_new_path);
    assert_eq!(saved_c["tags"], json!(["car"]));
    assert_eq!(saved_c["later"], json!({"n": 1}));
    assert_eq!(saved_c["rebuilt_only"], json!({"keep": 3}));
    assert_eq!(saved_c["store"], json!("Acme Hardware"));
}

#[test]
fn an_oversized_record_is_not_written() {
    let temp = temp_dir("ligpit-unknown-oversized-write");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let sha = "c".repeat(64);
    let path = metadata::metadata_path(&root, &sha);
    let mut record = Metadata::new(&sha, "Receipts/2026/paper.pdf");
    record.store = Some("Acme Hardware".to_string());
    metadata::write_metadata(&root, &record).expect("small record writes");
    let original = read_file(&path);

    let mut oversized = record.clone();
    oversized.extra.insert(
        "future".to_string(),
        json!("x".repeat(metadata::MAX_METADATA_BYTES as usize)),
    );
    let error = metadata::write_metadata(&root, &oversized).expect_err("too big to write");
    assert!(
        matches!(error, metadata::MetadataError::TooLarge { .. }),
        "expected TooLarge, got {error:?}"
    );
    assert_eq!(read_file(&path), original, "existing record is unchanged");

    let fresh_sha = "d".repeat(64);
    let fresh_path = metadata::metadata_path(&root, &fresh_sha);
    let mut fresh = oversized;
    fresh.sha256 = fresh_sha;
    fresh.last_known_rel_path = "Receipts/2026/fresh.pdf".to_string();
    let error = metadata::write_metadata(&root, &fresh).expect_err("too big to write");
    assert!(
        matches!(error, metadata::MetadataError::TooLarge { .. }),
        "expected TooLarge, got {error:?}"
    );
    assert!(!fresh_path.exists(), "oversized record must not be created");
}

#[test]
fn settings_keep_unknown_fields() {
    let temp = temp_dir("ligpit-unknown-settings");
    let app_data = temp.path().join("app");
    fs::create_dir_all(&app_data).expect("app data dir");
    let path = settings::settings_path(&app_data);
    let mut raw = json!({
        "vault_path": null,
        "mute": false,
        "text_size": 100,
        "tags": ["car"],
        "later": {"n": 1},
        "other_scale": 1.5
    });
    write_file(
        &path,
        &serde_json::to_vec_pretty(&raw).expect("settings json"),
    );

    let loaded = settings::read_settings(&app_data).expect("read settings");
    assert!(!loaded.mute);
    settings::set_mute(&app_data, true).expect("set mute");
    raw = serde_json::from_slice(&read_file(&path)).expect("settings json after mute");
    assert_eq!(raw["mute"], json!(true));
    assert_eq!(raw["tags"], json!(["car"]));
    assert_eq!(raw["later"], json!({"n": 1}));
    assert_eq!(raw["other_scale"], json!(1.5));

    settings::set_text_size(&app_data, 150).expect("set text size");
    let saved: Value = serde_json::from_slice(&read_file(&path)).expect("settings json after size");
    assert_eq!(saved["mute"], json!(true));
    assert_eq!(saved["text_size"], json!(150));
    assert_eq!(saved["tags"], json!(["car"]));
    assert_eq!(saved["later"], json!({"n": 1}));
    assert_eq!(saved["other_scale"], json!(1.5));
}
