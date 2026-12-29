//! Integration tests for removing a paper, its real Trash boundary and Undo.
//! All fixtures are invented bytes in temporary folders.

mod common;

use chrono::{Days, Local};
use common::{
    entry_names, make_dir_link, read_file, sorted_tree, temp_dir, write_file, WAIT_TIMEOUT,
};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{
    testing as commands_testing, AppState, CommandError, FileEdits, FileResult, OcrState,
    VaultState,
};
use ligpit_lib::fsops;
use ligpit_lib::metadata;
use ligpit_lib::money;
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::trash::{system_trash, Trash, TrashError};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tempfile::TempDir;

struct FakeTrash {
    root: PathBuf,
    available: AtomicBool,
    refuse: AtomicBool,
    in_use: AtomicBool,
    failed: AtomicBool,
    silent: AtomicBool,
    calls: AtomicUsize,
}

impl FakeTrash {
    fn new(root: PathBuf) -> Arc<Self> {
        fs::create_dir_all(&root).expect("fake Trash folder");
        Arc::new(Self {
            root,
            available: AtomicBool::new(true),
            refuse: AtomicBool::new(false),
            in_use: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            silent: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
        })
    }

    fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::SeqCst);
    }

    fn set_refuse(&self, refuse: bool) {
        self.refuse.store(refuse, Ordering::SeqCst);
    }

    fn set_in_use(&self, in_use: bool) {
        self.in_use.store(in_use, Ordering::SeqCst);
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn items(&self) -> Vec<PathBuf> {
        let mut items: Vec<PathBuf> = fs::read_dir(&self.root)
            .expect("fake Trash should be readable")
            .map(|entry| entry.expect("fake Trash entry").path())
            .filter(|path| {
                fs::symlink_metadata(path)
                    .map(|meta| meta.is_file())
                    .unwrap_or(false)
            })
            .collect();
        items.sort();
        items
    }

    fn only_item(&self) -> PathBuf {
        let items = self.items();
        assert_eq!(items.len(), 1, "expected one item in the fake Trash");
        items.into_iter().next().expect("fake Trash item")
    }
}

impl Trash for FakeTrash {
    fn can_trash(&self, _path: &Path) -> bool {
        self.available.load(Ordering::SeqCst)
    }

    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if !self.available.load(Ordering::SeqCst) || self.refuse.load(Ordering::SeqCst) {
            return Err(TrashError::Unavailable);
        }
        if self.in_use.load(Ordering::SeqCst) {
            return Err(TrashError::InUse);
        }
        if self.failed.load(Ordering::SeqCst) {
            return Err(TrashError::Failed);
        }
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or(TrashError::Unavailable)?;
        let mut number = 1usize;
        loop {
            let candidate = if number == 1 {
                self.root.join(name)
            } else {
                self.root.join(format!("{number}-{name}"))
            };
            if fs::symlink_metadata(&candidate).is_err() {
                fs::rename(path, &candidate).map_err(|_| TrashError::Unavailable)?;
                return Ok((!self.silent.load(Ordering::SeqCst)).then_some(candidate));
            }
            number += 1;
        }
    }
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

fn mock_engine(text: &'static str) -> Arc<dyn OcrEngine + Send + Sync> {
    Arc::new(MockEngine { text })
}

struct BlockingEngine {
    text: &'static str,
    started: Mutex<bool>,
    started_cv: Condvar,
    released: Mutex<bool>,
    released_cv: Condvar,
}

impl BlockingEngine {
    fn new(text: &'static str) -> Arc<Self> {
        Arc::new(Self {
            text,
            started: Mutex::new(false),
            started_cv: Condvar::new(),
            released: Mutex::new(false),
            released_cv: Condvar::new(),
        })
    }

    fn wait_started(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut started = self.started.lock().unwrap_or_else(|p| p.into_inner());
        while !*started {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = self
                .started_cv
                .wait_timeout(started, deadline - now)
                .unwrap_or_else(|p| p.into_inner());
            started = next;
        }
        true
    }

    fn release(&self) {
        *self.released.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.released_cv.notify_all();
    }
}

impl OcrEngine for BlockingEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        *self.started.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.started_cv.notify_all();
        let mut released = self.released.lock().unwrap_or_else(|p| p.into_inner());
        while !*released {
            released = self
                .released_cv
                .wait(released)
                .unwrap_or_else(|p| p.into_inner());
        }
        drop(released);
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

struct Env {
    temp: TempDir,
    app_data: PathBuf,
    root: PathBuf,
    trash: Arc<FakeTrash>,
}

impl Env {
    fn new(prefix: &str) -> Self {
        let temp = temp_dir(prefix);
        let app_data = temp.path().join("app-data");
        let root = temp.path().join("Vault");
        let trash = FakeTrash::new(temp.path().join("TestTrash"));
        Self {
            temp,
            app_data,
            root,
            trash,
        }
    }

    fn open(&self, engine: Arc<dyn OcrEngine + Send + Sync>) -> Arc<AppState> {
        let trash: Arc<dyn Trash> = self.trash.clone();
        Arc::new(AppState::new_with_trash(&self.app_data, engine, trash))
    }

    fn vault_file(&self, rel_path: &str) -> PathBuf {
        vault_path(&self.root, rel_path)
    }
}

fn fixture(engine: Arc<dyn OcrEngine + Send + Sync>, prefix: &str) -> (Env, Arc<AppState>) {
    let env = Env::new(prefix);
    let state = env.open(engine);
    state
        .vault_choose(&env.root)
        .expect("vault should be chosen");
    (env, state)
}

fn vault_path(root: &Path, rel_path: &str) -> PathBuf {
    rel_path
        .split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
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

fn import_one(state: &AppState, source: &Path) -> (i64, String, String) {
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import should succeed");
    assert_eq!(imports.len(), 1);
    let imported = &imports[0];
    assert_eq!(
        imported.status,
        ligpit_lib::intake::ImportStatus::Imported,
        "unexpected import result: {imported:?}"
    );
    (
        imported.id.expect("imported id"),
        imported.path.clone().expect("imported path"),
        imported.sha256.clone().expect("imported sha"),
    )
}

fn import_ready(state: &AppState, dir: &Path, name: &str, seed: u8) -> (i64, String, String) {
    let source = dir.join(name);
    write_file(&source, &synthetic_png(seed));
    let (id, rel_path, sha) = import_one(state, &source);
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "OCR should finish before the test continues"
    );
    (id, rel_path, sha)
}

fn file_paper(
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
                due_date: Some("2027-04-05".to_string()),
                reminder_note: Some("Keep this note".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("filing should succeed")
}

fn shelf_count(state: &AppState, shelf: &str) -> usize {
    state
        .shelf_summary()
        .expect("shelf summary")
        .into_iter()
        .find(|row| row.shelf == shelf)
        .map(|row| row.count)
        .unwrap_or(0)
}

fn shelf_ids(state: &AppState, shelf: &str) -> Vec<i64> {
    state
        .list_shelf(shelf)
        .expect("list shelf")
        .into_iter()
        .map(|file| file.id)
        .collect()
}

fn recent_ids(state: &AppState) -> Vec<i64> {
    state
        .recent_filings(20)
        .expect("recent filings")
        .into_iter()
        .map(|file| file.id)
        .collect()
}

fn search_has(state: &AppState, query: &str, id: i64) -> bool {
    state
        .search(query)
        .expect("search")
        .results
        .iter()
        .any(|result| result.id == id)
}

fn assert_code(error: CommandError, code: &str) {
    assert_eq!(error.code, code, "unexpected error: {error:?}");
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

fn remove_dir_link(path: &Path) {
    if fs::symlink_metadata(path).is_ok() {
        let _ = fs::remove_file(path);
        let _ = fs::remove_dir(path);
    }
    assert!(
        fs::symlink_metadata(path).is_err(),
        "folder link should be gone: {}",
        path.display()
    );
}

#[test]
fn removal_check_reports_name_copies_reading_and_trash_without_changes() {
    let (env, state) = fixture(mock_engine("CHECK TOKEN 1001"), "ligpit-remove-check");
    let (id, _rel, _sha) = import_ready(&state, env.temp.path(), "one.png", 1);
    let filed = file_paper(&state, id, "Receipts", "2026-04-10", "Corner Shop", "Lamp");
    let view = state.get_file(id).expect("view");
    let before = sorted_tree(&env.root);
    let check = state.removal_check(id).expect("removal check");
    assert_eq!(check.name, view.filename);
    assert_eq!(check.name, filed.file.filename);
    assert!(
        !check.only_copy,
        "an imported paper was copied in by Ligpit"
    );
    assert_eq!(check.other_copies, 0);
    assert!(!check.reading);
    assert!(check.can_trash);
    assert_eq!(sorted_tree(&env.root), before);
    assert_eq!(env.trash.calls(), 0);

    let blocking = BlockingEngine::new("CHECK READING TOKEN 1002");
    let (env_reading, state_reading) = fixture(blocking.clone(), "ligpit-remove-check-reading");
    let source = env_reading.temp.path().join("reading.png");
    write_file(&source, &synthetic_png(2));
    let (reading_id, _rel, _sha) = import_one(&state_reading, &source);
    assert!(
        blocking.wait_started(WAIT_TIMEOUT),
        "the reader should start"
    );
    let check_reading = state_reading
        .removal_check(reading_id)
        .expect("removal check while reading");
    assert!(check_reading.reading);
    assert!(!check_reading.only_copy);
    assert!(check_reading.can_trash);
    blocking.release();
    assert!(
        state_reading.wait_until_ocr_idle(WAIT_TIMEOUT),
        "reading should finish"
    );
}

#[test]
fn remove_file_moves_only_the_vault_copy_to_trash_and_returns_the_file() {
    let (env, state) = fixture(mock_engine("REMOVE TOKEN 2001"), "ligpit-remove-basic");
    let source = env.temp.path().join("receipt.png");
    write_file(&source, &synthetic_png(3));
    let original = read_file(&source);
    let (id, _rel, sha) = import_one(&state, &source);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let filed = file_paper(&state, id, "Receipts", "2026-04-11", "Acme", "Drill");
    let vault_file = env.vault_file(&filed.file.path);
    assert_eq!(read_file(&vault_file), original);

    let result = state.remove_file(id).expect("remove should succeed");
    assert_eq!(result.file.id, id);
    assert_eq!(result.file.path, filed.file.path);
    assert_eq!(result.file.sha256, sha);
    assert!(
        fs::symlink_metadata(&vault_file).is_err(),
        "the Vault copy should be gone"
    );
    assert_eq!(read_file(&source), original, "the source copy is untouched");
    let trashed = env.trash.only_item();
    assert_eq!(read_file(&trashed), original, "Trash holds the same bytes");
    assert_eq!(env.trash.calls(), 1);
    assert_code(state.get_file(id).expect_err("removed"), "notFound");
    assert_code(state.removal_check(id).expect_err("removed"), "notFound");
    assert!(state.list_shelf("Receipts").expect("shelf").is_empty());
    assert_eq!(shelf_count(&state, "Receipts"), 0);
    assert!(state.recent_filings(10).expect("recent").is_empty());
    assert_no_partials(&env.root);
}

#[test]
fn remove_file_moves_a_waiting_paper_and_restore_brings_it_back_to_inbox() {
    let (env, state) = fixture(
        mock_engine("WAITING REMOVE TOKEN 2002"),
        "ligpit-remove-waiting",
    );
    let source = env.temp.path().join("waiting.png");
    write_file(&source, &synthetic_png(21));
    let source_bytes = read_file(&source);
    let (id, rel_path, _sha) = import_one(&state, &source);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let view = state.get_file(id).expect("waiting view");
    assert_eq!(view.shelf, None);
    assert!(rel_path.starts_with("Inbox/"));
    assert_eq!(read_file(&env.vault_file(&rel_path)), source_bytes);
    let check = state.removal_check(id).expect("waiting check");
    assert!(!check.only_copy);
    assert_eq!(check.name, view.filename);
    assert_eq!(check.other_copies, 0);

    let removed = state.remove_file(id).expect("remove waiting paper");
    assert_eq!(removed.file.id, id);
    assert_eq!(removed.file.path, rel_path);
    assert!(fs::symlink_metadata(env.vault_file(&rel_path)).is_err());
    assert_eq!(read_file(&source), source_bytes);
    assert_eq!(read_file(&env.trash.only_item()), source_bytes);
    assert!(state.list_inbox().expect("inbox").is_empty());
    assert!(state.recent_filings(10).expect("recent").is_empty());
    assert!(!search_has(&state, "WAITING REMOVE TOKEN 2002", id));

    let restored = state.restore_removed(id).expect("restore waiting paper");
    assert_eq!(restored.restored_name, "original");
    assert_eq!(restored.file.id, id);
    assert_eq!(restored.file.path, rel_path);
    assert_eq!(read_file(&env.vault_file(&rel_path)), source_bytes);
    assert_eq!(state.list_inbox().expect("inbox").len(), 1);
    assert!(search_has(&state, "WAITING REMOVE TOKEN 2002", id));
    assert_eq!(
        state.get_file(id).expect("restored waiting").ocr_state,
        OcrState::Done
    );
    assert!(env.trash.items().is_empty());
}

#[test]
fn remove_file_without_trash_or_when_trash_refuses_changes_nothing() {
    let (env, state) = fixture(mock_engine("NO TRASH TOKEN 3001"), "ligpit-remove-no-trash");
    let (id, _rel, _sha) = import_ready(&state, env.temp.path(), "paper.png", 4);
    let filed = file_paper(&state, id, "Receipts", "2026-04-12", "Acme", "Saw");
    let vault_file = env.vault_file(&filed.file.path);
    let bytes = read_file(&vault_file);
    let before = sorted_tree(&env.root);

    env.trash.set_available(false);
    let check = state.removal_check(id).expect("check without Trash");
    assert!(!check.can_trash);
    assert_code(
        state.remove_file(id).expect_err("no Trash should refuse"),
        "noTrash",
    );
    assert_eq!(sorted_tree(&env.root), before);
    assert_eq!(read_file(&vault_file), bytes);
    assert_eq!(state.get_file(id).expect("still indexed").id, id);
    assert!(env.trash.items().is_empty());
    assert_eq!(env.trash.calls(), 0);

    env.trash.set_available(true);
    env.trash.set_refuse(true);
    let check = state.removal_check(id).expect("check with Trash");
    assert!(check.can_trash);
    let error = state.remove_file(id).expect_err("Trash refusal");
    assert_code(error.clone(), "noTrash");
    assert!(
        error.message.contains("Trash"),
        "message should name Trash: {error:?}"
    );
    assert_eq!(sorted_tree(&env.root), before);
    assert_eq!(read_file(&vault_file), bytes);
    assert_eq!(state.get_file(id).expect("still indexed").id, id);
    assert!(env.trash.items().is_empty());
    assert_eq!(env.trash.calls(), 1);
}

#[test]
fn remove_file_maps_a_busy_trash_answer_to_file_in_use_and_leaves_the_file() {
    let (env, state) = fixture(mock_engine("BUSY TOKEN 3101"), "ligpit-remove-busy");
    let (id, _rel, _sha) = import_ready(&state, env.temp.path(), "paper.png", 5);
    let filed = file_paper(&state, id, "Receipts", "2026-04-13", "Acme", "Plane");
    let bytes = read_file(&env.vault_file(&filed.file.path));
    env.trash.set_in_use(true);
    let error = state.remove_file(id).expect_err("busy file");
    assert_code(error, "fileInUse");
    assert_eq!(read_file(&env.vault_file(&filed.file.path)), bytes);
    assert_eq!(state.get_file(id).expect("still indexed").id, id);
    assert!(env.trash.items().is_empty());
    assert_eq!(env.trash.calls(), 1);
}

#[test]
fn a_trash_that_fails_does_not_claim_the_drive_has_none() {
    let (env, state) = fixture(
        mock_engine("MADE UP SHOP\nTOTAL 1.00"),
        "ligpit-remove-failed",
    );
    let (id, rel, _) = import_ready(&state, env.temp.path(), "refused.png", 41);
    env.trash.failed.store(true, Ordering::SeqCst);
    assert_code(state.remove_file(id).expect_err("refused"), "moveFailed");
    assert!(env.vault_file(&rel).is_file());
    assert!(env.trash.items().is_empty());
}

#[test]
fn a_trash_that_does_not_say_where_still_counts_as_removed() {
    let (env, state) = fixture(
        mock_engine("MADE UP SHOP\nTOTAL 1.00"),
        "ligpit-remove-silent",
    );
    let (id, rel, _) = import_ready(&state, env.temp.path(), "silent.png", 42);
    env.trash.silent.store(true, Ordering::SeqCst);
    state.remove_file(id).expect("removed");
    assert!(!env.vault_file(&rel).exists());
    assert_eq!(env.trash.items().len(), 1);
    assert_code(
        state.restore_removed(id).expect_err("no place to look"),
        "undoUnavailable",
    );
}

#[test]
fn remove_file_refuses_a_linked_parent_folder_and_leaves_outside_file_alone() {
    let (env, state) = fixture(mock_engine("LINK TOKEN 3201"), "ligpit-remove-link");
    let (id, _rel, _sha) = import_ready(&state, env.temp.path(), "paper.png", 6);
    let filed = file_paper(&state, id, "Receipts", "2026-04-14", "Acme", "Hammer");
    let vault_file = env.vault_file(&filed.file.path);
    let bytes = read_file(&vault_file);
    let parent = vault_file.parent().expect("parent").to_path_buf();
    let outside = env.temp.path().join("Outside");
    fs::create_dir_all(&outside).expect("outside folder");
    let file_name = vault_file
        .file_name()
        .expect("filename")
        .to_string_lossy()
        .into_owned();
    let outside_file = outside.join(&file_name);
    fs::rename(&vault_file, &outside_file).expect("move fixture file outside");
    fs::remove_dir(&parent).expect("empty year folder should be removable");
    make_dir_link(&outside, &parent).expect("folder link should be created");
    let outside_bytes = read_file(&outside_file);
    assert_eq!(outside_bytes, bytes);

    let check_error = state.removal_check(id).expect_err("linked parent check");
    assert_code(check_error, "outsideVault");
    let remove_error = state.remove_file(id).expect_err("linked parent remove");
    assert_code(remove_error, "outsideVault");
    assert_eq!(read_file(&outside_file), outside_bytes);
    assert!(env.trash.items().is_empty());
    assert_eq!(env.trash.calls(), 0);
    assert_eq!(shelf_count(&state, "Receipts"), 1);

    remove_dir_link(&parent);
}

#[test]
fn removing_a_paper_being_read_cancels_it_and_writes_nothing_back() {
    let blocking = BlockingEngine::new("READING REMOVE TOKEN 5001");
    let (env, state) = fixture(blocking.clone(), "ligpit-remove-reading");
    let source = env.temp.path().join("being-read.png");
    write_file(&source, &synthetic_png(7));
    let (id, rel_path, sha) = import_one(&state, &source);
    assert!(
        blocking.wait_started(WAIT_TIMEOUT),
        "the reader should start"
    );
    let check = state.removal_check(id).expect("check while reading");
    assert!(check.reading);

    let result = state
        .remove_file(id)
        .expect("removing a paper being read should succeed");
    assert_eq!(result.file.id, id);
    let vault_file = env.vault_file(&rel_path);
    assert!(fs::symlink_metadata(&vault_file).is_err());
    let trashed = env.trash.only_item();
    assert_eq!(read_file(&trashed), synthetic_png(7));

    blocking.release();
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "the reading queue should go idle"
    );
    assert!(
        !metadata::metadata_path(&env.root, &sha).exists(),
        "no details should be written back"
    );
    assert!(
        !metadata::ocr_path(&env.root, &sha).exists(),
        "no OCR words should be written back"
    );
    assert_code(state.get_file(id).expect_err("removed"), "notFound");
    assert!(state
        .search("READING REMOVE TOKEN 5001")
        .expect("search")
        .results
        .is_empty());

    drop(state);
    let restarted = env.open(mock_engine("unused"));
    assert!(restarted.list_inbox().expect("inbox").is_empty());
    assert!(restarted
        .search("READING REMOVE TOKEN 5001")
        .expect("search")
        .results
        .is_empty());
}

#[test]
fn restore_removed_puts_back_bytes_name_details_text_and_counts() {
    let (env, state) = fixture(mock_engine("RESTORE TOKEN 6001"), "ligpit-remove-restore");
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "receipt.png", 8);
    let filed = file_paper(
        &state,
        id,
        "Receipts",
        "2026-04-15",
        "Corner Shop",
        "Table Lamp",
    );
    let vault_file = env.vault_file(&filed.file.path);
    let bytes = read_file(&vault_file);
    let original_view = state.get_file(id).expect("view");
    let metadata_file = metadata::metadata_path(&env.root, &sha);
    let ocr_file = metadata::ocr_path(&env.root, &sha);
    let metadata_before = read_file(&metadata_file);
    let ocr_before = read_file(&ocr_file);
    let metadata_json: serde_json::Value =
        serde_json::from_slice(&metadata_before).expect("metadata JSON");
    assert_eq!(metadata_json["version"], 1);
    assert!(search_has(&state, "RESTORE TOKEN 6001", id));
    assert_eq!(shelf_count(&state, "Receipts"), 1);
    assert!(recent_ids(&state).contains(&id));

    state.remove_file(id).expect("remove");
    assert!(fs::symlink_metadata(&vault_file).is_err());
    assert_eq!(
        read_file(&metadata_file),
        metadata_before,
        "details stay for Undo"
    );
    assert_eq!(read_file(&ocr_file), ocr_before, "OCR words stay for Undo");
    assert!(!search_has(&state, "RESTORE TOKEN 6001", id));
    assert_eq!(shelf_count(&state, "Receipts"), 0);
    assert!(shelf_ids(&state, "Receipts").is_empty());
    assert!(recent_ids(&state).is_empty());

    let restored = state.restore_removed(id).expect("restore should succeed");
    assert_eq!(restored.restored_name, "original");
    assert_eq!(restored.file.id, id);
    assert_eq!(restored.file.path, filed.file.path);
    assert_eq!(restored.file.filename, original_view.filename);
    assert_eq!(restored.file.store.as_deref(), Some("Corner Shop"));
    assert_eq!(restored.file.item.as_deref(), Some("Table Lamp"));
    assert_eq!(restored.file.date.as_deref(), Some("2026-04-15"));
    assert_eq!(restored.file.due_date.as_deref(), Some("2027-04-05"));
    assert_eq!(
        restored.file.reminder_note.as_deref(),
        Some("Keep this note")
    );
    assert_eq!(read_file(&env.vault_file(&filed.file.path)), bytes);
    let current = state.get_file(id).expect("restored row");
    assert_eq!(current.store.as_deref(), Some("Corner Shop"));
    assert_eq!(current.item.as_deref(), Some("Table Lamp"));
    assert!(search_has(&state, "RESTORE TOKEN 6001", id));
    assert_eq!(shelf_ids(&state, "Receipts"), vec![id]);
    assert_eq!(shelf_count(&state, "Receipts"), 1);
    assert!(recent_ids(&state).contains(&id));
    let metadata_after = read_file(&metadata_file);
    let metadata_after_json: serde_json::Value =
        serde_json::from_slice(&metadata_after).expect("metadata JSON");
    assert_eq!(metadata_after_json["version"], 1);
    assert_eq!(metadata_after_json["last_known_rel_path"], filed.file.path);
    assert_eq!(read_file(&ocr_file), ocr_before);
    assert!(env.trash.items().is_empty());
    assert_no_partials(&env.root);
}

#[test]
fn restore_removed_gives_a_taken_name_a_number_and_says_changed() {
    let (env, state) = fixture(mock_engine("TAKEN NAME TOKEN 6101"), "ligpit-remove-taken");
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "receipt.png", 9);
    let filed = file_paper(&state, id, "Receipts", "2026-04-16", "Corner Shop", "Desk");
    let original_path = filed.file.path.clone();
    let original_filename = filed.file.filename.clone();
    let original_bytes = read_file(&env.vault_file(&original_path));
    state.remove_file(id).expect("remove");

    let occupied = env.vault_file(&original_path);
    write_file(&occupied, b"another paper now lives here");
    let restored = state.restore_removed(id).expect("restore with taken name");
    assert_eq!(restored.restored_name, "changed");
    assert_ne!(restored.file.path, original_path);
    assert_ne!(restored.file.filename, original_filename);
    assert!(
        restored.file.filename.contains(" (2)"),
        "expected numbered name, got {}",
        restored.file.filename
    );
    assert_eq!(
        read_file(&env.vault_file(&restored.file.path)),
        original_bytes
    );
    assert_eq!(read_file(&occupied), b"another paper now lives here");
    assert_eq!(
        state.get_file(id).expect("restored row").path,
        restored.file.path
    );
    assert_eq!(shelf_count(&state, "Receipts"), 1);
    assert!(search_has(&state, "TAKEN NAME TOKEN 6101", id));
    let saved = metadata::read_metadata(&env.root, &sha)
        .expect("metadata")
        .expect("filed details exist");
    assert_eq!(saved.version, metadata::METADATA_VERSION);
    assert_eq!(saved.last_known_rel_path, restored.file.path);
}

#[test]
fn two_removals_and_one_undo_bring_back_only_the_second_paper() {
    let (env, state) = fixture(mock_engine("TWO REMOVE TOKEN 7001"), "ligpit-remove-two");
    let (first_id, _rel, _sha) = import_ready(&state, env.temp.path(), "first.png", 10);
    let first = file_paper(
        &state,
        first_id,
        "Receipts",
        "2026-04-17",
        "Corner Shop",
        "First Item",
    );
    let first_bytes = read_file(&env.vault_file(&first.file.path));
    let (second_id, _rel, _sha) = import_ready(&state, env.temp.path(), "second.png", 11);
    let second = file_paper(
        &state,
        second_id,
        "Receipts",
        "2026-04-18",
        "Corner Shop",
        "Second Item",
    );
    let second_bytes = read_file(&env.vault_file(&second.file.path));

    state.remove_file(first_id).expect("remove first");
    state.remove_file(second_id).expect("remove second");
    assert_eq!(env.trash.items().len(), 2);
    assert_eq!(shelf_ids(&state, "Receipts"), Vec::<i64>::new());
    assert_eq!(shelf_count(&state, "Receipts"), 0);

    let restored = state.restore_removed(second_id).expect("undo second");
    assert_eq!(restored.restored_name, "original");
    assert_eq!(restored.file.id, second_id);
    assert_eq!(read_file(&env.vault_file(&second.file.path)), second_bytes);
    assert_code(
        state.get_file(first_id).expect_err("first stays removed"),
        "notFound",
    );
    assert_eq!(shelf_ids(&state, "Receipts"), vec![second_id]);
    assert_eq!(shelf_count(&state, "Receipts"), 1);
    assert_eq!(recent_ids(&state), vec![second_id]);
    let results = state
        .search("TWO REMOVE TOKEN 7001")
        .expect("search")
        .results;
    assert!(results.iter().any(|result| result.id == second_id));
    assert!(!results.iter().any(|result| result.id == first_id));
    let remaining = env.trash.only_item();
    assert_eq!(read_file(&remaining), first_bytes);
    assert_code(
        state.restore_removed(second_id).expect_err("second undo"),
        "undoUnavailable",
    );
}

#[test]
fn removed_paper_stays_gone_after_restart_and_its_kept_records_remain() {
    let (env, state) = fixture(mock_engine("RESTART TOKEN 8001"), "ligpit-remove-restart");
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "receipt.png", 12);
    let filed = file_paper(&state, id, "Receipts", "2026-04-19", "Corner Shop", "Clock");
    let original_bytes = read_file(&env.vault_file(&filed.file.path));
    let metadata_file = metadata::metadata_path(&env.root, &sha);
    let ocr_file = metadata::ocr_path(&env.root, &sha);
    let metadata_before = read_file(&metadata_file);
    let ocr_before = read_file(&ocr_file);
    state.remove_file(id).expect("remove");
    assert_eq!(read_file(&metadata_file), metadata_before);
    assert_eq!(read_file(&ocr_file), ocr_before);

    drop(state);
    let restarted = env.open(mock_engine("RESTART TOKEN 8001"));
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    assert!(restarted.list_inbox().expect("inbox").is_empty());
    assert!(restarted.list_shelf("Receipts").expect("shelf").is_empty());
    assert_eq!(shelf_count(&restarted, "Receipts"), 0);
    assert!(restarted.recent_filings(20).expect("recent").is_empty());
    assert!(restarted
        .search("RESTART TOKEN 8001")
        .expect("search")
        .results
        .is_empty());
    assert_code(restarted.get_file(id).expect_err("gone"), "notFound");
    assert_code(restarted.removal_check(id).expect_err("gone"), "notFound");
    assert_eq!(read_file(&metadata_file), metadata_before);
    assert_eq!(read_file(&ocr_file), ocr_before);
    assert!(fs::symlink_metadata(env.vault_file(&filed.file.path)).is_err());
    assert_eq!(read_file(&env.trash.only_item()), original_bytes);
}

#[test]
fn only_copy_is_false_after_restart_for_imported_papers_and_true_for_found_files() {
    let (env, state) = fixture(
        mock_engine("ONLY COPY TOKEN 8101"),
        "ligpit-remove-only-copy",
    );
    let (id, _rel, _sha) = import_ready(&state, env.temp.path(), "imported.png", 13);
    let check = state.removal_check(id).expect("check imported");
    assert!(!check.only_copy);
    assert_eq!(check.other_copies, 0);
    assert!(!check.reading);
    assert!(check.can_trash);
    drop(state);

    let found_path = env.root.join("Inbox").join("found.png");
    write_file(&found_path, &synthetic_png(14));
    let restarted = env.open(mock_engine("ONLY COPY TOKEN 8101"));
    assert!(restarted.wait_until_ocr_idle(WAIT_TIMEOUT));
    let imported_check = restarted.removal_check(id).expect("check after restart");
    assert!(
        !imported_check.only_copy,
        "import provenance must survive a restart"
    );
    let found_view = restarted
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|view| view.filename == "found.png")
        .expect("found paper");
    let found_check = restarted.removal_check(found_view.id).expect("check found");
    assert!(
        found_check.only_copy,
        "a file found in the folder is the only one"
    );
    assert_eq!(found_check.other_copies, 0);
    assert_eq!(found_check.name, "found.png");
}

#[test]
fn identical_copy_stays_with_its_details_when_one_is_removed() {
    let (env, state) = fixture(mock_engine("TWIN TOKEN 8201"), "ligpit-remove-twin");
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "twin-one.png", 15);
    let filed = file_paper(
        &state,
        id,
        "Receipts",
        "2026-04-20",
        "Corner Shop",
        "Twin Item",
    );
    let bytes = read_file(&env.vault_file(&filed.file.path));
    let copy_path = env.root.join("Inbox").join("twin-two.png");
    write_file(&copy_path, &bytes);
    drop(state);

    let state = env.open(mock_engine("TWIN TOKEN 8201"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let twin = state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|view| view.filename == "twin-two.png")
        .expect("twin paper");
    assert_eq!(twin.sha256, sha);
    assert_eq!(twin.store.as_deref(), Some("Corner Shop"));
    assert_eq!(twin.item.as_deref(), Some("Twin Item"));
    assert_eq!(
        state.removal_check(id).expect("check first").other_copies,
        1
    );
    assert_eq!(
        state
            .removal_check(twin.id)
            .expect("check twin")
            .other_copies,
        1
    );

    state.remove_file(id).expect("remove one copy");
    assert_eq!(shelf_count(&state, "Receipts"), 0);
    let twin_after = state.get_file(twin.id).expect("twin remains");
    assert_eq!(twin_after.store.as_deref(), Some("Corner Shop"));
    assert_eq!(twin_after.item.as_deref(), Some("Twin Item"));
    assert!(search_has(&state, "TWIN TOKEN 8201", twin.id));
    assert_eq!(state.list_inbox().expect("inbox").len(), 1);
    assert_eq!(
        state
            .removal_check(twin.id)
            .expect("check twin")
            .other_copies,
        0
    );

    drop(state);
    let restarted = env.open(mock_engine("TWIN TOKEN 8201"));
    assert!(restarted.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_code(
        restarted.get_file(id).expect_err("removed copy"),
        "notFound",
    );
    let twin_restarted = restarted.get_file(twin.id).expect("twin after restart");
    assert_eq!(twin_restarted.item.as_deref(), Some("Twin Item"));
    assert!(search_has(&restarted, "TWIN TOKEN 8201", twin.id));
}

#[test]
fn remove_file_succeeds_when_the_index_cannot_be_saved_and_restart_repairs_it() {
    let (env, state) = fixture(
        mock_engine("INDEX FAIL TOKEN 9001"),
        "ligpit-remove-index-fail",
    );
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "receipt.png", 16);
    let filed = file_paper(&state, id, "Receipts", "2026-04-21", "Corner Shop", "Radio");
    let bytes = read_file(&env.vault_file(&filed.file.path));
    let metadata_file = metadata::metadata_path(&env.root, &sha);
    let ocr_file = metadata::ocr_path(&env.root, &sha);
    let metadata_before = read_file(&metadata_file);
    let ocr_before = read_file(&ocr_file);

    commands_testing::fail_next_index_update();
    let result = state
        .remove_file(id)
        .expect("success after the file reached Trash");
    assert_eq!(result.file.id, id);
    assert!(fs::symlink_metadata(env.vault_file(&filed.file.path)).is_err());
    assert_eq!(read_file(&env.trash.only_item()), bytes);
    assert_eq!(read_file(&metadata_file), metadata_before);
    assert_eq!(read_file(&ocr_file), ocr_before);

    drop(state);
    let restarted = env.open(mock_engine("unused"));
    assert!(restarted.list_shelf("Receipts").expect("shelf").is_empty());
    assert!(restarted.list_inbox().expect("inbox").is_empty());
    assert!(restarted
        .search("INDEX FAIL TOKEN 9001")
        .expect("search")
        .results
        .is_empty());
    assert_eq!(shelf_count(&restarted, "Receipts"), 0);
    assert_code(
        restarted.removal_check(id).expect_err("removed"),
        "notFound",
    );
    assert_code(restarted.get_file(id).expect_err("removed"), "notFound");
    assert_eq!(read_file(&metadata_file), metadata_before);
    assert_eq!(read_file(&ocr_file), ocr_before);
}

#[test]
fn remove_file_and_check_report_vault_missing_when_the_vault_folder_is_gone() {
    let (env, state) = fixture(
        mock_engine("VAULT GONE TOKEN 5002"),
        "ligpit-remove-vault-gone",
    );
    let (id, _rel, _sha) = import_ready(&state, env.temp.path(), "paper.png", 22);
    let gone = env.temp.path().join("Vault moved away");
    fs::rename(&env.root, &gone).expect("move vault folder aside");
    assert_code(
        state.removal_check(id).expect_err("vault missing check"),
        "vaultMissing",
    );
    assert_code(
        state.remove_file(id).expect_err("vault missing remove"),
        "vaultMissing",
    );
    assert!(env.trash.items().is_empty());
    fs::rename(&gone, &env.root).expect("put fixture vault back");
}

#[test]
fn remove_file_refuses_a_changed_or_missing_paper_and_unknown_ids() {
    let (env, state) = fixture(mock_engine("CHANGED TOKEN 9101"), "ligpit-remove-changed");
    let (id, rel_path, sha) = import_ready(&state, env.temp.path(), "paper.png", 17);
    let vault_file = env.vault_file(&rel_path);
    write_file(&vault_file, b"changed bytes");
    let error = state.remove_file(id).expect_err("changed bytes");
    assert_code(error, "fileChanged");
    assert_eq!(read_file(&vault_file), b"changed bytes");
    assert_eq!(state.get_file(id).expect("row").sha256, sha);
    assert!(env.trash.items().is_empty());
    assert_eq!(env.trash.calls(), 0);

    fs::remove_file(&vault_file).expect("remove fixture file");
    assert_code(state.remove_file(id).expect_err("missing"), "fileMissing");
    assert_code(
        state.removal_check(id).expect_err("missing check"),
        "fileMissing",
    );
    assert_code(state.remove_file(999_999).expect_err("unknown"), "notFound");
    assert_code(
        state.removal_check(999_999).expect_err("unknown check"),
        "notFound",
    );
    assert_code(
        state.restore_removed(999_999).expect_err("unknown undo"),
        "undoUnavailable",
    );
}

#[test]
fn restore_removed_says_undo_unavailable_when_the_trash_item_is_gone() {
    let (env, state) = fixture(
        mock_engine("TRASH GONE TOKEN 9201"),
        "ligpit-remove-trash-gone",
    );
    let (id, _rel, _sha) = import_ready(&state, env.temp.path(), "paper.png", 18);
    let filed = file_paper(&state, id, "Receipts", "2026-04-22", "Corner Shop", "Fan");
    state.remove_file(id).expect("remove");
    let trashed = env.trash.only_item();
    fs::remove_file(&trashed).expect("empty the fake Trash item");
    let error = state.restore_removed(id).expect_err("Trash item gone");
    assert_code(error, "undoUnavailable");
    assert!(fs::symlink_metadata(env.vault_file(&filed.file.path)).is_err());
    assert_eq!(shelf_count(&state, "Receipts"), 0);
    assert_code(state.get_file(id).expect_err("still removed"), "notFound");
    assert!(env.trash.items().is_empty());
}

#[test]
fn restore_removed_refuses_a_linked_parent_folder_then_succeeds_after_repair() {
    let (env, state) = fixture(
        mock_engine("RESTORE LINK TOKEN 9251"),
        "ligpit-remove-restore-link",
    );
    let (id, _rel, _sha) = import_ready(&state, env.temp.path(), "paper.png", 19);
    let filed = file_paper(
        &state,
        id,
        "Receipts",
        "2026-04-23",
        "Corner Shop",
        "Kettle",
    );
    let original_path = env.vault_file(&filed.file.path);
    state.remove_file(id).expect("remove");
    let trashed = env.trash.only_item();
    let trashed_bytes = read_file(&trashed);
    let parent = original_path.parent().expect("parent").to_path_buf();
    fs::remove_dir(&parent).expect("empty year folder should be removable");
    let outside = env.temp.path().join("OutsideRestore");
    fs::create_dir_all(&outside).expect("outside folder");
    make_dir_link(&outside, &parent).expect("folder link should be created");

    let error = state
        .restore_removed(id)
        .expect_err("linked parent restore");
    assert_code(error, "outsideVault");
    assert_eq!(read_file(&trashed), trashed_bytes);
    assert!(entry_names(&outside).is_empty());
    assert_eq!(shelf_count(&state, "Receipts"), 0);

    remove_dir_link(&parent);
    let restored = state
        .restore_removed(id)
        .expect("restore should work after the link is gone");
    assert_eq!(restored.restored_name, "original");
    assert_eq!(read_file(&env.vault_file(&filed.file.path)), trashed_bytes);
    assert!(fs::symlink_metadata(&trashed).is_err());
    assert_eq!(shelf_count(&state, "Receipts"), 1);
}

#[test]
fn restoring_a_paper_that_was_being_read_queues_it_for_reading_again() {
    let blocking = BlockingEngine::new("RESTORE READING TOKEN 9301");
    let (env, state) = fixture(blocking.clone(), "ligpit-remove-restore-reading");
    let source = env.temp.path().join("requeue.png");
    write_file(&source, &synthetic_png(20));
    let (id, rel_path, sha) = import_one(&state, &source);
    assert!(
        blocking.wait_started(WAIT_TIMEOUT),
        "the reader should start"
    );
    state.remove_file(id).expect("remove while reading");
    blocking.release();
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(!metadata::ocr_path(&env.root, &sha).exists());

    let restored = state.restore_removed(id).expect("restore");
    assert_eq!(restored.restored_name, "original");
    assert_eq!(restored.file.id, id);
    assert_eq!(read_file(&env.vault_file(&rel_path)), synthetic_png(20));
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "restored paper should be read again"
    );
    assert!(metadata::ocr_path(&env.root, &sha).exists());
    assert!(search_has(&state, "RESTORE READING TOKEN 9301", id));
    assert_eq!(
        state.get_file(id).expect("restored row").ocr_state,
        OcrState::Done
    );
}

fn money_file_paper(
    state: &AppState,
    id: i64,
    total: &str,
    currency: &str,
    store: &str,
) -> FileResult {
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-04-21".to_string()),
                store: Some(store.to_string()),
                item: Some("Lamp".to_string()),
                total_minor: Some(total.to_string()),
                currency: Some(currency.to_string()),
                money_direction: Some("out".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("money filing should succeed")
}

#[cfg(debug_assertions)]
#[cfg(debug_assertions)]
#[test]
fn removing_answer_papers_keeps_an_older_answer_or_takes_the_answer_back() {
    let _lock = BACKGROUND_TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let env = Env::new("ligpit-remove-shop-answers");
    ligpit_lib::vault::create_vault(&env.root).expect("vault");
    let old_rel = "Receipts/2026/old.png";
    let old_path = env.vault_file(old_rel);
    write_file(&old_path, &synthetic_png(61));
    let old_sha = fsops::sha256_file(&old_path).expect("hash");
    metadata::write_ocr_record(
        &env.root,
        &old_sha,
        &metadata::OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "Pine Mart\nTOTAL 45.00\nThank you".to_string(),
        },
    )
    .expect("seed old OCR");
    let mut old_meta = metadata::Metadata::new(&old_sha, old_rel);
    old_meta.store = Some("Pine Mart".to_string());
    old_meta.date = Some("2026-04-24".to_string());
    old_meta.state = "none".to_string();
    old_meta.filed_at_us = Some(1_700_000_000_000_000);
    metadata::write_metadata(&env.root, &old_meta).expect("seed old metadata");
    let mut old_record = money::MoneyRecord::new(
        &old_sha,
        old_rel,
        money::DocKind::Receipt,
        money::MoneySource::Read,
    );
    old_record.total_minor = Some("4500".to_string());
    old_record.places = 2;
    old_record.currency = None;
    old_record.amount_needs_check = true;
    money::write(&env.root, &old_record).expect("seed old money");
    for (name, seed) in [("answer1.png", 62u8), ("answer2.png", 63)] {
        let rel = format!("Inbox/{name}");
        let path = env.vault_file(&rel);
        write_file(&path, &synthetic_png(seed));
        let sha = fsops::sha256_file(&path).expect("hash");
        metadata::write_ocr_record(
            &env.root,
            &sha,
            &metadata::OcrRecord {
                engine: Some("mock".to_string()),
                state: "done".to_string(),
                text: "TOTAL 45.00\nThank you".to_string(),
            },
        )
        .expect("seed answer OCR");
    }
    let trash: Arc<dyn Trash> = env.trash.clone();
    let state = Arc::new(AppState::new_with_trash(
        &env.app_data,
        mock_engine("TOTAL 45.00\nThank you"),
        trash,
    ));
    state.vault_use_existing(&env.root).expect("vault opens");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::testing::choice_cache_ready(&env.root)
            && money::read(&env.root, &old_sha).ok().flatten().is_some()
    }));
    let answer_id = |rel: &str| {
        state
            .list_inbox()
            .expect("inbox")
            .into_iter()
            .find(|row| row.path == rel)
            .unwrap_or_else(|| panic!("missing {rel}"))
            .id
    };
    let answer1 = answer_id("Inbox/answer1.png");
    let answer2 = answer_id("Inbox/answer2.png");
    let typed = |currency: &str, total: &str| FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-04-24".to_string()),
        store: Some("Pine Mart".to_string()),
        total_minor: Some(total.to_string()),
        currency: Some(currency.to_string()),
        money_direction: Some("out".to_string()),
        ..FileEdits::default()
    };
    state
        .file_file(answer1, typed("PHP", "4500"))
        .expect("file first answer");
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::read(&env.root, &old_sha)
            .ok()
            .flatten()
            .is_some_and(|record| record.currency.as_deref() == Some("PHP"))
    }));
    state
        .file_file(answer2, typed("JPY", "4500"))
        .expect("file second answer");
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::read(&env.root, &old_sha)
            .ok()
            .flatten()
            .is_some_and(|record| {
                record.currency.as_deref() == Some("JPY")
                    && record.total_minor.as_deref() == Some("45")
                    && record.places == 0
            })
    }));

    state.remove_file(answer2).expect("remove newer answer");
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            money::read(&env.root, &old_sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.currency.as_deref() == Some("PHP")
                        && record.total_minor.as_deref() == Some("4500")
                        && record.places == 2
                })
        }),
        "removing the newer answer leaves marked papers on the older answer"
    );

    state.remove_file(answer1).expect("remove last answer");
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            money::read(&env.root, &old_sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.currency.is_none()
                        && record.total_minor.as_deref() == Some("4500")
                        && record.places == 2
                })
        }),
        "removing the last answer gives marked papers back their old amount"
    );
}

fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    condition()
}

#[test]
fn basket_removal_removes_money_and_undo_restores_the_same_bytes() {
    let (env, state) = fixture(
        mock_engine("Pine Mart\nTOTAL 45.00\nThank you"),
        "ligpit-remove-money-bytes",
    );
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "money.png", 51);
    money_file_paper(&state, id, "4500", "PHP", "Pine Mart");
    let money_path = money::record_path(&env.root, &sha);
    let mut money_bytes = read_file(&money_path);
    money_bytes.push(b'\n');
    write_file(&money_path, &money_bytes);
    assert!(money::read(&env.root, &sha).expect("read").is_some());

    state.remove_file(id).expect("remove");
    assert!(
        fs::symlink_metadata(&money_path).is_err(),
        "the only copy's money record should leave with the paper"
    );
    assert!(money::read(&env.root, &sha).expect("read").is_none());

    state.restore_removed(id).expect("restore");
    assert_eq!(
        read_file(&money_path),
        money_bytes,
        "Undo restores the money record byte for byte"
    );
    let restored = money::read(&env.root, &sha)
        .expect("read")
        .expect("restored record");
    assert_eq!(restored.currency.as_deref(), Some("PHP"));
    assert_eq!(restored.total_minor.as_deref(), Some("4500"));
}

#[test]
fn basket_removal_keeps_money_while_an_identical_copy_exists() {
    let (env, state) = fixture(
        mock_engine("Pine Mart\nTOTAL 45.00\nThank you"),
        "ligpit-remove-money-twin",
    );
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "twin-money.png", 52);
    let filed = money_file_paper(&state, id, "4500", "PHP", "Pine Mart");
    let money_path = money::record_path(&env.root, &sha);
    let money_bytes = read_file(&money_path);
    let twin_path = env.root.join("Inbox").join("twin-money-copy.png");
    write_file(&twin_path, &read_file(&env.vault_file(&filed.file.path)));
    drop(state);

    let state = env.open(mock_engine("Pine Mart\nTOTAL 45.00\nThank you"));
    state.vault_use_existing(&env.root).expect("open existing");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    state.rebuild_index().expect("reindex twin");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let filed_id = state
        .list_shelf("Receipts")
        .expect("shelf")
        .into_iter()
        .find(|view| view.sha256 == sha)
        .expect("filed paper")
        .id;
    state.remove_file(filed_id).expect("remove one copy");
    assert_eq!(
        read_file(&money_path),
        money_bytes,
        "the copy that remains keeps the shared record"
    );
    let twin = state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|view| view.sha256 == sha)
        .expect("twin paper");
    assert!(money::read(&env.root, &sha).expect("read").is_some());
    state.remove_file(twin.id).expect("remove last copy");
    assert!(fs::symlink_metadata(&money_path).is_err());
}

#[test]
fn basket_removal_hides_its_reminder_and_undo_brings_it_back() {
    let (env, state) = fixture(
        mock_engine("Pine Mart\nTOTAL 45.00\nThank you"),
        "ligpit-remove-reminder",
    );
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "reminder.png", 53);
    money_file_paper(&state, id, "4500", "PHP", "Pine Mart");
    let today = Local::now().date_naive();
    let due = today.checked_add_days(Days::new(1)).expect("due date");
    let due_text = due.format("%Y-%m-%d").to_string();
    state
        .set_reminder(sha.clone(), &due_text, Some("Renew"))
        .expect("set reminder");
    let today_text = today.format("%Y-%m-%d").to_string();
    assert_eq!(state.coming_up(&today_text).expect("coming up").len(), 1);

    state.remove_file(id).expect("remove");
    assert!(state.coming_up(&today_text).expect("coming up").is_empty());
    assert!(state.list_reminders(&today_text).expect("list").is_empty());

    state.restore_removed(id).expect("restore");
    let rows = state.coming_up(&today_text).expect("coming up restored");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, sha);
    assert_eq!(rows[0].note.as_deref(), Some("Renew"));
}

#[test]
fn basket_removal_stops_typed_currency_being_used_as_its_shop_answer() {
    let (env, state) = fixture(
        mock_engine("Pine Mart\nTOTAL 45.00\nThank you"),
        "ligpit-remove-shop-answer",
    );
    let (answer_id, _rel, _sha) = import_ready(&state, env.temp.path(), "answer.png", 54);
    money_file_paper(&state, answer_id, "4500", "PHP", "Pine Mart");
    let (next_id, _next_rel, _next_sha) = import_ready(&state, env.temp.path(), "next.png", 55);
    let shop_edits = FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-04-22".to_string()),
        store: Some("Pine Mart".to_string()),
        ..FileEdits::default()
    };
    let before = state
        .suggest_file_with_edits(next_id, &shop_edits)
        .expect("suggest before");
    let before_money = before.money.expect("before money");
    assert_eq!(before_money.currency.as_deref(), Some("PHP"));
    assert!(!before_money.currency_is_guess);

    state.remove_file(answer_id).expect("remove answer");
    let after = state
        .suggest_file_with_edits(next_id, &shop_edits)
        .expect("suggest after");
    let after_money = after.money.expect("after money");
    assert!(
        after_money.currency.as_deref() != Some("PHP") || after_money.currency_is_guess,
        "a removed paper's typed currency must not settle its shop"
    );

    state.restore_removed(answer_id).expect("restore answer");
    let restored = state
        .suggest_file_with_edits(next_id, &shop_edits)
        .expect("suggest restored");
    let restored_money = restored.money.expect("restored money");
    assert_eq!(restored_money.currency.as_deref(), Some("PHP"));
    assert!(!restored_money.currency_is_guess);
}

#[test]
fn basket_removal_stops_typed_direction_being_used_as_its_shop_answer() {
    let (env, state) = fixture(
        mock_engine("PINE MART RECEIPT\nTOTAL PHP 45.00\nThank you"),
        "ligpit-remove-direction-answer",
    );
    let (answer_id, _rel, _sha) = import_ready(&state, env.temp.path(), "answer.png", 56);
    money_file_paper(&state, answer_id, "4500", "PHP", "Pine Mart");
    state
        .money_set(answer_id, None, None, Some("in"))
        .expect("in answer");
    let (next_id, _next_rel, _next_sha) = import_ready(&state, env.temp.path(), "next.png", 57);
    let shop_edits = FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-04-22".to_string()),
        store: Some("Pine Mart".to_string()),
        ..FileEdits::default()
    };
    let before = state
        .suggest_file_with_edits(next_id, &shop_edits)
        .expect("suggest before");
    assert_eq!(
        before.money.and_then(|money| money.money_direction),
        Some(money::MoneyDirection::In)
    );

    state.remove_file(answer_id).expect("remove answer");
    let after = state
        .suggest_file_with_edits(next_id, &shop_edits)
        .expect("suggest after");
    assert_eq!(
        after.money.and_then(|money| money.money_direction),
        Some(money::MoneyDirection::Out),
        "removing the answer paper takes its remembered direction away"
    );

    state.restore_removed(answer_id).expect("restore answer");
    let restored = state
        .suggest_file_with_edits(next_id, &shop_edits)
        .expect("suggest restored");
    assert_eq!(
        restored.money.and_then(|money| money.money_direction),
        Some(money::MoneyDirection::In),
        "undo puts the remembered direction back with the paper"
    );
}

#[test]
fn basket_removal_while_reading_removes_typed_money_and_late_reading_does_not_create_it() {
    let blocking = BlockingEngine::new("LATE MONEY TOKEN 9401\nTOTAL 12.00");
    let (env, state) = fixture(blocking.clone(), "ligpit-remove-late-money");
    let source = env.temp.path().join("late-money.png");
    write_file(&source, &synthetic_png(56));
    let (id, _rel, sha) = import_one(&state, &source);
    assert!(blocking.wait_started(WAIT_TIMEOUT));
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-04-23".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file while reading");
    state
        .money_set_currency(id, Some("PHP"))
        .expect("typed currency");
    let money_path = money::record_path(&env.root, &sha);
    assert!(money_path.exists());

    state.remove_file(id).expect("remove while reading");
    assert!(fs::symlink_metadata(&money_path).is_err());
    blocking.release();
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(fs::symlink_metadata(&money_path).is_err());
    assert!(money::read(&env.root, &sha).expect("read").is_none());
}

#[cfg(debug_assertions)]
static BACKGROUND_TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(debug_assertions)]
#[test]
fn basket_removal_keeps_backfill_from_creating_a_money_record() {
    let _lock = BACKGROUND_TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let env = Env::new("ligpit-remove-backfill-money");
    ligpit_lib::vault::create_vault(&env.root).expect("vault");
    let rel = "Receipts/2026/old.png";
    let path = env.vault_file(rel);
    write_file(&path, &synthetic_png(57));
    let sha = fsops::sha256_file(&path).expect("hash");
    let text = "Pine Mart\nTOTAL 45.00\nThank you";
    metadata::write_ocr_record(
        &env.root,
        &sha,
        &metadata::OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: text.to_string(),
        },
    )
    .expect("seed OCR");
    let mut saved = metadata::Metadata::new(&sha, rel);
    saved.store = Some("Pine Mart".to_string());
    saved.date = Some("2026-04-24".to_string());
    saved.state = "none".to_string();
    saved.filed_at_us = Some(1_700_000_000_000_000);
    metadata::write_metadata(&env.root, &saved).expect("seed metadata");
    let pause = ligpit_lib::money_backfill::testing::pause_at_index(0);
    let trash: Arc<dyn Trash> = env.trash.clone();
    let state = Arc::new(AppState::new_with_trash(
        &env.app_data,
        mock_engine(text),
        trash,
    ));
    state.vault_use_existing(&env.root).expect("open existing");
    assert!(pause.wait_reached(WAIT_TIMEOUT), "backfill is paused");
    let id = state
        .list_shelf("Receipts")
        .expect("shelf")
        .into_iter()
        .next()
        .expect("old paper")
        .id;
    state.remove_file(id).expect("remove");
    pause.release();
    drop(state);
    assert!(money::read(&env.root, &sha).expect("read").is_none());
    assert!(!money::record_path(&env.root, &sha).exists());
    ligpit_lib::money_backfill::testing::clear();
}

#[cfg(debug_assertions)]
#[test]
fn basket_removal_keeps_shop_fill_from_recreating_a_money_record() {
    let _lock = BACKGROUND_TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let text = "Pine Mart\nTOTAL 45.00\nThank you";
    let (env, state) = fixture(mock_engine(text), "ligpit-remove-shop-fill-money");
    let (target_id, _target_rel, target_sha) =
        import_ready(&state, env.temp.path(), "target.png", 58);
    state
        .file_file(
            target_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-04-25".to_string()),
                store: Some("Pine Mart".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file target");
    let (answer_id, _answer_rel, _answer_sha) =
        import_ready(&state, env.temp.path(), "answer.png", 59);
    let pause = ligpit_lib::money_backfill::testing::pause_before_fill(&target_sha);
    ligpit_lib::money_backfill::testing::reset_fills_done();
    money_file_paper(&state, answer_id, "4500", "PHP", "Pine Mart");
    assert!(
        pause.wait_reached(WAIT_TIMEOUT),
        "shop fill paused before its target"
    );
    state.remove_file(target_id).expect("remove target");
    assert!(!money::record_path(&env.root, &target_sha).exists());
    pause.release();
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            ligpit_lib::money_backfill::testing::fills_done() >= 1
        }),
        "paused shop fill finishes after removal"
    );
    assert!(
        money::read(&env.root, &target_sha).expect("read").is_none(),
        "removed paper's money record must not come back"
    );
    ligpit_lib::money_backfill::testing::clear();
}

#[test]
#[ignore = "uses the real system Trash once with one invented file"]
fn real_system_trash_moves_and_puts_back_an_invented_file() {
    let temp = temp_dir("ligpit-real-trash");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let name = format!(
        "ligpit-remove-core-trash-test-{}-{nonce}.txt",
        std::process::id()
    );
    let source = temp.path().join(&name);
    let bytes = format!("Invented test bytes for {name}\n").into_bytes();
    write_file(&source, &bytes);
    let expected_sha = fsops::sha256_file(&source).expect("hash invented file");

    let trash = system_trash();
    let can_trash = trash.can_trash(&source);
    eprintln!("real Trash can_trash: {can_trash}");
    assert!(can_trash, "the real system Trash should be available");
    let trashed = match trash.trash(&source) {
        Ok(path) => path.expect("the Trash should say where"),
        Err(error) => panic!("real Trash refused: {error:?}"),
    };
    eprintln!("real Trash answered: {}", trashed.display());
    assert!(
        fs::symlink_metadata(&source).is_err(),
        "the temp file should have left its folder"
    );
    assert!(
        fs::symlink_metadata(&trashed)
            .map(|meta| meta.is_file())
            .unwrap_or(false),
        "the real Trash should hold the same file"
    );
    assert_eq!(read_file(&trashed), bytes);

    let published = fsops::move_into_dir(&trashed, temp.path(), &name)
        .expect("moving the invented file back should be allowed");
    assert_eq!(published.sha256, expected_sha);
    assert_eq!(read_file(&published.path), bytes);
    assert!(
        fs::symlink_metadata(&trashed).is_err(),
        "the file should have left the Trash"
    );
}

#[test]
fn restoring_a_taken_name_moves_the_kept_money_record_path_too() {
    let (env, state) = fixture(
        mock_engine("Pine Mart\nTOTAL 45.00\nThank you"),
        "ligpit-remove-money-taken",
    );
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "money.png", 61);
    let filed = money_file_paper(&state, id, "4500", "PHP", "Pine Mart");
    let original_path = filed.file.path.clone();
    state.remove_file(id).expect("remove");
    write_file(
        &env.vault_file(&original_path),
        b"another paper now lives here",
    );
    let restored = state.restore_removed(id).expect("restore with taken name");
    assert_eq!(restored.restored_name, "changed");
    assert_ne!(restored.file.path, original_path);
    let kept = money::read(&env.root, &sha)
        .expect("read money")
        .expect("money record exists");
    assert_eq!(kept.currency.as_deref(), Some("PHP"));
    assert_eq!(kept.total_minor.as_deref(), Some("4500"));
    assert_eq!(
        kept.last_known_rel_path, restored.file.path,
        "a kept money record must follow the restored file name"
    );
}

#[test]
fn restoring_one_identical_copy_first_brings_back_the_money_record_removed_with_the_last_copy() {
    let (env, state) = fixture(
        mock_engine("Pine Mart\nTOTAL 45.00\nThank you"),
        "ligpit-remove-money-twin-restore-first",
    );
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "twin-one.png", 53);
    let filed = money_file_paper(&state, id, "4500", "PHP", "Pine Mart");
    let money_path = money::record_path(&env.root, &sha);
    let money_bytes = read_file(&money_path);
    let twin_path = env.root.join("Inbox").join("twin-two.png");
    write_file(&twin_path, &read_file(&env.vault_file(&filed.file.path)));
    drop(state);

    let state = env.open(mock_engine("Pine Mart\nTOTAL 45.00\nThank you"));
    state.vault_use_existing(&env.root).expect("open existing");
    state.rebuild_index().expect("reindex twin");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let filed_id = state
        .list_shelf("Receipts")
        .expect("shelf")
        .into_iter()
        .find(|view| view.sha256 == sha)
        .expect("filed paper")
        .id;
    let twin_id = state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|view| view.sha256 == sha)
        .expect("twin paper")
        .id;
    state.remove_file(filed_id).expect("remove filed copy");
    state.remove_file(twin_id).expect("remove last copy");
    assert!(!money_path.exists());

    state
        .restore_removed(filed_id)
        .expect("restore filed copy first");
    assert_eq!(
        read_file(&money_path),
        money_bytes,
        "restoring the filed copy brings the shared money record back"
    );
    let restored = money::read(&env.root, &sha)
        .expect("read money")
        .expect("money record back");
    assert_eq!(restored.currency.as_deref(), Some("PHP"));
    assert_eq!(restored.last_known_rel_path, filed.file.path);

    state.restore_removed(twin_id).expect("restore twin later");
    assert_eq!(
        read_file(&money_path),
        money_bytes,
        "restoring the second copy after the first does not overwrite the shared record"
    );
}

#[test]
fn importing_a_new_paper_after_removal_does_not_take_the_removed_id_or_get_replaced_by_restore() {
    let (env, state) = fixture(mock_engine("FIRST TOKEN 9501"), "ligpit-remove-id-reuse");
    let (first_id, first_rel, first_sha) = import_ready(&state, env.temp.path(), "first.png", 61);
    state.remove_file(first_id).expect("remove first");
    let (second_id, second_rel, second_sha) =
        import_ready(&state, env.temp.path(), "second.png", 62);
    assert_ne!(
        second_id, first_id,
        "a new paper must not reuse the id of a removed paper"
    );
    assert_ne!(second_sha, first_sha);

    let restored = state.restore_removed(first_id).expect("restore first");
    assert_eq!(restored.file.id, first_id);
    assert_eq!(restored.file.path, first_rel);
    let second = state
        .get_file(second_id)
        .expect("second paper must still be indexed after restoring first");
    assert_eq!(second.path, second_rel);
    assert_eq!(second.sha256, second_sha);
    assert_eq!(state.list_inbox().expect("inbox").len(), 2);
    assert!(env.vault_file(&first_rel).is_file());
    assert!(env.vault_file(&second_rel).is_file());
}

fn indexed_twin_for_remove(
    env: &Env,
    state: Arc<AppState>,
    engine: &Arc<dyn OcrEngine + Send + Sync>,
    original_id: i64,
    original_sha: &str,
) -> (Arc<AppState>, i64, PathBuf) {
    let _original = state.get_file(original_id).expect("original view");
    let filed = file_paper(
        &state,
        original_id,
        "Receipts",
        "2026-05-05",
        "Invented Copy Shop",
        "Invented Copy Item",
    );
    let bytes = read_file(&env.vault_file(&filed.file.path));
    let twin_path = env.root.join("Inbox").join("Inbox twin.png");
    write_file(&twin_path, &bytes);
    drop(state);
    let reopened = env.open(Arc::clone(engine));
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        reopened
            .get_file(original_id)
            .expect("original after reopen")
            .sha256,
        original_sha
    );
    let twin_id = reopened
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|view| view.filename == "Inbox twin.png")
        .expect("twin row")
        .id;
    assert_eq!(
        reopened.get_file(twin_id).expect("twin view").sha256,
        original_sha
    );
    (reopened, twin_id, twin_path)
}

fn rewrite_keeping_size_and_time(path: &Path, bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let before = fs::metadata(path).expect("metadata before change");
    let modified = before.modified().expect("modified time");
    let mut changed = bytes.to_vec();
    changed[0] ^= 0xff;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open twin for rewrite");
    file.write_all(&changed).expect("rewrite twin");
    file.set_modified(modified).expect("restore modified time");
    file.sync_all().expect("sync twin");
    changed
}

#[test]
fn changed_content_with_the_same_size_and_time_is_not_another_copy() {
    let engine = mock_engine("COPY PROOF TOKEN 3101");
    let (env, state) = fixture(engine.clone(), "ligpit-remove-copy-same-time");
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "original.png", 31);
    let (state, _twin_id, twin_path) = indexed_twin_for_remove(&env, state, &engine, id, &sha);
    let bytes = read_file(&env.vault_file(&state.get_file(id).expect("original").path));
    let before = state.removal_check(id).expect("check before change");
    assert_eq!(before.other_copies, 1, "the indexed twin is a real copy");

    let _changed = rewrite_keeping_size_and_time(&twin_path, &bytes);
    let check = state.removal_check(id).expect("check changed twin");
    assert_eq!(
        check.other_copies, 0,
        "a file with the index's size and time but different bytes is not a copy"
    );
    let original = state.get_file(id).expect("original view");
    let mut record = money::MoneyRecord::new(
        &sha,
        &original.path,
        money::DocKind::Receipt,
        money::MoneySource::Typed,
    );
    record.total_minor = Some("1250".to_string());
    record.places = 2;
    record.currency = Some("PHP".to_string());
    record.amount_needs_check = false;
    money::write(&env.root, &record).expect("seed typed money record");
    state.remove_file(id).expect("remove original paper");
    assert!(
        money::read(&env.root, &sha)
            .expect("read money after remove")
            .is_none(),
        "a false candidate must not keep the shared money record when the proven only copy is removed"
    );
    assert!(
        fs::symlink_metadata(&twin_path).is_ok(),
        "the false twin file itself stays"
    );
}

#[test]
fn an_unreadable_candidate_is_not_counted_as_another_copy() {
    let engine = mock_engine("COPY PROOF TOKEN 3102");
    let (env, state) = fixture(engine.clone(), "ligpit-remove-copy-unreadable");
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "original.png", 32);
    let (state, _twin_id, twin_path) = indexed_twin_for_remove(&env, state, &engine, id, &sha);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let original = fs::metadata(&twin_path).expect("twin metadata");
        let original_permissions = original.permissions();
        fs::set_permissions(&twin_path, fs::Permissions::from_mode(0o000))
            .expect("make twin unreadable");
        if fs::read(&twin_path).is_ok() {
            fs::set_permissions(&twin_path, original_permissions).expect("restore permissions");
            eprintln!("skipping unreadable assertion under a privileged user");
            return;
        }
        let check = state.removal_check(id).expect("check unreadable candidate");
        let count = check.other_copies;
        fs::set_permissions(&twin_path, original_permissions).expect("restore permissions");
        assert_eq!(count, 0, "a candidate that cannot be read is not a copy");
    }
    #[cfg(not(unix))]
    {
        let _ = (env, state, id, twin_path);
    }
}

#[test]
fn one_real_and_one_false_candidate_count_one_and_nothing_else_is_read() {
    let engine = mock_engine("COPY PROOF TOKEN 3103");
    let (env, state) = fixture(engine.clone(), "ligpit-remove-copy-real-false");
    let (id, _rel, sha) = import_ready(&state, env.temp.path(), "original.png", 33);
    let (state, twin_id, twin_path) = indexed_twin_for_remove(&env, state, &engine, id, &sha);
    let original_bytes = read_file(&env.vault_file(&state.get_file(id).expect("original").path));

    // A second indexed copy that will change while keeping size and time.
    let false_path = env.root.join("Inbox").join("False twin.png");
    write_file(&false_path, &original_bytes);
    // Same-size unrelated papers with other hashes, indexed too.
    let mut decoy_bytes = original_bytes.clone();
    decoy_bytes[0] = decoy_bytes[0].wrapping_add(7);
    let mut decoy_bytes2 = original_bytes.clone();
    decoy_bytes2[0] = decoy_bytes2[0].wrapping_add(11);
    write_file(&env.root.join("Inbox").join("Decoy one.png"), &decoy_bytes);
    write_file(&env.root.join("Inbox").join("Decoy two.png"), &decoy_bytes2);
    drop(state);
    let state = env.open(engine);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let _false_id = state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|view| view.filename == "False twin.png")
        .expect("false twin row")
        .id;
    let _twin_id = twin_id;
    let _ = rewrite_keeping_size_and_time(&false_path, &original_bytes);

    #[cfg(debug_assertions)]
    fsops::testing::reset_hash_file_calls();
    let check = state.removal_check(id).expect("removal check");
    assert_eq!(
        check.other_copies, 1,
        "only the real candidate may be counted as another copy"
    );
    #[cfg(debug_assertions)]
    assert_eq!(
        fsops::testing::hash_file_calls(),
        2,
        "only the two candidates (one real, one false) may be read; unrelated same-size papers stay unread"
    );
    let _ = twin_path;
}

// ---------------------------------------------------------------------------
// Doubt keeps money and QR records; proved copies count for the person.
// ---------------------------------------------------------------------------

fn seed_removal_records(env: &Env, sha: &str, rel: &str) -> (Vec<u8>, Vec<u8>) {
    let mut record =
        money::MoneyRecord::new(sha, rel, money::DocKind::Receipt, money::MoneySource::Typed);
    record.total_minor = Some("1250".to_string());
    record.places = 2;
    record.currency = Some("PHP".to_string());
    record.money_direction = Some(money::MoneyDirection::Out);
    record.amount_needs_check = false;
    money::write(&env.root, &record).expect("seed money");
    let qr_record = ligpit_lib::qr::QrRecord {
        version: ligpit_lib::qr::QR_RECORD_VERSION,
        sha256: sha.to_string(),
        last_known_rel_path: rel.to_string(),
        kind: ligpit_lib::qr::QrKind::Other,
        person_label: Some("Old QR Label".to_string()),
        app_label: Some("Invented App".to_string()),
        masked_details: vec!["ending 1250".to_string()],
        marks: ligpit_lib::qr::Marks::default(),
        contains_sign_in_code: Some(false),
    };
    ligpit_lib::qr::write_record(&env.root, &qr_record).expect("seed QR record");
    (
        read_file(&money::record_path(&env.root, sha)),
        read_file(&ligpit_lib::qr::record_path(&env.root, sha)),
    )
}

fn setup_removal_doubt(
    env: &Env,
    engine: Arc<dyn OcrEngine + Send + Sync>,
    seed: u8,
) -> (Arc<AppState>, i64, String, String, Vec<u8>, Vec<u8>) {
    let state = env.open(engine);
    state.vault_choose(&env.root).expect("choose vault");
    let source = env.temp.path().join(format!("doubt-paper-{seed}.png"));
    write_file(&source, &synthetic_png(seed));
    let (id, _rel, sha) = import_one(&state, &source);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let _ = state.wait_until_money_idle(WAIT_TIMEOUT);
    let row = state.get_file(id).expect("view");
    let (money_before, qr_before) = seed_removal_records(env, &sha, &row.path);
    (state, id, row.path, sha, money_before, qr_before)
}

fn add_indexed_removal_copy(
    env: &Env,
    state: Arc<AppState>,
    engine: Arc<dyn OcrEngine + Send + Sync>,
    name: &str,
    bytes: &[u8],
) -> (Arc<AppState>, PathBuf) {
    let path = env.root.join("Inbox").join(name);
    write_file(&path, bytes);
    drop(state);
    let state = env.open(engine);
    assert_eq!(state.vault_status().state, VaultState::Ready);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let _ = state.wait_until_money_idle(WAIT_TIMEOUT);
    (state, path)
}

fn assert_removal_records(env: &Env, sha: &str, money_before: &[u8], qr_before: &[u8], kept: bool) {
    let money_path = money::record_path(&env.root, sha);
    let qr_path = ligpit_lib::qr::record_path(&env.root, sha);
    if kept {
        assert_eq!(read_file(&money_path), money_before, "money record stays");
        assert_eq!(read_file(&qr_path), qr_before, "QR record stays");
    } else {
        assert!(!money_path.exists(), "money record is taken");
        assert!(!qr_path.exists(), "QR record is taken");
        assert!(money::read(&env.root, sha).expect("money read").is_none());
        assert!(ligpit_lib::qr::read_record(&env.root, sha)
            .expect("QR read")
            .is_none());
    }
}

fn undo_removal_brings_records_back(
    env: &Env,
    state: &AppState,
    id: i64,
    rel: &str,
    sha: &str,
    money_before: &[u8],
    qr_before: &[u8],
) {
    let restored = state.restore_removed(id).expect("Undo restores paper");
    assert_eq!(restored.file.path, rel);
    assert_eq!(read_file(&money::record_path(&env.root, sha)), money_before);
    assert_eq!(
        read_file(&ligpit_lib::qr::record_path(&env.root, sha)),
        qr_before
    );
    let money = money::read(&env.root, sha)
        .expect("money read after Undo")
        .expect("money record after Undo");
    assert_eq!(money.total_minor.as_deref(), Some("1250"));
    assert_eq!(money.currency.as_deref(), Some("PHP"));
    let qr = ligpit_lib::qr::read_record(&env.root, sha)
        .expect("QR read after Undo")
        .expect("QR record after Undo");
    assert_eq!(qr.person_label.as_deref(), Some("Old QR Label"));
}

#[test]
fn removal_keeps_records_when_second_copy_is_unreadable() {
    let env = Env::new("ligpit-remove-doubt-unreadable");
    let engine = mock_engine("DOUBT TOKEN 4101");
    let (state, id, rel, sha, money_before, qr_before) =
        setup_removal_doubt(&env, engine.clone(), 41);
    let bytes = read_file(&env.vault_file(&rel));
    let (state, _twin) =
        add_indexed_removal_copy(&env, state, engine, "unreadable-twin.png", &bytes);
    let twin = env.root.join("Inbox/unreadable-twin.png");
    let guard = common::hold_unreadable(&twin);
    if fs::read(&twin).is_ok() {
        eprintln!("skipping unreadable assertion under a privileged user");
        return;
    }
    assert_eq!(state.removal_check(id).expect("check").other_copies, 0);
    state.remove_file(id).expect("remove paper");
    assert_removal_records(&env, &sha, &money_before, &qr_before, true);
    drop(guard);
    undo_removal_brings_records_back(&env, &state, id, &rel, &sha, &money_before, &qr_before);
}

#[test]
fn removal_takes_records_when_index_row_is_old_but_copy_content_changed() {
    let env = Env::new("ligpit-remove-doubt-changed");
    let engine = mock_engine("DOUBT TOKEN 4102");
    let (state, id, rel, sha, money_before, qr_before) =
        setup_removal_doubt(&env, engine.clone(), 42);
    let bytes = read_file(&env.vault_file(&rel));
    let (state, twin) = add_indexed_removal_copy(&env, state, engine, "changed-twin.png", &bytes);
    let _changed = common::rewrite_same_size_and_time(&twin, &bytes);
    state.remove_file(id).expect("remove paper");
    assert_removal_records(&env, &sha, &money_before, &qr_before, false);
    undo_removal_brings_records_back(&env, &state, id, &rel, &sha, &money_before, &qr_before);
}

#[test]
fn removal_takes_records_when_indexed_copy_is_really_gone() {
    let env = Env::new("ligpit-remove-doubt-gone");
    let engine = mock_engine("DOUBT TOKEN 4103");
    let (state, id, rel, sha, money_before, qr_before) =
        setup_removal_doubt(&env, engine.clone(), 43);
    let bytes = read_file(&env.vault_file(&rel));
    let (state, twin) = add_indexed_removal_copy(&env, state, engine, "gone-twin.png", &bytes);
    fs::remove_file(&twin).expect("twin really gone");
    state.remove_file(id).expect("remove paper");
    assert_removal_records(&env, &sha, &money_before, &qr_before, false);
    undo_removal_brings_records_back(&env, &state, id, &rel, &sha, &money_before, &qr_before);
}

#[test]
fn removal_keeps_records_with_one_unreadable_and_one_proved_copy() {
    let env = Env::new("ligpit-remove-doubt-mixed");
    let engine = mock_engine("DOUBT TOKEN 4104");
    let (state, id, rel, sha, money_before, qr_before) =
        setup_removal_doubt(&env, engine.clone(), 44);
    let bytes = read_file(&env.vault_file(&rel));
    let (state, _twin1) =
        add_indexed_removal_copy(&env, state, engine.clone(), "mixed-unreadable.png", &bytes);
    let (state, _twin2) = add_indexed_removal_copy(&env, state, engine, "mixed-proved.png", &bytes);
    let unreadable = env.root.join("Inbox/mixed-unreadable.png");
    let guard = common::hold_unreadable(&unreadable);
    if fs::read(&unreadable).is_ok() {
        eprintln!("skipping unreadable assertion under a privileged user");
        return;
    }
    assert_eq!(state.removal_check(id).expect("check").other_copies, 1);
    state.remove_file(id).expect("remove paper");
    assert_removal_records(&env, &sha, &money_before, &qr_before, true);
    drop(guard);
    undo_removal_brings_records_back(&env, &state, id, &rel, &sha, &money_before, &qr_before);
}

#[test]
fn leftover_money_and_qr_records_after_wrong_doubt_are_harmless_and_found_again() {
    let env = Env::new("ligpit-remove-doubt-harmless");
    let engine = mock_engine("DOUBT TOKEN 4105");
    let (state, id, rel, sha, _money_before, _qr_before) =
        setup_removal_doubt(&env, engine.clone(), 45);
    let other_source = env.temp.path().join("other-paper.png");
    write_file(&other_source, &synthetic_png(90));
    let (other_id, _other_rel, other_sha) = import_one(&state, &other_source);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    let bytes = read_file(&env.vault_file(&rel));
    let twin = env.root.join("Inbox/not-indexed-unreadable.png");
    write_file(&twin, &bytes);
    let guard = common::hold_unreadable(&twin);
    if fs::read(&twin).is_ok() {
        eprintln!("skipping unreadable assertion under a privileged user");
        return;
    }
    state.remove_file(id).expect("remove paper while doubt");
    drop(guard);
    let _changed = common::rewrite_same_size_and_time(&twin, &bytes);

    // The doubt was wrong: no copy exists, but the left records stay harmless.
    assert!(money::record_path(&env.root, &sha).is_file());
    assert!(ligpit_lib::qr::record_path(&env.root, &sha).is_file());
    assert!(state.get_file(id).is_err());
    let db = ligpit_lib::db::Db::open(&env.app_data).expect("open index");
    assert!(db.files_by_sha(&sha).expect("rows by sha").is_empty());
    assert_eq!(db.files_by_sha(&other_sha).expect("other rows").len(), 1);
    drop(db);
    let other_money = state.money_get(other_id).expect("other money").money;
    assert!(
        other_money
            .as_ref()
            .is_none_or(|money| money.total_minor.as_deref() != Some("1250")),
        "the orphan record is not shown for another paper"
    );
    let summary = state.shelf_summary().expect("shelf summary");
    assert_eq!(summary.iter().map(|row| row.count).sum::<usize>(), 0);
    assert!(state
        .search("1250")
        .expect("search")
        .results
        .iter()
        .all(|hit| hit.path != rel));

    let restored = state
        .restore_removed(id)
        .expect("Undo brings the paper back");
    assert_eq!(restored.file.path, rel);
    let money = state
        .money_get(id)
        .expect("money of restored paper")
        .money
        .expect("restored paper shows its kept amount");
    assert_eq!(money.total_minor.as_deref(), Some("1250"));
    assert_eq!(money.currency.as_deref(), Some("PHP"));
    let qr = ligpit_lib::qr::read_record(&env.root, &sha)
        .expect("QR read")
        .expect("kept QR record is found again");
    assert_eq!(qr.person_label.as_deref(), Some("Old QR Label"));
}

#[cfg(unix)]
#[test]
fn removal_keeps_records_when_a_copy_folder_cannot_be_listed() {
    let env = Env::new("ligpit-remove-doubt-folder");
    let engine = mock_engine("DOUBT TOKEN 4106");
    let (state, id, rel, sha, money_before, qr_before) = setup_removal_doubt(&env, engine, 46);
    let bytes = read_file(&env.vault_file(&rel));
    let locked = env.root.join("Inbox/locked-folder");
    write_file(&locked.join("hidden-copy.png"), &bytes);
    let guard = common::hold_unreadable_dir(&locked);
    if fs::read_dir(&locked).is_ok() {
        eprintln!("skipping unreadable folder assertion under a privileged user");
        return;
    }
    state.remove_file(id).expect("remove paper");
    assert_removal_records(&env, &sha, &money_before, &qr_before, true);
    drop(guard);
    undo_removal_brings_records_back(&env, &state, id, &rel, &sha, &money_before, &qr_before);
}

#[test]
fn removal_and_undo_with_a_missing_shelf_folder_take_and_restore_records() {
    let env = Env::new("ligpit-remove-missing-shelf");
    let engine = mock_engine("DOUBT TOKEN 4107");
    let (state, id, rel, sha, money_before, qr_before) = setup_removal_doubt(&env, engine, 47);
    let empty_shelf = env.root.join("Medical");
    assert!(empty_shelf.is_dir());
    fs::remove_dir(&empty_shelf).expect("delete an empty shelf folder");
    assert!(!empty_shelf.exists());
    assert_eq!(state.removal_check(id).expect("check").other_copies, 0);
    state.remove_file(id).expect("remove the only copy");
    assert_removal_records(&env, &sha, &money_before, &qr_before, false);
    undo_removal_brings_records_back(&env, &state, id, &rel, &sha, &money_before, &qr_before);
}

#[cfg(debug_assertions)]
#[test]
fn undo_still_restores_the_paper_when_the_amount_path_cannot_be_saved() {
    let (env, state) = fixture(
        mock_engine("Invented Lamp Shop"),
        "ligpit-restore-amount-path",
    );
    let (id, _, sha) = import_ready(&state, env.temp.path(), "lamp.png", 57);
    let filed = money_file_paper(&state, id, "1250", "USD", "Invented Lamp Shop");
    assert!(state.wait_until_money_idle(WAIT_TIMEOUT));
    state.remove_file(id).expect("remove");
    let original = env.vault_file(&filed.file.path);
    write_file(&original, &synthetic_png(58));
    money::testing::fail_next_write_for(&env.root, &sha);

    let restored = state.restore_removed(id).expect("the paper comes back");

    assert_eq!(restored.restored_name, "changed");
    assert_eq!(state.get_file(id).expect("listed again").sha256, sha);
}
