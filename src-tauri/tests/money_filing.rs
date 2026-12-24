//! Amounts going along with filing, changing and Undo. All fixtures are synthetic.

mod common;

use common::{read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, FileResult, VaultState};
use ligpit_lib::fsops;
#[cfg(debug_assertions)]
use ligpit_lib::fsops::testing as fsops_testing;
use ligpit_lib::metadata;
use ligpit_lib::money::{self, DocKind as MoneyDocKind, MoneyDirection, MoneyRecord, MoneySource};
use ligpit_lib::ocr::{OcrEngine, OcrError, OcrLine, OcrOutput};
use std::collections::HashSet;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const RECEIPT_TEXT: &str = "ACME HARDWARE\nTOTAL PHP 1,250.00\nThank you";
const GUESS_TEXT: &str = "CORNER SHOP\nTOTAL 45.00\nThank you";

static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct TestEngine {
    text: String,
    fail: AtomicBool,
}

impl TestEngine {
    fn fixed(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: text.to_string(),
            fail: AtomicBool::new(false),
        })
    }

    fn set_fail(&self, fail: bool) {
        self.fail.store(fail, Ordering::SeqCst);
    }
}

impl OcrEngine for TestEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(OcrError::Engine);
        }
        Ok(OcrOutput {
            text: self.text.clone(),
            lines: vec![OcrLine {
                text: self.text.clone(),
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

struct GatedEngine {
    text: String,
    state: Mutex<GatedState>,
    changed: Condvar,
}

struct GatedState {
    started: usize,
    released: bool,
}

impl GatedEngine {
    fn new(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: text.to_string(),
            state: Mutex::new(GatedState {
                started: 0,
                released: false,
            }),
            changed: Condvar::new(),
        })
    }

    fn wait_started(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while state.started == 0 {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = self
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
        }
        true
    }

    fn release(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.released = true;
        self.changed.notify_all();
    }
}

impl OcrEngine for GatedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.started += 1;
        self.changed.notify_all();
        while !state.released {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        Ok(OcrOutput {
            text: self.text.clone(),
            lines: vec![OcrLine {
                text: self.text.clone(),
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

struct ScriptedEngine {
    text: String,
    state: Mutex<ScriptedState>,
    changed: Condvar,
}

struct ScriptedState {
    started: usize,
    blocked: HashSet<usize>,
    released: HashSet<usize>,
}

impl ScriptedEngine {
    fn new(text: &str, blocked: &[usize]) -> Arc<Self> {
        Arc::new(Self {
            text: text.to_string(),
            state: Mutex::new(ScriptedState {
                started: 0,
                blocked: blocked.iter().copied().collect(),
                released: HashSet::new(),
            }),
            changed: Condvar::new(),
        })
    }

    fn wait_call(&self, call: usize, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while state.started < call {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = self
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
        }
        true
    }

    fn release_call(&self, call: usize) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.released.insert(call);
        self.changed.notify_all();
    }

    fn release_all(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let calls: Vec<usize> = state.blocked.iter().copied().collect();
        for call in calls {
            state.released.insert(call);
        }
        self.changed.notify_all();
    }
}

impl OcrEngine for ScriptedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.started += 1;
        let call = state.started;
        self.changed.notify_all();
        while state.blocked.contains(&call) && !state.released.contains(&call) {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        Ok(OcrOutput {
            text: self.text.clone(),
            lines: vec![OcrLine {
                text: self.text.clone(),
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
    root: PathBuf,
    state: Arc<AppState>,
}

fn fixture_with(engine: Arc<TestEngine>, prefix: &str) -> Fixture {
    fixture_with_any(engine, prefix)
}

fn fixture_with_any(engine: Arc<dyn OcrEngine + Send + Sync>, prefix: &str) -> Fixture {
    let temp = temp_dir(prefix);
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = Arc::new(AppState::new(&app_data, engine));
    choose_vault(&state, &root);
    Fixture { temp, root, state }
}

fn import_no_wait(fx: &Fixture, name: &str, seed: u8) -> (i64, String, String) {
    import_no_wait_in(&fx.state, fx.temp.path(), name, seed)
}

fn import_no_wait_in(
    state: &AppState,
    source_dir: &Path,
    name: &str,
    seed: u8,
) -> (i64, String, String) {
    let source = source_dir.join(name);
    write_file(&source, &synthetic_png(seed));
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import should succeed");
    assert_eq!(imports.len(), 1);
    (
        imports[0].id.expect("imported id"),
        imports[0].path.clone().expect("imported path"),
        imports[0].sha256.clone().expect("sha"),
    )
}

fn import_ready(fx: &Fixture, name: &str, seed: u8) -> (i64, String, String) {
    let source = fx.temp.path().join(name);
    write_file(&source, &synthetic_png(seed));
    let imports = fx
        .state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import should succeed");
    assert_eq!(imports.len(), 1);
    let id = imports[0].id.expect("imported id");
    let rel = imports[0].path.clone().expect("imported path");
    let sha = imports[0].sha256.clone().expect("sha");
    assert!(
        fx.state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "OCR should finish"
    );
    (id, rel, sha)
}

fn shelf_only(shelf: &str) -> FileEdits {
    FileEdits {
        shelf: Some(shelf.to_string()),
        ..FileEdits::default()
    }
}

fn file_paper(state: &AppState, id: i64, edits: FileEdits) -> FileResult {
    state.file_file(id, edits).expect("filing should succeed")
}

fn money_edits(
    shelf: &str,
    total: &str,
    currency: Option<&str>,
    direction: Option<&str>,
) -> FileEdits {
    FileEdits {
        shelf: Some(shelf.to_string()),
        date: Some("2026-03-14".to_string()),
        store: Some("Acme Hardware".to_string()),
        item: Some("Claw Hammer".to_string()),
        filename: Some("receipt.png".to_string()),
        total_minor: Some(total.to_string()),
        currency: currency.map(str::to_string),
        money_direction: direction.map(str::to_string),
        ..FileEdits::default()
    }
}

fn open_existing(
    app_data: &Path,
    root: &Path,
    engine: Arc<dyn OcrEngine + Send + Sync>,
) -> AppState {
    let state = AppState::new(app_data, engine);
    state.vault_use_existing(root).expect("vault opens");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    state
}

fn filed_metadata(root: &Path, sha: &str, rel: &str, store: &str) {
    let mut record = metadata::Metadata::new(sha, rel);
    record.store = Some(store.to_string());
    record.date = Some("2026-03-14".to_string());
    record.state = "none".to_string();
    record.filed_at_us = Some(1_700_000_000_000_000);
    metadata::write_metadata(root, &record).expect("seed metadata");
}

fn seed_ocr(root: &Path, sha: &str, text: &str) {
    metadata::write_ocr_record(
        root,
        sha,
        &metadata::OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: text.to_string(),
        },
    )
    .expect("seed OCR");
}

fn seed_old_vault(temp: &TempDir) -> (PathBuf, PathBuf, String, String, String) {
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let old_bytes = synthetic_png(11);
    let inbox_bytes = synthetic_png(12);
    write_file(&vault_path(&root, "Receipts/2026/old.png"), &old_bytes);
    write_file(&vault_path(&root, "Inbox/new.png"), &inbox_bytes);
    let old_sha = fsops::sha256_file(&vault_path(&root, "Receipts/2026/old.png")).expect("hash");
    let inbox_sha = fsops::sha256_file(&vault_path(&root, "Inbox/new.png")).expect("hash");
    seed_ocr(&root, &old_sha, RECEIPT_TEXT);
    filed_metadata(&root, &old_sha, "Receipts/2026/old.png", "Acme Hardware");
    seed_ocr(&root, &inbox_sha, RECEIPT_TEXT);
    (
        root,
        app_data,
        old_sha,
        inbox_sha,
        "Receipts/2026/old.png".to_string(),
    )
}

#[test]
fn suggest_money_uses_saved_record_first_and_shows_a_guess_without_saving_it() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-suggest");
    let (id, _, sha) = import_ready(&fx, "receipt.png", 1);
    let view = fx.state.suggest_file(id).expect("suggestion");
    let money = view.money.expect("suggested money");
    assert_eq!(money.total_minor.as_deref(), Some("125000"));
    assert_eq!(money.currency.as_deref(), Some("PHP"));
    assert!(!money.currency_is_guess);
    assert!(
        money::read(&fx.root, &sha).expect("read").is_none(),
        "suggest must never save a record"
    );

    file_paper(&fx.state, id, shelf_only("Receipts"));
    let saved = money::read(&fx.root, &sha)
        .expect("read")
        .expect("saved money");
    assert_eq!(saved.total_minor.as_deref(), Some("125000"));
    assert_eq!(saved.currency.as_deref(), Some("PHP"));
    assert_eq!(saved.source, MoneySource::Read);
    let mut changed = saved.clone();
    changed.total_minor = Some("4321".to_string());
    changed.source = MoneySource::Typed;
    changed.currency = Some("PHP".to_string());
    changed.places = 2;
    money::write(&fx.root, &changed).expect("replace record");
    let view = fx.state.suggest_file(id).expect("suggestion saved");
    let money = view.money.expect("saved money shown");
    assert_eq!(money.total_minor.as_deref(), Some("4321"));

    let guessed = TestEngine::fixed(GUESS_TEXT);
    let fx2 = fixture_with(guessed, "ligpit-money-guess");
    let (php_id, _, _) = import_ready(&fx2, "first.png", 2);
    file_paper(
        &fx2.state,
        php_id,
        money_edits("Receipts", "1000", Some("PHP"), Some("out")),
    );
    let (guess_id, _, guess_sha) = import_ready(&fx2, "guess.png", 3);
    let view = fx2.state.suggest_file(guess_id).expect("guess suggestion");
    let money = view.money.expect("guess money");
    assert_eq!(money.total_minor.as_deref(), Some("4500"));
    assert_eq!(money.currency.as_deref(), Some("PHP"));
    assert!(money.currency_is_guess, "a guess is shown as a guess");
    assert!(
        money::read(&fx2.root, &guess_sha).expect("read").is_none(),
        "a guess is never saved"
    );
    file_paper(&fx2.state, guess_id, shelf_only("Receipts"));
    let saved = money::read(&fx2.root, &guess_sha)
        .expect("read")
        .expect("record saved at filing");
    assert_eq!(saved.currency, None, "the guessed currency is not stored");
    assert_eq!(saved.total_minor.as_deref(), Some("4500"));
    assert_eq!(saved.source, MoneySource::Read);
}

#[test]
fn file_file_saves_typed_money_with_the_paper_and_undo_removes_it() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-file");
    let (id, _, sha) = import_ready(&fx, "receipt.png", 4);
    let result = file_paper(
        &fx.state,
        id,
        money_edits("Receipts", "12345", Some("PHP"), Some("in")),
    );
    assert_eq!(result.file.path, "Receipts/2026/receipt.png");
    let record = money::read(&fx.root, &sha).expect("read").expect("money");
    assert_eq!(record.total_minor.as_deref(), Some("12345"));
    assert_eq!(record.currency.as_deref(), Some("PHP"));
    assert_eq!(record.places, 2);
    assert_eq!(record.money_direction, Some(MoneyDirection::In));
    assert_eq!(record.source, MoneySource::Typed);
    assert_eq!(record.last_known_rel_path, "Receipts/2026/receipt.png");

    let undone = fx.state.undo_filing(id).expect("undo");
    assert_eq!(undone.file.path, "Inbox/receipt.png");
    assert!(
        money::read(&fx.root, &sha).expect("read").is_none(),
        "undo of a first filing removes the money record"
    );
    assert!(metadata::read_metadata(&fx.root, &sha)
        .expect("read")
        .is_none());
}

#[test]
fn invalid_money_fields_fail_before_anything_changes() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-invalid");
    let (id, rel, sha) = import_ready(&fx, "receipt.png", 5);
    let paper_before = read_file(&vault_path(&fx.root, &rel));
    let cases = [
        FileEdits {
            total_minor: Some("12.50".to_string()),
            ..money_edits("Receipts", "1", None, None)
        },
        FileEdits {
            total_minor: Some("1".to_string()),
            ..money_edits("Receipts", "1", Some("ZZZ"), None)
        },
        FileEdits {
            total_minor: Some("1".to_string()),
            ..money_edits("Receipts", "1", None, Some("sideways"))
        },
        FileEdits {
            total_minor: Some("999999999999999999999999".to_string()),
            ..money_edits("Receipts", "1", None, None)
        },
    ];
    for edits in cases {
        let error = fx
            .state
            .file_file(id, edits)
            .expect_err("invalid money refuses");
        assert_eq!(error.code, "invalidAmount", "error: {error:?}");
        assert_eq!(read_file(&vault_path(&fx.root, &rel)), paper_before);
        assert_eq!(fx.state.get_file(id).expect("row").path, rel);
        assert!(metadata::read_metadata(&fx.root, &sha)
            .expect("read")
            .is_none());
        assert!(money::read(&fx.root, &sha).expect("read").is_none());
        assert!(!vault_path(&fx.root, "Receipts/2026/receipt.png").exists());
    }
}

#[test]
fn money_write_failure_restores_metadata_and_leaves_the_paper_in_inbox() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-fail");
    let (id, rel, sha) = import_ready(&fx, "receipt.png", 6);
    let mut old = metadata::Metadata::new(&sha, &rel);
    old.store = Some("Old Store".to_string());
    metadata::write_metadata(&fx.root, &old).expect("seed old");
    let metadata_before = read_file(&metadata::metadata_path(&fx.root, &sha));
    let paper_before = read_file(&vault_path(&fx.root, &rel));
    ligpit_lib::commands::testing::fail_next_money_write();
    let error = fx
        .state
        .file_file(
            id,
            money_edits("Receipts", "9000", Some("PHP"), Some("out")),
        )
        .expect_err("money write fails");
    assert_eq!(error.code, "moneyFailed");
    assert_eq!(read_file(&vault_path(&fx.root, &rel)), paper_before);
    assert_eq!(
        read_file(&metadata::metadata_path(&fx.root, &sha)),
        metadata_before
    );
    assert!(money::read(&fx.root, &sha).expect("read").is_none());
    let row = fx.state.get_file(id).expect("row");
    assert_eq!(row.path, rel);
    assert_eq!(row.shelf, None);
}

#[cfg(debug_assertions)]
#[test]
fn move_failure_restores_previous_metadata_and_money() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-move-fail");
    let (id, rel, sha) = import_ready(&fx, "receipt.png", 7);
    let previous = MoneyRecord::new(&sha, &rel, MoneyDocKind::Receipt, MoneySource::Typed);
    let mut previous = previous;
    previous.total_minor = Some("500".to_string());
    previous.currency = Some("PHP".to_string());
    money::write(&fx.root, &previous).expect("seed money");
    let money_before = read_file(&money::record_path(&fx.root, &sha));
    let paper_before = read_file(&vault_path(&fx.root, &rel));
    fsops_testing::set_fault(|point| {
        if point == fsops_testing::FaultPoint::BeforePublish {
            Some(std::io::Error::other("injected move stop"))
        } else {
            None
        }
    });
    let error = fx
        .state
        .file_file(
            id,
            money_edits("Receipts", "9000", Some("PHP"), Some("out")),
        )
        .expect_err("move fails");
    fsops_testing::clear();
    assert_eq!(error.code, "moveFailed");
    assert_eq!(read_file(&vault_path(&fx.root, &rel)), paper_before);
    assert_eq!(read_file(&money::record_path(&fx.root, &sha)), money_before);
    assert!(metadata::read_metadata(&fx.root, &sha)
        .expect("read")
        .is_none());
    let row = fx.state.get_file(id).expect("row");
    assert_eq!(row.path, rel);
    assert_eq!(row.shelf, None);
}

#[test]
fn undo_restores_previous_money_but_keeps_a_later_change() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-undo");
    let (id, rel, sha) = import_ready(&fx, "receipt.png", 8);
    let mut previous = MoneyRecord::new(&sha, &rel, MoneyDocKind::Receipt, MoneySource::Typed);
    previous.total_minor = Some("500".to_string());
    previous.currency = Some("PHP".to_string());
    previous.places = 2;
    money::write(&fx.root, &previous).expect("seed money");
    let previous_bytes = read_file(&money::record_path(&fx.root, &sha));
    file_paper(
        &fx.state,
        id,
        money_edits("Receipts", "700", Some("PHP"), Some("out")),
    );
    assert_eq!(
        money::read(&fx.root, &sha)
            .expect("read")
            .expect("money")
            .total_minor
            .as_deref(),
        Some("700")
    );
    fx.state.undo_filing(id).expect("undo");
    assert_eq!(
        read_file(&money::record_path(&fx.root, &sha)),
        previous_bytes
    );

    let (id2, _, sha2) = import_ready(&fx, "second.png", 9);
    file_paper(
        &fx.state,
        id2,
        money_edits("Receipts", "800", Some("PHP"), Some("out")),
    );
    fx.state
        .money_set_currency(id2, Some("JPY"))
        .expect("change after filing");
    let changed = money::read(&fx.root, &sha2).expect("read").expect("money");
    fx.state.undo_filing(id2).expect("undo keeps later change");
    let kept = money::read(&fx.root, &sha2)
        .expect("read")
        .expect("kept money");
    assert_eq!(kept.currency.as_deref(), Some("JPY"));
    assert_eq!(kept.total_minor, changed.total_minor);
}

#[test]
fn moved_renamed_and_turned_papers_keep_their_money_record_bytes() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-keep");
    let (id, _, sha) = import_ready(&fx, "receipt.png", 10);
    file_paper(
        &fx.state,
        id,
        money_edits("Receipts", "12345", Some("PHP"), Some("out")),
    );
    let bytes = read_file(&money::record_path(&fx.root, &sha));
    fx.state
        .move_file(id, "Bills", Some("2025-02-03"))
        .expect("move");
    assert_eq!(read_file(&money::record_path(&fx.root, &sha)), bytes);
    fx.state.rename_file(id, "renamed.png").expect("rename");
    assert_eq!(read_file(&money::record_path(&fx.root, &sha)), bytes);
    fx.state.rotate_file(id, true).expect("turn");
    assert_eq!(read_file(&money::record_path(&fx.root, &sha)), bytes);
    assert_eq!(
        money::read(&fx.root, &sha)
            .expect("read")
            .expect("money")
            .total_minor
            .as_deref(),
        Some("12345")
    );
}

#[test]
fn changed_content_carries_the_typed_record_and_keeps_the_old_one() {
    let _serial = test_lock();
    let fx2 = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-changed");
    let (id3, rel3, old_sha3) = import_ready(&fx2, "inbox.png", 16);
    let mut typed = MoneyRecord::new(&old_sha3, &rel3, MoneyDocKind::Receipt, MoneySource::Typed);
    typed.total_minor = Some("2468".to_string());
    typed.currency = Some("PHP".to_string());
    typed.places = 2;
    money::write(&fx2.root, &typed).expect("seed typed");
    let old_bytes3 = read_file(&money::record_path(&fx2.root, &old_sha3));
    write_file(&vault_path(&fx2.root, &rel3), &synthetic_png(17));
    let new_sha3 = fsops::sha256_file(&vault_path(&fx2.root, &rel3)).expect("hash");
    seed_ocr(&fx2.root, &new_sha3, RECEIPT_TEXT);
    let error = fx2
        .state
        .file_file(id3, shelf_only("Receipts"))
        .expect_err("changed file asks to press file again");
    assert_eq!(error.code, "fileChanged");
    assert_eq!(
        read_file(&money::record_path(&fx2.root, &old_sha3)),
        old_bytes3,
        "old record is kept"
    );
    let carried = money::read(&fx2.root, &new_sha3)
        .expect("read")
        .expect("carried record");
    assert_eq!(carried.source, MoneySource::Typed);
    assert_eq!(carried.total_minor.as_deref(), Some("2468"));
    assert_eq!(carried.currency.as_deref(), Some("PHP"));
    assert_eq!(carried.last_known_rel_path, rel3);
}

#[test]
fn changed_paper_accepts_money_edits_and_a_money_write_failure_keeps_new_details_as_before() {
    let _serial = test_lock();
    let fx = fixture_with(
        TestEngine::fixed(RECEIPT_TEXT),
        "ligpit-money-changed-edits",
    );
    let (id, rel, old_sha) = import_ready(&fx, "receipt.png", 21);
    write_file(&vault_path(&fx.root, &rel), &synthetic_png(22));
    let new_sha = fsops::sha256_file(&vault_path(&fx.root, &rel)).expect("hash");
    seed_ocr(&fx.root, &new_sha, RECEIPT_TEXT);
    ligpit_lib::commands::testing::fail_next_money_write();
    let error = fx
        .state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                total_minor: Some("3210".to_string()),
                currency: Some("PHP".to_string()),
                money_direction: Some("out".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("money write fails");
    assert_eq!(error.code, "moneyFailed");
    assert!(metadata::read_metadata(&fx.root, &new_sha)
        .expect("read")
        .is_none());
    assert!(money::read(&fx.root, &new_sha).expect("read").is_none());
    assert!(money::read(&fx.root, &old_sha).expect("read").is_none());
    assert_eq!(fx.state.get_file(id).expect("row").sha256, old_sha);

    let error = fx
        .state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                total_minor: Some("3210".to_string()),
                currency: Some("PHP".to_string()),
                money_direction: Some("in".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("changed paper asks to be filed again");
    assert_eq!(error.code, "fileChanged");
    let saved = money::read(&fx.root, &new_sha)
        .expect("read")
        .expect("new money");
    assert_eq!(saved.source, MoneySource::Typed);
    assert_eq!(saved.total_minor.as_deref(), Some("3210"));
    assert_eq!(saved.currency.as_deref(), Some("PHP"));
    assert_eq!(saved.money_direction, Some(MoneyDirection::In));
    let filed = file_paper(&fx.state, id, shelf_only("Receipts"));
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    let saved = money::read(&fx.root, &new_sha)
        .expect("read")
        .expect("money kept");
    assert_eq!(saved.total_minor.as_deref(), Some("3210"));
    assert_eq!(saved.source, MoneySource::Typed);
}

#[cfg(debug_assertions)]
#[test]
fn metadata_write_failure_before_move_leaves_money_and_paper_as_before() {
    let _serial = test_lock();
    use ligpit_lib::metadata::testing as metadata_testing;
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-meta-fail");
    let (id, rel, sha) = import_ready(&fx, "receipt.png", 23);
    let mut previous = MoneyRecord::new(&sha, &rel, MoneyDocKind::Receipt, MoneySource::Typed);
    previous.total_minor = Some("50".to_string());
    previous.currency = Some("PHP".to_string());
    money::write(&fx.root, &previous).expect("seed money");
    let money_before = read_file(&money::record_path(&fx.root, &sha));
    let paper_before = read_file(&vault_path(&fx.root, &rel));
    metadata_testing::set_replace_hook(|path| {
        if path.components().any(|part| part.as_os_str() == "metadata") {
            Some(std::io::Error::other("injected metadata stop"))
        } else {
            None
        }
    });
    let error = fx
        .state
        .file_file(
            id,
            money_edits("Receipts", "1000", Some("PHP"), Some("out")),
        )
        .expect_err("metadata write fails");
    metadata_testing::clear_replace_hook();
    assert_eq!(error.code, "metadataFailed");
    assert_eq!(read_file(&vault_path(&fx.root, &rel)), paper_before);
    assert_eq!(read_file(&money::record_path(&fx.root, &sha)), money_before);
    assert_eq!(fx.state.get_file(id).expect("row").path, rel);
}

#[test]
fn identical_copies_share_one_record_and_money_edits_show_for_both() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-twins");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let bytes = synthetic_png(18);
    write_file(&vault_path(&root, "Inbox/a.png"), &bytes);
    write_file(&vault_path(&root, "Inbox/b.png"), &bytes);
    let sha = fsops::sha256_file(&vault_path(&root, "Inbox/a.png")).expect("hash");
    seed_ocr(&root, &sha, RECEIPT_TEXT);
    let state = open_existing(&app_data, &root, TestEngine::fixed(RECEIPT_TEXT));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let inbox = state.list_inbox().expect("inbox");
    let a = inbox
        .iter()
        .find(|f| f.path == "Inbox/a.png")
        .expect("a")
        .id;
    let b = inbox
        .iter()
        .find(|f| f.path == "Inbox/b.png")
        .expect("b")
        .id;
    file_paper(
        &state,
        a,
        FileEdits {
            shelf: Some("Receipts".to_string()),
            total_minor: Some("1200".to_string()),
            currency: Some("PHP".to_string()),
            money_direction: Some("out".to_string()),
            ..FileEdits::default()
        },
    );
    file_paper(&state, b, shelf_only("Receipts"));
    let one = money::read(&root, &sha)
        .expect("read")
        .expect("shared record");
    assert_eq!(one.total_minor.as_deref(), Some("1200"));
    assert_eq!(one.source, MoneySource::Typed);
    let views = state.describe_files(&[a, b]).expect("describe");
    for described in &views {
        let money = described
            .suggestion
            .as_ref()
            .expect("suggestion")
            .money
            .as_ref()
            .expect("money");
        assert_eq!(money.total_minor.as_deref(), Some("1200"));
    }
    file_paper(
        &state,
        b,
        FileEdits {
            shelf: Some("Receipts".to_string()),
            ..shelf_only("Receipts")
        },
    );
    // Editing the shared record by currency changes both copies' suggestion.
    state
        .money_set_currency(b, Some("JPY"))
        .expect("set currency");
    let updated = money::read(&root, &sha).expect("read").expect("record");
    assert_eq!(updated.currency.as_deref(), Some("JPY"));
    assert_eq!(updated.total_minor.as_deref(), Some("12"));
}

#[test]
fn money_set_currency_changes_and_rescales_and_refuses_bad_codes() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-set");
    let (id, _, sha) = import_ready(&fx, "receipt.png", 19);
    file_paper(
        &fx.state,
        id,
        money_edits("Receipts", "198000", Some("PHP"), Some("out")),
    );
    fx.state.money_set_currency(id, Some("JPY")).expect("JPY");
    let record = money::read(&fx.root, &sha).expect("read").expect("money");
    assert_eq!(record.currency.as_deref(), Some("JPY"));
    assert_eq!(record.total_minor.as_deref(), Some("1980"));
    assert_eq!(record.places, 0);
    assert_eq!(record.source, MoneySource::Typed);
    fx.state.money_set_currency(id, None).expect("clear");
    let record = money::read(&fx.root, &sha).expect("read").expect("money");
    assert_eq!(record.currency, None);
    assert_eq!(record.total_minor.as_deref(), Some("198000"));
    assert_eq!(record.places, 2);
    assert_eq!(record.source, MoneySource::Typed);
    let bytes = read_file(&money::record_path(&fx.root, &sha));
    let error = fx
        .state
        .money_set_currency(id, Some("ZZZ"))
        .expect_err("bad code");
    assert_eq!(error.code, "invalidAmount");
    assert_eq!(read_file(&money::record_path(&fx.root, &sha)), bytes);
}

#[test]
fn money_set_currency_none_with_no_record_changes_nothing() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-null-noop");
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 29);
    let error = fx
        .state
        .money_set_currency(id, Some("PHP"))
        .expect_err("inbox paper with no record is refused");
    assert_eq!(error.code, "notFiled");
    assert!(money::read(&fx.root, &sha).expect("read").is_none());
    file_paper(&fx.state, id, shelf_only("Receipts"));
    // Filing saved a read record with PHP from the text. Clearing it removes
    // the currency but keeps the record read, not typed.
    fx.state
        .money_set_currency(id, None)
        .expect("clearing currency is fine");
    let record = money::read(&fx.root, &sha).expect("read").expect("record");
    assert_eq!(record.source, MoneySource::Read);
    assert_eq!(record.currency, None);
    // Clearing again changes nothing and rewrites nothing.
    let before = read_file(&money::record_path(&fx.root, &sha));
    fx.state
        .money_set_currency(id, None)
        .expect("clearing nothing is fine");
    assert_eq!(read_file(&money::record_path(&fx.root, &sha)), before);
    // With no saved record at all, choosing nothing creates none.
    money::remove(&fx.root, &sha).expect("remove record");
    fx.state
        .money_set_currency(id, None)
        .expect("clearing with no record is fine");
    assert!(money::read(&fx.root, &sha).expect("read").is_none());
}

#[test]
fn backfill_fills_only_filed_papers_without_touching_typed_or_existing_records() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-backfill");
    let (root, app_data, old_sha, inbox_sha, _) = seed_old_vault(&temp);
    let (typed_sha, typed_bytes) = {
        let bytes = synthetic_png(20);
        let path = vault_path(&root, "Receipts/2026/typed.png");
        write_file(&path, &bytes);
        let typed_sha = fsops::sha256_file(&path).expect("hash");
        seed_ocr(&root, &typed_sha, "TOTAL PHP 99.00");
        filed_metadata(
            &root,
            &typed_sha,
            "Receipts/2026/typed.png",
            "Acme Hardware",
        );
        let mut record = MoneyRecord::new(
            &typed_sha,
            "Receipts/2026/typed.png",
            MoneyDocKind::Receipt,
            MoneySource::Typed,
        );
        record.total_minor = Some("777".to_string());
        record.currency = Some("PHP".to_string());
        record.places = 2;
        money::write(&root, &record).expect("typed record");
        let bytes = read_file(&money::record_path(&root, &typed_sha));
        (typed_sha, bytes)
    };
    let state = open_existing(&app_data, &root, TestEngine::fixed(RECEIPT_TEXT));
    assert!(
        wait_until(WAIT_TIMEOUT, || money::read(&root, &old_sha)
            .ok()
            .flatten()
            .is_some()),
        "backfill finishes old paper"
    );
    let old = money::read(&root, &old_sha)
        .expect("read")
        .expect("backfill record");
    assert_eq!(old.source, MoneySource::Backfill);
    assert_eq!(old.total_minor.as_deref(), Some("125000"));
    assert_eq!(old.currency.as_deref(), Some("PHP"));
    assert!(
        money::read(&root, &inbox_sha).expect("read").is_none(),
        "Inbox papers are not backfilled"
    );
    assert_eq!(
        read_file(&money::record_path(&root, &typed_sha)),
        typed_bytes,
        "typed record is never replaced"
    );
    let old_bytes = read_file(&money::record_path(&root, &old_sha));
    drop(state);
    // Changing OCR text and opening again must not rewrite an existing record.
    seed_ocr(&root, &old_sha, "TOTAL PHP 999.00");
    let state = open_existing(&app_data, &root, TestEngine::fixed("TOTAL PHP 999.00"));
    assert!(wait_until(WAIT_TIMEOUT, || state.vault_status().state
        == VaultState::Ready));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        read_file(&money::record_path(&root, &old_sha)),
        old_bytes,
        "backfill never runs twice"
    );
    assert_eq!(
        read_file(&money::record_path(&root, &typed_sha)),
        typed_bytes
    );
}

#[cfg(debug_assertions)]
#[test]
fn backfill_stops_partway_and_continues_later_without_running_during_filing() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-backfill-stop");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let mut shas = Vec::new();
    for (index, rel) in ["Receipts/2026/a.png", "Receipts/2026/b.png"]
        .iter()
        .enumerate()
    {
        let bytes = synthetic_png(30 + index as u8);
        write_file(&vault_path(&root, rel), &bytes);
        let sha = fsops::sha256_file(&vault_path(&root, rel)).expect("hash");
        seed_ocr(&root, &sha, RECEIPT_TEXT);
        filed_metadata(&root, &sha, rel, "Acme Hardware");
        shas.push(sha);
    }
    let inbox_bytes = synthetic_png(33);
    write_file(&vault_path(&root, "Inbox/new.png"), &inbox_bytes);
    let inbox_sha = fsops::sha256_file(&vault_path(&root, "Inbox/new.png")).expect("hash");
    seed_ocr(&root, &inbox_sha, RECEIPT_TEXT);
    assert!(shas.len() == 2);
    let pause = ligpit_lib::money_backfill::testing::pause_at_index(1);
    let state = open_existing(&app_data, &root, TestEngine::fixed(RECEIPT_TEXT));
    assert!(
        pause.wait_reached(Duration::from_secs(10)),
        "backfill paused"
    );
    // One record exists, the second does not yet.
    let first_done = money::read(&root, &shas[0]).ok().flatten().is_some()
        || money::read(&root, &shas[1]).ok().flatten().is_some();
    let one_missing = money::read(&root, &shas[0]).ok().flatten().is_none()
        || money::read(&root, &shas[1]).ok().flatten().is_none();
    assert!(first_done && one_missing, "stopped partway");
    drop(state);
    let after_stop_missing = shas
        .iter()
        .filter(|sha| money::read(&root, sha).ok().flatten().is_none())
        .count();
    assert_eq!(after_stop_missing, 1, "stopped before finishing the second");
    ligpit_lib::money_backfill::testing::clear();

    let state = open_existing(&app_data, &root, TestEngine::fixed(RECEIPT_TEXT));
    assert!(wait_until(WAIT_TIMEOUT, || {
        shas.iter()
            .all(|sha| money::read(&root, sha).ok().flatten().is_some())
    }));
    assert!(money::read(&root, &inbox_sha).expect("read").is_none());
    drop(state);
    // Now hold a filing paused while a fresh backfill runs on a new folder.
    let temp2 = temp_dir("ligpit-money-backfill-filing");
    let root2 = temp2.path().join("Vault");
    let app_data2 = temp2.path().join("app-data");
    ligpit_lib::vault::create_vault(&root2).expect("vault");
    let old_bytes = synthetic_png(41);
    write_file(&vault_path(&root2, "Receipts/2026/old.png"), &old_bytes);
    let old_sha = fsops::sha256_file(&vault_path(&root2, "Receipts/2026/old.png")).expect("hash");
    seed_ocr(&root2, &old_sha, RECEIPT_TEXT);
    filed_metadata(&root2, &old_sha, "Receipts/2026/old.png", "Acme Hardware");
    let inbox_bytes2 = synthetic_png(42);
    write_file(&vault_path(&root2, "Inbox/filing.png"), &inbox_bytes2);
    let filing_sha = fsops::sha256_file(&vault_path(&root2, "Inbox/filing.png")).expect("hash");
    seed_ocr(&root2, &filing_sha, RECEIPT_TEXT);
    let state2 = Arc::new(open_existing(
        &app_data2,
        &root2,
        TestEngine::fixed(RECEIPT_TEXT),
    ));
    assert!(state2.wait_until_ocr_idle(WAIT_TIMEOUT));
    let filing_id = state2
        .list_inbox()
        .expect("inbox")
        .iter()
        .find(|f| f.path == "Inbox/filing.png")
        .expect("filing row")
        .id;
    let filing_pause = ligpit_lib::commands::testing::pause_next_filing("filing.png");
    let filler_state = Arc::clone(&state2);
    let filler = std::thread::spawn(move || {
        filler_state.file_file(
            filing_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                total_minor: Some("100".to_string()),
                currency: Some("PHP".to_string()),
                money_direction: Some("out".to_string()),
                ..FileEdits::default()
            },
        )
    });
    assert!(filing_pause.wait_started(Duration::from_secs(10)));
    assert!(
        wait_until(WAIT_TIMEOUT, || money::read(&root2, &old_sha)
            .ok()
            .flatten()
            .is_some()),
        "backfill works on old paper while filing is paused"
    );
    assert!(
        money::read(&root2, &filing_sha).ok().flatten().is_none(),
        "backfill leaves the paper being filed alone"
    );
    filing_pause.release();
    let filed = filler.join().expect("join").expect("file succeeds");
    assert!(
        filed.file.path.starts_with("Receipts/2026/"),
        "{}",
        filed.file.path
    );
    let record = money::read(&root2, &filing_sha)
        .expect("read")
        .expect("typed record");
    assert_eq!(record.source, MoneySource::Typed);
    assert_eq!(record.total_minor.as_deref(), Some("100"));
    drop(state2);
}

#[test]
fn old_folder_papers_and_metadata_stay_byte_identical_after_opening() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-old-folder");
    let (root, app_data, old_sha, _inbox_sha, rel) = seed_old_vault(&temp);
    let paper_before = read_file(&vault_path(&root, &rel));
    let inbox_before = read_file(&vault_path(&root, "Inbox/new.png"));
    let metadata_before = read_file(&metadata::metadata_path(&root, &old_sha));
    let state = open_existing(&app_data, &root, TestEngine::fixed(RECEIPT_TEXT));
    assert!(wait_until(WAIT_TIMEOUT, || money::read(&root, &old_sha)
        .ok()
        .flatten()
        .is_some()));
    assert_eq!(read_file(&vault_path(&root, &rel)), paper_before);
    assert_eq!(read_file(&vault_path(&root, "Inbox/new.png")), inbox_before);
    assert_eq!(
        read_file(&metadata::metadata_path(&root, &old_sha)),
        metadata_before
    );
    drop(state);
}

fn damaged_money_bytes(_sha: &str) -> Vec<u8> {
    b"{damaged".to_vec()
}

fn newer_money_bytes(sha: &str) -> Vec<u8> {
    format!(r#"{{"version":2,"sha256":"{sha}","future":true}}"#).into_bytes()
}

#[test]
fn paper_filed_while_reading_is_held_gets_amount_when_reading_finishes() {
    let _serial = test_lock();
    let engine = GatedEngine::new(RECEIPT_TEXT);
    let fx = fixture_with_any(
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
        "ligpit-money-reading-late",
    );
    let (id, _rel, sha) = import_no_wait(&fx, "receipt.png", 60);
    assert!(engine.wait_started(WAIT_TIMEOUT), "reading started");
    file_paper(&fx.state, id, shelf_only("Receipts"));
    assert!(
        money::read(&fx.root, &sha).expect("read").is_none(),
        "no empty record is written before reading finishes"
    );
    engine.release();
    assert!(
        wait_until(Duration::from_secs(10), || money::read(&fx.root, &sha)
            .ok()
            .flatten()
            .is_some_and(|record| record.total_minor.is_some())),
        "the finished reading saves the amount"
    );
    let record = money::read(&fx.root, &sha).expect("read").expect("record");
    assert_eq!(record.total_minor.as_deref(), Some("125000"));
    assert_eq!(record.currency.as_deref(), Some("PHP"));
    assert_eq!(record.source, MoneySource::Read);
}

#[test]
fn paper_filed_before_reading_finishes_gets_amount_after_reopen() {
    let _serial = test_lock();
    let engine = GatedEngine::new(RECEIPT_TEXT);
    let Fixture { temp, root, state } = fixture_with_any(
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
        "ligpit-money-reading-reopen",
    );
    let app_data = temp.path().join("app-data");
    let (id, _rel, sha) = import_no_wait_in(&state, temp.path(), "receipt.png", 61);
    assert!(engine.wait_started(WAIT_TIMEOUT), "reading started");
    file_paper(&state, id, shelf_only("Receipts"));
    assert!(money::read(&root, &sha).expect("read").is_none());
    drop(state);
    engine.release();
    let reopened = open_existing(
        &app_data,
        &root,
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
    );
    assert!(
        wait_until(Duration::from_secs(10), || money::read(&root, &sha)
            .ok()
            .flatten()
            .is_some_and(
                |record| record.total_minor.as_deref() == Some("125000")
            )),
        "reopened session gets the amount after reading finishes"
    );
    drop(reopened);
}

#[test]
fn failed_reading_writes_no_record_until_a_later_reading_works() {
    let _serial = test_lock();
    let engine = TestEngine::fixed(RECEIPT_TEXT);
    engine.set_fail(true);
    let fx = fixture_with(Arc::clone(&engine), "ligpit-money-reading-failed");
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 62);
    file_paper(&fx.state, id, shelf_only("Receipts"));
    assert!(
        money::read(&fx.root, &sha).expect("read").is_none(),
        "a failed reading writes no record"
    );
    drop(fx.state);
    engine.set_fail(true);
    let reopened = open_existing(
        &fx.temp.path().join("app-data"),
        &fx.root,
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
    );
    assert!(reopened.vault_status().state == VaultState::Ready);
    std::thread::sleep(Duration::from_millis(150));
    assert!(
        money::read(&fx.root, &sha).expect("read").is_none(),
        "backfill leaves a failed reading alone"
    );
    engine.set_fail(false);
    reopened.read_again(id).expect("read again");
    assert!(reopened.wait_until_ocr_idle(Duration::from_secs(10)));
    assert!(
        wait_until(Duration::from_secs(10), || money::read(&fx.root, &sha)
            .ok()
            .flatten()
            .is_some_and(
                |record| record.total_minor.as_deref() == Some("125000")
            )),
        "a later successful reading saves the amount"
    );
}

#[test]
fn typed_amount_entered_before_reading_finishes_stays() {
    let _serial = test_lock();
    let engine = GatedEngine::new(RECEIPT_TEXT);
    let fx = fixture_with_any(
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
        "ligpit-money-typed-before-reading",
    );
    let (typed_id, _rel, typed_sha) = import_no_wait(&fx, "typed.png", 63);
    let (plain_id, _rel, plain_sha) = import_no_wait(&fx, "plain.png", 64);
    assert!(engine.wait_started(WAIT_TIMEOUT), "reading started");
    file_paper(
        &fx.state,
        typed_id,
        money_edits("Receipts", "777", Some("PHP"), Some("in")),
    );
    let typed_before = money::read(&fx.root, &typed_sha)
        .expect("read")
        .expect("typed record");
    assert_eq!(typed_before.source, MoneySource::Typed);
    assert_eq!(typed_before.total_minor.as_deref(), Some("777"));
    file_paper(&fx.state, plain_id, shelf_only("Receipts"));
    assert!(
        money::read(&fx.root, &plain_sha).expect("read").is_none(),
        "untyped paper waits for its reading"
    );
    engine.release();
    assert!(
        wait_until(Duration::from_secs(10), || money::read(
            &fx.root, &plain_sha
        )
        .ok()
        .flatten()
        .is_some_and(|record| record.total_minor.is_some())),
        "plain paper gets its read amount later"
    );
    let typed_after = money::read(&fx.root, &typed_sha)
        .expect("read")
        .expect("typed record");
    assert_eq!(typed_after, typed_before, "typed amount stays as typed");
}

#[test]
fn damaged_or_newer_record_never_blocks_filing_changing_or_typed_refusal() {
    let _serial = test_lock();
    for (label, make_bytes) in [
        ("damaged", damaged_money_bytes as fn(&str) -> Vec<u8>),
        ("newer", newer_money_bytes as fn(&str) -> Vec<u8>),
    ] {
        // Filing and Undo leave the bad record byte-for-byte alone.
        let fx = fixture_with(
            TestEngine::fixed(RECEIPT_TEXT),
            &format!("ligpit-money-bad-file-{label}"),
        );
        let (id, rel, sha) = import_ready(&fx, "receipt.png", 65);
        let bad = make_bytes(&sha);
        let money_path = money::record_path(&fx.root, &sha);
        write_file(&money_path, &bad);
        let filed = fx
            .state
            .file_file(id, shelf_only("Receipts"))
            .unwrap_or_else(|error| panic!("{label} filing failed: {error:?}"));
        assert!(filed.file.path.starts_with("Receipts/2026/"));
        assert_eq!(read_file(&money_path), bad, "{label} record untouched");
        let undone = fx
            .state
            .undo_filing(id)
            .unwrap_or_else(|error| panic!("{label} undo failed: {error:?}"));
        assert_eq!(undone.file.path, rel);
        assert_eq!(
            read_file(&money_path),
            bad,
            "{label} record untouched by undo"
        );

        // A changed paper is taken in without touching the old bad record.
        let fx = fixture_with(
            TestEngine::fixed(RECEIPT_TEXT),
            &format!("ligpit-money-bad-change-{label}"),
        );
        let (id, rel, old_sha) = import_ready(&fx, "receipt.png", 66);
        let bad = make_bytes(&old_sha);
        let old_money_path = money::record_path(&fx.root, &old_sha);
        write_file(&old_money_path, &bad);
        write_file(&vault_path(&fx.root, &rel), &synthetic_png(67));
        let new_sha = fsops::sha256_file(&vault_path(&fx.root, &rel)).expect("hash");
        let error = fx
            .state
            .file_file(id, shelf_only("Receipts"))
            .expect_err("changed content asks to file again");
        assert_eq!(error.code, "fileChanged", "{label}: {error:?}");
        assert_eq!(fx.state.get_file(id).expect("row").sha256, new_sha);
        assert_eq!(read_file(&old_money_path), bad);
        assert!(!money::record_path(&fx.root, &new_sha).exists());

        // A typed amount refuses in plain words before anything moves.
        let fx = fixture_with(
            TestEngine::fixed(RECEIPT_TEXT),
            &format!("ligpit-money-bad-typed-{label}"),
        );
        let (id, rel, sha) = import_ready(&fx, "receipt.png", 68);
        filed_metadata(&fx.root, &sha, &rel, "Old Store");
        let metadata_bytes = read_file(&metadata::metadata_path(&fx.root, &sha));
        let paper_bytes = read_file(&vault_path(&fx.root, &rel));
        let bad = make_bytes(&sha);
        let money_path = money::record_path(&fx.root, &sha);
        write_file(&money_path, &bad);
        let error = fx
            .state
            .file_file(
                id,
                money_edits("Receipts", "9000", Some("PHP"), Some("out")),
            )
            .expect_err("typed amount refuses");
        if label == "damaged" {
            assert_eq!(error.code, "moneyFailed");
            assert!(
                error.message.contains("Nothing was changed"),
                "{}",
                error.message
            );
            assert!(error.message.contains("amount"), "{}", error.message);
        } else {
            assert_eq!(error.code, "newerLigpit");
            assert!(error.message.contains("newer Ligpit"), "{}", error.message);
        }
        assert_eq!(read_file(&vault_path(&fx.root, &rel)), paper_bytes);
        assert_eq!(
            read_file(&metadata::metadata_path(&fx.root, &sha)),
            metadata_bytes
        );
        assert_eq!(read_file(&money_path), bad);
        assert_eq!(fx.state.get_file(id).expect("row").path, rel);
        assert!(!vault_path(&fx.root, "Receipts/2026/receipt.png").exists());
    }
}

#[test]
fn undo_restores_paper_and_leaves_a_damaged_or_newer_record_alone() {
    let _serial = test_lock();
    for (label, make_bytes) in [
        ("damaged", damaged_money_bytes as fn(&str) -> Vec<u8>),
        ("newer", newer_money_bytes as fn(&str) -> Vec<u8>),
    ] {
        let fx = fixture_with(
            TestEngine::fixed(RECEIPT_TEXT),
            &format!("ligpit-money-bad-undo-{label}"),
        );
        let (id, rel, sha) = import_ready(&fx, "receipt.png", 69);
        file_paper(
            &fx.state,
            id,
            money_edits("Receipts", "700", Some("PHP"), Some("out")),
        );
        let money_path = money::record_path(&fx.root, &sha);
        let bad = make_bytes(&sha);
        write_file(&money_path, &bad);
        let undone = fx
            .state
            .undo_filing(id)
            .unwrap_or_else(|error| panic!("{label} undo failed: {error:?}"));
        assert_eq!(undone.file.path, rel);
        assert_eq!(fx.state.get_file(id).expect("row").path, rel);
        assert_eq!(read_file(&money_path), bad);
        assert!(metadata::read_metadata(&fx.root, &sha)
            .expect("read")
            .is_none());
    }
}

#[test]
fn disk_refusal_saving_self_read_amount_still_files_and_backfill_fills_later() {
    let _serial = test_lock();
    use ligpit_lib::metadata::testing as metadata_testing;
    let Fixture { temp, root, state } = fixture_with(
        TestEngine::fixed(RECEIPT_TEXT),
        "ligpit-money-read-write-fail",
    );
    let app_data = temp.path().join("app-data");
    let (id, _rel, sha) = import_no_wait_in(&state, temp.path(), "receipt.png", 70);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    metadata_testing::set_replace_hook(|path| {
        if path.components().any(|part| part.as_os_str() == "money") {
            Some(std::io::Error::other("injected money stop"))
        } else {
            None
        }
    });
    let filed = state
        .file_file(id, shelf_only("Receipts"))
        .expect("paper is filed even when its read amount cannot be saved");
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    metadata_testing::clear_replace_hook();
    assert!(money::read(&root, &sha).expect("read").is_none());
    drop(state);
    let reopened = open_existing(&app_data, &root, TestEngine::fixed(RECEIPT_TEXT));
    assert!(
        wait_until(Duration::from_secs(10), || money::read(&root, &sha)
            .ok()
            .flatten()
            .is_some_and(
                |record| record.total_minor.as_deref() == Some("125000")
            )),
        "backfill writes the amount later"
    );
    drop(reopened);
}

#[test]
fn post_move_money_failure_still_files_a_self_read_paper() {
    let _serial = test_lock();
    let Fixture { temp, root, state } = fixture_with(
        TestEngine::fixed(RECEIPT_TEXT),
        "ligpit-money-post-write-fail",
    );
    let app_data = temp.path().join("app-data");
    let (id, _rel, sha) = import_no_wait_in(&state, temp.path(), "receipt.png", 71);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    ligpit_lib::commands::testing::fail_next_post_move_money_write();
    let filed = state
        .file_file(id, shelf_only("Receipts"))
        .expect("paper is filed even when the post-move amount save fails");
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    drop(state);
    let reopened = open_existing(&app_data, &root, TestEngine::fixed(RECEIPT_TEXT));
    assert!(
        wait_until(Duration::from_secs(10), || money::read(&root, &sha)
            .ok()
            .flatten()
            .is_some_and(
                |record| record.total_minor.as_deref() == Some("125000")
            )),
        "the amount is saved or backfilled later"
    );
    drop(reopened);
}

#[test]
fn money_set_currency_on_filed_paper_without_record_uses_saved_text_amount() {
    let _serial = test_lock();
    let fx = fixture_with(
        TestEngine::fixed(RECEIPT_TEXT),
        "ligpit-money-set-no-record",
    );
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 72);
    file_paper(&fx.state, id, shelf_only("Receipts"));
    money::remove(&fx.root, &sha).expect("remove record");
    fx.state
        .money_set_currency(id, Some("JPY"))
        .expect("set currency");
    let record = money::read(&fx.root, &sha)
        .expect("read")
        .expect("typed record");
    assert_eq!(record.source, MoneySource::Typed);
    assert_eq!(record.currency.as_deref(), Some("JPY"));
    assert_eq!(record.places, 0);
    assert_eq!(record.total_minor.as_deref(), Some("1250"));
}

#[test]
fn money_set_currency_before_reading_keeps_currency_until_later_reading_fills_amount() {
    let _serial = test_lock();
    let engine = GatedEngine::new(RECEIPT_TEXT);
    let fx = fixture_with_any(
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
        "ligpit-money-currency-late-read",
    );
    let (id, _rel, sha) = import_no_wait(&fx, "receipt.png", 73);
    assert!(engine.wait_started(WAIT_TIMEOUT), "reading started");
    file_paper(&fx.state, id, shelf_only("Receipts"));
    fx.state
        .money_set_currency(id, Some("JPY"))
        .expect("choose currency");
    let before = money::read(&fx.root, &sha)
        .expect("read")
        .expect("typed currency record");
    assert_eq!(before.source, MoneySource::Typed);
    assert_eq!(before.currency.as_deref(), Some("JPY"));
    assert_eq!(before.total_minor, None);
    engine.release();
    assert!(
        wait_until(Duration::from_secs(10), || money::read(&fx.root, &sha)
            .ok()
            .flatten()
            .is_some_and(|record| record.total_minor.is_some())),
        "later reading fills the amount"
    );
    let after = money::read(&fx.root, &sha)
        .expect("read")
        .expect("filled record");
    assert_eq!(after.source, MoneySource::Typed);
    assert_eq!(after.currency.as_deref(), Some("JPY"));
    assert_eq!(after.places, 0);
    assert_eq!(after.total_minor.as_deref(), Some("1250"));
    assert_eq!(after.money_direction, None, "only the amount is filled");
}

#[test]
fn suggestions_read_currency_records_once_per_session() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-cache-reads");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let typed_count = 12usize;
    for index in 0..typed_count {
        let rel = format!("Receipts/2026/typed-{index}.png");
        let bytes = synthetic_png(100 + index as u8);
        write_file(&vault_path(&root, &rel), &bytes);
        let sha = fsops::sha256_file(&vault_path(&root, &rel)).expect("hash");
        seed_ocr(&root, &sha, RECEIPT_TEXT);
        let mut meta = metadata::Metadata::new(&sha, &rel);
        meta.store = Some(format!("Shop {index}"));
        meta.date = Some("2026-03-14".to_string());
        meta.state = "none".to_string();
        meta.filed_at_us = Some(1_700_000_000_000_000 + index as i64);
        metadata::write_metadata(&root, &meta).expect("metadata");
        let mut record = MoneyRecord::new(&sha, &rel, MoneyDocKind::Receipt, MoneySource::Typed);
        record.total_minor = Some("100".to_string());
        record.currency = Some(if index % 2 == 0 { "PHP" } else { "JPY" }.to_string());
        record.places = if record.currency.as_deref() == Some("JPY") {
            0
        } else {
            2
        };
        money::write(&root, &record).expect("typed record");
    }
    let guess_rel = "Inbox/guess.png";
    write_file(&vault_path(&root, guess_rel), &synthetic_png(140));
    let guess_sha = fsops::sha256_file(&vault_path(&root, guess_rel)).expect("hash");
    seed_ocr(&root, &guess_sha, GUESS_TEXT);
    let state = open_existing(&app_data, &root, TestEngine::fixed(GUESS_TEXT));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            money::testing::choice_cache_ready(&root)
        }),
        "the background thread loads the choice list after opening"
    );
    let id = state
        .list_inbox()
        .expect("inbox")
        .iter()
        .find(|file| file.path == guess_rel)
        .expect("guess row")
        .id;
    money::testing::reset_reads();
    metadata::testing::reset_reads();
    let first = state.suggest_file(id).expect("first suggestion");
    let first_money_reads = money::testing::read_count();
    let first_metadata_reads = metadata::testing::read_count();
    assert!(
        first_money_reads <= 2,
        "the first suggestion uses the background list: {first_money_reads}"
    );
    assert!(
        first_metadata_reads <= 3,
        "the first suggestion reads saved details at most a few times: {first_metadata_reads}"
    );
    let money = first.money.expect("guessed money");
    assert_eq!(money.currency.as_deref(), Some("JPY"));
    assert!(money.currency_is_guess);
    for round in 0..5 {
        money::testing::reset_reads();
        metadata::testing::reset_reads();
        let view = state.suggest_file(id).expect("suggestion");
        assert!(view.money.is_some());
        let money_reads = money::testing::read_count();
        let metadata_reads = metadata::testing::read_count();
        assert!(
            money_reads <= 2,
            "suggestion {round} read money records {money_reads} times"
        );
        assert!(
            metadata_reads <= 3,
            "suggestion {round} read saved details {metadata_reads} times"
        );
    }
}

#[test]
fn currency_choices_cache_updates_with_records_and_drops_on_rebuild() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-cache-update");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let a_rel = "Receipts/2026/a.png";
    write_file(&vault_path(&root, a_rel), &synthetic_png(150));
    let a_sha = fsops::sha256_file(&vault_path(&root, a_rel)).expect("hash");
    seed_ocr(&root, &a_sha, RECEIPT_TEXT);
    let mut a_meta = metadata::Metadata::new(&a_sha, a_rel);
    a_meta.store = Some("Shop A".to_string());
    a_meta.date = Some("2026-03-14".to_string());
    a_meta.state = "none".to_string();
    a_meta.filed_at_us = Some(1_700_000_000_000_000);
    metadata::write_metadata(&root, &a_meta).expect("a metadata");
    let mut a_record = MoneyRecord::new(&a_sha, a_rel, MoneyDocKind::Receipt, MoneySource::Typed);
    a_record.total_minor = Some("100".to_string());
    a_record.currency = Some("PHP".to_string());
    a_record.places = 2;
    money::write(&root, &a_record).expect("a record");

    let b_rel = "Receipts/2026/b.png";
    write_file(&vault_path(&root, b_rel), &synthetic_png(151));
    let b_sha = fsops::sha256_file(&vault_path(&root, b_rel)).expect("hash");
    let mut b_meta = metadata::Metadata::new(&b_sha, b_rel);
    b_meta.store = Some("Shop B".to_string());
    b_meta.date = Some("2026-03-14".to_string());
    b_meta.state = "none".to_string();
    b_meta.filed_at_us = Some(1_700_000_000_001_000);
    metadata::write_metadata(&root, &b_meta).expect("b metadata");

    let guess_rel = "Inbox/guess.png";
    write_file(&vault_path(&root, guess_rel), &synthetic_png(152));
    let guess_sha = fsops::sha256_file(&vault_path(&root, guess_rel)).expect("hash");
    seed_ocr(&root, &guess_sha, GUESS_TEXT);
    let state = open_existing(&app_data, &root, TestEngine::fixed(GUESS_TEXT));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::testing::choice_cache_ready(&root)
    }));
    let id = state
        .list_inbox()
        .expect("inbox")
        .iter()
        .find(|file| file.path == guess_rel)
        .expect("guess row")
        .id;
    let guessed_currency = |state: &AppState| {
        state
            .suggest_file(id)
            .expect("suggest")
            .money
            .expect("money")
            .currency
    };
    assert_eq!(guessed_currency(&state).as_deref(), Some("PHP"));

    let mut b_record = MoneyRecord::new(&b_sha, b_rel, MoneyDocKind::Receipt, MoneySource::Typed);
    b_record.total_minor = Some("100".to_string());
    b_record.currency = Some("JPY".to_string());
    b_record.places = 0;
    money::write(&root, &b_record).expect("b typed record");
    assert_eq!(guessed_currency(&state).as_deref(), Some("JPY"));
    money::remove(&root, &b_sha).expect("remove b");
    assert_eq!(guessed_currency(&state).as_deref(), Some("PHP"));

    // A file changed outside this app is picked up after a scan clears the cache.
    let mut external = a_record.clone();
    external.currency = Some("EUR".to_string());
    external.places = 2;
    let external_bytes = serde_json::to_vec_pretty(&external).expect("json");
    write_file(&money::record_path(&root, &a_sha), &external_bytes);
    assert_eq!(guessed_currency(&state).as_deref(), Some("PHP"));
    state.rebuild_index().expect("rebuild");
    assert_eq!(guessed_currency(&state).as_deref(), Some("EUR"));
}

#[cfg(debug_assertions)]
#[test]
fn swapped_contents_do_not_deadlock_two_filings() {
    let _serial = test_lock();
    let fx = fixture_with(
        TestEngine::fixed(RECEIPT_TEXT),
        "ligpit-money-swapped-gates",
    );
    let (id_a, rel_a, sha_a) = import_ready(&fx, "a.png", 160);
    let (id_b, rel_b, sha_b) = import_ready(&fx, "b.png", 161);
    assert_ne!(sha_a, sha_b);
    let bytes_a = read_file(&vault_path(&fx.root, &rel_a));
    let bytes_b = read_file(&vault_path(&fx.root, &rel_b));
    write_file(&vault_path(&fx.root, &rel_a), &bytes_b);
    write_file(&vault_path(&fx.root, &rel_b), &bytes_a);

    let pause_a = ligpit_lib::commands::testing::pause_next_filing("Inbox/a.png");
    let pause_b = ligpit_lib::commands::testing::pause_next_filing("Inbox/b.png");
    let (sender, receiver) = mpsc::channel();
    let state_a = Arc::clone(&fx.state);
    let sender_a = sender.clone();
    std::thread::spawn(move || {
        let result = state_a
            .file_file(id_a, shelf_only("Receipts"))
            .map(|filed| filed.file.path)
            .map_err(|error| (error.code, error.message));
        let _ = sender_a.send(("a", result));
    });
    let state_b = Arc::clone(&fx.state);
    std::thread::spawn(move || {
        let result = state_b
            .file_file(id_b, shelf_only("Receipts"))
            .map(|filed| filed.file.path)
            .map_err(|error| (error.code, error.message));
        let _ = sender.send(("b", result));
    });
    assert!(pause_a.wait_started(WAIT_TIMEOUT), "first filing paused");
    assert!(pause_b.wait_started(WAIT_TIMEOUT), "second filing paused");
    pause_a.release();
    pause_b.release();
    let mut outcomes = Vec::new();
    for _ in 0..2 {
        let (label, result) = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("both filings finish without locking each other out");
        let (code, _message) = result.expect_err("changed file asks to press File again");
        assert_eq!(code, "fileChanged", "filing {label}");
        outcomes.push(label);
    }
    outcomes.sort();
    assert_eq!(outcomes, vec!["a", "b"]);
}

#[cfg(debug_assertions)]
#[test]
fn paused_fill_does_not_overwrite_a_typed_amount() {
    let _serial = test_lock();
    let engine = GatedEngine::new(RECEIPT_TEXT);
    let fx = fixture_with_any(
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
        "ligpit-money-fill-typed-pause",
    );
    let (id, _rel, sha) = import_no_wait(&fx, "receipt.png", 170);
    assert!(engine.wait_started(WAIT_TIMEOUT), "reading started");
    file_paper(&fx.state, id, shelf_only("Receipts"));
    fx.state
        .money_set_currency(id, Some("PHP"))
        .expect("choose currency before reading finishes");
    let before = money::read(&fx.root, &sha)
        .expect("read")
        .expect("typed currency record");
    assert_eq!(before.source, MoneySource::Typed);
    assert_eq!(before.currency.as_deref(), Some("PHP"));
    assert_eq!(before.total_minor, None);

    let pause = ligpit_lib::money_backfill::testing::pause_before_fill(&sha);
    ligpit_lib::money_backfill::testing::reset_fills_done();
    engine.release();
    assert!(pause.wait_reached(WAIT_TIMEOUT), "fill paused");

    let mut typed = money::read(&fx.root, &sha)
        .expect("read")
        .expect("typed record before amount");
    typed.total_minor = Some("4321".to_string());
    typed.source = MoneySource::Typed;
    money::write(&fx.root, &typed).expect("type a different amount");
    pause.release();
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            ligpit_lib::money_backfill::testing::fills_done() >= 1
        }),
        "the fill finishes after the pause"
    );
    let after = money::read(&fx.root, &sha)
        .expect("read")
        .expect("final record");
    assert_eq!(after.total_minor.as_deref(), Some("4321"));
    assert_eq!(after.currency.as_deref(), Some("PHP"));
    assert_eq!(after.source, MoneySource::Typed);
    ligpit_lib::money_backfill::testing::clear();
}

#[cfg(debug_assertions)]
#[test]
fn reading_finishing_during_filing_gets_amount_without_reopen() {
    let _serial = test_lock();
    let engine = ScriptedEngine::new(RECEIPT_TEXT, &[1, 2, 3]);
    let fx = fixture_with_any(
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
        "ligpit-money-reading-during-filing",
    );
    let (id, _rel, sha) = import_no_wait(&fx, "receipt.png", 171);
    assert!(engine.wait_call(1, WAIT_TIMEOUT), "reading started");
    let state = Arc::clone(&fx.state);
    let pause = ligpit_lib::commands::testing::pause_next_filing_after_reading("receipt.png");
    let filer = std::thread::spawn(move || state.file_file(id, shelf_only("Receipts")));
    assert!(
        pause.wait_started(WAIT_TIMEOUT),
        "filing paused after checking the reading"
    );
    import_no_wait(&fx, "blocker-one.png", 172);
    assert!(engine.wait_call(2, WAIT_TIMEOUT), "first blocker started");
    import_no_wait(&fx, "blocker-two.png", 173);
    engine.release_call(1);
    assert!(
        engine.wait_call(3, WAIT_TIMEOUT),
        "both reading workers are busy, so a reread would wait"
    );
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            metadata::read_ocr_record(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| record.state == "done")
        }),
        "the paper's reading finishes while filing is paused"
    );
    pause.release();
    let filed = filer.join().expect("join").expect("filing succeeds");
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    let filled = wait_until(Duration::from_secs(2), || {
        money::read(&fx.root, &sha)
            .ok()
            .flatten()
            .is_some_and(|record| record.total_minor.as_deref() == Some("125000"))
    });
    engine.release_all();
    let _ = fx.state.wait_until_ocr_idle(Duration::from_secs(5));
    assert!(
        filled,
        "the reading that finished during filing is filled without reopening or rereading"
    );
}

#[cfg(debug_assertions)]
#[test]
fn reading_cache_keeps_32_hashes_and_clears_between_sessions() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-reading-cache-cap");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    for index in 0..40u8 {
        let rel = format!("Inbox/paper-{index:02}.png");
        write_file(&vault_path(&root, &rel), &synthetic_png(index));
        let sha = fsops::sha256_file(&vault_path(&root, &rel)).expect("hash");
        seed_ocr(
            &root,
            &sha,
            &format!("SHOP {index}\nTOTAL PHP {}.00\nThank you", index + 1),
        );
    }
    let state = open_existing(&app_data, &root, TestEngine::fixed(RECEIPT_TEXT));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let rows = state.list_inbox().expect("inbox");
    assert_eq!(rows.len(), 40);
    for row in &rows {
        state.suggest_file(row.id).expect("suggest each paper");
    }
    let (entries, text_bytes) =
        ligpit_lib::commands::testing::money_reading_cache_stats(&state, &root);
    assert_eq!(entries, 32, "the reading cache keeps at most 32 papers");
    assert_eq!(
        text_bytes, 0,
        "the reading cache keeps a hash, not the text of each paper"
    );
    drop(state);

    let reopened = open_existing(&app_data, &root, TestEngine::fixed(RECEIPT_TEXT));
    let (entries_after, text_after) =
        ligpit_lib::commands::testing::money_reading_cache_stats(&reopened, &root);
    assert_eq!(
        (entries_after, text_after),
        (0, 0),
        "opening the folder starts with an empty reading cache"
    );
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
}

#[cfg(debug_assertions)]
#[test]
fn reading_cache_is_not_shared_between_open_folders() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-reading-cache-sessions");
    let mut fixtures = Vec::new();
    for index in 0..2u8 {
        let root = temp.path().join(format!("Vault-{index}"));
        let app_data = temp.path().join(format!("app-data-{index}"));
        ligpit_lib::vault::create_vault(&root).expect("vault");
        let rel = format!("Inbox/paper-{index}.png");
        write_file(&vault_path(&root, &rel), &synthetic_png(210 + index));
        let sha = fsops::sha256_file(&vault_path(&root, &rel)).expect("hash");
        seed_ocr(
            &root,
            &sha,
            &format!("SHOP {index}\nTOTAL PHP 12.00\nThank you"),
        );
        let state = open_existing(&app_data, &root, TestEngine::fixed(RECEIPT_TEXT));
        assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
        let id = state
            .list_inbox()
            .expect("inbox")
            .iter()
            .find(|row| row.path == rel)
            .expect("row")
            .id;
        fixtures.push((root, state, id));
    }
    fixtures[0]
        .1
        .suggest_file(fixtures[0].2)
        .expect("suggest a");
    assert_eq!(
        ligpit_lib::commands::testing::money_reading_cache_stats(&fixtures[0].1, &fixtures[0].0),
        (1, 0)
    );
    fixtures[1]
        .1
        .suggest_file(fixtures[1].2)
        .expect("suggest b");
    assert_eq!(
        ligpit_lib::commands::testing::money_reading_cache_stats(&fixtures[1].1, &fixtures[1].0),
        (1, 0)
    );
    assert_eq!(
        ligpit_lib::commands::testing::money_reading_cache_stats(&fixtures[0].1, &fixtures[0].0),
        (1, 0),
        "one open folder's reading cache is not cleared by another folder"
    );
}

#[cfg(debug_assertions)]
#[test]
fn choice_cache_rechecks_after_a_record_is_written_during_its_load() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-choice-load-race");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");

    let a_rel = "Receipts/2026/a.png";
    write_file(&vault_path(&root, a_rel), &synthetic_png(220));
    let a_sha = fsops::sha256_file(&vault_path(&root, a_rel)).expect("hash");
    seed_ocr(&root, &a_sha, RECEIPT_TEXT);
    let mut a_meta = metadata::Metadata::new(&a_sha, a_rel);
    a_meta.store = Some("Shop A".to_string());
    a_meta.date = Some("2026-03-14".to_string());
    a_meta.state = "none".to_string();
    a_meta.filed_at_us = Some(1_700_000_000_000_000);
    metadata::write_metadata(&root, &a_meta).expect("a metadata");
    let mut a_record = MoneyRecord::new(&a_sha, a_rel, MoneyDocKind::Receipt, MoneySource::Typed);
    a_record.total_minor = Some("100".to_string());
    a_record.currency = Some("PHP".to_string());
    a_record.places = 2;
    money::write(&root, &a_record).expect("a record");

    let b_rel = "Receipts/2026/b.png";
    write_file(&vault_path(&root, b_rel), &synthetic_png(221));
    let b_sha = fsops::sha256_file(&vault_path(&root, b_rel)).expect("hash");
    seed_ocr(&root, &b_sha, RECEIPT_TEXT);
    let mut b_meta = metadata::Metadata::new(&b_sha, b_rel);
    b_meta.store = Some("Shop B".to_string());
    b_meta.date = Some("2026-03-14".to_string());
    b_meta.state = "none".to_string();
    b_meta.filed_at_us = Some(1_700_000_001_000_000);
    metadata::write_metadata(&root, &b_meta).expect("b metadata");

    let guess_rel = "Inbox/guess.png";
    write_file(&vault_path(&root, guess_rel), &synthetic_png(222));
    let guess_sha = fsops::sha256_file(&vault_path(&root, guess_rel)).expect("hash");
    seed_ocr(&root, &guess_sha, GUESS_TEXT);

    let pause = money::testing::pause_next_choice_cache_load();
    let state = Arc::new(open_existing(
        &app_data,
        &root,
        TestEngine::fixed(GUESS_TEXT),
    ));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let id = state
        .list_inbox()
        .expect("inbox")
        .iter()
        .find(|row| row.path == guess_rel)
        .expect("guess row")
        .id;
    let suggesting_state = Arc::clone(&state);
    let suggestion = std::thread::spawn(move || suggesting_state.suggest_file(id));
    assert!(
        pause.wait_reached(WAIT_TIMEOUT),
        "the choice list read is paused"
    );
    let mut b_record = MoneyRecord::new(&b_sha, b_rel, MoneyDocKind::Receipt, MoneySource::Typed);
    b_record.total_minor = Some("100".to_string());
    b_record.currency = Some("JPY".to_string());
    b_record.places = 0;
    money::write(&root, &b_record).expect("write b while the list is paused");
    pause.release();
    let _ = suggestion.join();

    let guessed_currency = |state: &AppState| {
        state
            .suggest_file(id)
            .expect("suggest")
            .money
            .expect("money")
            .currency
    };
    assert!(
        wait_until(Duration::from_secs(5), || {
            guessed_currency(&state).as_deref() == Some("JPY")
        }),
        "the record written during the paused list read is included"
    );
}

#[cfg(debug_assertions)]
#[test]
fn choice_cache_loads_in_the_background_per_folder() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-choice-background");
    let mut roots = Vec::new();
    let mut states = Vec::new();
    for (index, currency, places) in [(0u8, "PHP", 2u8), (1, "JPY", 0)] {
        let root = temp.path().join(format!("Vault-{index}"));
        let app_data = temp.path().join(format!("app-data-{index}"));
        ligpit_lib::vault::create_vault(&root).expect("vault");
        let rel = "Receipts/2026/typed.png";
        write_file(&vault_path(&root, rel), &synthetic_png(230 + index));
        let sha = fsops::sha256_file(&vault_path(&root, rel)).expect("hash");
        seed_ocr(&root, &sha, RECEIPT_TEXT);
        let mut meta = metadata::Metadata::new(&sha, rel);
        meta.store = Some(format!("Shop {index}"));
        meta.date = Some("2026-03-14".to_string());
        meta.state = "none".to_string();
        meta.filed_at_us = Some(1_700_000_000_000_000 + index as i64);
        metadata::write_metadata(&root, &meta).expect("metadata");
        let mut record = MoneyRecord::new(&sha, rel, MoneyDocKind::Receipt, MoneySource::Typed);
        record.total_minor = Some("100".to_string());
        record.currency = Some(currency.to_string());
        record.places = places;
        money::write(&root, &record).expect("typed record");
        let guess_rel = "Inbox/guess.png";
        write_file(&vault_path(&root, guess_rel), &synthetic_png(240 + index));
        let guess_sha = fsops::sha256_file(&vault_path(&root, guess_rel)).expect("hash");
        seed_ocr(&root, &guess_sha, GUESS_TEXT);
        roots.push((root, app_data));
    }

    let pause = money::testing::pause_next_choice_cache_load();
    let first = open_existing(&roots[0].1, &roots[0].0, TestEngine::fixed(GUESS_TEXT));
    let reached = pause.wait_reached(Duration::from_secs(5));
    pause.release();
    money::testing::clear_choice_cache_load_pause();
    assert!(
        reached,
        "the background thread reads the choice list after opening, before any suggestion"
    );
    let second = open_existing(&roots[1].1, &roots[1].0, TestEngine::fixed(GUESS_TEXT));
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::testing::choice_cache_ready(&roots[0].0)
            && money::testing::choice_cache_ready(&roots[1].0)
    }));
    for (state, root, expected) in [
        (&first, &roots[0].0, "PHP"),
        (&second, &roots[1].0, "JPY"),
        (&first, &roots[0].0, "PHP"),
        (&second, &roots[1].0, "JPY"),
    ] {
        let id = state
            .list_inbox()
            .expect("inbox")
            .iter()
            .find(|row| row.path == "Inbox/guess.png")
            .expect("guess row")
            .id;
        let view = state.suggest_file(id).expect("suggest");
        assert_eq!(
            view.money.expect("money").currency.as_deref(),
            Some(expected),
            "each open folder keeps its own choice cache"
        );
        assert!(money::testing::choice_cache_ready(root));
    }
    states.push(first);
    states.push(second);
    drop(states);
}

#[cfg(debug_assertions)]
#[test]
fn two_filings_of_one_changed_paper_do_not_ingest_together() {
    let _serial = test_lock();
    let fx = fixture_with(
        TestEngine::fixed(RECEIPT_TEXT),
        "ligpit-money-changed-twice",
    );
    let (id, rel, _sha) = import_ready(&fx, "changed.png", 250);
    let new_bytes = synthetic_png(251);
    write_file(&vault_path(&fx.root, &rel), &new_bytes);

    let gate_a = ligpit_lib::commands::testing::pause_next_changed_filing("changed.png");
    let gate_b = ligpit_lib::commands::testing::pause_next_changed_filing("changed.png");
    let (sender, receiver) = mpsc::channel();
    for store in ["First", "Second"] {
        let state = Arc::clone(&fx.state);
        let sender = sender.clone();
        let edits = FileEdits {
            shelf: Some("Receipts".to_string()),
            store: Some(store.to_string()),
            ..FileEdits::default()
        };
        std::thread::spawn(move || {
            let result = state
                .file_file(id, edits)
                .map(|filed| filed.file.path)
                .map_err(|error| error.code);
            let _ = sender.send(result);
        });
    }
    assert!(
        gate_a.wait_started(WAIT_TIMEOUT),
        "first changed filing paused"
    );
    let second_started = gate_b.wait_started(Duration::from_millis(500));
    gate_a.release();
    gate_b.release();
    let mut codes = Vec::new();
    for _ in 0..2 {
        let result = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("both filings finish");
        codes.push(result.expect_err("changed paper asks to be filed again"));
    }
    ligpit_lib::commands::testing::clear_changed_filing_pauses();
    assert!(
        !second_started,
        "a second filing of the same changed paper waits on its file gate instead of running ingest together"
    );
    assert_eq!(codes, vec!["fileChanged", "fileChanged"]);
}

#[cfg(debug_assertions)]
#[test]
fn closing_folder_stops_the_money_thread_while_a_fill_is_paused() {
    let _serial = test_lock();
    let engine = GatedEngine::new(RECEIPT_TEXT);
    let fx = fixture_with_any(
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
        "ligpit-money-fill-close",
    );
    let (id, _rel, sha) = import_no_wait(&fx, "receipt.png", 180);
    assert!(engine.wait_started(WAIT_TIMEOUT), "reading started");
    file_paper(&fx.state, id, shelf_only("Receipts"));
    fx.state
        .money_set_currency(id, Some("PHP"))
        .expect("choose currency");
    let pause = ligpit_lib::money_backfill::testing::pause_before_fill(&sha);
    engine.release();
    assert!(pause.wait_reached(WAIT_TIMEOUT), "fill paused");
    let started = Instant::now();
    drop(fx.state);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "closing the folder stops the paused money thread quickly"
    );
    pause.release();
    ligpit_lib::money_backfill::testing::clear();
}

#[cfg(debug_assertions)]
#[test]
fn idle_folder_worker_does_not_wake_and_closes_quickly() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-idle-worker");
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            ligpit_lib::money_backfill::testing::worker_waits() > 0
                && money::testing::choice_cache_ready(&fx.root)
        }),
        "the worker reaches its waiting loop after the backfill"
    );
    ligpit_lib::money_backfill::testing::reset_worker_timeouts();
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(
        ligpit_lib::money_backfill::testing::worker_timeouts(),
        0,
        "an idle folder's worker does not wake on its own"
    );
    let started = Instant::now();
    drop(fx.state);
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(1),
        "closing an idle folder is quick, took {elapsed:?}"
    );
}

#[cfg(debug_assertions)]
#[test]
fn closing_is_quick_with_a_paper_waiting_in_the_worker_queue() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-close-queued");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let old_rel = "Receipts/2026/old.png";
    write_file(&vault_path(&root, old_rel), &synthetic_png(48));
    let old_sha = fsops::sha256_file(&vault_path(&root, old_rel)).expect("hash");
    seed_ocr(&root, &old_sha, RECEIPT_TEXT);
    filed_metadata(&root, &old_sha, old_rel, "Acme Hardware");

    let pause = ligpit_lib::money_backfill::testing::pause_at_index(0);
    let engine = GatedEngine::new(RECEIPT_TEXT);
    let state = open_existing(
        &app_data,
        &root,
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
    );
    assert!(pause.wait_reached(WAIT_TIMEOUT), "backfill is paused");
    let (_, _, _) = {
        let source = temp.path().join("late.png");
        write_file(&source, &synthetic_png(49));
        let imports = state
            .import_paths(vec![source.to_string_lossy().into_owned()])
            .expect("import");
        assert_eq!(imports.len(), 1);
        (
            imports[0].id.expect("id"),
            imports[0].path.clone().expect("path"),
            imports[0].sha256.clone().expect("sha"),
        )
    };
    assert!(engine.wait_started(WAIT_TIMEOUT), "reading starts");
    engine.release();
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    std::thread::sleep(Duration::from_millis(50));
    let started = Instant::now();
    drop(state);
    let elapsed = started.elapsed();
    pause.release();
    assert!(
        elapsed < Duration::from_secs(1),
        "closing with a queued paper is quick, took {elapsed:?}"
    );
}
