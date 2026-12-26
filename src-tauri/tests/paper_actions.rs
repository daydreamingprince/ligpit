//! Integration tests for fixing a filed paper: move, rename, turn, read
//! again and show in folder. All fixtures are synthetic.

mod common;

use common::{entry_names, make_file_symlink, read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, CommandError, FileEdits, FileResult, OcrState};
use ligpit_lib::fsops;
#[cfg(debug_assertions)]
use ligpit_lib::fsops::testing as fsops_testing;
use ligpit_lib::metadata;
use ligpit_lib::money;
use ligpit_lib::ocr::{EngineFailure, OcrEngine, OcrError, OcrLine, OcrOutput};
use ligpit_lib::trash::{Trash, TrashError};
use std::collections::VecDeque;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const TOKEN_A: &str = "ALPHA RECEIPT TOKEN 1111";
const TOKEN_B: &str = "BRAVO REREAD TOKEN 2222";
const ORIENT_0: &str = "ORIENT UPRIGHT ZERO 5101";
const ORIENT_90: &str = "ORIENT CLOCKWISE NINETY 5102";
const ORIENT_180: &str = "ORIENT UPSIDE DOWN 5103";
const ORIENT_270: &str = "ORIENT COUNTER NINETY 5104";

struct Gate {
    started: Mutex<bool>,
    started_cv: Condvar,
    released: Mutex<bool>,
    released_cv: Condvar,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            started: Mutex::new(false),
            started_cv: Condvar::new(),
            released: Mutex::new(false),
            released_cv: Condvar::new(),
        })
    }

    fn enter_and_wait(&self) {
        *self.started.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.started_cv.notify_all();
        let mut released = self.released.lock().unwrap_or_else(|p| p.into_inner());
        while !*released {
            released = self
                .released_cv
                .wait(released)
                .unwrap_or_else(|p| p.into_inner());
        }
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

struct PausingTrash {
    gate: Arc<Gate>,
    root: PathBuf,
}

impl Trash for PausingTrash {
    fn can_trash(&self, _path: &Path) -> bool {
        self.gate.enter_and_wait();
        true
    }

    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or(TrashError::Unavailable)?;
        let destination = self.root.join(name);
        fs::rename(path, &destination).map_err(|_| TrashError::Failed)?;
        Ok(Some(destination))
    }
}

#[derive(Clone)]
enum EngineMode {
    Fixed(String),
    Fail,
    Short,
    Quadrant,
}

struct TestEngine {
    mode: Mutex<EngineMode>,
    calls: AtomicUsize,
    gates: Mutex<VecDeque<Arc<Gate>>>,
    temporary_failures: AtomicUsize,
}

impl TestEngine {
    fn fixed(text: &str) -> Arc<Self> {
        Arc::new(Self {
            mode: Mutex::new(EngineMode::Fixed(text.to_string())),
            calls: AtomicUsize::new(0),
            gates: Mutex::new(VecDeque::new()),
            temporary_failures: AtomicUsize::new(0),
        })
    }

    fn quadrant() -> Arc<Self> {
        Arc::new(Self {
            mode: Mutex::new(EngineMode::Quadrant),
            calls: AtomicUsize::new(0),
            gates: Mutex::new(VecDeque::new()),
            temporary_failures: AtomicUsize::new(0),
        })
    }

    fn fail_temporarily(&self, count: usize) {
        self.temporary_failures.store(count, Ordering::SeqCst);
    }

    fn set_mode(&self, mode: EngineMode) {
        *self.mode.lock().unwrap_or_else(|p| p.into_inner()) = mode;
    }

    fn set_text(&self, text: &str) {
        self.set_mode(EngineMode::Fixed(text.to_string()));
    }

    fn gate_next(&self) -> Arc<Gate> {
        let gate = Gate::new();
        self.gates
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push_back(Arc::clone(&gate));
        gate
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl OcrEngine for TestEngine {
    fn ocr_image(&self, image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let gate = self
            .gates
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pop_front();
        if let Some(gate) = gate {
            gate.enter_and_wait();
        }
        let remaining = self.temporary_failures.load(Ordering::SeqCst);
        if remaining > 0 {
            self.temporary_failures
                .store(remaining - 1, Ordering::SeqCst);
            return Err(OcrError::EngineFailure(EngineFailure::new(
                "com.apple.Vision",
                9,
            )));
        }
        let mode = self.mode.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let text = match mode {
            EngineMode::Fixed(text) => text,
            EngineMode::Fail => return Err(OcrError::Engine),
            EngineMode::Short => "no".to_string(),
            EngineMode::Quadrant => quadrant_token(image),
        };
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

fn quadrant_token(image: &DynamicImage) -> String {
    let rgba = image.to_rgba8();
    let pixel = rgba.get_pixel(0, 0).0;
    let text = if pixel[0] > 150 && pixel[1] < 100 && pixel[2] < 100 {
        ORIENT_0
    } else if pixel[0] < 100 && pixel[1] > 150 && pixel[2] < 100 {
        ORIENT_270
    } else if pixel[0] < 100 && pixel[1] < 100 && pixel[2] > 150 {
        ORIENT_90
    } else {
        ORIENT_180
    };
    text.to_string()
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

/// A 20 by 10 picture with four coloured corners so a turn changes the
/// top-left pixel in a known order.
fn quadrant_png() -> Vec<u8> {
    let image = RgbImage::from_fn(20, 10, |x, y| {
        let red = if x < 10 && y < 5 {
            [220, 20, 20]
        } else if x >= 10 && y < 5 {
            [20, 220, 20]
        } else if x < 10 {
            [20, 20, 220]
        } else {
            [220, 220, 20]
        };
        Rgb(red)
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("quadrant PNG encodes");
    cursor.into_inner()
}

fn vault_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn choose_vault(state: &AppState, root: &Path) {
    state.vault_choose(root).expect("vault should be chosen");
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

struct Fixture {
    temp: TempDir,
    app_data: PathBuf,
    root: PathBuf,
    state: Arc<AppState>,
}

fn fixture_with(engine: Arc<TestEngine>, prefix: &str) -> Fixture {
    let temp = temp_dir(prefix);
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = Arc::new(AppState::new(&app_data, engine));
    choose_vault(&state, &root);
    Fixture {
        temp,
        app_data,
        root,
        state,
    }
}

fn import_image(fx: &Fixture, name: &str, bytes: &[u8]) -> (i64, String, String) {
    let source = fx.temp.path().join(name);
    write_file(&source, bytes);
    let imports = fx
        .state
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

fn import_ready(fx: &Fixture, name: &str, seed: u8) -> (i64, String, String) {
    let (id, rel, sha) = import_image(fx, name, &synthetic_png(seed));
    assert!(
        fx.state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "OCR should finish"
    );
    (id, rel, sha)
}

fn file_paper(state: &AppState, id: i64, shelf: &str, date: &str, filename: &str) -> FileResult {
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
        .expect("filing should succeed")
}

fn assert_no_partials(root: &Path) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(
                !name.contains(".ligpit-partial-") && !name.contains(".ligpit-rename-"),
                "leftover partial file: {}",
                path.display()
            );
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
}

/// Counts regular files anywhere in the Vault (except the hidden store) whose
/// bytes match `sha256`.
fn count_files_with_hash(root: &Path, sha256: &str) -> usize {
    let mut count = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if name != ".ligpit" {
                    stack.push(path);
                }
            } else if fsops::sha256_file(&path).ok().as_deref() == Some(sha256) {
                count += 1;
            }
        }
    }
    count
}

fn assert_error(error: CommandError, code: &str, message_part: &str) {
    assert_eq!(error.code, code, "unexpected error: {error:?}");
    assert!(
        error.message.contains(message_part),
        "error message {:?} should contain {:?}",
        error.message,
        message_part
    );
}

#[test]
fn move_file_moves_drawer_and_keeps_details_text_and_search() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-drawer");
    let (id, _, sha) = import_ready(&fx, "photo.png", 11);
    let bytes = read_file(&vault_path(&fx.root, "Inbox/photo.png"));
    let filed = file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    assert_eq!(filed.file.path, "Receipts/2026/receipt.png");

    let moved = fx
        .state
        .move_file(id, "Bills", None)
        .expect("move to another drawer");
    assert_eq!(moved.from, "Receipts/2026/receipt.png");
    assert_eq!(moved.file.id, id);
    assert_eq!(moved.file.path, "Bills/2026/receipt.png");
    assert_eq!(moved.file.shelf.as_deref(), Some("Bills"));
    assert_eq!(moved.file.date.as_deref(), Some("2026-03-14"));
    assert_eq!(moved.file.due_date.as_deref(), Some("2028-03-04"));
    assert_eq!(
        moved.file.reminder_note.as_deref(),
        Some("Keep the receipt")
    );
    assert_eq!(moved.file.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(moved.file.item.as_deref(), Some("Claw Hammer"));
    assert_eq!(moved.file.ocr_state, OcrState::Done);
    assert_eq!(read_file(&vault_path(&fx.root, &moved.file.path)), bytes);
    assert!(!vault_path(&fx.root, &filed.file.path).exists());
    assert!(fx
        .state
        .list_shelf("Receipts")
        .expect("receipts")
        .is_empty());
    let bills = fx.state.list_shelf("Bills").expect("bills");
    assert_eq!(bills.len(), 1);
    assert_eq!(bills[0].path, "Bills/2026/receipt.png");

    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata read")
        .expect("metadata exists");
    assert_eq!(stored.last_known_rel_path, "Bills/2026/receipt.png");
    assert_eq!(stored.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(stored.item.as_deref(), Some("Claw Hammer"));
    assert_eq!(stored.date.as_deref(), Some("2026-03-14"));
    assert_eq!(stored.due_date.as_deref(), Some("2028-03-04"));
    assert_eq!(stored.reminder_note.as_deref(), Some("Keep the receipt"));

    let preview = fx.state.get_preview_text(id).expect("preview text");
    assert_eq!(preview.text, TOKEN_A);
    let hits = fx.state.search("ALPHA").expect("search finds text");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "Bills/2026/receipt.png");
    assert!(fx.state.search("receipt").expect("name search").len() == 1);

    // One step back: undo moves it back to the old drawer.
    let undone = fx.state.undo_filing(id).expect("undo move");
    assert_eq!(undone.file.path, "Receipts/2026/receipt.png");
    assert_eq!(undone.file.shelf.as_deref(), Some("Receipts"));
    assert_eq!(undone.restored_name, "original");
    assert!(fx.state.list_shelf("Bills").expect("bills").is_empty());
    assert_eq!(fx.state.list_shelf("Receipts").expect("receipts").len(), 1);
    assert_eq!(
        read_file(&vault_path(&fx.root, "Receipts/2026/receipt.png")),
        bytes
    );
    let second = fx.state.undo_filing(id).expect_err("one step only");
    assert_error(second, "undoUnavailable", "Couldn't undo.");
    assert_no_partials(&fx.root);
}

#[test]
fn move_file_changes_year_with_date_and_rename_uses_safe_collisions() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-date");
    let (id, _, _sha) = import_ready(&fx, "photo.png", 12);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let (other_id, _, _) = import_ready(&fx, "other.png", 13);
    file_paper(&fx.state, other_id, "Receipts", "2025-02-03", "receipt.png");

    let moved = fx
        .state
        .move_file(id, "Receipts", Some("2025-02-03"))
        .expect("date moves the year folder");
    assert_eq!(moved.file.path, "Receipts/2025/receipt (2).png");
    assert_eq!(moved.file.year, Some(2025));
    assert_eq!(moved.file.date.as_deref(), Some("2025-02-03"));
    assert_eq!(
        read_file(&vault_path(&fx.root, "Receipts/2025/receipt.png")),
        synthetic_png(13)
    );
    assert_eq!(
        read_file(&vault_path(&fx.root, "Receipts/2025/receipt (2).png")),
        synthetic_png(12)
    );
    assert!(!vault_path(&fx.root, "Receipts/2026/receipt.png").exists());
}

#[test]
fn rename_file_handles_accents_long_names_and_case_collisions() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-rename-names");
    let (id, _, sha) = import_ready(&fx, "photo.png", 14);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");

    let accented = fx
        .state
        .rename_file(id, "Café facture")
        .expect("rename with accent");
    assert_eq!(accented.file.path, "Receipts/2026/Café facture.png");
    assert_eq!(accented.file.filename, "Café facture.png");
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata read")
        .expect("metadata");
    assert_eq!(stored.last_known_rel_path, "Receipts/2026/Café facture.png");
    assert_eq!(fx.state.get_preview_text(id).expect("text").text, TOKEN_A);

    let long_name = format!("{}.png", "Receipt with a very long name ".repeat(20));
    let long = fx
        .state
        .rename_file(id, &long_name)
        .expect("long name is shortened safely");
    assert!(
        long.file.filename.chars().count() <= 120,
        "name too long: {} chars",
        long.file.filename.chars().count()
    );
    assert!(long.file.filename.ends_with(".png"));
    assert!(vault_path(&fx.root, &long.file.path).is_file());

    let (other_id, _, _) = import_ready(&fx, "second.png", 15);
    file_paper(&fx.state, other_id, "Receipts", "2026-01-02", "report.png");

    let collision = fx
        .state
        .rename_file(id, "Report")
        .expect("rename colliding only by capitals");
    assert_eq!(collision.file.path, "Receipts/2026/Report (2).png");
    assert_eq!(
        read_file(&vault_path(&fx.root, "Receipts/2026/report.png")),
        synthetic_png(15)
    );
    assert_eq!(
        read_file(&vault_path(&fx.root, &collision.file.path)),
        synthetic_png(14)
    );

    // Renaming only the capitals of its own name does not add a suffix.
    let cased = fx
        .state
        .rename_file(other_id, "REPORT")
        .expect("case-only rename of itself");
    assert_eq!(cased.file.path.to_lowercase(), "receipts/2026/report.png");
    assert_eq!(cased.file.filename, "REPORT.png");
    assert_no_partials(&fx.root);
}

#[test]
fn move_into_missing_drawer_creates_folders_and_placeholder_is_left_alone() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-missing-folder");
    let (id, _, sha) = import_ready(&fx, "photo.png", 16);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    fs::remove_dir_all(fx.root.join("Bills")).expect("remove missing drawer");

    let moved = fx
        .state
        .move_file(id, "Bills", None)
        .expect("missing drawer folder is created");
    assert_eq!(moved.file.path, "Bills/2026/receipt.png");
    assert!(vault_path(&fx.root, "Bills/2026/receipt.png").is_file());

    #[cfg(debug_assertions)]
    {
        fsops_testing::mark_cloud_placeholder_for(&vault_path(&fx.root, "Bills/2026/receipt.png"));
        let blocked = fx
            .state
            .rename_file(id, "renamed.png")
            .expect_err("placeholder is not downloaded or moved");
        assert_error(blocked, "notDownloaded", "isn't downloaded yet");
        assert_eq!(
            fx.state.get_file(id).expect("row").path,
            "Bills/2026/receipt.png"
        );
        assert_eq!(
            read_file(&vault_path(&fx.root, "Bills/2026/receipt.png")),
            synthetic_png(16)
        );
        assert_eq!(
            metadata::read_metadata(&fx.root, &sha)
                .expect("metadata")
                .expect("exists")
                .last_known_rel_path,
            "Bills/2026/receipt.png"
        );
        fsops_testing::clear_cloud_placeholder_for(&vault_path(&fx.root, "Bills/2026/receipt.png"));
    }
}

#[test]
fn move_and_rename_refuse_changed_or_missing_file_and_leave_all_alone() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-changed");
    let (id, _, sha) = import_ready(&fx, "photo.png", 17);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let path = vault_path(&fx.root, "Receipts/2026/receipt.png");
    let before = read_file(&path);
    write_file(&path, b"changed in another app");

    let changed = fx
        .state
        .move_file(id, "Bills", None)
        .expect_err("changed file is refused");
    assert_error(changed, "fileChanged", "changed");
    assert_eq!(
        fx.state.get_file(id).expect("row").path,
        "Receipts/2026/receipt.png"
    );
    assert_eq!(read_file(&path), b"changed in another app");
    assert!(!vault_path(&fx.root, "Bills/2026/receipt.png").exists());
    assert_eq!(
        metadata::read_metadata(&fx.root, &sha)
            .expect("metadata")
            .expect("exists")
            .last_known_rel_path,
        "Receipts/2026/receipt.png"
    );

    fs::remove_file(&path).expect("remove file");
    let missing = fx
        .state
        .rename_file(id, "other.png")
        .expect_err("missing file is refused");
    assert_error(missing, "fileMissing", "here any more");
    assert_eq!(
        fx.state.get_file(id).expect("row").path,
        "Receipts/2026/receipt.png"
    );
    assert!(!vault_path(&fx.root, "Receipts/2026/other.png").exists());

    // Putting the original bytes back lets the rename go ahead.
    write_file(&path, &before);
    let renamed = fx
        .state
        .rename_file(id, "other.png")
        .expect("rename after restore");
    assert_eq!(renamed.file.path, "Receipts/2026/other.png");
}

#[cfg(unix)]
#[test]
fn move_to_read_only_folder_leaves_everything_alone() {
    use std::os::unix::fs::PermissionsExt;
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-readonly");
    let (id, _, sha) = import_ready(&fx, "photo.png", 18);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let source = vault_path(&fx.root, "Receipts/2026/receipt.png");
    let bytes = read_file(&source);
    let target_dir = fx.root.join("Bills");
    fs::create_dir_all(&target_dir).expect("bills folder");
    let original = fs::metadata(&target_dir).expect("metadata").permissions();
    let mut read_only = original.clone();
    read_only.set_mode(0o555);
    fs::set_permissions(&target_dir, read_only).expect("make read-only");
    if fs::write(target_dir.join("probe"), b"x").is_ok() {
        fs::set_permissions(&target_dir, original).expect("restore permissions");
        let _ = fs::remove_file(target_dir.join("probe"));
        eprintln!("skipping read-only folder assertion under a privileged user");
        return;
    }
    let result = fx.state.move_file(id, "Bills", None);
    fs::set_permissions(&target_dir, original).expect("restore permissions");
    let error = result.expect_err("read-only folder refuses move");
    assert_error(error, "moveFailed", "folder");
    assert_eq!(read_file(&source), bytes);
    assert!(!target_dir.join("2026").exists());
    assert_eq!(
        fx.state.get_file(id).expect("row").path,
        "Receipts/2026/receipt.png"
    );
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.last_known_rel_path, "Receipts/2026/receipt.png");
    assert_eq!(stored.due_date.as_deref(), Some("2028-03-04"));
    assert_no_partials(&fx.root);
}

#[test]
fn two_moves_at_once_never_overwrite_or_lose_a_paper() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-parallel");
    let (first_id, _, first_sha) = import_ready(&fx, "first.png", 19);
    file_paper(&fx.state, first_id, "Receipts", "2026-03-14", "first.png");
    let (second_id, _, second_sha) = import_ready(&fx, "second.png", 20);
    file_paper(&fx.state, second_id, "Receipts", "2026-03-14", "second.png");

    let barrier = Arc::new(std::sync::Barrier::new(2));
    let mut threads = Vec::new();
    for id in [first_id, second_id] {
        let state = Arc::clone(&fx.state);
        let barrier = Arc::clone(&barrier);
        threads.push(std::thread::spawn(move || {
            barrier.wait();
            state.rename_file(id, "shared")
        }));
    }
    let results: Vec<_> = threads
        .into_iter()
        .map(|thread| thread.join().expect("thread join"))
        .collect();
    let first = results[0].as_ref().expect("first rename");
    let second = results[1].as_ref().expect("second rename");
    let paths = [first.file.path.clone(), second.file.path.clone()];
    assert_ne!(paths[0], paths[1]);
    assert!(paths.iter().any(|path| path == "Receipts/2026/shared.png"));
    assert!(paths
        .iter()
        .any(|path| path == "Receipts/2026/shared (2).png"));
    assert_eq!(count_files_with_hash(&fx.root, &first_sha), 1);
    assert_eq!(count_files_with_hash(&fx.root, &second_sha), 1);
    let bytes_first = synthetic_png(19);
    let bytes_second = synthetic_png(20);
    assert!(paths.iter().any(|path| {
        read_file(&vault_path(&fx.root, path)) == bytes_first
            && fx.state.get_file(first_id).expect("row").path == *path
    }));
    assert!(paths.iter().any(|path| {
        read_file(&vault_path(&fx.root, path)) == bytes_second
            && fx.state.get_file(second_id).expect("row").path == *path
    }));
    assert_no_partials(&fx.root);
}

#[test]
fn undo_is_forgotten_after_restart() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-undo-restart");
    let (id, _, _) = import_ready(&fx, "photo.png", 21);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    fx.state
        .move_file(id, "Bills", None)
        .expect("move before restart");
    let Fixture {
        temp: _temp,
        app_data,
        state,
        root: _,
    } = fx;
    drop(state);

    let restarted = AppState::new(&app_data, engine);
    assert_eq!(
        restarted.get_file(id).expect("row after restart").path,
        "Bills/2026/receipt.png"
    );
    let refused = restarted.undo_filing(id).expect_err("undo after restart");
    assert_error(refused, "undoUnavailable", "Couldn't undo.");
    assert_eq!(
        restarted.get_file(id).expect("row").path,
        "Bills/2026/receipt.png"
    );
}

#[test]
fn undo_after_move_refuses_changed_file_and_suffixes_taken_old_name() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-undo-move-refuse");
    let (id, _, _) = import_ready(&fx, "photo.png", 22);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    fx.state.rename_file(id, "renamed.png").expect("rename");
    let renamed = vault_path(&fx.root, "Receipts/2026/renamed.png");
    write_file(&renamed, b"edited after rename");
    let refused = fx
        .state
        .undo_filing(id)
        .expect_err("undo refuses changed file");
    assert_error(refused, "undoUnavailable", "Couldn't undo.");
    assert_eq!(
        fx.state.get_file(id).expect("row").path,
        "Receipts/2026/renamed.png"
    );
    assert_eq!(read_file(&renamed), b"edited after rename");

    let (id2, _, _) = import_ready(&fx, "second.png", 23);
    file_paper(&fx.state, id2, "Receipts", "2026-03-14", "original.png");
    fx.state.rename_file(id2, "moved.png").expect("rename");
    // Another paper now takes the old name before undo.
    write_file(
        &vault_path(&fx.root, "Receipts/2026/original.png"),
        b"other paper",
    );
    let undone = fx.state.undo_filing(id2).expect("undo with old name taken");
    assert_eq!(undone.restored_name, "changed");
    assert_eq!(undone.file.path, "Receipts/2026/original (2).png");
    assert_eq!(
        read_file(&vault_path(&fx.root, "Receipts/2026/original.png")),
        b"other paper"
    );
    assert_eq!(
        read_file(&vault_path(&fx.root, "Receipts/2026/original (2).png")),
        synthetic_png(23)
    );
}

#[test]
fn rotate_file_turns_preview_and_keeps_original_bytes() {
    let engine = TestEngine::quadrant();
    let fx = fixture_with(engine.clone(), "ligpit-rotate-basic");
    let (id, _, sha) = import_image(&fx, "sideways.png", &quadrant_png());
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "sideways.png");
    let path = vault_path(&fx.root, "Receipts/2026/sideways.png");
    let original_bytes = read_file(&path);
    assert_eq!(fx.state.get_preview_text(id).expect("text").text, ORIENT_0);
    let upright = fx.state.get_page_image(id, 0, 100).expect("page image");
    assert_eq!((upright.width, upright.height), (20, 10));

    let turned = fx.state.rotate_file(id, true).expect("turn clockwise");
    assert_eq!(turned.id, id);
    assert_eq!(turned.rotated_deg, 90);
    assert_eq!(turned.path, "Receipts/2026/sideways.png");
    assert_eq!(read_file(&path), original_bytes);
    assert_eq!(fsops::sha256_file(&path).expect("hash"), sha);
    let preview = fx
        .state
        .get_page_image(id, 0, 100)
        .expect("rotated page image");
    assert_eq!((preview.width, preview.height), (10, 20));
    let decoded = image::load_from_memory(&preview.bytes).expect("PNG decodes");
    let top_left = decoded.to_rgba8().get_pixel(0, 0).0;
    assert!(
        top_left[2] > 150 && top_left[0] < 100 && top_left[1] < 100,
        "clockwise turn should bring the blue corner to the top left: {top_left:?}"
    );
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let after = fx.state.get_preview_text(id).expect("text after turn");
    assert_eq!(after.text, ORIENT_90);
    assert_eq!(fx.state.search("CLOCKWISE").expect("new text").len(), 1);
    assert!(fx
        .state
        .search("UPRIGHT")
        .expect("old text gone")
        .is_empty());
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.rotated_deg, Some(90));
    let raw = fs::read_to_string(metadata::metadata_path(&fx.root, &sha)).expect("metadata raw");
    assert!(raw.contains("\"rotated_deg\": 90"), "raw metadata: {raw}");
    let ocr_raw = fs::read_to_string(metadata::ocr_path(&fx.root, &sha)).expect("ocr raw");
    assert!(ocr_raw.contains("rotation: 90"), "ocr raw: {ocr_raw}");

    let back = fx.state.rotate_file(id, false).expect("turn left");
    assert_eq!(back.rotated_deg, 0);
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        fx.state.get_preview_text(id).expect("text back").text,
        ORIENT_0
    );
    assert_eq!(read_file(&path), original_bytes);

    let mut degrees = Vec::new();
    for _ in 0..4 {
        degrees.push(fx.state.rotate_file(id, true).expect("turn").rotated_deg);
        assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    }
    assert_eq!(degrees, vec![90, 180, 270, 0]);
    assert_eq!(read_file(&path), original_bytes);
    assert_no_partials(&fx.root);
}

#[test]
fn vault_switch_while_undo_import_waits_for_trash_leaves_old_vault_copy() {
    let temp = temp_dir("ligpit-undo-import-switch");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let trash_root = temp.path().join("TestTrash");
    fs::create_dir_all(&trash_root).expect("test trash folder");
    let gate = Gate::new();
    let trash: Arc<dyn Trash> = Arc::new(PausingTrash {
        gate: Arc::clone(&gate),
        root: trash_root,
    });
    let state = Arc::new(AppState::new_with_trash(
        &app_data,
        TestEngine::fixed(TOKEN_A),
        trash,
    ));
    choose_vault(&state, &root);
    let source = temp.path().join("a.png");
    write_file(&source, &synthetic_png(41));
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import should succeed");
    assert_eq!(imports.len(), 1);
    let id = imports[0].id.expect("imported id");
    let rel = imports[0].path.clone().expect("imported path");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    // Change the original outside the Vault so Undo asks the Trash about the
    // copy instead of deleting it directly.
    write_file(&source, b"changed original bytes");
    let copy_path = vault_path(&root, &rel);
    assert!(copy_path.exists());

    let (tx, rx) = std::sync::mpsc::channel();
    let undo_state = Arc::clone(&state);
    let undo_thread = std::thread::spawn(move || {
        let result = undo_state.undo_import(vec![id]);
        let _ = tx.send(result);
    });
    assert!(
        gate.wait_started(WAIT_TIMEOUT),
        "undo_import should ask the Trash before removing the copy"
    );

    let other_root = temp.path().join("OtherVault");
    let switched = state.vault_choose(&other_root).expect("switch away");
    assert_eq!(PathBuf::from(switched.vault), other_root);
    gate.release();
    undo_thread.join().expect("undo import join");
    let result = rx.recv_timeout(WAIT_TIMEOUT).expect("undo import result");
    assert!(
        copy_path.exists(),
        "a late undo_import must not remove the old vault's copy after switching"
    );
    let error = result.expect_err("late undo_import must fail");
    assert_eq!(error.code, "vaultChanged");
}

#[test]
fn vault_switch_while_rotate_waits_on_content_gate_leaves_old_vault_untouched() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-rotate-switch");
    let bytes = synthetic_png(11);
    let (b_id, _, b_sha) = import_image(&fx, "b.png", &bytes);
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    write_file(&vault_path(&fx.root, "Receipts/2026/a.png"), &bytes);
    fx.state.rebuild_index().expect("rebuild");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let receipts = fx.state.list_shelf("Receipts").expect("receipts");
    let a = receipts
        .iter()
        .find(|row| row.path == "Receipts/2026/a.png")
        .expect("a row")
        .clone();
    assert_eq!(a.sha256, b_sha, "the two papers share one content hash");
    let a_id = a.id;
    let a_sha = a.sha256;
    file_paper(&fx.state, b_id, "Bills", "2026-03-14", "b.png");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let metadata_before = metadata::read_metadata(&fx.root, &a_sha).expect("metadata before");

    let pause = ligpit_lib::commands::testing::pause_next_undo_filing("b.png");
    let undo_state = Arc::clone(&fx.state);
    let undo_thread = std::thread::spawn(move || undo_state.undo_filing(b_id));
    assert!(pause.wait_started(WAIT_TIMEOUT), "undo should pause");
    let (tx, rx) = std::sync::mpsc::channel();
    let rotate_state = Arc::clone(&fx.state);
    let rotate_thread = std::thread::spawn(move || {
        let result = rotate_state.rotate_file(a_id, true);
        let _ = tx.send(result);
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "rotate should wait on the shared content gate"
    );

    let other_root = fx.temp.path().join("OtherVault");
    let switched = fx.state.vault_choose(&other_root).expect("switch away");
    assert_eq!(PathBuf::from(switched.vault), other_root);
    pause.release();
    let undo_error = undo_thread
        .join()
        .expect("undo join")
        .expect_err("late undo must fail");
    assert_eq!(undo_error.code, "vaultChanged");
    rotate_thread.join().expect("rotate join");
    let rotate_result = rx.recv_timeout(WAIT_TIMEOUT).expect("rotate result");
    let after = metadata::read_metadata(&fx.root, &a_sha).expect("metadata after");
    assert_eq!(
        after, metadata_before,
        "a late rotate must not save metadata in the old vault after switching"
    );
    let rotate_error = rotate_result.expect_err("late rotate must fail");
    assert_eq!(rotate_error.code, "vaultChanged");
}

#[test]
fn vault_switch_while_read_again_waits_on_changed_inbox_gate_leaves_old_vault_untouched() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-read-again-switch");
    let new_bytes = synthetic_png(22);
    let (a_id, a_rel, old_sha) = import_ready(&fx, "a.png", 11);
    file_paper(&fx.state, a_id, "Receipts", "2026-03-14", "a.png");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    fx.state
        .money_set(a_id, Some("1234"), Some("USD"), Some("out"))
        .expect("typed money");
    assert!(fx.state.wait_until_money_idle(WAIT_TIMEOUT));
    let undone = fx.state.undo_filing(a_id).expect("undo to Inbox");
    assert_eq!(undone.file.path, a_rel);
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    fx.state
        .set_reminder(&old_sha, "2028-03-04", Some("Keep old details"))
        .expect("set reminder");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let old_metadata = metadata::read_metadata(&fx.root, &old_sha)
        .expect("old metadata")
        .expect("old metadata exists");
    let (b_id, _, new_sha) = import_ready(&fx, "b.png", 22);
    assert_ne!(old_sha, new_sha);
    file_paper(&fx.state, b_id, "Bills", "2026-03-14", "b.png");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(fx.state.wait_until_money_idle(WAIT_TIMEOUT));
    let new_money_before = money::read(&fx.root, &new_sha).expect("new money before");
    write_file(&vault_path(&fx.root, &a_rel), &new_bytes);
    assert_eq!(
        fsops::sha256_file(&vault_path(&fx.root, &a_rel)).expect("new hash"),
        new_sha
    );

    let pause = ligpit_lib::commands::testing::pause_next_undo_filing("b.png");
    let undo_state = Arc::clone(&fx.state);
    let undo_thread = std::thread::spawn(move || undo_state.undo_filing(b_id));
    assert!(pause.wait_started(WAIT_TIMEOUT), "undo should pause");
    let (tx, rx) = std::sync::mpsc::channel();
    let read_state = Arc::clone(&fx.state);
    let read_thread = std::thread::spawn(move || {
        let result = read_state.read_again(a_id);
        let _ = tx.send(result);
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "read_again should wait on the changed file's content gate"
    );

    let other_root = fx.temp.path().join("OtherVault");
    let switched = fx.state.vault_choose(&other_root).expect("switch away");
    assert_eq!(PathBuf::from(switched.vault), other_root);
    pause.release();
    let undo_error = undo_thread
        .join()
        .expect("undo join")
        .expect_err("late undo must fail");
    assert_eq!(undo_error.code, "vaultChanged");
    read_thread.join().expect("read_again join");
    let read_result = rx.recv_timeout(WAIT_TIMEOUT).expect("read_again result");
    let after = metadata::read_metadata(&fx.root, &old_sha).expect("metadata after");
    assert_eq!(
        after,
        Some(old_metadata),
        "a late read again must not remove or change the old vault's metadata after switching"
    );
    let new_money_after = money::read(&fx.root, &new_sha).expect("new money after");
    assert_eq!(
        new_money_after, new_money_before,
        "a late read again must not copy a money record into the old vault after switching"
    );
    let read_error = read_result.expect_err("late read again must fail");
    assert_eq!(read_error.code, "vaultChanged");
}

#[test]
fn rotation_survives_restart_and_deleted_index_and_old_records_load() {
    let engine = TestEngine::quadrant();
    let fx = fixture_with(engine.clone(), "ligpit-rotate-restart");
    let (id, _, sha) = import_image(&fx, "sideways.png", &quadrant_png());
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "sideways.png");
    fx.state.rotate_file(id, true).expect("turn");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let (old_id, _, old_sha) = import_ready(&fx, "legacy.png", 31);
    file_paper(&fx.state, old_id, "Receipts", "2026-03-14", "legacy.png");
    let old_metadata_path = metadata::metadata_path(&fx.root, &old_sha);
    let mut json: serde_json::Value =
        serde_json::from_slice(&read_file(&old_metadata_path)).expect("metadata JSON");
    json.as_object_mut().expect("object").remove("rotated_deg");
    write_file(
        &old_metadata_path,
        &serde_json::to_vec_pretty(&json).expect("json"),
    );
    assert!(metadata::read_metadata(&fx.root, &old_sha)
        .expect("old record loads")
        .is_some());

    let Fixture {
        temp: _temp,
        app_data,
        root,
        state,
    } = fx;
    drop(state);
    let index = ligpit_lib::db::index_path(&app_data);
    let _ = fs::remove_file(&index);
    let _ = fs::remove_file(index.with_extension("sqlite3-wal"));
    let _ = fs::remove_file(index.with_extension("sqlite3-shm"));
    let _ = fs::remove_file(format!("{}-wal", index.display()));
    let _ = fs::remove_file(format!("{}-shm", index.display()));

    let restarted = AppState::new(&app_data, engine);
    let receipts = restarted
        .list_shelf("Receipts")
        .expect("shelf after restart");
    let turned = receipts
        .iter()
        .find(|file| file.path.ends_with("sideways.png"))
        .expect("turned paper after restart");
    assert_eq!(turned.rotated_deg, 90);
    let turned_id = turned.id;
    assert_eq!(
        restarted.get_preview_text(turned_id).expect("text").text,
        ORIENT_90
    );
    let image = restarted
        .get_page_image(turned_id, 0, 100)
        .expect("rotated preview after restart");
    assert_eq!((image.width, image.height), (10, 20));
    let legacy = receipts
        .iter()
        .find(|file| file.path.ends_with("legacy.png"))
        .expect("legacy row");
    assert_eq!(legacy.rotated_deg, 0);
    let legacy_id = legacy.id;
    let stored = metadata::read_metadata(&root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.rotated_deg, Some(90));
    // A rebuild reads the saved record too.
    restarted.rebuild_index().expect("rebuild index");
    let rebuilt = restarted
        .list_shelf("Receipts")
        .expect("shelf after rebuild");
    assert_eq!(
        rebuilt
            .iter()
            .find(|file| file.path.ends_with("sideways.png"))
            .expect("turned paper after rebuild")
            .rotated_deg,
        90
    );
    assert_eq!(
        rebuilt
            .iter()
            .find(|file| file.path.ends_with("legacy.png"))
            .expect("legacy paper after rebuild")
            .rotated_deg,
        0
    );
    let _ = (old_id, legacy_id);
}

#[test]
fn turn_during_reading_does_not_save_old_direction_text() {
    let engine = TestEngine::quadrant();
    let fx = fixture_with(engine.clone(), "ligpit-rotate-during-read");
    let gate = engine.gate_next();
    let (id, _, sha) = import_image(&fx, "sideways.png", &quadrant_png());
    assert!(gate.wait_started(WAIT_TIMEOUT));
    let turned = fx.state.rotate_file(id, true).expect("turn while reading");
    assert_eq!(turned.rotated_deg, 90);
    gate.release();
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(fx.state.get_preview_text(id).expect("text").text, ORIENT_90);
    assert_eq!(fx.state.search("CLOCKWISE").expect("new").len(), 1);
    assert!(fx.state.search("UPRIGHT").expect("old gone").is_empty());
    let record = metadata::read_ocr_record(&fx.root, &sha)
        .expect("ocr record")
        .expect("exists");
    assert_eq!(record.text, ORIENT_90);
    assert!(
        engine.calls() >= 2,
        "a turn during a reading should read again, calls={}",
        engine.calls()
    );
    assert_eq!(
        read_file(&vault_path(&fx.root, "Inbox/sideways.png")).len(),
        quadrant_png().len()
    );
}

#[test]
fn rotate_locked_pdf_keeps_needs_password_and_does_not_read_it() {
    let engine = TestEngine::quadrant();
    let fx = fixture_with(engine.clone(), "ligpit-rotate-locked");
    let fixture_pdf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("locked.pdf");
    let bytes = read_file(&fixture_pdf);
    let (id, _, sha) = import_image(&fx, "locked.pdf", &bytes);
    assert!(
        fx.state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "the locked PDF should settle"
    );
    assert_eq!(
        fx.state.get_file(id).expect("row").ocr_state,
        OcrState::NeedsPassword
    );
    let turned = fx
        .state
        .rotate_file(id, true)
        .expect("turn locked PDF record");
    assert_eq!(turned.rotated_deg, 90);
    assert_eq!(turned.ocr_state, OcrState::NeedsPassword);
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        fx.state.get_file(id).expect("row").ocr_state,
        OcrState::NeedsPassword
    );
    assert_eq!(engine.calls(), 0);
    assert_eq!(read_file(&vault_path(&fx.root, "Inbox/locked.pdf")), bytes);
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.rotated_deg, Some(90));
}

#[test]
fn read_again_keeps_old_text_until_new_text_is_ready_and_queues_twice_once() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-read-again");
    let (id, _, sha) = import_ready(&fx, "photo.png", 41);
    let filed = file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    assert_eq!(fx.state.get_preview_text(id).expect("text").text, TOKEN_A);
    engine.set_text(TOKEN_B);
    let gate = engine.gate_next();
    let calls_before = engine.calls();
    let queued = fx.state.read_again(id).expect("read again");
    assert_eq!(queued.id, id);
    assert!(matches!(
        queued.ocr_state,
        OcrState::Queued | OcrState::Running
    ));
    assert!(gate.wait_started(WAIT_TIMEOUT));
    assert_eq!(
        fx.state.get_preview_text(id).expect("old text stays").text,
        TOKEN_A
    );
    assert_eq!(fx.state.search("ALPHA").expect("old search").len(), 1);
    assert!(fx.state.search("BRAVO").expect("no new yet").is_empty());
    let old_record = metadata::read_ocr_record(&fx.root, &sha)
        .expect("record")
        .expect("exists");
    assert_eq!(old_record.text, TOKEN_A);

    let second = fx.state.read_again(id).expect("second ask while running");
    assert_eq!(second.id, id);
    gate.release();
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        fx.state.get_preview_text(id).expect("new text").text,
        TOKEN_B
    );
    assert_eq!(fx.state.search("BRAVO").expect("new search").len(), 1);
    assert!(fx
        .state
        .search("ALPHA")
        .expect("old search gone")
        .is_empty());
    assert_eq!(
        engine.calls(),
        calls_before + 1,
        "asking twice queues the reading once"
    );
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.last_known_rel_path, "Receipts/2026/receipt.png");
    assert_eq!(stored.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(stored.item.as_deref(), Some("Claw Hammer"));
    assert_eq!(stored.date.as_deref(), Some("2026-03-14"));
    assert_eq!(stored.due_date.as_deref(), Some("2028-03-04"));
    assert_eq!(stored.reminder_note.as_deref(), Some("Keep the receipt"));
    assert_eq!(fx.state.get_file(id).expect("row").path, filed.file.path);
}

#[test]
fn read_again_handles_failed_and_no_text_and_refuses_locked_pdf() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-read-again-states");
    engine.set_mode(EngineMode::Fail);
    let (failed_id, _, _) = import_ready(&fx, "broken.png", 42);
    let failed = fx.state.get_file(failed_id).expect("row");
    assert_eq!(failed.ocr_state, OcrState::Failed);
    engine.set_text(TOKEN_B);
    fx.state.read_again(failed_id).expect("retry failed");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        fx.state.get_file(failed_id).expect("row").ocr_state,
        OcrState::Done
    );
    assert_eq!(
        fx.state.get_preview_text(failed_id).expect("text").text,
        TOKEN_B
    );

    engine.set_mode(EngineMode::Short);
    let (no_text_id, _, _) = import_ready(&fx, "empty.png", 43);
    assert_eq!(
        fx.state.get_file(no_text_id).expect("row").ocr_state,
        OcrState::NoText
    );
    assert_eq!(
        fx.state.get_preview_text(no_text_id).expect("text").state,
        OcrState::NoText
    );
    engine.set_text(TOKEN_B);
    fx.state.read_again(no_text_id).expect("read no-text again");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        fx.state.get_preview_text(no_text_id).expect("text").text,
        TOKEN_B
    );

    let fixture_pdf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("locked.pdf");
    let (locked_id, _, _) = import_image(&fx, "locked.pdf", &read_file(&fixture_pdf));
    assert!(
        fx.state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "the locked PDF should settle"
    );
    assert_eq!(
        fx.state.get_file(locked_id).expect("row").ocr_state,
        OcrState::NeedsPassword
    );
    let error = fx
        .state
        .read_again(locked_id)
        .expect_err("locked PDF is not retried");
    assert_error(error, "needsPassword", "This PDF needs its password.");
    assert_eq!(
        fx.state.get_file(locked_id).expect("row").ocr_state,
        OcrState::NeedsPassword
    );
}

#[test]
fn read_again_on_a_cloud_placeholder_waits_without_replacing_text() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-read-again-placeholder");
    let (id, _, _) = import_ready(&fx, "photo.png", 44);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let path = vault_path(&fx.root, "Receipts/2026/receipt.png");
    #[cfg(debug_assertions)]
    fsops_testing::mark_cloud_placeholder_for(&path);
    fx.state.read_again(id).expect("ask while placeholder");
    let waited = wait_until(WAIT_TIMEOUT, || {
        fx.state
            .get_file(id)
            .map(|view| view.ocr_state == OcrState::Waiting)
            .unwrap_or(false)
    });
    assert!(
        waited,
        "placeholder should wait: {:?}",
        fx.state.get_file(id)
    );
    assert_eq!(
        fx.state.get_preview_text(id).expect("old text").text,
        TOKEN_A
    );
    assert_eq!(
        fx.state.get_file(id).expect("row").ocr_state,
        OcrState::Waiting
    );
    #[cfg(debug_assertions)]
    fsops_testing::clear_cloud_placeholder_for(&path);
}

#[test]
fn read_again_works_after_a_queued_inbox_file_was_edited() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-edited-while-queued");
    let (first, second) = hold_both_workers(&engine, &fx);
    let (id, rel, _) = import_image(&fx, "third.png", &synthetic_png(205));
    write_file(&vault_path(&fx.root, &rel), &synthetic_png(206));
    first.release();
    second.release();
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_ne!(
        fx.state.get_file(id).expect("row").ocr_state,
        OcrState::Done
    );

    fx.state.read_again(id).expect("read again");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        fx.state.get_file(id).expect("row").ocr_state,
        OcrState::Done
    );
    assert_eq!(
        fx.state.get_preview_text(id).expect("preview").text,
        TOKEN_A
    );
}

#[test]
fn show_in_folder_checks_the_vault_and_starts_the_system_program_directly() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-show-in-folder");
    let (id, _, _) = import_ready(&fx, "photo.png", 51);
    let filed = file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let expected = fs::canonicalize(vault_path(&fx.root, &filed.file.path)).expect("canonical");

    type Recorded = Vec<(String, Vec<String>)>;
    let recorded: Arc<Mutex<Recorded>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&recorded);
    fx.state
        .show_in_folder_with(id, move |program, args| {
            sink.lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((program.to_string(), args.to_vec()));
            Ok(())
        })
        .expect("show in folder");
    let calls = recorded.lock().unwrap_or_else(|p| p.into_inner()).clone();
    assert_eq!(calls.len(), 1);
    let (program, args) = &calls[0];
    #[cfg(target_os = "macos")]
    {
        assert_eq!(program, "/usr/bin/open");
        assert_eq!(args.len(), 2);
        assert_eq!(args[0], "-R");
        assert_eq!(Path::new(&args[1]), expected.as_path());
    }
    #[cfg(windows)]
    {
        assert_eq!(program, "explorer.exe");
        assert_eq!(args.len(), 1);
        assert_eq!(
            args[0],
            ligpit_lib::commands::files::explorer_select_arg(expected.to_string_lossy().as_ref())
        );
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (program, args);
    }
    assert!(
        !matches!(
            Path::new(program)
                .file_name()
                .and_then(|name| name.to_str()),
            Some("sh" | "bash" | "zsh" | "cmd" | "cmd.exe" | "powershell" | "powershell.exe")
        ),
        "must start the system program directly, not a shell: {program}"
    );
    assert!(
        !args.iter().any(|arg| arg == "-c" || arg == "/C"),
        "no shell command arguments: {args:?}"
    );

    let failed = fx
        .state
        .show_in_folder_with(id, |_, _| Err("no launcher".to_string()))
        .expect_err("launcher failure is reported");
    assert_error(
        failed,
        "showFailed",
        "Couldn't show this file in its folder.",
    );

    assert_error(
        fx.state
            .show_in_folder_with(9_999_999, |_, _| Ok(()))
            .expect_err("unknown id"),
        "notFound",
        "isn't in the index",
    );

    let path = vault_path(&fx.root, &filed.file.path);
    let outside = fx.temp.path().join("outside.png");
    write_file(&outside, b"outside bytes");
    fs::remove_file(&path).expect("remove filed file");
    if make_file_symlink(&outside, &path).is_ok() {
        let linked = fx
            .state
            .show_in_folder_with(id, |_, _| Ok(()))
            .expect_err("link outside the Vault is refused");
        assert_error(linked, "outsideVault", "outside the Vault");
    }
    fs::remove_file(&path).expect("remove link");
    assert_error(
        fx.state
            .show_in_folder_with(id, |_, _| Ok(()))
            .expect_err("missing file"),
        "fileMissing",
        "here any more",
    );
}

#[test]
fn windows_sharing_violation_codes_are_classified() {
    assert!(fsops::is_windows_sharing_violation_code(Some(32)));
    assert!(fsops::is_windows_sharing_violation_code(Some(33)));
    assert!(!fsops::is_windows_sharing_violation_code(Some(5)));
    assert!(!fsops::is_windows_sharing_violation_code(Some(13)));
    assert!(!fsops::is_windows_sharing_violation_code(None));
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug)]
enum CrashAction {
    Move,
    Rename,
}

#[cfg(debug_assertions)]
fn find_file_with_hash(root: &Path, sha256: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if name != ".ligpit" {
                    stack.push(path);
                }
            } else if fsops::sha256_file(&path).ok().as_deref() == Some(sha256) {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

#[cfg(debug_assertions)]
#[test]
fn crash_at_each_move_or_rename_step_leaves_one_whole_paper_and_restart_fixes_the_index() {
    use std::io;
    let engine = TestEngine::fixed(TOKEN_A);
    let faults = [
        Some(fsops_testing::FaultPoint::MidCopyRead),
        Some(fsops_testing::FaultPoint::BeforeVerify),
        Some(fsops_testing::FaultPoint::BeforePublish),
        Some(fsops_testing::FaultPoint::AfterReserveCreate),
        Some(fsops_testing::FaultPoint::AfterPublish),
        Some(fsops_testing::FaultPoint::DeleteSource),
    ];
    for action in [CrashAction::Move, CrashAction::Rename] {
        for fault in faults {
            let point = fault.expect("fault point");
            let prefix = format!("ligpit-crash-{action:?}-{point:?}");
            let fx = fixture_with(engine.clone(), &prefix);
            let (id, _, sha) = import_ready(&fx, "photo.png", 61);
            file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
            fsops_testing::clear();
            fsops_testing::set_publish_strategy(
                fsops_testing::PublishStrategy::ForceReserveFallback,
            );
            fsops_testing::set_fault(move |observed| {
                if observed == point {
                    Some(io::Error::other("injected stop"))
                } else {
                    None
                }
            });
            let result = match action {
                CrashAction::Move => fx.state.move_file(id, "Bills", Some("2025-02-03")),
                CrashAction::Rename => fx.state.rename_file(id, "renamed.png"),
            };
            fsops_testing::clear();
            assert!(
                result.is_err(),
                "{action:?} at {point:?} should stop: {result:?}"
            );
            let expected_old = "Receipts/2026/receipt.png";
            let expected_new = match action {
                CrashAction::Move => "Bills/2025/receipt.png",
                CrashAction::Rename => "Receipts/2026/renamed.png",
            };
            let found = find_file_with_hash(&fx.root, &sha);
            assert_eq!(found.len(), 1, "{action:?} at {point:?} left {:?}", found);
            let relative = found[0]
                .strip_prefix(&fx.root)
                .expect("inside vault")
                .to_string_lossy()
                .replace('\\', "/");
            assert!(
                relative == expected_old || relative == expected_new,
                "{action:?} at {point:?} left paper at {relative}"
            );
            assert_eq!(
                relative, expected_old,
                "{action:?} at {point:?} should leave the source at its old place after cleanup"
            );
            assert_no_partials(&fx.root);

            let Fixture {
                temp: _temp,
                app_data,
                root,
                state,
            } = fx;
            drop(state);
            let restarted = AppState::new(&app_data, engine.clone());
            let rows: Vec<_> = restarted
                .list_shelf("Receipts")
                .expect("receipts")
                .into_iter()
                .chain(restarted.list_shelf("Bills").expect("bills"))
                .collect();
            assert_eq!(rows.len(), 1, "{action:?} at {point:?} rows: {rows:?}");
            let row = &rows[0];
            assert_eq!(row.path, relative, "{action:?} at {point:?}");
            assert_eq!(row.sha256, sha);
            assert_eq!(row.store.as_deref(), Some("Acme Hardware"));
            assert_eq!(row.item.as_deref(), Some("Claw Hammer"));
            assert_eq!(row.due_date.as_deref(), Some("2028-03-04"));
            assert_eq!(row.reminder_note.as_deref(), Some("Keep the receipt"));
            let stored = metadata::read_metadata(&root, &sha)
                .expect("metadata")
                .expect("exists");
            assert_eq!(stored.last_known_rel_path, row.path);
            assert_eq!(restarted.search("ALPHA").expect("search").len(), 1);
            assert_eq!(
                restarted.get_preview_text(row.id).expect("text").text,
                TOKEN_A
            );
            assert_eq!(find_file_with_hash(&root, &sha).len(), 1);
            assert_no_partials(&root);
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn crash_after_move_before_metadata_or_index_restart_fixes_index_and_undo_works() {
    use std::io;
    let engine = TestEngine::fixed(TOKEN_A);

    // Direct same-volume move stopped just before publish leaves the source.
    let fx = fixture_with(engine.clone(), "ligpit-crash-direct");
    let (id, _, sha) = import_ready(&fx, "photo.png", 62);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    fsops_testing::set_fault(|point| {
        if point == fsops_testing::FaultPoint::BeforePublish {
            Some(io::Error::other("injected stop"))
        } else {
            None
        }
    });
    let error = fx
        .state
        .move_file(id, "Bills", Some("2025-02-03"))
        .expect_err("direct move stops before publish");
    fsops_testing::clear();
    assert_eq!(error.code, "moveFailed");
    assert_eq!(
        error.message,
        "This file couldn't be moved. Nothing was changed."
    );
    assert_eq!(
        find_file_with_hash(&fx.root, &sha),
        vec![vault_path(&fx.root, "Receipts/2026/receipt.png")]
    );
    drop(fx);

    // Post-move metadata write failure after a drawer move: paper is at the
    // new place, metadata is still at the old path; restart fixes both.
    let fx = fixture_with(engine.clone(), "ligpit-crash-postmeta");
    let (id, _, sha) = import_ready(&fx, "photo.png", 63);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    ligpit_lib::commands::testing::fail_next_post_move_metadata_write();
    let error = fx
        .state
        .move_file(id, "Bills", Some("2025-02-03"))
        .expect_err("post metadata write stops");
    assert_eq!(error.code, "moveFailed");
    assert_eq!(
        find_file_with_hash(&fx.root, &sha),
        vec![vault_path(&fx.root, "Bills/2025/receipt.png")]
    );
    let Fixture {
        temp: _temp,
        app_data,
        root,
        state,
    } = fx;
    drop(state);
    let restarted = AppState::new(&app_data, engine.clone());
    let bills = restarted.list_shelf("Bills").expect("bills");
    assert_eq!(bills.len(), 1);
    assert_eq!(bills[0].path, "Bills/2025/receipt.png");
    assert_eq!(bills[0].id, id);
    assert_eq!(bills[0].date.as_deref(), Some("2025-02-03"));
    assert_eq!(bills[0].store.as_deref(), Some("Acme Hardware"));
    let stored = metadata::read_metadata(&root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.last_known_rel_path, "Bills/2025/receipt.png");
    assert_eq!(stored.date.as_deref(), Some("2025-02-03"));
    assert_eq!(restarted.search("ALPHA").expect("search").len(), 1);
    let _ = id;

    // Index update failure after a move: paper and metadata at new place,
    // index still old; restart fixes the row and keeps its id, and undo before
    // restart still moves the paper back.
    let fx = fixture_with(engine.clone(), "ligpit-crash-index");
    let (id, _, sha) = import_ready(&fx, "photo.png", 64);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    ligpit_lib::commands::testing::fail_next_index_update();
    let error = fx
        .state
        .rename_file(id, "renamed.png")
        .expect_err("index update stops");
    assert_eq!(error.code, "moveFailed");
    assert_eq!(
        find_file_with_hash(&fx.root, &sha),
        vec![vault_path(&fx.root, "Receipts/2026/renamed.png")]
    );
    let undone = fx
        .state
        .undo_filing(id)
        .expect("undo after failed index update");
    assert_eq!(undone.file.path, "Receipts/2026/receipt.png");
    assert_eq!(
        read_file(&vault_path(&fx.root, "Receipts/2026/receipt.png")),
        synthetic_png(64)
    );
    assert!(!vault_path(&fx.root, "Receipts/2026/renamed.png").exists());
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.last_known_rel_path, "Receipts/2026/receipt.png");
    assert_eq!(
        fx.state.get_file(id).expect("row").path,
        "Receipts/2026/receipt.png"
    );

    // Rename with index failure left to restart.
    ligpit_lib::commands::testing::fail_next_index_update();
    let error = fx
        .state
        .rename_file(id, "renamed.png")
        .expect_err("index update stops again");
    assert_eq!(error.code, "moveFailed");
    let Fixture {
        temp: _temp,
        app_data,
        root,
        state,
    } = fx;
    drop(state);
    let restarted = AppState::new(&app_data, engine);
    let receipts = restarted.list_shelf("Receipts").expect("receipts");
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].path, "Receipts/2026/renamed.png");
    assert_eq!(receipts[0].id, id);
    let stored = metadata::read_metadata(&root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.last_known_rel_path, "Receipts/2026/renamed.png");
    assert_eq!(restarted.search("ALPHA").expect("search").len(), 1);
    assert_no_partials(&root);
}

use lopdf::{dictionary, Document, Object, Stream};

fn save_pdf(doc: &mut Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF should save");
    bytes
}

fn image_pdf() -> Vec<u8> {
    let width = 20u32;
    let height = 10u32;
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            let color = if x < 10 && y < 5 {
                [220u8, 20, 20]
            } else if x >= 10 && y < 5 {
                [20, 220, 20]
            } else if x < 10 {
                [20, 20, 220]
            } else {
                [220, 220, 20]
            };
            pixels.extend_from_slice(&color);
        }
    }
    let mut doc = Document::with_version("1.7");
    let image_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => width as i64,
            "Height" => height as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
        },
        pixels,
    ));
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"q 72 0 0 72 0 0 cm /Im0 Do Q".to_vec(),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(72),
            Object::Integer(72),
        ],
        "Resources" => dictionary! {
            "XObject" => dictionary! { "Im0" => image_id },
        },
        "Contents" => content_id,
    });
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => vec![Object::Reference(page_id)],
        "Count" => 1,
    });
    doc.get_object_mut(page_id)
        .expect("page object")
        .as_dict_mut()
        .expect("page dict")
        .set("Parent", pages_id);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

fn next_clockwise_token(token: &str) -> &'static str {
    if token == ORIENT_0 {
        ORIENT_90
    } else if token == ORIENT_90 {
        ORIENT_180
    } else if token == ORIENT_180 {
        ORIENT_270
    } else {
        ORIENT_0
    }
}

#[test]
fn rotate_pdf_reads_again_the_right_way_up_without_rewriting_bytes() {
    let engine = TestEngine::quadrant();
    let fx = fixture_with(engine, "ligpit-rotate-pdf");
    let bytes = image_pdf();
    let (id, _, sha) = import_image(&fx, "scan.pdf", &bytes);
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let initial = fx.state.get_preview_text(id).expect("text").text;
    assert!(
        [ORIENT_0, ORIENT_90, ORIENT_180, ORIENT_270].contains(&initial.as_str()),
        "unexpected initial PDF text: {initial}"
    );
    let expected = next_clockwise_token(&initial);
    let turned = fx.state.rotate_file(id, true).expect("turn PDF");
    assert_eq!(turned.rotated_deg, 90);
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        fx.state
            .get_preview_text(id)
            .expect("rotated PDF text")
            .text,
        expected
    );
    assert_eq!(read_file(&vault_path(&fx.root, "Inbox/scan.pdf")), bytes);
    assert_eq!(
        fsops::sha256_file(&vault_path(&fx.root, "Inbox/scan.pdf")).expect("hash"),
        sha
    );
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.rotated_deg, Some(90));
    let image = fx
        .state
        .get_page_image(id, 0, 100)
        .expect("rotated PDF page");
    assert!(image.width > 0 && image.height > 0);
}

#[test]
fn restart_reconciles_a_turn_saved_in_metadata_without_rebuilding() {
    let engine = TestEngine::quadrant();
    let fx = fixture_with(engine.clone(), "ligpit-rotate-sync");
    let (id, _, sha) = import_ready(&fx, "photo.png", 71);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let metadata_path = metadata::metadata_path(&fx.root, &sha);
    let mut json: serde_json::Value =
        serde_json::from_slice(&read_file(&metadata_path)).expect("metadata JSON");
    json["rotated_deg"] = 270.into();
    write_file(
        &metadata_path,
        &serde_json::to_vec_pretty(&json).expect("json"),
    );
    let Fixture {
        temp: _temp,
        app_data,
        state,
        root: _,
    } = fx;
    drop(state);
    let restarted = AppState::new(&app_data, engine.clone());
    assert_eq!(restarted.get_file(id).expect("row").rotated_deg, 270);

    let mut json: serde_json::Value =
        serde_json::from_slice(&read_file(&metadata_path)).expect("metadata JSON");
    json.as_object_mut().expect("object").remove("rotated_deg");
    write_file(
        &metadata_path,
        &serde_json::to_vec_pretty(&json).expect("json"),
    );
    drop(restarted);
    let restarted_again = AppState::new(&app_data, engine);
    assert_eq!(restarted_again.get_file(id).expect("row").rotated_deg, 0);
}

#[test]
fn read_again_failure_keeps_the_old_text() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-read-again-failure");
    let (id, _, _) = import_ready(&fx, "photo.png", 72);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    engine.set_mode(EngineMode::Fail);
    fx.state.read_again(id).expect("ask again");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        fx.state.get_preview_text(id).expect("old text kept").text,
        TOKEN_A
    );
    assert_eq!(fx.state.search("ALPHA").expect("old search kept").len(), 1);
}

#[test]
fn move_undo_restores_the_year_and_suffixes_an_occupied_old_name() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-undo-year");
    let (id, _, sha) = import_ready(&fx, "photo.png", 73);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    fs::remove_dir_all(fx.root.join("Bills")).expect("remove bills folder");
    let moved = fx
        .state
        .move_file(id, "Bills", Some("2025-02-03"))
        .expect("move to new year");
    assert_eq!(moved.file.path, "Bills/2025/receipt.png");
    assert!(fx.root.join("Bills/2025").is_dir());
    write_file(
        &vault_path(&fx.root, "Receipts/2026/receipt.png"),
        b"occupied by another paper",
    );
    let undone = fx.state.undo_filing(id).expect("undo move");
    assert_eq!(undone.restored_name, "changed");
    assert_eq!(undone.file.path, "Receipts/2026/receipt (2).png");
    assert_eq!(undone.file.date.as_deref(), Some("2026-03-14"));
    assert_eq!(undone.file.year, Some(2026));
    assert!(
        !fx.root.join("Bills/2025").exists(),
        "the year folder created for the move is removed when empty"
    );
    assert!(fx.root.join("Bills").is_dir(), "the drawer folder stays");
    assert_eq!(
        read_file(&vault_path(&fx.root, "Receipts/2026/receipt.png")),
        b"occupied by another paper"
    );
    assert_eq!(
        read_file(&vault_path(&fx.root, "Receipts/2026/receipt (2).png")),
        synthetic_png(73)
    );
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.last_known_rel_path, "Receipts/2026/receipt (2).png");
    assert_eq!(stored.date.as_deref(), Some("2026-03-14"));
}

#[test]
fn move_and_rename_refuse_inbox_papers_and_empty_names() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-inbox");
    let (id, _, _) = import_ready(&fx, "photo.png", 74);
    let moved = fx
        .state
        .move_file(id, "Bills", None)
        .expect_err("Inbox paper cannot be moved");
    assert_error(moved, "notFiled", "File this paper first");
    let renamed = fx
        .state
        .rename_file(id, "new.png")
        .expect_err("Inbox paper cannot be renamed");
    assert_error(renamed, "notFiled", "File this paper first");
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let empty = fx
        .state
        .rename_file(id, "   ")
        .expect_err("empty name is refused");
    assert_error(empty, "invalidName", "Enter a name for this file.");
    let invalid_shelf = fx
        .state
        .move_file(id, "Drawer 7", None)
        .expect_err("unknown drawer");
    assert_error(
        invalid_shelf,
        "invalidShelf",
        "Choose one of the six drawers.",
    );
}

#[cfg(unix)]
#[test]
fn move_stops_before_the_move_when_metadata_cannot_be_saved() {
    use std::os::unix::fs::PermissionsExt;
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-metadata-readonly");
    let (id, _, sha) = import_ready(&fx, "photo.png", 75);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let metadata_dir = metadata::metadata_dir(&fx.root);
    let original = fs::metadata(&metadata_dir)
        .expect("metadata dir")
        .permissions();
    let mut read_only = original.clone();
    read_only.set_mode(0o555);
    fs::set_permissions(&metadata_dir, read_only).expect("make metadata read-only");
    if fs::write(metadata_dir.join("probe"), b"x").is_ok() {
        fs::set_permissions(&metadata_dir, original).expect("restore permissions");
        let _ = fs::remove_file(metadata_dir.join("probe"));
        eprintln!("skipping metadata read-only assertion under a privileged user");
        return;
    }
    let result = fx.state.move_file(id, "Bills", Some("2025-02-03"));
    fs::set_permissions(&metadata_dir, original).expect("restore permissions");
    let error = result.expect_err("metadata write refusal stops the move");
    assert_error(error, "metadataFailed", "details couldn't be saved");
    assert_eq!(
        find_file_with_hash(&fx.root, &sha),
        vec![vault_path(&fx.root, "Receipts/2026/receipt.png")]
    );
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.date.as_deref(), Some("2026-03-14"));
    assert_eq!(stored.last_known_rel_path, "Receipts/2026/receipt.png");
    assert_eq!(
        fx.state.get_file(id).expect("row").date.as_deref(),
        Some("2026-03-14")
    );
}

#[test]
fn move_fs_errors_classify_open_files_and_read_only_folders() {
    use std::io;
    let open_file = fsops::FsError::Publish {
        path: PathBuf::from("synthetic"),
        source: io::Error::from_raw_os_error(32),
    };
    assert!(open_file.is_sharing_violation());
    assert!(!open_file.is_permission_denied());
    let locked_file = fsops::FsError::Publish {
        path: PathBuf::from("synthetic"),
        source: io::Error::from_raw_os_error(33),
    };
    assert!(locked_file.is_sharing_violation());
    let read_only = fsops::FsError::DestinationWrite {
        path: PathBuf::from("synthetic"),
        source: io::Error::from_raw_os_error(13),
    };
    assert!(read_only.is_permission_denied());
    assert!(!read_only.is_sharing_violation());
}

#[test]
fn changing_the_date_inside_the_same_year_updates_without_moving() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-same-year");
    let (id, _, sha) = import_ready(&fx, "photo.png", 81);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let moved = fx
        .state
        .move_file(id, "Receipts", Some("2026-03-20"))
        .expect("date in the same year");
    assert_eq!(moved.file.path, "Receipts/2026/receipt.png");
    assert_eq!(moved.file.date.as_deref(), Some("2026-03-20"));
    assert_eq!(moved.from, "Receipts/2026/receipt.png");
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.date.as_deref(), Some("2026-03-20"));
    assert_eq!(stored.last_known_rel_path, "Receipts/2026/receipt.png");
    assert_eq!(
        read_file(&vault_path(&fx.root, "Receipts/2026/receipt.png")),
        synthetic_png(81)
    );
    let undone = fx.state.undo_filing(id).expect("undo date change");
    assert_eq!(undone.file.date.as_deref(), Some("2026-03-14"));
    assert_eq!(undone.file.path, "Receipts/2026/receipt.png");
}

#[test]
fn moving_and_renaming_keep_the_turn_and_the_text() {
    let engine = TestEngine::quadrant();
    let fx = fixture_with(engine, "ligpit-move-turn");
    let (id, _, sha) = import_image(&fx, "sideways.png", &quadrant_png());
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "sideways.png");
    fx.state.rotate_file(id, true).expect("turn");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let moved = fx
        .state
        .move_file(id, "Bills", Some("2025-02-03"))
        .expect("move turned paper");
    assert_eq!(moved.file.rotated_deg, 90);
    assert_eq!(moved.file.path, "Bills/2025/sideways.png");
    assert_eq!(fx.state.get_preview_text(id).expect("text").text, ORIENT_90);
    let renamed = fx
        .state
        .rename_file(id, "turned")
        .expect("rename turned paper");
    assert_eq!(renamed.file.rotated_deg, 90);
    assert_eq!(renamed.file.path, "Bills/2025/turned.png");
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.rotated_deg, Some(90));
    assert_eq!(stored.last_known_rel_path, "Bills/2025/turned.png");
    let undone = fx.state.undo_filing(id).expect("undo rename");
    assert_eq!(undone.file.path, "Bills/2025/sideways.png");
    assert_eq!(undone.file.rotated_deg, 90);
    let image = fx.state.get_page_image(id, 0, 100).expect("turned preview");
    assert_eq!((image.width, image.height), (10, 20));
}

#[test]
fn changing_the_date_updates_a_dated_filename_and_undo_puts_everything_back() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-dated-name");
    let (id, _, sha) = import_ready(&fx, "photo.png", 91);
    let old_name = "2026-03-14_Acme-Hardware_claw-hammer-receipt.png";
    file_paper(&fx.state, id, "Receipts", "2026-03-14", old_name);

    let moved = fx
        .state
        .move_file(id, "Bills", Some("2025-02-03"))
        .expect("date change rewrites the dated name");
    assert_eq!(
        moved.file.path,
        "Bills/2025/2025-02-03_Acme-Hardware_claw-hammer-receipt.png"
    );
    assert_eq!(moved.file.date.as_deref(), Some("2025-02-03"));
    assert_eq!(moved.file.year, Some(2025));
    assert_eq!(moved.file.shelf.as_deref(), Some("Bills"));
    assert_eq!(
        read_file(&vault_path(&fx.root, &moved.file.path)),
        synthetic_png(91)
    );
    assert!(!vault_path(&fx.root, "Receipts/2026")
        .join(old_name)
        .exists());
    let undone = fx.state.undo_filing(id).expect("undo the dated move");
    assert_eq!(undone.file.path, format!("Receipts/2026/{old_name}"));
    assert_eq!(undone.file.date.as_deref(), Some("2026-03-14"));
    assert_eq!(undone.file.shelf.as_deref(), Some("Receipts"));
    assert_eq!(undone.restored_name, "original");
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.date.as_deref(), Some("2026-03-14"));
    assert_eq!(
        stored.last_known_rel_path,
        format!("Receipts/2026/{old_name}")
    );
    assert_eq!(find_file_with_hash(&fx.root, &sha).len(), 1);

    // Same year: the date at the front changes too, without changing folder.
    let same_year = fx
        .state
        .move_file(id, "Receipts", Some("2026-03-20"))
        .expect("same-year date change");
    assert_eq!(
        same_year.file.path,
        "Receipts/2026/2026-03-20_Acme-Hardware_claw-hammer-receipt.png"
    );
    assert_eq!(same_year.file.date.as_deref(), Some("2026-03-20"));
    let undone_same_year = fx.state.undo_filing(id).expect("undo same-year change");
    assert_eq!(
        undone_same_year.file.path,
        "Receipts/2026/2026-03-14_Acme-Hardware_claw-hammer-receipt.png"
    );
    assert_eq!(undone_same_year.file.date.as_deref(), Some("2026-03-14"));

    // A different date someone typed is left alone.
    let (typed_id, _, typed_sha) = import_ready(&fx, "typed.png", 92);
    file_paper(
        &fx.state,
        typed_id,
        "Receipts",
        "2026-03-14",
        "2025-01-01_notes.png",
    );
    let typed = fx
        .state
        .move_file(typed_id, "Bills", Some("2025-02-03"))
        .expect("date move with a typed name");
    assert_eq!(typed.file.path, "Bills/2025/2025-01-01_notes.png");
    assert_eq!(typed.file.date.as_deref(), Some("2025-02-03"));
    assert_eq!(
        read_file(&vault_path(&fx.root, &typed.file.path)),
        synthetic_png(92)
    );
    let undone_typed = fx
        .state
        .undo_filing(typed_id)
        .expect("undo typed name move");
    assert_eq!(undone_typed.file.path, "Receipts/2026/2025-01-01_notes.png");
    assert_eq!(undone_typed.file.date.as_deref(), Some("2026-03-14"));
    let _ = typed_sha;

    // A name with no leading date stays as it is.
    let (plain_id, _, _) = import_ready(&fx, "plain.png", 93);
    file_paper(
        &fx.state,
        plain_id,
        "Receipts",
        "2026-03-14",
        "plain receipt.png",
    );
    let plain = fx
        .state
        .move_file(plain_id, "Bills", Some("2025-02-03"))
        .expect("date move with plain name");
    assert_eq!(plain.file.path, "Bills/2025/plain receipt.png");
    assert_eq!(plain.file.date.as_deref(), Some("2025-02-03"));
}

#[test]
fn dated_filename_collision_gets_the_usual_suffix() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-dated-collision");
    let (id, _, _) = import_ready(&fx, "photo.png", 94);
    file_paper(
        &fx.state,
        id,
        "Receipts",
        "2026-03-14",
        "2026-03-14_Acme-Hardware_claw-hammer-receipt.png",
    );
    let (other_id, _, _) = import_ready(&fx, "other.png", 95);
    file_paper(
        &fx.state,
        other_id,
        "Bills",
        "2025-02-03",
        "2025-02-03_Acme-Hardware_claw-hammer-receipt.png",
    );
    let moved = fx
        .state
        .move_file(id, "Bills", Some("2025-02-03"))
        .expect("dated collision gets a suffix");
    assert_eq!(
        moved.file.path,
        "Bills/2025/2025-02-03_Acme-Hardware_claw-hammer-receipt (2).png"
    );
    assert_eq!(
        read_file(&vault_path(
            &fx.root,
            "Bills/2025/2025-02-03_Acme-Hardware_claw-hammer-receipt.png"
        )),
        synthetic_png(95)
    );
    assert_eq!(
        read_file(&vault_path(&fx.root, &moved.file.path)),
        synthetic_png(94)
    );
    let undone = fx.state.undo_filing(id).expect("undo suffixed dated move");
    assert_eq!(
        undone.file.path,
        "Receipts/2026/2026-03-14_Acme-Hardware_claw-hammer-receipt.png"
    );
    assert_eq!(undone.restored_name, "original");
}

#[cfg(debug_assertions)]
#[test]
fn stopped_dated_move_leaves_one_whole_paper_and_restart_fixes_the_index() {
    use std::io;
    let engine = TestEngine::fixed(TOKEN_A);
    let old_name = "2026-03-14_Acme-Hardware_claw-hammer-receipt.png";
    let new_name = "2025-02-03_Acme-Hardware_claw-hammer-receipt.png";
    let faults = [
        fsops_testing::FaultPoint::MidCopyRead,
        fsops_testing::FaultPoint::BeforeVerify,
        fsops_testing::FaultPoint::BeforePublish,
        fsops_testing::FaultPoint::AfterReserveCreate,
        fsops_testing::FaultPoint::AfterPublish,
        fsops_testing::FaultPoint::DeleteSource,
    ];
    for point in faults {
        let fx = fixture_with(engine.clone(), &format!("ligpit-dated-crash-{point:?}"));
        let (id, _, sha) = import_ready(&fx, "photo.png", 96);
        file_paper(&fx.state, id, "Receipts", "2026-03-14", old_name);
        fsops_testing::clear();
        fsops_testing::set_publish_strategy(fsops_testing::PublishStrategy::ForceReserveFallback);
        fsops_testing::set_fault(move |observed| {
            if observed == point {
                Some(io::Error::other("injected stop"))
            } else {
                None
            }
        });
        let result = fx.state.move_file(id, "Bills", Some("2025-02-03"));
        fsops_testing::clear();
        assert!(result.is_err(), "dated move should stop at {point:?}");
        assert_eq!(
            find_file_with_hash(&fx.root, &sha),
            vec![vault_path(&fx.root, &format!("Receipts/2026/{old_name}"))],
            "dated move stopped at {point:?}"
        );
        assert!(!vault_path(&fx.root, &format!("Bills/2025/{new_name}")).exists());
        let Fixture {
            temp: _temp,
            app_data,
            root,
            state,
        } = fx;
        drop(state);
        let restarted = AppState::new(&app_data, engine.clone());
        let receipts = restarted.list_shelf("Receipts").expect("receipts");
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].path, format!("Receipts/2026/{old_name}"));
        assert_eq!(receipts[0].date.as_deref(), Some("2026-03-14"));
        let stored = metadata::read_metadata(&root, &sha)
            .expect("metadata")
            .expect("exists");
        assert_eq!(
            stored.last_known_rel_path,
            format!("Receipts/2026/{old_name}")
        );
        assert_eq!(stored.date.as_deref(), Some("2026-03-14"));
        assert!(restarted.list_shelf("Bills").expect("bills").is_empty());
    }

    // A stop after the move: the new name and date are already saved.
    let fx = fixture_with(engine.clone(), "ligpit-dated-crash-postmeta");
    let (id, _, sha) = import_ready(&fx, "photo.png", 97);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", old_name);
    ligpit_lib::commands::testing::fail_next_post_move_metadata_write();
    let error = fx
        .state
        .move_file(id, "Bills", Some("2025-02-03"))
        .expect_err("post metadata write stops");
    assert_eq!(error.code, "moveFailed");
    assert_eq!(
        find_file_with_hash(&fx.root, &sha),
        vec![vault_path(&fx.root, &format!("Bills/2025/{new_name}"))]
    );
    let Fixture {
        temp: _temp,
        app_data,
        root,
        state,
    } = fx;
    drop(state);
    let restarted = AppState::new(&app_data, engine);
    let bills = restarted.list_shelf("Bills").expect("bills");
    assert_eq!(bills.len(), 1);
    assert_eq!(bills[0].path, format!("Bills/2025/{new_name}"));
    assert_eq!(bills[0].date.as_deref(), Some("2025-02-03"));
    assert_eq!(bills[0].id, id);
    let stored = metadata::read_metadata(&root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.last_known_rel_path, format!("Bills/2025/{new_name}"));
    assert_eq!(stored.date.as_deref(), Some("2025-02-03"));
    assert_no_partials(&root);
}

#[test]
fn same_file_without_follow_compares_identity_without_following_links() {
    let temp = temp_dir("ligpit-same-file");
    let folder = temp.path();
    let source = folder.join("Report.pdf");
    write_file(&source, b"identity bytes");
    let other = folder.join("other.pdf");
    write_file(&other, b"other bytes");
    assert!(fsops::same_file_without_follow(&source, &source));
    assert!(!fsops::same_file_without_follow(&source, &other));
    assert!(!fsops::same_file_without_follow(
        &source,
        &folder.join("missing.pdf")
    ));
    let link = folder.join("link.pdf");
    if make_file_symlink(&source, &link).is_ok() {
        assert!(
            !fsops::same_file_without_follow(&source, &link),
            "a link must not count as the same file"
        );
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        let case_variant = folder.join("REPORT.pdf");
        assert!(fsops::same_file_without_follow(&source, &case_variant));
    }
}

#[cfg(windows)]
#[test]
fn windows_case_only_rename_uses_the_same_file_id_without_following_links() {
    let temp = temp_dir("ligpit-windows-case-rename");
    let folder = temp.path();
    let source = folder.join("Report.pdf");
    write_file(&source, b"windows identity bytes");
    let case_variant = folder.join("REPORT.pdf");
    assert!(
        fsops::same_file_without_follow(&source, &case_variant),
        "a different capitalisation of one file is the same file on NTFS"
    );
    let published = fsops::move_into_dir(&source, folder, "REPORT.pdf")
        .expect("Windows case-only rename should move in one step");
    assert_eq!(published.path, case_variant);
    assert_eq!(read_file(&published.path), b"windows identity bytes");
    assert_eq!(
        entry_names(folder),
        vec!["REPORT.pdf".to_string()],
        "no hidden rename name should be left or needed"
    );

    let other = folder.join("other.pdf");
    write_file(&other, b"a different file");
    assert!(
        !fsops::same_file_without_follow(&published.path, &other),
        "two different files must have different file ids"
    );
    assert!(
        !fsops::same_file_without_follow(&published.path, &folder.join("missing.pdf")),
        "unreadable or missing file information counts as different"
    );
}

#[cfg(windows)]
#[test]
fn windows_two_different_files_have_different_file_ids() {
    let temp = temp_dir("ligpit-windows-two-files");
    let folder = temp.path();
    let first = folder.join("first.pdf");
    let second = folder.join("second.pdf");
    write_file(&first, b"same bytes in two files");
    write_file(&second, b"same bytes in two files");
    assert!(fsops::same_file_without_follow(&first, &first));
    assert!(
        !fsops::same_file_without_follow(&first, &second),
        "two different files with identical bytes must have different file ids"
    );
    assert!(!fsops::same_file_without_follow(&second, &first));
    let published = fsops::move_into_dir(&first, folder, "second.pdf")
        .expect("a taken name still gets the usual suffix");
    assert_eq!(published.path, folder.join("second (2).pdf"));
    assert_eq!(read_file(&second), b"same bytes in two files");
    assert_eq!(read_file(&published.path), b"same bytes in two files");
    assert!(!first.exists());
}

#[test]
fn case_only_rename_uses_one_atomic_rename_without_a_hidden_name() {
    let temp = temp_dir("ligpit-case-rename");
    let dir = temp.path().join("Vault").join("Receipts").join("2026");
    fs::create_dir_all(&dir).expect("folder");
    let src = dir.join("report.pdf");
    write_file(&src, b"moving bytes");
    #[cfg(unix)]
    let before_inode = {
        use std::os::unix::fs::MetadataExt;
        fs::symlink_metadata(&src).expect("stat").ino()
    };
    let published =
        fsops::move_into_dir(&src, &dir, "REPORT.pdf").expect("case-only rename should move");
    assert_eq!(published.path, dir.join("REPORT.pdf"));
    assert_eq!(read_file(&published.path), b"moving bytes");
    assert_eq!(
        entry_names(&dir),
        vec!["REPORT.pdf".to_string()],
        "only the renamed file should exist, with no hidden name left or needed"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            fs::symlink_metadata(&published.path)
                .expect("stat after")
                .ino(),
            before_inode,
            "the same file should be renamed in one step"
        );
    }
}

#[cfg(all(debug_assertions, any(target_os = "macos", windows)))]
#[test]
fn case_only_rename_refuses_plainly_when_the_single_step_fails() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-case-refuse");
    let (id, _, sha) = import_ready(&fx, "photo.png", 101);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "report.png");
    fsops_testing::clear();
    fsops_testing::fail_next_case_only_rename();
    let error = fx
        .state
        .rename_file(id, "REPORT")
        .expect_err("single-step failure must be refused, not hidden");
    fsops_testing::clear();
    assert_error(error, "moveFailed", "capitals");
    assert_eq!(
        fx.state.get_file(id).expect("row").path,
        "Receipts/2026/report.png"
    );
    assert_eq!(
        entry_names(&vault_path(&fx.root, "Receipts/2026")),
        vec!["report.png".to_string()]
    );
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("exists");
    assert_eq!(stored.last_known_rel_path, "Receipts/2026/report.png");
    // Clearing the fault lets the ordinary single step work again.
    let renamed = fx
        .state
        .rename_file(id, "REPORT")
        .expect("rename after failure");
    assert_eq!(renamed.file.path, "Receipts/2026/REPORT.png");
}

#[cfg(target_os = "macos")]
struct CaseSensitiveVolume {
    temp: tempfile::TempDir,
    mount: PathBuf,
    mounted: bool,
}

#[cfg(target_os = "macos")]
impl CaseSensitiveVolume {
    fn create() -> Self {
        use std::process::Command;
        let temp = tempfile::Builder::new()
            .prefix("ligpit-case-apfs-")
            .tempdir_in("/tmp")
            .expect("temp dir under /tmp");
        let image = temp.path().join("case.dmg");
        let mount = temp.path().join("mnt");
        fs::create_dir_all(&mount).expect("mount point");
        let volume = format!("LigpitCase{}", std::process::id());
        let created = Command::new("hdiutil")
            .args([
                "create",
                "-size",
                "16m",
                "-fs",
                "Case-sensitive APFS",
                "-volname",
                &volume,
            ])
            .arg(&image)
            .status()
            .expect("hdiutil create starts");
        assert!(
            created.success(),
            "could not create case-sensitive APFS image"
        );
        let attached = Command::new("hdiutil")
            .args(["attach", "-nobrowse", "-readwrite", "-mountpoint"])
            .arg(&mount)
            .arg(&image)
            .status()
            .expect("hdiutil attach starts");
        assert!(
            attached.success(),
            "could not attach case-sensitive APFS image"
        );
        Self {
            temp,
            mount,
            mounted: true,
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for CaseSensitiveVolume {
    fn drop(&mut self) {
        if self.mounted {
            let _ = std::process::Command::new("hdiutil")
                .args(["detach", "-force"])
                .arg(&self.mount)
                .status();
            self.mounted = false;
        }
        let _ = &self.temp;
    }
}

#[cfg(target_os = "macos")]
#[test]
fn case_sensitive_apfs_disk_keeps_case_only_names_apart_and_suffixes_collisions() {
    let volume = CaseSensitiveVolume::create();
    let dir = volume.mount.join("Vault").join("Receipts").join("2026");
    fs::create_dir_all(&dir).expect("folder on case-sensitive volume");
    let other = dir.join("report.pdf");
    let source = dir.join("Report.pdf");
    write_file(&other, b"other paper");
    write_file(&source, b"moving paper");
    let published = fsops::move_into_dir(&source, &dir, "report.pdf")
        .expect("case collision on case-sensitive disk");
    assert_eq!(published.path, dir.join("report (2).pdf"));
    assert_eq!(read_file(&other), b"other paper");
    assert_eq!(read_file(&published.path), b"moving paper");
    assert!(!source.exists());

    let only = dir.join("Only.pdf");
    write_file(&only, b"only paper");
    let moved =
        fsops::move_into_dir(&only, &dir, "ONLY.pdf").expect("case rename on case-sensitive disk");
    assert_eq!(moved.path, dir.join("ONLY.pdf"));
    assert_eq!(read_file(&moved.path), b"only paper");
    assert!(!only.exists());
    assert!(!dir.join("only.pdf").exists());
    drop(volume);
}

#[test]
fn explorer_select_argument_is_built_purely_for_windows_paths() {
    use ligpit_lib::commands::files::explorer_select_arg;
    let cases = [
        (
            r"C:\Users\Sam\My Papers\file, one.pdf",
            r#"/select,"C:\Users\Sam\My Papers\file, one.pdf""#,
        ),
        (
            r"C:\Users\Sam\My Papers\file.pdf",
            r#"/select,"C:\Users\Sam\My Papers\file.pdf""#,
        ),
        (
            r"C:\Users\Sam\Documents\Café\reçu, final.pdf",
            r#"/select,"C:\Users\Sam\Documents\Café\reçu, final.pdf""#,
        ),
        (
            r"\\?\C:\Users\Sam\My Papers\file, one.pdf",
            r#"/select,"C:\Users\Sam\My Papers\file, one.pdf""#,
        ),
        (
            r"\\?\C:\Users\Sam\Documents\Café\reçu.pdf",
            r#"/select,"C:\Users\Sam\Documents\Café\reçu.pdf""#,
        ),
        (
            r"\\?\UNC\server\share\My Papers\Café, final.pdf",
            r#"/select,"\\server\share\My Papers\Café, final.pdf""#,
        ),
        (
            r"\\?\unc\server\share\lower.pdf",
            r#"/select,"\\server\share\lower.pdf""#,
        ),
        (
            r"\\server\share\plain.pdf",
            r#"/select,"\\server\share\plain.pdf""#,
        ),
    ];
    for (path, expected) in cases {
        assert_eq!(explorer_select_arg(path), expected, "path {path}");
    }
}

#[cfg(unix)]
#[test]
fn reveal_child_is_reaped_in_the_background_without_holding_up_the_command() {
    let pid = ligpit_lib::commands::files::spawn_and_wait_in_background(
        "/bin/sleep",
        &["30".to_string()],
    )
    .expect("spawn sleep");
    let alive = std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    assert!(
        alive,
        "starting the program returned only after it had already finished"
    );
    let status = std::process::Command::new("/bin/kill")
        .args(["-9", &pid.to_string()])
        .status()
        .expect("kill background child");
    assert!(status.success());
    let deadline = Instant::now() + common::WAIT_TIMEOUT;
    loop {
        let alive = std::process::Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if !alive {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "child {pid} was left behind or not reaped"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(debug_assertions)]
#[test]
fn copy_fallback_stop_between_publish_and_delete_restarts_as_two_papers() {
    use std::io;
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-copy-open-case");
    let (id, _, sha) = import_ready(&fx, "photo.png", 111);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let source = vault_path(&fx.root, "Receipts/2026/receipt.png");
    let target_dir = fx.root.join("Bills").join("2026");
    fs::create_dir_all(&target_dir).expect("bills year");
    fsops_testing::clear();
    fsops_testing::set_publish_strategy(fsops_testing::PublishStrategy::ForceReserveFallback);
    fsops_testing::set_fault(|point| {
        if point == fsops_testing::FaultPoint::AfterPublish {
            Some(io::Error::other(
                "simulated stop between publish and delete",
            ))
        } else {
            None
        }
    });
    // Stop fsops directly, as a killed process would: no command cleanup runs,
    // so both the old source and the new published copy stay on disk.
    let err = fsops::move_into_dir(&source, &target_dir, "receipt.png")
        .expect_err("stop after publishing");
    fsops_testing::clear();
    assert!(err.published_path().is_some());
    assert!(source.is_file());
    assert!(target_dir.join("receipt.png").is_file());

    let Fixture {
        temp: _temp,
        app_data,
        root,
        state,
    } = fx;
    drop(state);
    let restarted = AppState::new(&app_data, engine);
    let receipts = restarted.list_shelf("Receipts").expect("receipts");
    let bills = restarted.list_shelf("Bills").expect("bills");
    assert_eq!(receipts.len(), 1, "old place remains listed");
    assert_eq!(bills.len(), 1, "new place is also listed");
    assert_eq!(receipts[0].sha256, sha);
    assert_eq!(bills[0].sha256, sha);
    assert_eq!(
        restarted.search("ALPHA").expect("search").len(),
        2,
        "search shows both copies"
    );
    assert_eq!(
        count_files_with_hash(&root, &sha),
        2,
        "a stop in the copy fallback leaves two whole copies until the journal"
    );
}

fn hold_both_workers(engine: &Arc<TestEngine>, fx: &Fixture) -> (Arc<Gate>, Arc<Gate>) {
    let first = engine.gate_next();
    let second = engine.gate_next();
    let _ = import_image(fx, "held-one.png", &synthetic_png(201));
    assert!(
        first.wait_started(WAIT_TIMEOUT),
        "the first OCR worker should reach its gate"
    );
    let _ = import_image(fx, "held-two.png", &synthetic_png(202));
    assert!(
        second.wait_started(WAIT_TIMEOUT),
        "the second OCR worker should reach its gate"
    );
    (first, second)
}

#[test]
fn a_queued_paper_filed_before_its_turn_is_still_read() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-queued-file");
    let (first, second) = hold_both_workers(&engine, &fx);
    let (id, _, _) = import_image(&fx, "third.png", &synthetic_png(203));
    file_paper(&fx.state, id, "Receipts", "2026-12-22", "third.png");
    first.release();
    second.release();
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let file = fx.state.get_file(id).expect("filed row");
    assert_eq!(file.ocr_state, OcrState::Done);
    assert_eq!(
        fx.state.get_preview_text(id).expect("preview").text,
        TOKEN_A
    );
}

#[test]
fn a_queued_paper_moved_before_its_turn_is_still_read() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-queued-move");
    let (first, second) = hold_both_workers(&engine, &fx);
    let (id, _, _) = import_image(&fx, "third.png", &synthetic_png(204));
    file_paper(&fx.state, id, "Receipts", "2026-12-22", "third.png");
    let moved = fx
        .state
        .move_file(id, "Bills", Some("2026-12-22"))
        .expect("move");
    assert_eq!(moved.file.shelf.as_deref(), Some("Bills"));
    first.release();
    second.release();
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let file = fx.state.get_file(id).expect("moved row");
    assert_eq!(file.ocr_state, OcrState::Done);
    assert_eq!(
        fx.state.get_preview_text(id).expect("preview").text,
        TOKEN_A
    );
}

#[test]
fn a_queued_paper_renamed_before_its_turn_is_still_read() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-queued-rename");
    let (first, second) = hold_both_workers(&engine, &fx);
    let (id, _, _) = import_image(&fx, "third.png", &synthetic_png(205));
    file_paper(&fx.state, id, "Receipts", "2026-12-22", "third.png");
    let renamed = fx.state.rename_file(id, "renamed.png").expect("rename");
    assert_eq!(renamed.file.filename, "renamed.png");
    first.release();
    second.release();
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let file = fx.state.get_file(id).expect("renamed row");
    assert_eq!(file.ocr_state, OcrState::Done);
    assert_eq!(
        fx.state.get_preview_text(id).expect("preview").text,
        TOKEN_A
    );
}

#[test]
fn a_queued_paper_undone_before_its_turn_is_still_read() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-queued-undo");
    let (first, second) = hold_both_workers(&engine, &fx);
    let (id, _, _) = import_image(&fx, "third.png", &synthetic_png(206));
    file_paper(&fx.state, id, "Receipts", "2026-12-22", "third.png");
    let undone = fx.state.undo_filing(id).expect("undo");
    assert!(undone.file.path.starts_with("Inbox/"));
    first.release();
    second.release();
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let file = fx.state.get_file(id).expect("restored row");
    assert_eq!(file.ocr_state, OcrState::Done);
    assert_eq!(
        fx.state.get_preview_text(id).expect("preview").text,
        TOKEN_A
    );
}

#[test]
fn a_paper_filed_while_being_read_is_still_read_after_a_passing_failure() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-running-file-passing");
    let gate = engine.gate_next();
    engine.fail_temporarily(2);
    let (id, _, _) = import_image(&fx, "reading.png", &synthetic_png(207));
    assert!(gate.wait_started(WAIT_TIMEOUT));
    assert_eq!(
        fx.state.get_file(id).expect("row").ocr_state,
        OcrState::Running
    );
    file_paper(&fx.state, id, "Receipts", "2026-12-22", "reading.png");
    gate.release();
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let file = fx.state.get_file(id).expect("filed row");
    assert_eq!(file.path, "Receipts/2026/reading.png");
    assert_eq!(file.ocr_state, OcrState::Done);
    assert_eq!(
        fx.state.get_preview_text(id).expect("preview").text,
        TOKEN_A
    );
}

#[test]
fn read_again_survives_a_move_made_before_reading_starts() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-reread-move-before-start");
    let (id, _, _) = import_ready(&fx, "photo.png", 208);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    engine.set_text(TOKEN_B);
    let (first, second) = hold_both_workers(&engine, &fx);
    fx.state.read_again(id).expect("read again");
    let moved = fx
        .state
        .move_file(id, "Bills", Some("2026-03-14"))
        .expect("move before reading starts");
    assert_eq!(moved.file.path, "Bills/2026/receipt.png");
    let before = engine.calls();
    first.release();
    second.release();
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        engine.calls(),
        before + 1,
        "the forced reread must run at the new path"
    );
    assert_eq!(
        fx.state.get_file(id).expect("row").ocr_state,
        OcrState::Done
    );
    assert_eq!(
        fx.state.get_preview_text(id).expect("preview").text,
        TOKEN_B
    );
}

#[test]
fn renaming_to_only_the_extension_keeps_the_extension() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-rename-dot-ext");
    let (id, _, _) = import_ready(&fx, "photo.png", 83);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let renamed = fx.state.rename_file(id, ".png").expect("rename");
    assert_eq!(renamed.file.filename, "untitled.png");
}

#[test]
fn rename_keeps_the_paper_in_its_own_folder() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-rename-subfolder");
    let folder = vault_path(&fx.root, "Receipts/2025/Car");
    fs::create_dir_all(&folder).expect("subfolder");
    write_file(&folder.join("garage.png"), &synthetic_png(81));
    fx.state.rebuild_index().expect("rebuild");
    let id = fx.state.list_shelf("Receipts").expect("shelf")[0].id;

    let renamed = fx.state.rename_file(id, "tyres.png").expect("rename");
    assert_eq!(renamed.file.path, "Receipts/2025/Car/tyres.png");
    assert!(folder.join("tyres.png").is_file());

    let undone = fx.state.undo_filing(id).expect("undo");
    assert_eq!(undone.file.path, "Receipts/2025/Car/garage.png");
}

#[test]
fn a_new_date_also_reaches_the_identical_copy() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-twin-date");
    let (id, _, _) = import_ready(&fx, "photo.png", 82);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    fs::copy(
        vault_path(&fx.root, "Receipts/2026/receipt.png"),
        vault_path(&fx.root, "Receipts/2026/copy.png"),
    )
    .expect("copy");
    fx.state.rebuild_index().expect("rebuild");
    let find = |name: &str| {
        fx.state
            .list_shelf("Receipts")
            .expect("shelf")
            .into_iter()
            .find(|file| file.filename == name)
            .expect("listed")
    };
    fx.state
        .move_file(find("receipt.png").id, "Receipts", Some("2025-02-03"))
        .expect("new date");
    assert_eq!(find("copy.png").date.as_deref(), Some("2025-02-03"));
}

#[cfg(debug_assertions)]
#[test]
fn a_move_that_cannot_be_put_back_says_the_file_moved() {
    use std::io;
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-cant-put-back");
    let (id, _, sha) = import_ready(&fx, "photo.png", 85);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let old_year = vault_path(&fx.root, "Receipts/2026");
    let moved_path = vault_path(&fx.root, "Bills/2025/receipt.png");
    fsops_testing::clear();
    fsops_testing::set_fault(move |point| {
        if point == fsops_testing::FaultPoint::AfterDirectPublish {
            if old_year.is_dir() {
                fs::remove_dir(&old_year).expect("empty old year folder");
                fs::write(&old_year, b"not a folder").expect("block old year path");
            }
            Some(io::Error::other("injected stop after direct rename"))
        } else {
            None
        }
    });
    let error = fx
        .state
        .move_file(id, "Bills", Some("2025-02-03"))
        .expect_err("the move back is refused");
    fsops_testing::clear();
    assert_eq!(error.code, "moveFailed");
    assert!(
        error.message.starts_with("This file moved, but "),
        "message: {}",
        error.message
    );
    assert!(moved_path.is_file(), "the paper stays where it moved");
    let stored = metadata::read_metadata(&fx.root, &sha)
        .expect("metadata")
        .expect("record exists");
    assert_eq!(stored.last_known_rel_path, "Bills/2025/receipt.png");
    assert_eq!(stored.date.as_deref(), Some("2025-02-03"));
    let row = fx.state.get_file(id).expect("row");
    assert_eq!(row.path, "Bills/2025/receipt.png");
    assert_eq!(row.date.as_deref(), Some("2025-02-03"));
}

#[test]
fn undo_with_a_failed_details_write_does_not_promise_a_repair() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine.clone(), "ligpit-undo-details-failed");
    let (id, _, sha) = import_ready(&fx, "photo.png", 86);
    file_paper(&fx.state, id, "Receipts", "2024-03-14", "receipt.png");
    fx.state
        .move_file(id, "Bills", Some("2025-02-03"))
        .expect("move to 2025");
    ligpit_lib::commands::testing::fail_next_post_move_metadata_write();
    let error = fx
        .state
        .undo_filing(id)
        .expect_err("undo details write fails");
    assert_eq!(error.code, "moveFailed");
    assert!(
        error.message.starts_with("This file moved back, but "),
        "message: {}",
        error.message
    );
    assert!(
        !error.message.contains("will repair"),
        "message must not promise a repair it does not do: {}",
        error.message
    );
    let row = fx.state.get_file(id).expect("row after undo");
    assert_eq!(row.path, "Receipts/2024/receipt.png");
    assert_eq!(row.date.as_deref(), Some("2024-03-14"));
    let Fixture {
        temp: _temp,
        app_data,
        root,
        state,
    } = fx;
    drop(state);
    let restarted = AppState::new(&app_data, engine);
    assert!(restarted.wait_until_ocr_idle(WAIT_TIMEOUT));
    let row = restarted.get_file(id).expect("row after restart");
    assert_eq!(row.path, "Receipts/2024/receipt.png");
    assert_eq!(row.date.as_deref(), Some("2024-03-14"));
    let stored = metadata::read_metadata(&root, &sha)
        .expect("metadata")
        .expect("record exists");
    assert_eq!(stored.last_known_rel_path, "Receipts/2024/receipt.png");
    assert_eq!(stored.date.as_deref(), Some("2024-03-14"));
}

#[test]
fn filing_a_deleted_inbox_paper_takes_it_off_the_desk() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-deleted-inbox-paper");
    let (id, rel, sha) = import_ready(&fx, "photo.png", 87);
    let record = metadata::Metadata::new(&sha, &rel);
    metadata::write_metadata(&fx.root, &record).expect("seed metadata");
    let record_path = metadata::metadata_path(&fx.root, &sha);
    let text_path = metadata::ocr_path(&fx.root, &sha);
    let record_bytes = read_file(&record_path);
    let text_bytes = read_file(&text_path);
    fs::remove_file(vault_path(&fx.root, &rel)).expect("delete the Inbox paper");

    let error = fx
        .state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("deleted paper is gone");
    assert_eq!(error.code, "fileMissing");
    assert_eq!(error.message, "This file isn't here any more.");
    let inbox = fx.state.list_inbox().expect("inbox");
    assert!(
        inbox.iter().all(|file| file.id != id),
        "deleted paper leaves the desk: {inbox:?}"
    );
    assert!(fx.state.get_file(id).is_err(), "index row is gone");
    assert_eq!(read_file(&record_path), record_bytes, "metadata is kept");
    assert_eq!(read_file(&text_path), text_bytes, "text is kept");
}

#[cfg(debug_assertions)]
#[test]
fn filing_and_undo_of_a_file_in_use_say_it_is_open() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-file-in-use");
    let (id, rel, _) = import_ready(&fx, "photo.png", 90);
    let inbox_path = vault_path(&fx.root, &rel);
    let edits = || FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        filename: Some("receipt.png".to_string()),
        ..FileEdits::default()
    };
    fsops_testing::set_fault(|point| {
        if point == fsops_testing::FaultPoint::BeforePublish {
            Some(std::io::Error::from_raw_os_error(32))
        } else {
            None
        }
    });
    let error = fx
        .state
        .file_file(id, edits())
        .expect_err("filing an open file is refused");
    assert_eq!(error.code, "fileInUse");
    assert!(inbox_path.is_file(), "the open paper stays in Inbox");
    assert_eq!(fx.state.get_file(id).expect("row").path, rel);
    fsops_testing::clear();

    let filed = fx.state.file_file(id, edits()).expect("file after close");
    let filed_path = vault_path(&fx.root, &filed.file.path);
    fsops_testing::set_fault(|point| {
        if point == fsops_testing::FaultPoint::BeforePublish {
            Some(std::io::Error::from_raw_os_error(32))
        } else {
            None
        }
    });
    let error = fx
        .state
        .undo_filing(id)
        .expect_err("undo of an open file is refused");
    fsops_testing::clear();
    assert_eq!(error.code, "fileInUse");
    assert!(filed_path.is_file(), "the open paper stays filed");
    assert_eq!(fx.state.get_file(id).expect("row").path, filed.file.path);
    let undone = fx.state.undo_filing(id).expect("undo after close");
    assert_eq!(undone.restored_name, "original");
    assert_eq!(undone.file.path, rel);
}

#[cfg(debug_assertions)]
#[test]
fn undo_of_a_cloud_only_paper_says_it_is_not_downloaded() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-undo-cloud-only");
    let (id, _, _) = import_ready(&fx, "photo.png", 88);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let filed_path = vault_path(&fx.root, "Receipts/2026/receipt.png");
    fsops_testing::mark_cloud_placeholder_for(&filed_path);
    let error = fx
        .state
        .undo_filing(id)
        .expect_err("a cloud-only paper cannot be undone");
    fsops_testing::clear_cloud_placeholder_for(&filed_path);
    assert_eq!(error.code, "notDownloaded");
    assert!(filed_path.is_file(), "the cloud-only paper stays filed");
    assert_eq!(
        fx.state.get_file(id).expect("row").path,
        "Receipts/2026/receipt.png"
    );
}

#[cfg(debug_assertions)]
#[test]
fn adding_a_paper_that_is_only_in_the_cloud_is_a_duplicate() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-add-cloud-only");
    let source = fx.temp.path().join("photo.png");
    write_file(&source, &synthetic_png(89));
    let first = fx
        .state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("first import");
    assert_eq!(first.len(), 1);
    let id = first[0].id.expect("id");
    let rel = first[0].path.clone().expect("rel");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let vault_file = vault_path(&fx.root, &rel);
    write_file(&vault_file, b"");
    fsops_testing::mark_cloud_placeholder_for(&vault_file);
    let second = fx
        .state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("second import");
    fsops_testing::clear_cloud_placeholder_for(&vault_file);
    assert_eq!(second.len(), 1);
    assert_eq!(
        second[0].status,
        ligpit_lib::intake::ImportStatus::Duplicate,
        "the cloud-only copy is already in the Vault: {second:?}"
    );
    assert_eq!(second[0].id, Some(id));
    let inbox = fx.state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 1, "no second copy is put in Inbox: {inbox:?}");
}

#[test]
fn undo_gives_back_a_hand_made_name_exactly() {
    let temp = temp_dir("ligpit-hand-made-name");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let original_rel = "Inbox/two  spaces.png";
    write_file(&vault_path(&root, original_rel), &synthetic_png(91));
    let state = AppState::new(&app_data, TestEngine::fixed(TOKEN_A));
    state.vault_use_existing(&root).expect("vault opens");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let id = state.list_inbox().expect("inbox")[0].id;
    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file")
        .file;
    assert_ne!(filed.path, original_rel);
    let undone = state.undo_filing(id).expect("undo");
    assert_eq!(undone.restored_name, "original");
    assert_eq!(undone.file.path, original_rel);
    assert_eq!(
        read_file(&vault_path(&root, original_rel)),
        synthetic_png(91),
        "the hand-made paper is back under its own name"
    );
}

#[test]
fn a_move_that_cannot_save_details_says_it_moved_and_lists_the_new_place() {
    let engine = TestEngine::fixed(TOKEN_A);
    let fx = fixture_with(engine, "ligpit-move-details-listed");
    let (id, _, _) = import_ready(&fx, "photo.png", 84);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    ligpit_lib::commands::testing::fail_next_post_move_metadata_write();
    let error = fx
        .state
        .move_file(id, "Bills", Some("2025-02-03"))
        .expect_err("details not saved");
    assert_eq!(error.code, "moveFailed");
    assert_eq!(
        error.message,
        "This file moved, but Ligpit couldn't save all its details. It will repair this when it next starts."
    );
    let row = fx.state.get_file(id).expect("row");
    assert_eq!(row.path, "Bills/2025/receipt.png");
    assert_eq!(row.shelf.as_deref(), Some("Bills"));
    assert_eq!(row.date.as_deref(), Some("2025-02-03"));
    let bills = fx.state.list_shelf("Bills").expect("bills");
    assert_eq!(bills.len(), 1);
    assert_eq!(bills[0].path, "Bills/2025/receipt.png");
    assert!(fx
        .state
        .list_shelf("Receipts")
        .expect("receipts")
        .is_empty());

    let undone = fx.state.undo_filing(id).expect("undo");
    assert_eq!(undone.file.path, "Receipts/2026/receipt.png");
    assert_eq!(
        fx.state.get_file(id).expect("row after undo").path,
        "Receipts/2026/receipt.png"
    );
}

#[cfg(debug_assertions)]
#[test]
fn a_file_changed_during_the_move_is_not_filed_or_moved() {
    for filed_first in [false, true] {
        let engine = TestEngine::fixed(TOKEN_A);
        let fx = fixture_with(engine, "ligpit-changed-mid-move");
        let (id, inbox_rel, _) = import_ready(&fx, "photo.png", 101);
        let source_rel = if filed_first {
            file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png")
                .file
                .path
        } else {
            inbox_rel
        };
        let source = vault_path(&fx.root, &source_rel);
        let hooked = source.clone();
        fsops_testing::set_fault(move |point| {
            if point == fsops_testing::FaultPoint::BeforePublish && hooked.exists() {
                let _ = fs::write(&hooked, b"changed while moving");
            }
            None
        });
        let result = if filed_first {
            fx.state.move_file(id, "Bills", None)
        } else {
            fx.state.file_file(
                id,
                FileEdits {
                    shelf: Some("Receipts".into()),
                    ..FileEdits::default()
                },
            )
        };
        fsops_testing::clear();
        assert_eq!(
            result.expect_err("changed file is refused").code,
            "fileChanged"
        );
        assert_eq!(read_file(&source), b"changed while moving");
        assert_eq!(fx.state.get_file(id).expect("row").path, source_rel);
    }
}

#[test]
fn filing_an_already_filed_paper_again_keeps_the_original_undo_step() {
    let fx = fixture_with(TestEngine::fixed(TOKEN_A), "ligpit-file-again-undo");
    let (id, _, _) = import_ready(&fx, "photo.png", 209);
    let filed = file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    let again = file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    assert_eq!(again.file.path, filed.file.path);
    let undone = fx.state.undo_filing(id).expect("undo the original filing");
    assert_eq!(undone.file.path, "Inbox/photo.png");
    assert_eq!(
        read_file(&vault_path(&fx.root, "Inbox/photo.png")),
        synthetic_png(209)
    );
}

#[cfg(debug_assertions)]
#[test]
fn a_filing_move_failure_after_saving_details_leaves_no_new_record() {
    let fx = fixture_with(TestEngine::fixed(TOKEN_A), "ligpit-filing-move-fail");
    let (id, rel, sha) = import_ready(&fx, "photo.png", 210);
    fsops_testing::set_fault(|point| {
        if point == fsops_testing::FaultPoint::BeforePublish {
            Some(std::io::Error::other("injected publish failure"))
        } else {
            None
        }
    });
    let result = fx.state.file_file(
        id,
        FileEdits {
            shelf: Some("Receipts".into()),
            ..FileEdits::default()
        },
    );
    fsops_testing::clear();
    assert_eq!(result.expect_err("failed move").code, "moveFailed");
    assert_eq!(fx.state.get_file(id).expect("row").path, rel);
    assert!(
        metadata::read_metadata(&fx.root, &sha)
            .expect("metadata read")
            .is_none(),
        "a failed move must not leave new metadata behind"
    );
}

#[test]
fn undoing_a_rename_keeps_a_page_turn_made_after_it() {
    let fx = fixture_with(TestEngine::fixed(TOKEN_A), "ligpit-turn-after-rename");
    let (id, _, sha) = import_ready(&fx, "photo.png", 102);
    file_paper(&fx.state, id, "Receipts", "2026-03-14", "receipt.png");
    fx.state.rename_file(id, "other.png").expect("rename");
    fx.state.rotate_file(id, true).expect("turn");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let undone = fx.state.undo_filing(id).expect("undo rename");
    assert_eq!(undone.file.rotated_deg, 90);
    let saved = metadata::read_metadata(&fx.root, &sha)
        .expect("read")
        .expect("record");
    assert_eq!(saved.rotation_deg(), 90);
}
