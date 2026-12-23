//! Integration tests for window support: folder inspection, fresh Vault
//! status and undoing a filing.

mod common;

use common::{entry_names, read_file, sorted_tree, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{
    testing as commands_testing, AppState, FileEdits, FileResult, VaultState,
};
#[cfg(debug_assertions)]
use ligpit_lib::db::testing as db_testing;
#[cfg(debug_assertions)]
use ligpit_lib::db::{self, Db};
use ligpit_lib::fsops;
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::settings;
use ligpit_lib::sync::SyncKind;
use ligpit_lib::vault;
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, SystemTime};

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
        text: "WINDOW ENGINE TOKEN 4242",
    })
}

fn vault_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn settings_snapshot(app_data: &Path) -> Option<Vec<u8>> {
    fs::read(settings::settings_path(app_data)).ok()
}

fn assert_no_partials(root: &Path) {
    for path in sorted_tree(root) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        assert!(
            !name.contains(".ligpit-partial-"),
            "leftover partial file: {}",
            path.display()
        );
    }
}

fn choose_vault(state: &AppState, root: &Path) {
    state.vault_choose(root).expect("vault should be chosen");
}

fn import_file(state: &AppState, source: &Path, bytes: &[u8]) -> (i64, String, String) {
    write_file(source, bytes);
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import should succeed");
    assert_eq!(imports.len(), 1);
    let imported = &imports[0];
    assert_eq!(imported.status, ligpit_lib::intake::ImportStatus::Imported);
    (
        imported.id.expect("imported id"),
        imported.path.clone().expect("imported path"),
        imported.sha256.clone().expect("imported sha"),
    )
}

fn import_ready(state: &AppState, temp: &Path, name: &str, seed: u8) -> (i64, String, String) {
    let source = temp.join(name);
    let (id, rel, sha) = import_file(state, &source, &synthetic_png(seed));
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "OCR should finish before the test continues"
    );
    (id, rel, sha)
}

fn file_into(
    state: &AppState,
    id: i64,
    shelf: &str,
    date: &str,
    store: &str,
    item: &str,
) -> FileResult {
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some(shelf.to_string()),
                date: Some(date.to_string()),
                store: Some(store.to_string()),
                item: Some(item.to_string()),
                ..FileEdits::default()
            },
        )
        .expect("filing should succeed")
}

fn assert_undo_unavailable(error: ligpit_lib::commands::CommandError) {
    assert_eq!(error.code, "undoUnavailable");
    assert_eq!(
        error.message,
        "Couldn't undo. The file has since moved or changed, so it stays where it is."
    );
}

fn shelf_row(state: &AppState, shelf: &str) -> ligpit_lib::commands::ShelfSummary {
    state
        .shelf_summary()
        .expect("shelf summary")
        .into_iter()
        .find(|row| row.shelf == shelf)
        .expect("shelf row")
}

#[test]
fn inspect_existing_folders_and_vaults_reports_state_without_changes() {
    let temp = temp_dir("ligpit-inspect-existing");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    import_ready(&state, temp.path(), "photo.png", 1);

    let settings_before = settings_snapshot(&app_data);
    let tree_before = sorted_tree(&vault_root);
    let inspected = state
        .vault_inspect(&vault_root)
        .expect("inspect an existing Vault");
    assert_eq!(inspected.path, vault_root.to_string_lossy());
    assert!(inspected.exists);
    assert!(inspected.writable);
    assert!(!inspected.has_files);
    assert!(inspected.is_vault);
    assert_eq!(inspected.sync_kind, None);
    assert_eq!(sorted_tree(&vault_root), tree_before);
    assert_eq!(settings_snapshot(&app_data), settings_before);
    assert_eq!(
        entry_names(&vault_root)
            .into_iter()
            .filter(|name| name.starts_with(".ligpit-inspect"))
            .count(),
        0,
        "the writable probe must leave nothing behind"
    );
    let value = serde_json::to_value(&inspected).expect("inspect JSON");
    for field in [
        "path", "exists", "writable", "hasFiles", "isVault", "syncKind",
    ] {
        assert!(
            value.get(field).is_some(),
            "missing camelCase field {field}"
        );
    }

    let empty = temp.path().join("Empty Folder");
    fs::create_dir_all(&empty).expect("empty folder");
    let empty_before = entry_names(&empty);
    let inspected_empty = state.vault_inspect(&empty).expect("inspect empty folder");
    assert!(inspected_empty.exists);
    assert!(inspected_empty.writable);
    assert!(!inspected_empty.has_files);
    assert!(!inspected_empty.is_vault);
    assert_eq!(entry_names(&empty), empty_before);

    let hidden_only = temp.path().join("Hidden Only");
    write_file(&hidden_only.join(".hidden"), b"hidden");
    let inspected_hidden = state.vault_inspect(&hidden_only).expect("inspect hidden");
    assert!(inspected_hidden.exists);
    assert!(!inspected_hidden.has_files);

    let with_files = temp.path().join("With Files");
    write_file(&with_files.join("notes.txt"), b"not hidden");
    let inspected_files = state.vault_inspect(&with_files).expect("inspect files");
    assert!(inspected_files.exists);
    assert!(!inspected_files.is_vault);
    assert!(inspected_files.has_files);

    let folders_only = temp.path().join("Folders Only");
    for folder in [
        "Inbox",
        "Receipts",
        "Warranties",
        "Bills",
        "IDs",
        "Medical",
        "Important",
    ] {
        fs::create_dir_all(folders_only.join(folder)).expect("ligpit folder");
    }
    write_file(&folders_only.join("Inbox").join("inside.png"), b"inside");
    let inspected_folders = state
        .vault_inspect(&folders_only)
        .expect("inspect Ligpit folders");
    assert!(inspected_folders.exists);
    assert!(!inspected_folders.is_vault);
    assert!(!inspected_folders.has_files);

    let other_folder = temp.path().join("Other Folder");
    write_file(&other_folder.join("Projects").join(".keep"), b"");
    let inspected_other = state.vault_inspect(&other_folder).expect("inspect other");
    assert!(inspected_other.has_files);
}

#[test]
fn inspect_missing_folder_checks_the_nearest_existing_parent_and_creates_nothing() {
    let temp = temp_dir("ligpit-inspect-missing");
    let app_data = temp.path().join("app-data");
    let state = AppState::new(&app_data, engine());
    let parent = temp.path().join("Google Drive");
    fs::create_dir_all(&parent).expect("synced parent");
    let missing = parent.join("New Vault");

    let tree_before = sorted_tree(temp.path());
    let settings_before = settings_snapshot(&app_data);
    let inspected = state
        .vault_inspect(&missing)
        .expect("inspect a missing folder");
    assert_eq!(inspected.path, missing.to_string_lossy());
    assert!(!inspected.exists);
    assert!(inspected.writable);
    assert!(!inspected.has_files);
    assert!(!inspected.is_vault);
    assert_eq!(inspected.sync_kind, Some(SyncKind::GoogleDrive));
    assert!(!missing.exists(), "inspection must not create the folder");
    assert_eq!(sorted_tree(temp.path()), tree_before);
    assert_eq!(settings_snapshot(&app_data), settings_before);
    assert_eq!(
        entry_names(&parent)
            .into_iter()
            .filter(|name| name.starts_with(".ligpit-inspect"))
            .count(),
        0
    );

    let synced = temp.path().join("Google Drive").join("Existing");
    fs::create_dir_all(&synced).expect("synced folder");
    let inspected_synced = state.vault_inspect(&synced).expect("inspect synced");
    assert_eq!(inspected_synced.sync_kind, Some(SyncKind::GoogleDrive));
    assert!(inspected_synced.writable);
    assert_eq!(entry_names(&synced), Vec::<String>::new());

    let blocker = temp.path().join("blocker");
    write_file(&blocker, b"a file is in the way");
    let tree_before = sorted_tree(temp.path());
    let blocked = state
        .vault_inspect(blocker.join("New Vault"))
        .expect("inspect under a file");
    assert!(!blocked.exists);
    assert!(!blocked.writable);
    assert_eq!(sorted_tree(temp.path()), tree_before);

    for bad in ["", "relative/Vault"] {
        let error = state
            .vault_inspect(bad)
            .expect_err("bad path should be refused");
        assert_eq!(error.code, "invalidPath");
    }
    assert_eq!(sorted_tree(temp.path()), tree_before);
    assert_eq!(settings_snapshot(&app_data), settings_before);
}

#[cfg(unix)]
#[test]
fn inspect_read_only_folder_is_not_writable_and_leaves_no_probe_file() {
    use std::os::unix::fs::PermissionsExt;

    let temp = temp_dir("ligpit-inspect-readonly");
    let app_data = temp.path().join("app-data");
    let state = AppState::new(&app_data, engine());
    let folder = temp.path().join("Read Only");
    write_file(&folder.join("inside.txt"), b"kept");
    let original_permissions = fs::metadata(&folder).expect("metadata").permissions();
    let mut read_only = original_permissions.clone();
    read_only.set_mode(0o555);
    fs::set_permissions(&folder, read_only).expect("make read-only");
    let tree_before = sorted_tree(&folder);

    let inspected = state
        .vault_inspect(&folder)
        .expect("inspect read-only folder");
    fs::set_permissions(&folder, original_permissions).expect("restore permissions");
    assert!(inspected.exists);
    assert!(!inspected.writable);
    assert!(inspected.has_files);
    assert_eq!(sorted_tree(&folder), tree_before);
}

#[test]
fn vault_status_ready_is_fast_and_reports_disk_changes() {
    let temp = temp_dir("ligpit-status-fresh");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, rel, _) = import_ready(&state, temp.path(), "photo.png", 2);
    let index = db::index_path(&app_data);
    let settings_before = settings_snapshot(&app_data);

    #[cfg(debug_assertions)]
    {
        vault::testing::reset_scan_calls();
        vault::testing::reset_hash_calls();
    }
    for _ in 0..5 {
        let status = state.vault_status();
        assert_eq!(status.state, VaultState::Ready);
        assert_eq!(status.code, None);
        assert_eq!(
            status.vault.as_deref(),
            Some(vault_root.to_string_lossy().as_ref())
        );
    }
    #[cfg(debug_assertions)]
    {
        assert_eq!(
            vault::testing::scan_calls(),
            0,
            "unchanged ready status must not rescan the Vault"
        );
        assert_eq!(
            vault::testing::hash_calls(),
            0,
            "unchanged ready status must not open or hash files"
        );
        assert_eq!(db_testing::open_count_for(&index), 1);
    }

    let index_before_missing = read_file(&index);
    let detached = temp.path().join("Detached Vault");
    fs::rename(&vault_root, &detached).expect("simulate unplugging the drive");
    let missing = state.vault_status();
    assert_eq!(
        read_file(&index),
        index_before_missing,
        "a missing Vault must leave the index untouched"
    );
    assert_eq!(missing.state, VaultState::Missing);
    assert_eq!(missing.code.as_deref(), Some("vaultMissing"));
    assert_eq!(
        missing.vault.as_deref(),
        Some(vault_root.to_string_lossy().as_ref())
    );
    assert!(missing.message.is_some());
    assert!(
        !vault_root.exists(),
        "fresh status must not create a missing Vault"
    );
    assert_eq!(
        state.list_inbox().expect_err("listed needs the Vault").code,
        "vaultMissing"
    );
    assert_eq!(
        state
            .search("WINDOW")
            .expect_err("search needs the Vault")
            .code,
        "vaultMissing"
    );
    assert_eq!(
        state
            .get_settings()
            .expect("settings kept")
            .vault_path
            .as_deref(),
        Some(vault_root.to_string_lossy().as_ref())
    );
    assert_eq!(settings_snapshot(&app_data), settings_before);

    #[cfg(debug_assertions)]
    vault::testing::reset_scan_calls();
    let still_missing = state.vault_status();
    assert_eq!(still_missing.state, VaultState::Missing);
    #[cfg(debug_assertions)]
    assert_eq!(vault::testing::scan_calls(), 0);
    assert!(!vault_root.exists());

    fs::rename(&detached, &vault_root).expect("simulate plugging the drive back in");
    let ready = state.vault_status();
    assert_eq!(ready.state, VaultState::Ready);
    assert_eq!(ready.code, None);
    assert_eq!(ready.message, None);
    assert_eq!(
        ready.vault.as_deref(),
        Some(vault_root.to_string_lossy().as_ref())
    );
    let inbox = state.list_inbox().expect("working session after replug");
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].id, id);
    assert_eq!(inbox[0].path, rel);
    assert_eq!(
        state.search("WINDOW").expect("search after replug").len(),
        1
    );
    assert_eq!(settings_snapshot(&app_data), settings_before);
}

#[test]
fn vault_status_startup_missing_becomes_ready_without_creating_folders() {
    let temp = temp_dir("ligpit-status-startup-missing");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, rel, _) = import_ready(&state, temp.path(), "first.png", 3);
    drop(state);

    let detached = temp.path().join("Detached Vault");
    fs::rename(&vault_root, &detached).expect("simulate missing drive");
    write_file(
        &vault_path(&detached, "Inbox/added-while-away.png"),
        &synthetic_png(4),
    );

    let restarted = AppState::new(&app_data, engine());
    let missing = restarted.vault_status();
    assert_eq!(missing.state, VaultState::Missing);
    assert_eq!(missing.code.as_deref(), Some("vaultMissing"));
    let again = restarted.vault_status();
    assert_eq!(again.state, VaultState::Missing);
    assert!(
        !vault_root.exists(),
        "repeated fresh status must never create a missing folder"
    );
    assert_eq!(
        settings::read_settings(&app_data)
            .expect("settings")
            .vault_path
            .as_deref(),
        Some(vault_root.as_path())
    );

    fs::rename(&detached, &vault_root).expect("simulate replugging the drive");
    let ready = restarted.vault_status();
    assert_eq!(ready.state, VaultState::Ready);
    assert_eq!(ready.code, None);
    assert!(
        restarted.wait_until_ocr_idle(WAIT_TIMEOUT),
        "reopened session should index and read the new file"
    );
    let inbox = restarted.list_inbox().expect("inbox after replug");
    assert_eq!(inbox.len(), 2, "inbox after replug: {inbox:?}");
    assert!(inbox.iter().any(|file| file.id == id && file.path == rel));
    assert!(inbox
        .iter()
        .any(|file| file.filename == "added-while-away.png"));
    assert_eq!(restarted.search("WINDOW").expect("search").len(), 2);
}

#[test]
fn undo_restores_file_metadata_index_and_folder_state() {
    let temp = temp_dir("ligpit-undo-basic");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 10);
    let original_bytes = synthetic_png(10);
    let before_suggestion = state.suggest_file(id).expect("suggest before filing");
    let before_suggestion_json = serde_json::to_value(&before_suggestion).expect("suggestion JSON");
    let before_preview = state.get_preview_text(id).expect("preview before filing");
    assert_eq!(before_preview.state, ligpit_lib::commands::OcrState::Done);
    assert!(before_preview.text.contains("WINDOW"));
    assert!(
        metadata::read_metadata(&vault_root, &sha)
            .expect("metadata read")
            .is_none(),
        "fresh import has no metadata record"
    );

    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Claw Hammer".to_string()),
                due_date: Some("2026-04-01".to_string()),
                reminder_note: Some("Pay the bill".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file photo");
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    let filed_rel = filed.file.path.clone();
    let filed_name = filed.file.filename.clone();
    let year_dir = vault_path(&vault_root, "Receipts/2026");
    assert!(year_dir.is_dir());
    assert_eq!(shelf_row(&state, "Receipts").count, 1);
    assert_eq!(
        shelf_row(&state, "Receipts").last_filed_title.as_deref(),
        Some(filed_name.as_str())
    );
    assert_eq!(
        metadata::read_metadata(&vault_root, &sha)
            .expect("metadata")
            .expect("metadata exists")
            .last_known_rel_path,
        filed_rel
    );

    let undone = state.undo_filing(id).expect("undo should succeed");
    assert_eq!(undone.restored_name, "original");
    assert_eq!(undone.file.id, id);
    assert_eq!(undone.file.path, original_rel);
    assert_eq!(undone.file.shelf, None);
    assert_eq!(undone.file.year, None);
    assert_eq!(undone.file.date, None);
    assert_eq!(undone.file.store, None);
    assert_eq!(undone.file.item, None);
    assert_eq!(undone.file.due_date, None);
    assert_eq!(undone.file.reminder_note, None);
    assert_eq!(undone.file.state.as_deref(), Some("none"));
    assert_eq!(undone.file.snoozed_until, None);
    let undone_value = serde_json::to_value(&undone).expect("undo JSON");
    assert_eq!(undone_value["restoredName"], "original");
    assert!(undone_value.get("file").is_some());

    assert!(!vault_path(&vault_root, &filed_rel).exists());
    assert_eq!(
        read_file(&vault_path(&vault_root, &original_rel)),
        original_bytes
    );
    assert!(
        !year_dir.exists(),
        "a year folder Ligpit made for the filing is removed when empty"
    );
    assert!(vault_path(&vault_root, "Receipts").is_dir());
    assert!(
        metadata::read_metadata(&vault_root, &sha)
            .expect("metadata read")
            .is_none(),
        "a metadata record that did not exist before filing is removed"
    );
    let after_suggestion = state.suggest_file(id).expect("suggest after undo");
    assert_eq!(
        serde_json::to_value(&after_suggestion).expect("suggestion JSON"),
        before_suggestion_json,
        "the suggestion after undo matches the suggestion before filing"
    );
    let hits = state.search("WINDOW").expect("search after undo");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, original_rel);
    let after_preview = state.get_preview_text(id).expect("preview after undo");
    assert_eq!(after_preview.text, before_preview.text);
    assert_eq!(after_preview.state, before_preview.state);
    let row = shelf_row(&state, "Receipts");
    assert_eq!(row.count, 0);
    assert_eq!(row.last_filed_title, None);
    assert!(state.list_shelf("Receipts").expect("shelf").is_empty());
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].path, original_rel);
    assert_eq!(inbox[0].id, id);
    assert_no_partials(&vault_root);
}

#[test]
fn undo_restores_metadata_and_row_fields_that_existed_before_filing() {
    let temp = temp_dir("ligpit-undo-existing-metadata");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 11);
    drop(state);

    let old_metadata = Metadata {
        version: 1,
        sha256: sha.clone(),
        last_known_rel_path: original_rel.clone(),
        store: Some("Old Store".to_string()),
        item: Some("Old Item".to_string()),
        date: Some("2025-12-31".to_string()),
        due_date: Some("2026-01-15".to_string()),
        reminder_note: Some("Old note".to_string()),
        state: "pending".to_string(),
        snoozed_until: Some("2026-01-10".to_string()),
        filed_at_us: None,
        rotated_deg: None,
        extra: Default::default(),
    };
    metadata::write_metadata(&vault_root, &old_metadata).expect("seed metadata");
    let restarted = AppState::new(&app_data, engine());
    let row_before = restarted.get_file(id).expect("row loaded from metadata");
    assert_eq!(row_before.store.as_deref(), Some("Old Store"));
    assert_eq!(row_before.date.as_deref(), Some("2025-12-31"));
    assert_eq!(row_before.due_date.as_deref(), Some("2026-01-15"));
    assert_eq!(row_before.state.as_deref(), Some("pending"));
    assert_eq!(row_before.snoozed_until.as_deref(), Some("2026-01-10"));

    let filed = restarted
        .file_file(
            id,
            FileEdits {
                shelf: Some("Bills".to_string()),
                date: Some("2026-06-01".to_string()),
                store: Some("New Store".to_string()),
                item: Some("New Item".to_string()),
                due_date: Some(String::new()),
                reminder_note: Some("New note".to_string()),
                filename: Some("filed.png".to_string()),
                total_minor: None,
                currency: None,
                money_direction: None,
            },
        )
        .expect("file with edits");
    assert_eq!(filed.file.date.as_deref(), Some("2026-06-01"));
    assert_eq!(filed.file.store.as_deref(), Some("New Store"));
    assert_eq!(filed.file.item.as_deref(), Some("New Item"));
    assert_eq!(filed.file.due_date, None);
    assert_eq!(filed.file.state.as_deref(), Some("none"));
    assert_eq!(filed.file.reminder_note.as_deref(), Some("New note"));

    let undone = restarted.undo_filing(id).expect("undo existing metadata");
    assert_eq!(undone.restored_name, "original");
    assert_eq!(undone.file.path, original_rel);
    assert_eq!(undone.file.id, id);
    assert_eq!(undone.file.date.as_deref(), Some("2025-12-31"));
    assert_eq!(undone.file.store.as_deref(), Some("Old Store"));
    assert_eq!(undone.file.item.as_deref(), Some("Old Item"));
    assert_eq!(undone.file.due_date.as_deref(), Some("2026-01-15"));
    assert_eq!(undone.file.reminder_note.as_deref(), Some("Old note"));
    assert_eq!(undone.file.state.as_deref(), Some("pending"));
    assert_eq!(undone.file.snoozed_until.as_deref(), Some("2026-01-10"));
    assert_eq!(
        metadata::read_metadata(&vault_root, &sha)
            .expect("metadata read")
            .expect("metadata still exists"),
        old_metadata
    );
    assert_eq!(restarted.search("WINDOW").expect("search").len(), 1);
    assert!(restarted.list_shelf("Bills").expect("bills").is_empty());
    assert!(!vault_path(&vault_root, "Bills/2026").exists());
    assert_no_partials(&vault_root);
}

#[test]
fn undo_restores_with_safe_numbering_and_reports_changed_when_name_is_taken() {
    let temp = temp_dir("ligpit-undo-name-taken");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, _) = import_ready(&state, temp.path(), "photo.png", 12);
    let original_bytes = synthetic_png(12);
    let filed = file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    let occupied = b"a different file with the same name".to_vec();
    write_file(&vault_path(&vault_root, &original_rel), &occupied);

    let undone = state.undo_filing(id).expect("undo with a taken name");
    assert_eq!(undone.restored_name, "changed");
    assert_eq!(undone.file.filename, "photo (2).png");
    assert_eq!(undone.file.path, "Inbox/photo (2).png");
    assert_eq!(read_file(&vault_path(&vault_root, &original_rel)), occupied);
    assert_eq!(
        read_file(&vault_path(&vault_root, &undone.file.path)),
        original_bytes
    );
    assert!(!vault_path(&vault_root, &filed.file.path).exists());
    assert_eq!(
        state.get_file(id).expect("row restored").path,
        "Inbox/photo (2).png"
    );
    assert_eq!(state.search("WINDOW").expect("search").len(), 1);
    assert_no_partials(&vault_root);
}

#[test]
fn undo_refuses_when_the_filed_file_was_edited() {
    let temp = temp_dir("ligpit-undo-edited");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 13);
    let filed = file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    let filed_abs = vault_path(&vault_root, &filed.file.path);
    let mut edited = read_file(&filed_abs);
    edited.extend_from_slice(b"changed after filing");
    write_file(&filed_abs, &edited);

    let error = state
        .undo_filing(id)
        .expect_err("edited file must not be undone");
    assert_undo_unavailable(error);
    assert_eq!(read_file(&filed_abs), edited);
    assert!(!vault_path(&vault_root, &original_rel).exists());
    assert_eq!(
        state.get_file(id).expect("row unchanged").path,
        filed.file.path
    );
    let stored = metadata::read_metadata(&vault_root, &sha)
        .expect("metadata")
        .expect("metadata still there");
    assert_eq!(stored.last_known_rel_path, filed.file.path);
    assert!(vault_path(&vault_root, "Receipts/2026").is_dir());
}

#[test]
fn undo_refuses_when_the_filed_file_was_renamed() {
    let temp = temp_dir("ligpit-undo-renamed");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, _) = import_ready(&state, temp.path(), "photo.png", 14);
    let filed = file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    let filed_abs = vault_path(&vault_root, &filed.file.path);
    let renamed_abs = filed_abs.parent().expect("parent").join("renamed.png");
    fs::rename(&filed_abs, &renamed_abs).expect("rename filed file");

    let error = state
        .undo_filing(id)
        .expect_err("renamed file must not be undone");
    assert_undo_unavailable(error);
    assert!(!filed_abs.exists());
    assert!(renamed_abs.is_file());
    assert!(!vault_path(&vault_root, &original_rel).exists());
    assert_eq!(
        state.get_file(id).expect("row unchanged").path,
        filed.file.path
    );
}

#[test]
fn undo_refuses_when_the_drawer_is_missing() {
    let temp = temp_dir("ligpit-undo-drawer-missing");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, _) = import_ready(&state, temp.path(), "photo.png", 15);
    let filed = file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    let drawer = vault_path(&vault_root, "Receipts");
    fs::remove_dir_all(&drawer).expect("remove drawer");

    let error = state
        .undo_filing(id)
        .expect_err("missing drawer must refuse undo");
    assert_undo_unavailable(error);
    assert!(!drawer.exists(), "undo must not recreate a missing drawer");
    assert!(!vault_path(&vault_root, &original_rel).exists());
    assert_eq!(
        state.get_file(id).expect("row unchanged").path,
        filed.file.path
    );
}

#[test]
fn undo_refuses_without_a_matching_active_filing() {
    let temp = temp_dir("ligpit-undo-no-record");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, _) = import_ready(&state, temp.path(), "photo.png", 16);

    let unfiled = state
        .undo_filing(id)
        .expect_err("unfiled file cannot be undone");
    assert_undo_unavailable(unfiled);
    let unknown = state.undo_filing(9_999_999).expect_err("unknown id");
    assert_undo_unavailable(unknown);
    assert_eq!(state.get_file(id).expect("row intact").path, original_rel);

    let filed = file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    let filed_abs = vault_path(&vault_root, &filed.file.path);
    let vault_b = temp.path().join("Vault B");
    state.vault_choose(&vault_b).expect("switch to B");
    let switched = state
        .undo_filing(id)
        .expect_err("undo history is forgotten on a Vault switch");
    assert_undo_unavailable(switched);
    assert!(
        filed_abs.is_file(),
        "switching away must not move the filed file"
    );
    state
        .vault_choose(&vault_root)
        .expect("switch back to original");
    let after_switch = state
        .undo_filing(id)
        .expect_err("switching back must not restore forgotten history");
    assert_undo_unavailable(after_switch);
    assert!(filed_abs.is_file());
}

#[test]
fn double_undo_is_safe_sequentially_and_concurrently() {
    let temp = temp_dir("ligpit-undo-double");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = Arc::new(AppState::new(&app_data, engine()));
    choose_vault(&state, &vault_root);
    let (id, original_rel, _) = import_ready(&state, temp.path(), "photo.png", 17);
    file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    state.undo_filing(id).expect("first undo");
    assert_undo_unavailable(state.undo_filing(id).expect_err("second undo refuses"));
    assert_eq!(
        entry_names(&vault_path(&vault_root, "Inbox")),
        vec!["photo.png"]
    );
    assert_eq!(
        read_file(&vault_path(&vault_root, &original_rel)),
        synthetic_png(17)
    );

    let temp2 = temp_dir("ligpit-undo-double-concurrent");
    let app_data2 = temp2.path().join("app-data");
    let vault2 = temp2.path().join("Vault");
    let state2 = Arc::new(AppState::new(&app_data2, engine()));
    choose_vault(&state2, &vault2);
    let (id2, rel2, _) = import_ready(&state2, temp2.path(), "photo.png", 18);
    file_into(&state2, id2, "Receipts", "2026-03-14", "Acme", "Hammer");
    let barrier = Arc::new(Barrier::new(2));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let state2 = Arc::clone(&state2);
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            state2.undo_filing(id2)
        }));
    }
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("join"))
        .collect();
    let successes = results.iter().filter(|result| result.is_ok()).count();
    let refusals = results
        .iter()
        .filter(|result| matches!(result, Err(error) if error.code == "undoUnavailable"))
        .count();
    assert_eq!(
        successes, 1,
        "exactly one concurrent undo succeeds: {results:?}"
    );
    assert_eq!(
        refusals, 1,
        "the second concurrent undo is refused: {results:?}"
    );
    assert_eq!(
        entry_names(&vault_path(&vault2, "Inbox")),
        vec!["photo.png"]
    );
    assert_eq!(read_file(&vault_path(&vault2, &rel2)), synthetic_png(18));
    assert!(!vault_path(&vault2, "Receipts/2026").exists());
    assert_no_partials(&vault2);
}

#[test]
fn undo_index_failure_still_restores_the_file_for_the_next_start() {
    let temp = temp_dir("ligpit-undo-index-fail");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 19);
    let filed = file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");

    commands_testing::fail_next_index_update();
    let error = state
        .undo_filing(id)
        .expect_err("index update failure is reported");
    assert_eq!(error.code, "moveFailed");
    assert!(!vault_path(&vault_root, &filed.file.path).exists());
    assert_eq!(
        read_file(&vault_path(&vault_root, &original_rel)),
        synthetic_png(19)
    );
    assert!(!vault_path(&vault_root, "Receipts/2026").exists());
    assert!(metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .is_none());
    assert_undo_unavailable(
        state
            .undo_filing(id)
            .expect_err("a moved-back file cannot be undone twice"),
    );
    drop(state);

    let restarted = AppState::new(&app_data, engine());
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    let inbox = restarted.list_inbox().expect("inbox after restart");
    assert_eq!(inbox.len(), 1, "inbox after restart: {inbox:?}");
    assert_eq!(inbox[0].id, id);
    assert_eq!(inbox[0].path, original_rel);
    assert_eq!(inbox[0].date, None);
    assert_eq!(inbox[0].store, None);
    assert_eq!(inbox[0].item, None);
    assert_eq!(inbox[0].state.as_deref(), Some("none"));
    assert!(restarted.list_shelf("Receipts").expect("shelf").is_empty());
    assert_eq!(shelf_row(&restarted, "Receipts").count, 0);
    assert_eq!(shelf_row(&restarted, "Receipts").last_filed_title, None);
    assert_eq!(restarted.search("WINDOW").expect("search").len(), 1);
    assert_eq!(
        restarted.get_file(id).expect("row after restart").path,
        original_rel
    );
    assert_no_partials(&vault_root);
}

#[test]
fn undo_available_after_second_metadata_write_fails() {
    let temp = temp_dir("ligpit-undo-after-metadata-fail");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 30);
    let original_bytes = synthetic_png(30);
    let filed_rel = "Receipts/2026/filed.png";

    commands_testing::fail_next_post_move_metadata_write();
    let error = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme".to_string()),
                item: Some("Hammer".to_string()),
                filename: Some("filed.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("the second metadata write fails");
    assert_eq!(error.code, "moveFailed");
    assert_eq!(
        read_file(&vault_path(&vault_root, filed_rel)),
        original_bytes
    );
    assert!(!vault_path(&vault_root, &original_rel).exists());
    let row_after_failure = state.get_file(id).expect("row still readable");
    assert_eq!(row_after_failure.path, filed_rel);
    assert_eq!(row_after_failure.shelf, Some("Receipts".to_string()));
    let first_metadata = metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .expect("the first metadata write exists");
    assert_eq!(first_metadata.last_known_rel_path, original_rel);
    assert_eq!(first_metadata.store.as_deref(), Some("Acme"));
    let receipts = shelf_row(&state, "Receipts");
    assert_eq!(receipts.count, 1);
    assert_eq!(receipts.last_filed_title.as_deref(), Some("filed.png"));

    let undone = state.undo_filing(id).expect("undo after metadata failure");
    assert_eq!(undone.restored_name, "original");
    assert_eq!(undone.file.id, id);
    assert_eq!(undone.file.path, original_rel);
    assert_eq!(undone.file.shelf, None);
    assert_eq!(
        read_file(&vault_path(&vault_root, &original_rel)),
        original_bytes
    );
    assert!(!vault_path(&vault_root, filed_rel).exists());
    assert!(
        !vault_path(&vault_root, "Receipts/2026").exists(),
        "the year folder created for the filing is removed after undo"
    );
    assert!(
        metadata::read_metadata(&vault_root, &sha)
            .expect("metadata read")
            .is_none(),
        "a metadata record that did not exist before filing is removed"
    );
    let row_after_undo = state.get_file(id).expect("row restored");
    assert_eq!(row_after_undo.path, original_rel);
    assert_eq!(row_after_undo.shelf, None);
    assert_eq!(row_after_undo.store, None);
    assert_eq!(state.search("WINDOW").expect("search").len(), 1);
    assert_eq!(shelf_row(&state, "Receipts").count, 0);
    assert_eq!(shelf_row(&state, "Receipts").last_filed_title, None);

    let filed_again = file_into(&state, id, "Bills", "2025-02-03", "Northlight", "Power");
    assert!(filed_again.file.path.starts_with("Bills/2025/"));
    assert!(!vault_path(&vault_root, &original_rel).exists());
    let bills = shelf_row(&state, "Bills");
    assert_eq!(bills.count, 1);
    assert_eq!(
        bills.last_filed_title.as_deref(),
        Some(filed_again.file.filename.as_str())
    );
    assert_eq!(shelf_row(&state, "Receipts").count, 0);
    assert_eq!(shelf_row(&state, "Receipts").last_filed_title, None);
    assert_eq!(state.search("WINDOW").expect("search").len(), 1);
    assert_no_partials(&vault_root);
}

#[test]
fn undo_available_after_file_file_index_update_fails() {
    let temp = temp_dir("ligpit-undo-after-file-index-fail");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);

    let (first_id, _, _) = import_ready(&state, temp.path(), "first.png", 31);
    let first = state
        .file_file(
            first_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-01".to_string()),
                store: Some("Acme".to_string()),
                item: Some("First".to_string()),
                filename: Some("first.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("seed filing succeeds");
    assert_eq!(first.file.path, "Receipts/2026/first.png");
    let seeded = shelf_row(&state, "Receipts");
    assert_eq!(seeded.count, 1);
    assert_eq!(seeded.last_filed_title.as_deref(), Some("first.png"));

    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 32);
    let original_bytes = synthetic_png(32);
    let filed_rel = "Receipts/2026/second.png";
    commands_testing::fail_next_index_update();
    let error = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Other".to_string()),
                item: Some("Second".to_string()),
                filename: Some("second.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("the index update fails");
    assert_eq!(error.code, "moveFailed");
    assert_eq!(
        read_file(&vault_path(&vault_root, filed_rel)),
        original_bytes
    );
    assert!(!vault_path(&vault_root, &original_rel).exists());
    let row_after_failure = state.get_file(id).expect("row still readable");
    assert_eq!(row_after_failure.path, original_rel);
    assert_eq!(row_after_failure.shelf, None);
    assert_eq!(row_after_failure.store, None);
    let metadata_after_failure = metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .expect("the metadata record exists");
    assert_eq!(metadata_after_failure.last_known_rel_path, filed_rel);
    assert_eq!(metadata_after_failure.store.as_deref(), Some("Other"));
    let receipts = shelf_row(&state, "Receipts");
    assert_eq!(receipts.count, 1);
    assert_eq!(
        receipts.last_filed_title.as_deref(),
        Some("first.png"),
        "a failed index update does not replace the last filed title"
    );

    let undone = state.undo_filing(id).expect("undo after index failure");
    assert_eq!(undone.restored_name, "original");
    assert_eq!(undone.file.id, id);
    assert_eq!(undone.file.path, original_rel);
    assert_eq!(undone.file.shelf, None);
    assert_eq!(
        read_file(&vault_path(&vault_root, &original_rel)),
        original_bytes
    );
    assert!(!vault_path(&vault_root, filed_rel).exists());
    assert!(vault_path(&vault_root, "Receipts/2026/first.png").is_file());
    assert!(metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .is_none());
    let row_after_undo = state.get_file(id).expect("row restored");
    assert_eq!(row_after_undo.path, original_rel);
    assert_eq!(row_after_undo.shelf, None);
    assert_eq!(row_after_undo.store, None);
    assert_eq!(state.search("WINDOW").expect("search").len(), 2);
    let receipts = shelf_row(&state, "Receipts");
    assert_eq!(receipts.count, 1);
    assert_eq!(receipts.last_filed_title.as_deref(), Some("first.png"));

    let filed_again = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Other".to_string()),
                item: Some("Second".to_string()),
                filename: Some("second.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("filing again after undo succeeds");
    assert_eq!(filed_again.file.path, filed_rel);
    assert_eq!(
        read_file(&vault_path(&vault_root, filed_rel)),
        original_bytes
    );
    let receipts = shelf_row(&state, "Receipts");
    assert_eq!(receipts.count, 2);
    assert_eq!(receipts.last_filed_title.as_deref(), Some("second.png"));
    let stored = metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .expect("metadata written again");
    assert_eq!(stored.last_known_rel_path, filed_rel);
    assert_eq!(stored.store.as_deref(), Some("Other"));
    assert_eq!(state.search("WINDOW").expect("search").len(), 2);
    assert_no_partials(&vault_root);
}

#[test]
fn undo_then_filing_the_same_paper_again_works() {
    let temp = temp_dir("ligpit-undo-refile");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 20);
    let before_suggestion =
        serde_json::to_value(state.suggest_file(id).expect("suggest")).expect("suggestion JSON");

    for round in 0..4u8 {
        let shelf = if round % 2 == 0 { "Receipts" } else { "Bills" };
        let date = if round % 2 == 0 {
            "2026-03-14"
        } else {
            "2025-02-03"
        };
        let filed = file_into(&state, id, shelf, date, "Acme", "Hammer");
        assert!(filed.file.path.starts_with(&format!("{shelf}/")));
        let undone = state.undo_filing(id).expect("undo right after filing");
        assert_eq!(undone.restored_name, "original");
        assert_eq!(undone.file.id, id);
        assert_eq!(undone.file.path, original_rel);
        assert_eq!(undone.file.shelf, None);
        assert_eq!(undone.file.store, None);
        assert!(metadata::read_metadata(&vault_root, &sha)
            .expect("metadata read")
            .is_none());
        assert_eq!(
            serde_json::to_value(state.suggest_file(id).expect("suggest")).expect("JSON"),
            before_suggestion
        );
        assert_eq!(state.search("WINDOW").expect("search").len(), 1);
    }
    assert_no_partials(&vault_root);
    assert!(vault_path(&vault_root, "Receipts").is_dir());
    assert!(vault_path(&vault_root, "Bills").is_dir());
    assert!(!vault_path(&vault_root, "Receipts/2026").exists());
    assert!(!vault_path(&vault_root, "Bills/2025").exists());
}

#[test]
fn undo_year_folder_rules_keep_preexisting_folders_and_never_remove_drawers() {
    let temp = temp_dir("ligpit-undo-folders");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let preexisting = vault_path(&vault_root, "Receipts/2025");
    fs::create_dir_all(&preexisting).expect("pre-existing year folder");
    let (id_pre, _, _) = import_ready(&state, temp.path(), "pre.png", 21);
    file_into(&state, id_pre, "Receipts", "2025-05-01", "Acme", "One");
    assert!(preexisting.is_dir());
    state
        .undo_filing(id_pre)
        .expect("undo into preexisting year");
    assert!(
        preexisting.is_dir(),
        "a year folder that existed before filing must stay"
    );
    assert_eq!(entry_names(&preexisting), Vec::<String>::new());

    let shared = vault_path(&vault_root, "Receipts/2026");
    let (id_a, _, _) = import_ready(&state, temp.path(), "a.png", 22);
    let (id_b, _, _) = import_ready(&state, temp.path(), "b.png", 23);
    file_into(&state, id_a, "Receipts", "2026-01-01", "Acme", "A");
    file_into(&state, id_b, "Receipts", "2026-01-02", "Acme", "B");
    assert!(shared.is_dir());
    state.undo_filing(id_b).expect("undo second in shared year");
    assert!(shared.is_dir(), "the year folder is not empty yet");
    state.undo_filing(id_a).expect("undo last in shared year");
    assert!(
        !shared.exists(),
        "a year folder created by this session is removed once empty"
    );

    let drawer = vault_path(&vault_root, "Important");
    fs::remove_dir_all(&drawer).expect("remove drawer before filing");
    let (id_drawer, _, _) = import_ready(&state, temp.path(), "important.png", 24);
    let filed = file_into(&state, id_drawer, "Important", "2027-01-01", "Acme", "Keep");
    assert!(filed.file.path.starts_with("Important/2027/"));
    assert!(drawer.is_dir());
    state
        .undo_filing(id_drawer)
        .expect("undo from created drawer");
    assert!(!vault_path(&vault_root, "Important/2027").exists());
    assert!(drawer.is_dir(), "undo must never remove the drawer folder");
    assert_eq!(entry_names(&drawer), Vec::<String>::new());
    assert_no_partials(&vault_root);
}

#[test]
fn twenty_filings_undo_in_shuffled_order_while_others_are_filed() {
    let temp = temp_dir("ligpit-undo-concurrent");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = Arc::new(AppState::new(&app_data, engine()));
    choose_vault(&state, &vault_root);

    let mut filed_ids = Vec::new();
    let mut original_bytes = Vec::new();
    for index in 0..20u8 {
        let name = format!("batch-{index:02}.png");
        let (id, rel, _) = import_ready(&state, temp.path(), &name, 40 + index);
        assert_eq!(rel, format!("Inbox/{name}"));
        let filed = state
            .file_file(
                id,
                FileEdits {
                    shelf: Some("Receipts".to_string()),
                    date: Some("2026-03-14".to_string()),
                    store: Some("Acme".to_string()),
                    item: Some(format!("Item {index}")),
                    filename: Some(format!("undo-{index:02}.png")),
                    ..FileEdits::default()
                },
            )
            .expect("file batch item");
        assert!(filed.file.path.starts_with("Receipts/2026/"));
        filed_ids.push(id);
        original_bytes.push(synthetic_png(40 + index));
    }
    let mut extra_ids = Vec::new();
    for index in 0..10u8 {
        let name = format!("extra-{index:02}.png");
        let (id, rel, _) = import_ready(&state, temp.path(), &name, 80 + index);
        assert_eq!(rel, format!("Inbox/{name}"));
        extra_ids.push(id);
    }

    let mut order: Vec<usize> = (0..20).collect();
    let mut seed = 0x1234_5678u32;
    for index in (1..order.len()).rev() {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let pick = (seed as usize) % (index + 1);
        order.swap(index, pick);
    }
    let undo_queue = Arc::new(Mutex::new(VecDeque::from(
        order
            .iter()
            .map(|&position| (filed_ids[position], position))
            .collect::<Vec<_>>(),
    )));
    let mut extra_items: Vec<(i64, String)> = extra_ids
        .iter()
        .enumerate()
        .map(|(index, &id)| (id, format!("extra-{index:02}.png")))
        .collect();
    extra_items.reverse();
    let file_queue = Arc::new(Mutex::new(VecDeque::from(extra_items)));

    const UNDO_WORKERS: usize = 4;
    const FILE_WORKERS: usize = 3;
    let barrier = Arc::new(Barrier::new(UNDO_WORKERS + FILE_WORKERS));
    let undo_results = Arc::new(Mutex::new(Vec::new()));
    let file_results = Arc::new(Mutex::new(Vec::new()));
    let mut handles = Vec::new();
    for _ in 0..UNDO_WORKERS {
        let state = Arc::clone(&state);
        let barrier = Arc::clone(&barrier);
        let queue = Arc::clone(&undo_queue);
        let results = Arc::clone(&undo_results);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            loop {
                let next = queue.lock().expect("undo queue").pop_front();
                let Some((id, position)) = next else {
                    break;
                };
                let result = state.undo_filing(id);
                results
                    .lock()
                    .expect("undo results")
                    .push((id, position, result));
            }
        }));
    }
    for _ in 0..FILE_WORKERS {
        let state = Arc::clone(&state);
        let barrier = Arc::clone(&barrier);
        let queue = Arc::clone(&file_queue);
        let results = Arc::clone(&file_results);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            loop {
                let next = queue.lock().expect("file queue").pop_front();
                let Some((id, filename)) = next else {
                    break;
                };
                let result = state.file_file(
                    id,
                    FileEdits {
                        shelf: Some("Receipts".to_string()),
                        date: Some("2026-03-14".to_string()),
                        store: Some("Acme".to_string()),
                        item: Some("Extra".to_string()),
                        filename: Some(filename),
                        ..FileEdits::default()
                    },
                );
                results.lock().expect("file results").push(result);
            }
        }));
    }
    for handle in handles {
        handle.join().expect("worker join");
    }

    let undo_results = undo_results.lock().expect("undo results").clone();
    assert_eq!(undo_results.len(), 20);
    for (id, position, result) in &undo_results {
        let undone = result
            .as_ref()
            .unwrap_or_else(|error| panic!("undo for item {position} failed: {error:?}"));
        assert_eq!(undone.restored_name, "original");
        assert_eq!(undone.file.id, *id);
        assert_eq!(undone.file.path, format!("Inbox/batch-{position:02}.png"));
    }
    let file_results = file_results.lock().expect("file results").clone();
    assert_eq!(file_results.len(), 10);
    for result in &file_results {
        let filed = result.as_ref().expect("concurrent filing succeeds");
        assert!(filed.file.path.starts_with("Receipts/2026/extra-"));
    }

    for (position, &id) in filed_ids.iter().enumerate() {
        let name = format!("batch-{position:02}.png");
        let rel = format!("Inbox/{name}");
        assert_eq!(
            read_file(&vault_path(&vault_root, &rel)),
            original_bytes[position]
        );
        assert!(!vault_path(
            &vault_root,
            &format!("Receipts/2026/undo-{position:02}.png")
        )
        .exists());
        let row = state.get_file(id).expect("undone row");
        assert_eq!(row.path, rel);
        assert_eq!(row.shelf, None);
        assert!(metadata::read_metadata(
            &vault_root,
            &fsops::sha256_file(&vault_path(&vault_root, &rel)).expect("hash")
        )
        .expect("metadata read")
        .is_none());
    }
    let mut extra_titles = HashSet::new();
    for (index, &id) in extra_ids.iter().enumerate() {
        let filename = format!("extra-{index:02}.png");
        let rel = format!("Receipts/2026/{filename}");
        assert!(vault_path(&vault_root, &rel).is_file());
        assert_eq!(state.get_file(id).expect("extra row").path, rel);
        extra_titles.insert(filename);
    }
    assert!(vault_path(&vault_root, "Receipts/2026").is_dir());
    let summary = shelf_row(&state, "Receipts");
    assert_eq!(summary.count, 10);
    assert!(summary
        .last_filed_title
        .as_deref()
        .is_some_and(|title| extra_titles.contains(title)));
    assert_eq!(state.list_inbox().expect("inbox").len(), 20);
    assert_eq!(state.list_shelf("Receipts").expect("shelf").len(), 10);
    assert_eq!(state.search("WINDOW").expect("search").len(), 30);
    assert_no_partials(&vault_root);
}

fn age_file(path: &Path, age: Duration) {
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("file should open for times");
    let when = SystemTime::now()
        .checked_sub(age)
        .expect("age should be representable");
    file.set_times(fs::FileTimes::new().set_modified(when))
        .expect("file times should be set");
}

fn finished_child_pid() -> u32 {
    #[cfg(windows)]
    let mut child = std::process::Command::new("cmd")
        .args(["/C", "exit", "0"])
        .spawn()
        .expect("cmd should start");
    #[cfg(not(windows))]
    let mut child = std::process::Command::new("sh")
        .args(["-c", "exit 0"])
        .spawn()
        .expect("sh should start");
    let pid = child.id();
    let status = child.wait().expect("child should finish");
    assert!(status.success(), "helper child should exit cleanly");
    pid
}

#[test]
fn vault_open_removes_old_own_work_files_and_keeps_everything_else() {
    let temp = temp_dir("ligpit-clean-work-files");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    vault::create_vault(&vault_root).expect("vault layout");

    let old = Duration::from_secs(2 * 24 * 60 * 60);
    let dead_pid = finished_child_pid();
    let live_pid = std::process::id();

    let old_metadata_temp = vault_root
        .join(".ligpit")
        .join("metadata")
        .join(".ligpit-tmp-deadbeef");
    write_file(&old_metadata_temp, b"half metadata");
    age_file(&old_metadata_temp, old);

    let old_ocr_temp = vault_root
        .join(".ligpit")
        .join("ocr")
        .join(format!(".ligpit-tmp-{dead_pid}-deadbeef"));
    write_file(&old_ocr_temp, b"half ocr");
    age_file(&old_ocr_temp, old);

    let old_inspect = vault_root.join(".ligpit-inspect-deadbeef");
    write_file(&old_inspect, b"probe");
    age_file(&old_inspect, old);

    let old_duplicate_partial = vault_root
        .join("Inbox")
        .join(format!(".copy.png.ligpit-partial-{dead_pid}-deadbeef"));
    let duplicate_bytes = synthetic_png(61);
    write_file(&vault_root.join("Inbox").join("keep.png"), &duplicate_bytes);
    write_file(&old_duplicate_partial, &duplicate_bytes);
    age_file(&old_duplicate_partial, old);

    let fresh_partial = vault_root
        .join("Inbox")
        .join(".fresh.png.ligpit-partial-deadbeef");
    write_file(&fresh_partial, b"still being written");

    let live_temp = vault_root
        .join(".ligpit")
        .join(format!(".ligpit-tmp-{live_pid}-deadbeef"));
    write_file(&live_temp, b"writer still running");
    age_file(&live_temp, old);

    let live_partial = vault_root
        .join("Inbox")
        .join(format!(".busy.png.ligpit-partial-{live_pid}-deadbeef"));
    write_file(&live_partial, b"writer still running");
    age_file(&live_partial, old);

    let person_file = vault_root
        .join("Inbox")
        .join(".notes.txt.ligpit-partial-not-a-hex");
    write_file(&person_file, b"person made this");
    age_file(&person_file, old);

    let person_temp = vault_root.join(".ligpit").join(".ligpit-tmp-notes");
    write_file(&person_temp, b"person made this too");
    age_file(&person_temp, old);

    #[cfg(unix)]
    let linked_target = temp.path().join("person-target.txt");
    #[cfg(unix)]
    {
        write_file(&linked_target, b"person bytes");
        let link = vault_root.join(".ligpit-tmp-cafebabe");
        common::make_file_symlink(&linked_target, &link).expect("symlink fixture");
    }

    state
        .vault_use_existing(&vault_root)
        .expect("vault should open");

    assert!(!old_metadata_temp.exists(), "old metadata temp is removed");
    assert!(!old_ocr_temp.exists(), "old OCR temp is removed");
    assert!(!old_inspect.exists(), "old probe file is removed");
    assert!(
        !old_duplicate_partial.exists(),
        "old duplicate partial is removed"
    );
    assert_eq!(
        read_file(&vault_root.join("Inbox").join("keep.png")),
        duplicate_bytes,
        "the real copy stays"
    );
    assert!(fresh_partial.exists(), "a fresh partial is left alone");
    assert!(live_temp.exists(), "a temp with a running writer stays");
    assert!(
        live_partial.exists(),
        "a partial with a running writer stays"
    );
    assert!(person_file.exists(), "a person's file is left alone");
    assert!(person_temp.exists(), "a person's hidden file is left alone");
    #[cfg(unix)]
    {
        assert!(
            fs::symlink_metadata(vault_root.join(".ligpit-tmp-cafebabe")).is_ok(),
            "the link itself is left alone"
        );
        assert_eq!(read_file(&linked_target), b"person bytes");
    }
}

#[test]
fn vault_open_rescues_a_unique_partial_paper_to_inbox() {
    let temp = temp_dir("ligpit-rescue-partial");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    vault::create_vault(&vault_root).expect("vault layout");
    let old = Duration::from_secs(2 * 24 * 60 * 60);
    let dead_pid = finished_child_pid();
    let unique_bytes = synthetic_png(91);

    let filed_dir = vault_path(&vault_root, "Receipts/2026");
    fs::create_dir_all(&filed_dir).expect("year dir");
    let partial = filed_dir.join(format!(".saved.png.ligpit-partial-{dead_pid}-deadbeef"));
    write_file(&partial, &unique_bytes);
    age_file(&partial, old);

    let empty_partial = vault_root
        .join("Inbox")
        .join(format!(".empty.png.ligpit-partial-{dead_pid}-deadbeef"));
    write_file(&empty_partial, b"");
    age_file(&empty_partial, old);

    state
        .vault_use_existing(&vault_root)
        .expect("vault should open");

    assert!(
        !partial.exists(),
        "the rescued partial leaves its old place"
    );
    let rescued = vault_root.join("Inbox").join("saved.png");
    assert_eq!(read_file(&rescued), unique_bytes);
    assert!(!empty_partial.exists(), "an empty partial is removed");
    let inbox = state.list_inbox().expect("inbox list");
    assert!(
        inbox.iter().any(|file| file.path == "Inbox/saved.png"),
        "the rescued paper is indexed: {inbox:?}"
    );
    assert_no_partials(&vault_root);
}
#[test]
fn rescued_half_copied_paper_is_damaged_and_does_not_stop_other_readings() {
    let temp = temp_dir("ligpit-rescue-damaged");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    vault::create_vault(&vault_root).expect("vault layout");
    let old = Duration::from_secs(2 * 24 * 60 * 60);
    let dead_pid = finished_child_pid();

    let year_dir = vault_path(&vault_root, "Receipts/2026");
    fs::create_dir_all(&year_dir).expect("year dir");
    let half_paper = b"\x89PNG\r\n\x1a\ncut off half copy".to_vec();
    let partial = year_dir.join(format!(".broken.png.ligpit-partial-{dead_pid}-deadbeef"));
    write_file(&partial, &half_paper);
    age_file(&partial, old);

    let good_bytes = synthetic_png(93);
    let good_path = vault_root.join("Inbox").join("good.png");
    write_file(&good_path, &good_bytes);

    state
        .vault_use_existing(&vault_root)
        .expect("vault should open");
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "both the rescued damaged paper and the good paper should finish"
    );
    assert!(!partial.exists());
    let rescued = vault_root.join("Inbox").join("broken.png");
    assert_eq!(
        read_file(&rescued),
        half_paper,
        "the only copy is never lost, even when it is damaged"
    );
    let inbox = state.list_inbox().expect("inbox");
    let broken = inbox
        .iter()
        .find(|file| file.path == "Inbox/broken.png")
        .expect("damaged rescued paper is indexed");
    assert_eq!(
        broken.ocr_state,
        ligpit_lib::commands::OcrState::Failed,
        "a half-copied paper shows as damaged"
    );
    assert_eq!(
        broken.ocr_detail.as_deref(),
        Some("This file couldn't be read.")
    );
    let good = inbox
        .iter()
        .find(|file| file.path == "Inbox/good.png")
        .expect("good paper is indexed");
    assert_eq!(good.ocr_state, ligpit_lib::commands::OcrState::Done);
    assert_eq!(state.search("WINDOW").expect("search").len(), 1);
}

#[test]
fn undo_removes_created_year_folders_with_lone_os_clutter() {
    let temp = temp_dir("ligpit-year-clutter-undo");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);

    let (id_ds, _, _) = import_ready(&state, temp.path(), "ds.png", 71);
    file_into(&state, id_ds, "Receipts", "2026-01-02", "Acme", "Ds");
    let ds_folder = vault_path(&vault_root, "Receipts/2026");
    let ds_store = ds_folder.join(".DS_Store");
    write_file(&ds_store, b"os clutter");
    state.undo_filing(id_ds).expect("undo with .DS_Store");
    assert!(!ds_folder.exists(), "the created year folder is removed");
    assert!(!ds_store.exists(), "the lone .DS_Store is deleted with it");

    let (id_thumbs, _, _) = import_ready(&state, temp.path(), "thumbs.png", 72);
    file_into(&state, id_thumbs, "Bills", "2025-02-03", "Acme", "Thumbs");
    let thumbs_folder = vault_path(&vault_root, "Bills/2025");
    let thumbs_db = thumbs_folder.join("Thumbs.db");
    write_file(&thumbs_db, b"os clutter");
    state.undo_filing(id_thumbs).expect("undo with Thumbs.db");
    assert!(
        !thumbs_folder.exists(),
        "the created year folder is removed"
    );
    assert!(!thumbs_db.exists(), "the lone Thumbs.db is deleted with it");

    let preexisting = vault_path(&vault_root, "Warranties/2024");
    fs::create_dir_all(&preexisting).expect("person made year folder");
    let person_clutter = preexisting.join(".DS_Store");
    write_file(&person_clutter, b"person clutter");
    let (id_person, _, _) = import_ready(&state, temp.path(), "person.png", 73);
    file_into(
        &state,
        id_person,
        "Warranties",
        "2024-03-04",
        "Acme",
        "Person",
    );
    state
        .undo_filing(id_person)
        .expect("undo into person folder");
    assert!(
        preexisting.is_dir(),
        "a person made folder is never removed"
    );
    assert_eq!(read_file(&person_clutter), b"person clutter");
    let with_file = vault_path(&vault_root, "Warranties/2024");
    write_file(&with_file.join("kept.txt"), b"not empty");
    assert!(with_file.is_dir());
}

#[test]
fn move_removes_an_empty_created_source_year_folder() {
    let temp = temp_dir("ligpit-year-move");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, _, _) = import_ready(&state, temp.path(), "moved.png", 74);
    let filed = file_into(&state, id, "Receipts", "2026-04-05", "Acme", "Moved");
    let old_folder = vault_path(&vault_root, "Receipts/2026");
    assert!(old_folder.is_dir());
    let clutter = old_folder.join("Thumbs.db");
    write_file(&clutter, b"os clutter");

    let moved = state
        .move_file(id, "Bills", Some("2025-06-07"))
        .expect("move to another year");
    assert!(moved.file.path.starts_with("Bills/2025/"));
    assert!(
        !old_folder.exists(),
        "the emptied year folder Ligpit made is removed"
    );
    assert!(!clutter.exists(), "its lone Thumbs.db is deleted");
    let new_folder = vault_path(&vault_root, "Bills/2025");
    assert!(new_folder.is_dir());

    let undone = state.undo_filing(id).expect("undo the move");
    assert_eq!(undone.file.path, filed.file.path);
    assert!(old_folder.is_dir(), "undo recreates the source year folder");
    assert!(
        !new_folder.exists(),
        "undo removes the empty created destination year folder"
    );
}

#[test]
fn restart_cleans_only_empty_year_folders_ligpit_made_and_keeps_tracking_them() {
    let temp = temp_dir("ligpit-year-restart");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (gone_id, _, _) = import_ready(&state, temp.path(), "gone.png", 75);
    let gone_filed = file_into(&state, gone_id, "Receipts", "2025-01-02", "Acme", "Gone");
    let gone_rel = gone_filed.file.path.clone();
    let (kept_id, _, _) = import_ready(&state, temp.path(), "kept.png", 76);
    file_into(&state, kept_id, "Bills", "2026-02-03", "Acme", "Kept");
    let person_folder = vault_path(&vault_root, "Important/2020");
    fs::create_dir_all(&person_folder).expect("person year folder");
    write_file(&person_folder.join(".DS_Store"), b"person clutter");
    drop(state);

    let gone_folder = vault_path(&vault_root, "Receipts/2025");
    fs::remove_file(vault_path(&vault_root, &gone_rel)).expect("simulate paper gone after crash");
    write_file(&gone_folder.join(".DS_Store"), b"left behind");

    let restarted = AppState::new(&app_data, engine());
    assert!(
        !gone_folder.exists(),
        "restart removes the empty year folder Ligpit made"
    );
    assert!(
        person_folder.is_dir(),
        "restart keeps a person made year folder"
    );
    assert_eq!(
        read_file(&person_folder.join(".DS_Store")),
        b"person clutter"
    );
    let bills_folder = vault_path(&vault_root, "Bills/2026");
    assert!(
        bills_folder.is_dir(),
        "a non-empty created year folder stays"
    );

    restarted
        .move_file(kept_id, "Medical", Some("2030-03-04"))
        .expect("move after restart");
    assert!(
        !bills_folder.exists(),
        "a created year folder tracked before restart is removed when a later move empties it"
    );
    let medical_folder = vault_path(&vault_root, "Medical/2030");
    assert!(medical_folder.is_dir());
    drop(restarted);

    let restarted_again = AppState::new(&app_data, engine());
    let moved_rel = restarted_again
        .get_file(kept_id)
        .expect("row after restart")
        .path;
    drop(restarted_again);
    fs::remove_file(vault_path(&vault_root, &moved_rel)).expect("remove paper before last restart");
    let final_state = AppState::new(&app_data, engine());
    assert!(
        !medical_folder.exists(),
        "a year folder made after the first restart is cleaned later"
    );
    let _ = final_state.vault_status();
}

#[test]
#[cfg(debug_assertions)]
fn filing_after_direct_rename_failure_puts_the_paper_back_or_keeps_its_details() {
    use ligpit_lib::fsops::testing::{self as fsops_testing, FaultPoint};

    // First: the move can be put back, so the paper is in the Inbox again.
    let temp = temp_dir("ligpit-file-direct-rename-back");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 71);
    let bytes = synthetic_png(71);
    let mut failed_after_rename = false;
    fsops_testing::set_fault(move |point| {
        if point == FaultPoint::AfterDirectPublish && !failed_after_rename {
            failed_after_rename = true;
            return Some(std::io::Error::other("injected post-rename check failure"));
        }
        None
    });
    let error = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme".to_string()),
                item: Some("Hammer".to_string()),
                filename: Some("photo.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("the post-rename check fails");
    fsops_testing::clear();
    assert_eq!(error.code, "moveFailed");
    assert_eq!(
        error.message,
        "This file couldn't be moved and is still in Inbox."
    );
    assert_eq!(read_file(&vault_path(&vault_root, &original_rel)), bytes);
    assert!(!vault_path(&vault_root, "Receipts/2026/photo.png").exists());
    assert!(!vault_path(&vault_root, "Receipts/2026").exists());
    assert!(metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .is_none());
    let row = state.get_file(id).expect("row");
    assert_eq!(row.path, original_rel);
    assert_eq!(row.shelf, None);
    drop(state);

    // Second: if putting it back also fails, the paper and its typed details stay together.
    let temp = temp_dir("ligpit-file-direct-rename-kept");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 72);
    let bytes = synthetic_png(72);
    let mut failed_after_rename = false;
    let mut failed_move_back = false;
    fsops_testing::set_fault(move |point| {
        if point == FaultPoint::AfterDirectPublish && !failed_after_rename {
            failed_after_rename = true;
            return Some(std::io::Error::other("injected post-rename check failure"));
        }
        if point == FaultPoint::BeforePublish && failed_after_rename && !failed_move_back {
            failed_move_back = true;
            return Some(std::io::Error::other("injected move-back failure"));
        }
        None
    });
    let error = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme".to_string()),
                item: Some("Hammer".to_string()),
                filename: Some("photo.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("both checks fail");
    fsops_testing::clear();
    assert_eq!(error.code, "moveFailed");
    assert!(
        !error.message.contains("still in Inbox"),
        "message must not claim the paper is in the Inbox: {}",
        error.message
    );
    let filed_rel = "Receipts/2026/photo.png";
    assert_eq!(read_file(&vault_path(&vault_root, filed_rel)), bytes);
    assert!(!vault_path(&vault_root, &original_rel).exists());
    let stored = metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .expect("details survive at the published path");
    assert_eq!(stored.last_known_rel_path, filed_rel);
    assert_eq!(stored.store.as_deref(), Some("Acme"));
    assert_eq!(stored.item.as_deref(), Some("Hammer"));
    assert_eq!(stored.date.as_deref(), Some("2026-03-14"));
    drop(state);

    let restarted = AppState::new(&app_data, engine());
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    let shelf = restarted.list_shelf("Receipts").expect("receipts shelf");
    let row = shelf
        .iter()
        .find(|file| file.id == id)
        .expect("paper is in Receipts");
    assert_eq!(row.path, filed_rel);
    assert_eq!(row.store.as_deref(), Some("Acme"));
    assert_eq!(row.item.as_deref(), Some("Hammer"));
    assert_eq!(row.date.as_deref(), Some("2026-03-14"));
    assert!(restarted.list_inbox().expect("inbox").is_empty());
    assert_eq!(restarted.search("WINDOW").expect("search").len(), 1);
}

#[test]
fn import_checks_the_bytes_on_disk_before_calling_a_filed_paper_a_duplicate() {
    let temp = temp_dir("ligpit-import-changed-filed-copy");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let source = temp.path().join("photo.png");
    let bytes = synthetic_png(73);
    write_file(&source, &bytes);
    let first = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("first import");
    assert_eq!(first[0].status, ligpit_lib::intake::ImportStatus::Imported);
    let id = first[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let filed = file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    let filed_path = vault_path(&vault_root, &filed.file.path);

    let still_same = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("duplicate import");
    assert_eq!(
        still_same[0].status,
        ligpit_lib::intake::ImportStatus::Duplicate
    );

    let mut changed = bytes.clone();
    let last = changed.len() - 1;
    changed[last] ^= 0x55;
    write_file(&filed_path, &changed);
    let after_change = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import after the filed copy changed");
    assert_eq!(
        after_change[0].status,
        ligpit_lib::intake::ImportStatus::Imported,
        "a saved copy whose bytes changed is not a duplicate: {after_change:?}"
    );
    assert_eq!(
        after_change[0].sha256.as_deref(),
        Some(first[0].sha256.as_deref().expect("sha"))
    );
    assert_eq!(read_file(&filed_path), changed);
}

#[test]
fn edited_paper_keeps_its_details_and_rename_when_an_unrelated_folder_sits_at_the_root() {
    let temp = temp_dir("ligpit-edit-unrelated-root");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, _, _) = import_ready(&state, temp.path(), "photo.png", 80);
    let filed = file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    let filed_rel = filed.file.path.clone();
    let old_hash = fsops::sha256_file(&vault_path(&vault_root, &filed_rel)).expect("old hash");
    write_file(&vault_path(&vault_root, &filed_rel), &synthetic_png(81));
    let new_hash = fsops::sha256_file(&vault_path(&vault_root, &filed_rel)).expect("new hash");
    assert_ne!(old_hash, new_hash);
    write_file(
        &vault_path(&vault_root, "Taxes/notes.txt"),
        b"unrelated notes",
    );
    drop(state);

    let restarted = AppState::new(&app_data, engine());
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    let row = restarted.get_file(id).expect("row after edit");
    assert_eq!(row.path, filed_rel);
    assert_eq!(row.store.as_deref(), Some("Acme"));
    assert_eq!(row.item.as_deref(), Some("Hammer"));
    assert_eq!(row.date.as_deref(), Some("2026-03-14"));
    let stored = metadata::read_metadata(&vault_root, &new_hash)
        .expect("metadata read")
        .expect("details moved to the edited paper");
    assert_eq!(stored.last_known_rel_path, filed_rel);
    assert_eq!(stored.store.as_deref(), Some("Acme"));

    let renamed = restarted
        .rename_file(id, "renamed.png")
        .expect("rename keeps the details");
    assert!(renamed.file.path.ends_with("/renamed.png"));
    assert_eq!(renamed.file.store.as_deref(), Some("Acme"));
    assert_eq!(renamed.file.item.as_deref(), Some("Hammer"));
    assert_eq!(renamed.file.date.as_deref(), Some("2026-03-14"));
    let renamed_rel = renamed.file.path.clone();
    drop(restarted);

    let again = AppState::new(&app_data, engine());
    assert_eq!(again.vault_status().state, VaultState::Ready);
    let row = again.get_file(id).expect("row after rename");
    assert_eq!(row.path, renamed_rel);
    assert_eq!(row.store.as_deref(), Some("Acme"));
    assert_eq!(row.item.as_deref(), Some("Hammer"));
    assert_eq!(row.date.as_deref(), Some("2026-03-14"));
}

#[test]
fn rename_waits_when_details_matching_is_still_put_off() {
    let temp = temp_dir("ligpit-edit-deferred-move");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, _, _) = import_ready(&state, temp.path(), "photo.png", 82);
    let filed = file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    let filed_rel = filed.file.path.clone();
    let new_bytes = synthetic_png(83);
    write_file(&vault_path(&vault_root, &filed_rel), &new_bytes);
    let blocker = vault_path(&vault_root, "Inbox/blocked.png");
    write_file(&blocker, &synthetic_png(84));
    drop(state);

    vault::testing::fail_hash_for(&blocker, std::io::ErrorKind::PermissionDenied);
    let waiting = AppState::new(&app_data, engine());
    vault::testing::clear();
    assert_eq!(waiting.vault_status().state, VaultState::Ready);
    assert_eq!(waiting.get_file(id).expect("row").store, None);
    let error = waiting
        .rename_file(id, "renamed.png")
        .expect_err("rename waits for details matching");
    assert_eq!(error.code, "detailsWaiting");
    assert_eq!(read_file(&vault_path(&vault_root, &filed_rel)), new_bytes);
    assert!(!vault_path(&vault_root, "Receipts/2026/renamed.png").exists());
    drop(waiting);

    let ready = AppState::new(&app_data, engine());
    assert_eq!(ready.vault_status().state, VaultState::Ready);
    let row = ready.get_file(id).expect("row");
    assert_eq!(row.store.as_deref(), Some("Acme"));
    assert_eq!(row.item.as_deref(), Some("Hammer"));
    let renamed = ready
        .rename_file(id, "renamed.png")
        .expect("rename once matching is complete");
    assert_eq!(renamed.file.store.as_deref(), Some("Acme"));
    assert_eq!(renamed.file.item.as_deref(), Some("Hammer"));
}

#[test]
fn undo_of_filing_keeps_a_page_turn_made_after_filing() {
    let temp = temp_dir("ligpit-undo-keeps-turn");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 85);
    file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    let turned = state.rotate_file(id, true).expect("turn after filing");
    assert_eq!(turned.rotated_deg, 90);
    let undone = state.undo_filing(id).expect("undo after turn");
    assert_eq!(undone.file.path, original_rel);
    assert_eq!(undone.file.rotated_deg, 90);
    let kept = metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .expect("a record with the rotation stays");
    assert_eq!(kept.rotation_deg(), 90);
    assert_eq!(kept.store, None);
    assert_eq!(kept.item, None);
    assert_eq!(kept.date, None);
    drop(state);

    let restarted = AppState::new(&app_data, engine());
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    let row = restarted.get_file(id).expect("row after restart");
    assert_eq!(row.path, original_rel);
    assert_eq!(row.rotated_deg, 90);
    assert_eq!(row.store, None);
    assert_eq!(row.item, None);
    assert_eq!(row.date, None);
}

#[test]
fn undo_restores_details_when_the_saved_record_is_gone() {
    // A record that existed before filing stays the source of the details that Undo restores,
    // even if the saved record file was deleted or has not arrived on this computer yet.
    let temp = temp_dir("ligpit-undo-missing-record-old");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 86);
    let old_metadata = Metadata {
        version: 1,
        sha256: sha.clone(),
        last_known_rel_path: original_rel.clone(),
        store: Some("Old Store".to_string()),
        item: Some("Old Item".to_string()),
        date: Some("2025-12-31".to_string()),
        due_date: Some("2026-01-15".to_string()),
        reminder_note: Some("Old note".to_string()),
        state: "pending".to_string(),
        snoozed_until: Some("2026-01-10".to_string()),
        filed_at_us: None,
        rotated_deg: None,
        extra: Default::default(),
    };
    metadata::write_metadata(&vault_root, &old_metadata).expect("seed metadata");
    drop(state);
    let state = AppState::new(&app_data, engine());
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Bills".to_string()),
                date: Some("2026-06-01".to_string()),
                store: Some("New Store".to_string()),
                item: Some("New Item".to_string()),
                due_date: Some(String::new()),
                reminder_note: Some("New note".to_string()),
                filename: Some("filed.png".to_string()),
                total_minor: None,
                currency: None,
                money_direction: None,
            },
        )
        .expect("file with edits");
    let record_path = vault_root
        .join(".ligpit")
        .join("metadata")
        .join(format!("{sha}.json"));
    assert!(
        record_path.is_file(),
        "the filing writes the record before undo"
    );
    fs::remove_file(&record_path).expect("record file goes missing");

    let undone = state.undo_filing(id).expect("undo with the record gone");
    assert_eq!(undone.file.path, original_rel);
    assert_eq!(undone.file.store.as_deref(), Some("Old Store"));
    assert_eq!(undone.file.item.as_deref(), Some("Old Item"));
    assert_eq!(undone.file.date.as_deref(), Some("2025-12-31"));
    assert_eq!(undone.file.due_date.as_deref(), Some("2026-01-15"));
    assert_eq!(undone.file.reminder_note.as_deref(), Some("Old note"));
    assert_eq!(undone.file.state.as_deref(), Some("pending"));
    assert_eq!(undone.file.snoozed_until.as_deref(), Some("2026-01-10"));
    assert_eq!(
        metadata::read_metadata(&vault_root, &sha)
            .expect("metadata read")
            .expect("undo writes the old details back"),
        old_metadata
    );
    drop(state);

    let restarted = AppState::new(&app_data, engine());
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    let row = restarted.get_file(id).expect("row after restart");
    assert_eq!(row.path, original_rel);
    assert_eq!(row.store.as_deref(), Some("Old Store"));
    assert_eq!(row.item.as_deref(), Some("Old Item"));
    assert_eq!(row.date.as_deref(), Some("2025-12-31"));

    // With no earlier details, Undo leaves no details behind and no record file at all.
    let temp = temp_dir("ligpit-undo-missing-record-new");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 87);
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme".to_string()),
                item: Some("Hammer".to_string()),
                filename: Some("filed.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file typed details");
    let record_path = vault_root
        .join(".ligpit")
        .join("metadata")
        .join(format!("{sha}.json"));
    fs::remove_file(&record_path).expect("record file goes missing");
    let undone = state.undo_filing(id).expect("undo with the record gone");
    assert_eq!(undone.file.path, original_rel);
    assert_eq!(undone.file.store, None);
    assert_eq!(undone.file.item, None);
    assert_eq!(undone.file.date, None);
    assert!(
        metadata::read_metadata(&vault_root, &sha)
            .expect("metadata read")
            .is_none(),
        "no empty record when there were no earlier details"
    );
}

#[test]
fn undo_keeps_a_details_change_made_elsewhere_since_filing() {
    let temp = temp_dir("ligpit-undo-keeps-other-change");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 86);
    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme".to_string()),
                item: Some("Hammer".to_string()),
                filename: Some("receipt.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file paper");
    let filed_rel = filed.file.path.clone();
    let mut from_elsewhere = metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .expect("filed record");
    from_elsewhere.date = Some("2026-03-20".to_string());
    from_elsewhere.store = Some("Changed Shop".to_string());
    metadata::write_metadata(&vault_root, &from_elsewhere).expect("another computer's change");

    let result = state.undo_filing(id);
    let edited = metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .expect("the changed record is kept");
    assert_eq!(edited.date.as_deref(), Some("2026-03-20"));
    assert_eq!(edited.store.as_deref(), Some("Changed Shop"));
    match result {
        Ok(undone) => {
            assert_eq!(undone.file.path, original_rel);
            assert_eq!(undone.file.date.as_deref(), Some("2026-03-20"));
            assert_eq!(undone.file.store.as_deref(), Some("Changed Shop"));
            assert!(!vault_path(&vault_root, &filed_rel).exists());
        }
        Err(error) => {
            assert_eq!(error.code, "undoUnavailable");
            assert!(vault_path(&vault_root, &filed_rel).is_file());
            assert!(!vault_path(&vault_root, &original_rel).exists());
        }
    }
    drop(state);

    let restarted = AppState::new(&app_data, engine());
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    let row = restarted.get_file(id).expect("row after restart");
    assert_eq!(row.date.as_deref(), Some("2026-03-20"));
    assert_eq!(row.store.as_deref(), Some("Changed Shop"));
}

#[test]
fn damaged_files_page_is_set_aside_and_rebuilt_once() {
    let temp = temp_dir("ligpit-damaged-files-page");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, _, _) = import_ready(&state, temp.path(), "photo.png", 87);
    file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    drop(state);

    let index = db::index_path(&app_data);
    let (page_size, root_page): (i64, i64) = {
        let conn = rusqlite::Connection::open(&index).expect("inspect index");
        let page_size: i64 = conn
            .query_row("PRAGMA page_size", [], |row| row.get(0))
            .expect("page size");
        let root_page: i64 = conn
            .query_row(
                "SELECT rootpage FROM sqlite_master WHERE name = 'files'",
                [],
                |row| row.get(0),
            )
            .expect("files root page");
        (page_size, root_page)
    };
    assert!(page_size > 0 && root_page > 0);
    let mut bytes = fs::read(&index).expect("read index");
    let start = ((root_page - 1) * page_size) as usize;
    assert_eq!(bytes[start], 0x0d, "files root is a table leaf page");
    let old_cells = [bytes[start + 3], bytes[start + 4]];
    bytes[start + 3] = 0xff;
    bytes[start + 4] = 0xff;
    write_file(&index, &bytes);

    let raw = Db::open(&app_data).expect("open-time checks pass on the damaged page");
    let error = raw.files().expect_err("reading files later fails");
    assert!(
        format!("{error}").to_lowercase().contains("malformed")
            || format!("{error}").to_lowercase().contains("corrupt"),
        "unexpected error: {error}"
    );
    drop(raw);
    assert_eq!([bytes[start + 3], bytes[start + 4]], [0xff, 0xff]);
    let _ = old_cells;
    write_file(
        &PathBuf::from(format!("{}-wal", index.display())),
        b"damaged recovery wal bytes",
    );
    write_file(
        &PathBuf::from(format!("{}-shm", index.display())),
        b"damaged recovery shm bytes",
    );

    let restarted = AppState::new(&app_data, engine());
    let status = restarted.vault_status();
    assert_eq!(
        status.state,
        VaultState::Ready,
        "damaged index recovered: {status:?}"
    );
    let names = entry_names(&app_data);
    let set_aside = names
        .iter()
        .find(|name| {
            name.starts_with("index.sqlite3.corrupt")
                && !name.ends_with("-wal")
                && !name.ends_with("-shm")
        })
        .unwrap_or_else(|| panic!("damaged index is set aside: {names:?}"));
    for (suffix, old) in [
        ("-wal", b"damaged recovery wal bytes".as_slice()),
        ("-shm", b"damaged recovery shm bytes".as_slice()),
    ] {
        let live = PathBuf::from(format!("{}{suffix}", index.display()));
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
    let receipts = restarted
        .list_shelf("Receipts")
        .expect("receipts after rebuild");
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].id, id);
    assert_eq!(restarted.search("WINDOW").expect("search").len(), 1);
}

#[test]
fn startup_tells_the_window_about_a_conflict_copy_of_a_record() {
    let temp = temp_dir("ligpit-start-conflict-copy");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, _, sha) = import_ready(&state, temp.path(), "photo.png", 88);
    let filed = file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    assert_eq!(filed.file.store.as_deref(), Some("Acme"));
    drop(state);

    let canonical = metadata::read_metadata(&vault_root, &sha)
        .expect("read metadata")
        .expect("canonical record");
    let conflict_path =
        metadata::metadata_dir(&vault_root).join(format!("{sha} (conflicted copy).json"));
    let mut other = canonical.clone();
    other.store = Some("Other Shop".to_string());
    let conflict_bytes = serde_json::to_vec_pretty(&other).expect("conflict json");
    write_file(&conflict_path, &conflict_bytes);

    let restarted = AppState::new(&app_data, engine());
    let status = restarted.vault_status();
    assert_eq!(status.state, VaultState::Ready);
    let as_json = serde_json::to_value(&status)
        .expect("status json")
        .to_string();
    assert!(
        as_json.contains("(conflicted copy).json"),
        "the window must be told about the conflict copy through the startup report: {as_json}"
    );
    assert_eq!(read_file(&conflict_path), conflict_bytes);
    let row = restarted.get_file(id).expect("row after restart");
    assert_eq!(row.store.as_deref(), Some("Acme"));
    assert_eq!(row.item.as_deref(), Some("Hammer"));
    let receipts = restarted.list_shelf("Receipts").expect("receipts");
    assert_eq!(receipts.len(), 1);
}

#[test]
fn undo_with_a_damaged_record_moves_nothing() {
    let temp = temp_dir("ligpit-undo-damaged-record");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, sha) = import_ready(&state, temp.path(), "photo.png", 41);
    let filed = file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");
    write_file(
        &vault_root
            .join(".ligpit")
            .join("metadata")
            .join(format!("{sha}.json")),
        b"not json",
    );

    let error = state.undo_filing(id).expect_err("unreadable details");
    assert_eq!(error.code, "metadataFailed");
    assert!(vault_path(&vault_root, &filed.file.path).is_file());
    assert!(!vault_path(&vault_root, &original_rel).exists());
}

#[test]
fn undo_that_cannot_save_details_still_lists_the_paper_in_inbox() {
    let temp = temp_dir("ligpit-undo-details-after-move");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, original_rel, _) = import_ready(&state, temp.path(), "photo.png", 42);
    file_into(&state, id, "Receipts", "2026-03-14", "Acme", "Hammer");

    commands_testing::fail_next_post_move_metadata_write();
    let error = state.undo_filing(id).expect_err("details not saved");
    assert_eq!(error.code, "moveFailed");
    assert!(error.message.starts_with("This file moved back, but "));
    assert_eq!(state.get_file(id).expect("row").path, original_rel);
}

#[test]
fn filing_that_cannot_update_its_list_says_the_file_moved() {
    let temp = temp_dir("ligpit-file-list-after-move");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let (id, _, _) = import_ready(&state, temp.path(), "photo.png", 43);
    let filed_rel = "Receipts/2026/filed.png";

    commands_testing::fail_next_index_update();
    let error = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme".to_string()),
                item: Some("Hammer".to_string()),
                filename: Some("filed.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("list update fails");
    assert_eq!(error.code, "moveFailed");
    assert_eq!(
        error.message,
        "This file moved, but Ligpit couldn't update its list of your papers. Your files are safe in your folder."
    );
    assert!(vault_path(&vault_root, filed_rel).is_file());
}

#[cfg(debug_assertions)]
#[test]
fn shelf_summary_ignores_rows_with_unsafe_paths() {
    let temp = temp_dir("ligpit-shelf-summary-paths");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine());
    choose_vault(&state, &vault_root);
    let other = Db::open(&app_data).expect("second db handle");
    let mut valid = ligpit_lib::db::FileRow {
        id: 0,
        vault_rel_path: "Receipts/2025/valid.png".to_string(),
        sha256: "a".repeat(64),
        bytes: 10,
        mtime_ms: 1,
        ext: "png".to_string(),
        shelf: Some("Receipts".to_string()),
        year: Some(2025),
        date_text: Some("2025-01-02".to_string()),
        store_text: None,
        item_text: None,
        due_date: None,
        reminder_note: None,
        state: Some("none".to_string()),
        snoozed_until: None,
        ocr_state: "done".to_string(),
        ocr_engine: None,
        rotated_deg: 0,
        filed_at_us: None,
    };
    other.insert_file_row(&valid).expect("valid row");
    valid.vault_rel_path = "../Receipts/2026/bad.png".to_string();
    valid.sha256 = "b".repeat(64);
    valid.year = Some(2030);
    valid.date_text = Some("2030-01-01".to_string());
    other.insert_file_row(&valid).expect("unsafe row");
    drop(other);
    let receipts = shelf_row(&state, "Receipts");
    assert_eq!(receipts.count, 1);
    assert_eq!(receipts.last_filed_title.as_deref(), Some("valid.png"));
}
