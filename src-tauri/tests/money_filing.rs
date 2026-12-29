//! Amounts going along with filing, changing and Undo. All fixtures are synthetic.

mod common;

#[cfg(debug_assertions)]
use common::pdf_clean_fixtures_more::{build_text_lines_page, build_text_pages};
use common::{read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
#[cfg(debug_assertions)]
use ligpit_lib::commands::pdftools::{NewPdfFile, NewPdfPage};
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
    text: Mutex<String>,
    fail: AtomicBool,
}

impl TestEngine {
    fn fixed(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: Mutex::new(text.to_string()),
            fail: AtomicBool::new(false),
        })
    }

    fn set_text(&self, text: &str) {
        *self
            .text
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = text.to_string();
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
        let text = self
            .text
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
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

struct GatedEngine {
    text: Mutex<String>,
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
            text: Mutex::new(text.to_string()),
            state: Mutex::new(GatedState {
                started: 0,
                released: false,
            }),
            changed: Condvar::new(),
        })
    }

    #[cfg(debug_assertions)]
    fn set_text(&self, text: &str) {
        *self
            .text
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = text.to_string();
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
        let text = self
            .text
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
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
fn warranty_card_reads_its_total_and_currency_and_can_be_changed_later() {
    let _serial = test_lock();
    let text = "APPLIANCE WARRANTY CARD\nModel: WM-SAMPLE\nSerial 000111222\nPurchased 01 Dec 2026\nPrice Paid ₱18,500.00\nWarranty 1 year";
    let fx = fixture_with(TestEngine::fixed(text), "ligpit-money-warranty");
    let (id, _, sha) = import_ready(&fx, "warranty.png", 21);
    let suggestion = fx.state.suggest_file(id).expect("warranty suggestion");
    assert_eq!(suggestion.shelf.as_deref(), Some("Warranties"));
    assert_eq!(suggestion.doc_kind, "warranty");
    let money = suggestion.money.expect("warranty amount shown");
    assert_eq!(money.total_minor.as_deref(), Some("1850000"));
    assert_eq!(money.currency.as_deref(), Some("PHP"));
    assert!(!money.currency_is_guess);
    assert!(
        money::read(&fx.root, &sha).expect("read").is_none(),
        "showing the suggested amount must not save a record"
    );

    let result = file_paper(&fx.state, id, shelf_only("Warranties"));
    assert!(result.file.path.starts_with("Warranties/2026/"));
    assert!(result.file.path.ends_with(".png"));
    let saved = money::read(&fx.root, &sha)
        .expect("read")
        .expect("saved warranty amount");
    assert_eq!(saved.total_minor.as_deref(), Some("1850000"));
    assert_eq!(saved.currency.as_deref(), Some("PHP"));
    assert_eq!(saved.money_direction, Some(MoneyDirection::Out));

    let changed = fx
        .state
        .money_set(id, Some("1750000"), None, None)
        .expect("change warranty amount later");
    let changed_money = changed.money.expect("changed warranty amount");
    assert_eq!(changed_money.total_minor.as_deref(), Some("1750000"));
    assert_eq!(changed_money.currency.as_deref(), Some("PHP"));
    let after = money::read(&fx.root, &sha)
        .expect("read")
        .expect("changed warranty record");
    assert_eq!(after.total_minor.as_deref(), Some("1750000"));
    assert_eq!(after.source, MoneySource::Typed);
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
fn vault_switch_while_money_set_currency_waits_after_its_checks_leaves_old_vault_untouched() {
    let _serial = test_lock();
    let fx = fixture_with(
        TestEngine::fixed(RECEIPT_TEXT),
        "ligpit-money-currency-late-switch",
    );
    let (id, _, sha) = import_ready(&fx, "receipt.png", 31);
    file_paper(
        &fx.state,
        id,
        money_edits("Receipts", "198000", Some("PHP"), Some("out")),
    );
    assert!(fx.state.wait_until_money_idle(WAIT_TIMEOUT));
    let record_path = money::record_path(&fx.root, &sha);
    let before = read_file(&record_path);

    let pause = ligpit_lib::commands::testing::pause_next_money_set_currency("receipt.png");
    let currency_state = Arc::clone(&fx.state);
    let currency_thread =
        std::thread::spawn(move || currency_state.money_set_currency(id, Some("JPY")));
    assert!(
        pause.wait_started(WAIT_TIMEOUT),
        "currency change should pause"
    );

    let other_root = fx.temp.path().join("OtherVault");
    let switched = fx.state.vault_choose(&other_root).expect("switch away");
    assert_eq!(PathBuf::from(switched.vault), other_root);
    pause.release();
    let result = currency_thread.join().expect("currency join");
    assert_eq!(
        read_file(&record_path),
        before,
        "a late money_set_currency must not change the old vault's money record after switching"
    );
    let error = result.expect_err("late money_set_currency must fail");
    assert_eq!(error.code, "vaultChanged");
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
fn money_set_changes_amount_currency_and_direction_with_typed_marks_and_get_is_read_only() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-edit");
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 41);
    file_paper(&fx.state, id, shelf_only("Receipts"));
    let path = money::record_path(&fx.root, &sha);
    let read_bytes = read_file(&path);
    let before = money::read(&fx.root, &sha).expect("read").expect("record");
    assert_eq!(before.source, MoneySource::Read);
    assert_eq!(before.total_minor.as_deref(), Some("125000"));
    assert_eq!(before.currency.as_deref(), Some("PHP"));

    let paper = fx.state.money_get(id).expect("get money");
    assert_eq!(paper.doc_kind, "receipt");
    let money = paper.money.expect("money");
    assert_eq!(money.total_minor.as_deref(), Some("125000"));
    assert_eq!(money.currency.as_deref(), Some("PHP"));
    assert_eq!(money.money_direction, Some(MoneyDirection::Out));
    assert_eq!(read_file(&path), read_bytes);
    assert_eq!(money::read(&fx.root, &sha).unwrap().unwrap(), before);

    // Editing the amount alone marks only the amount as typed and remembers no shop.
    let updated = fx
        .state
        .money_set(id, Some("99900"), None, None)
        .expect("set amount");
    let money = updated.money.expect("money");
    assert_eq!(money.total_minor.as_deref(), Some("99900"));
    assert_eq!(money.currency.as_deref(), Some("PHP"));
    let record = money::read(&fx.root, &sha).unwrap().unwrap();
    assert_eq!(record.source, MoneySource::Typed);
    assert_eq!(record.total_typed, Some(true));
    assert_eq!(record.currency_typed, Some(false));
    assert_eq!(record.total_minor.as_deref(), Some("99900"));
    assert_eq!(record.currency.as_deref(), Some("PHP"));
    assert!(record.extra.get("typed_at_us").is_none());

    // Choosing a currency rescales the typed amount and marks the answer.
    let added = fx
        .state
        .money_set(id, None, Some("JPY"), None)
        .expect("set currency");
    let money = added.money.expect("money");
    assert_eq!(money.total_minor.as_deref(), Some("999"));
    assert_eq!(money.currency.as_deref(), Some("JPY"));
    let record = money::read(&fx.root, &sha).unwrap().unwrap();
    assert_eq!(record.places, 0);
    assert_eq!(record.source, MoneySource::Typed);
    assert_eq!(record.total_typed, Some(true));
    assert_eq!(record.currency_typed, Some(true));
    assert!(record.extra.get("typed_at_us").is_some());

    // Direction alone is saved without touching the amount.
    let turned = fx
        .state
        .money_set(id, None, None, Some("notPayment"))
        .expect("direction");
    assert_eq!(
        turned.money.expect("money").money_direction,
        Some(MoneyDirection::NotPayment)
    );
    assert_eq!(
        money::read(&fx.root, &sha)
            .unwrap()
            .unwrap()
            .money_direction,
        Some(MoneyDirection::NotPayment)
    );

    // An empty total clears it.
    let cleared = fx
        .state
        .money_set(id, Some(""), None, None)
        .expect("clear amount");
    let money = cleared.money.expect("money");
    assert_eq!(money.total_minor, None);
    assert_eq!(money.currency.as_deref(), Some("JPY"));
    let record = money::read(&fx.root, &sha).unwrap().unwrap();
    assert_eq!(record.total_minor, None);
    assert!(!record.amount_needs_check);

    // Invalid values refuse the whole change and leave the record byte for byte.
    let bytes = read_file(&path);
    for (total, currency, direction) in [
        (Some("12.5"), None, None),
        (None, Some("ZZZ"), None),
        (None, None, Some("sideways")),
    ] {
        let error = fx
            .state
            .money_set(id, total, currency, direction)
            .expect_err("invalid value");
        assert_eq!(error.code, "invalidAmount");
        assert_eq!(read_file(&path), bytes);
    }
}

#[test]
fn money_set_remembers_a_shop_only_when_currency_chosen_and_undo_restores_exact_records() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(GUESS_TEXT), "ligpit-money-set-undo");
    let (a, _rel_a, sha_a) = import_ready(&fx, "a.png", 51);
    let (b, _rel_b, _sha_b) = import_ready(&fx, "b.png", 52);
    file_paper(&fx.state, a, shop_only_edits("Corner Shop"));
    file_paper(&fx.state, b, shop_only_edits("Corner Shop"));
    let path_a = money::record_path(&fx.root, &sha_a);
    let initial_bytes = read_file(&path_a);
    let initial = money::read(&fx.root, &sha_a).unwrap().unwrap();
    assert_eq!(initial.currency, None);
    assert_eq!(initial.total_minor.as_deref(), Some("4500"));

    // Editing the amount alone changes the record but remembers no shop.
    let edited = fx
        .state
        .money_set(a, Some("5500"), None, None)
        .expect("amount");
    assert_eq!(
        edited.money.expect("money").total_minor.as_deref(),
        Some("5500")
    );
    let amount_record = money::read(&fx.root, &sha_a).unwrap().unwrap();
    assert_eq!(amount_record.source, MoneySource::Typed);
    assert!(amount_record.extra.get("typed_at_us").is_none());
    let (before_c, _rel_c, sha_c) = import_ready(&fx, "before.png", 53);
    file_paper(&fx.state, before_c, shop_only_edits("Corner Shop"));
    assert_eq!(
        money::read(&fx.root, &sha_c).unwrap().unwrap().currency,
        None,
        "editing the amount alone remembers no shop"
    );

    // Undo the amount edit exactly.
    let undone = fx.state.money_undo(a).expect("undo amount");
    assert_eq!(read_file(&path_a), initial_bytes);
    assert_eq!(
        undone.money.expect("money").total_minor.as_deref(),
        Some("4500")
    );
    assert_eq!(
        fx.state.money_undo(a).expect_err("nothing left").code,
        "nothingToUndo"
    );

    // Choosing a currency remembers the shop.
    let chosen = fx
        .state
        .money_set(a, None, Some("JPY"), None)
        .expect("choose JPY");
    let chosen_money = chosen.money.expect("money");
    assert_eq!(chosen_money.currency.as_deref(), Some("JPY"));
    assert_eq!(chosen_money.total_minor.as_deref(), Some("45"));
    let (after_c, _rel_after, sha_after) = import_ready(&fx, "after.png", 54);
    file_paper(&fx.state, after_c, shop_only_edits("Corner Shop"));
    assert_eq!(
        money::read(&fx.root, &sha_after)
            .unwrap()
            .unwrap()
            .currency
            .as_deref(),
        Some("JPY"),
        "choosing a currency remembers the shop"
    );

    // Undo puts the record back exactly and removes the remembered shop answer.
    let undone_currency = fx.state.money_undo(a).expect("undo currency");
    assert_eq!(read_file(&path_a), initial_bytes);
    assert_eq!(undone_currency.money.expect("money").currency, None);
    let (after_undo, _rel_undo, sha_undo) = import_ready(&fx, "after-undo.png", 55);
    file_paper(&fx.state, after_undo, shop_only_edits("Corner Shop"));
    assert_eq!(
        money::read(&fx.root, &sha_undo).unwrap().unwrap().currency,
        None,
        "undo takes the remembered shop answer back"
    );

    // Undoing the first answer removes a record that was created from nothing.
    money::remove(&fx.root, &sha_a).expect("remove record");
    assert!(money::read(&fx.root, &sha_a).unwrap().is_none());
    let created = fx
        .state
        .money_set(a, None, Some("USD"), None)
        .expect("create");
    assert_eq!(
        created.money.expect("money").currency.as_deref(),
        Some("USD")
    );
    assert!(money::read(&fx.root, &sha_a).unwrap().is_some());
    let removed = fx.state.money_undo(a).expect("undo create");
    assert!(money::read(&fx.root, &sha_a).unwrap().is_none());
    assert_eq!(removed.money.and_then(|money| money.currency), None);
}

#[test]
fn remembered_direction_money_set_newest_answer_wins_and_undo_restores_earlier() {
    let _serial = test_lock();
    let text = "ACME HARDWARE RECEIPT\nTOTAL PHP 1,250.00\nThank you";
    let fx = fixture_with(TestEngine::fixed(text), "ligpit-money-direction-set");
    let (a, _rel_a, sha_a) = import_ready(&fx, "receipt-a.png", 70);
    let (b, _rel_b, sha_b) = import_ready(&fx, "receipt-b.png", 71);
    file_paper(&fx.state, a, shop_only_edits("Corner Shop"));
    file_paper(&fx.state, b, shop_only_edits("Corner Shop"));
    assert_eq!(
        money::read(&fx.root, &sha_b)
            .unwrap()
            .unwrap()
            .money_direction,
        Some(MoneyDirection::Out)
    );

    let answered = fx
        .state
        .money_set(a, None, None, Some("in"))
        .expect("answer in");
    assert_eq!(
        answered.money.as_ref().unwrap().money_direction,
        Some(MoneyDirection::In)
    );
    let saved = answered.direction_saved.expect("in saved");
    assert_eq!(saved.direction, MoneyDirection::In);
    assert_eq!(saved.name, "Corner Shop");
    assert!(money::read(&fx.root, &sha_a)
        .unwrap()
        .unwrap()
        .extra
        .contains_key("direction_at_us"));
    assert_eq!(
        money::read(&fx.root, &sha_b)
            .unwrap()
            .unwrap()
            .money_direction,
        Some(MoneyDirection::Out),
        "a paper already filed is not changed by it"
    );

    let (c, _rel_c, _sha_c) = import_ready(&fx, "receipt-c.png", 72);
    let c_view = fx
        .state
        .suggest_file_with_edits(c, &shop_only_edits("CORNER SHOP CORP."))
        .expect("new suggestion");
    assert_eq!(
        c_view.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::In)
    );

    let ended = fx
        .state
        .money_set(a, None, None, Some("out"))
        .expect("back out");
    assert_eq!(
        ended.money.as_ref().unwrap().money_direction,
        Some(MoneyDirection::Out)
    );
    let saved = ended.direction_saved.expect("out saved");
    assert_eq!(saved.direction, MoneyDirection::Out);
    assert_eq!(saved.name, "Corner Shop");
    let (d, _rel_d, _sha_d) = import_ready(&fx, "receipt-d.png", 73);
    let d_view = fx
        .state
        .suggest_file_with_edits(d, &shop_only_edits("Corner Shop"))
        .expect("ended suggestion");
    assert_eq!(
        d_view.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::Out),
        "changing one back to out ends the remembered in"
    );

    let b_out = fx
        .state
        .money_set(b, None, None, Some("out"))
        .expect("out on another paper");
    assert!(
        b_out.direction_saved.is_none(),
        "going back to out says nothing new when no in was remembered before"
    );
    fx.state.money_undo(b).expect("undo the newer out answer");

    fx.state.money_undo(a).expect("undo the out answer");
    let (e, _rel_e, _sha_e) = import_ready(&fx, "receipt-e.png", 74);
    let e_view = fx
        .state
        .suggest_file_with_edits(e, &shop_only_edits("Corner Shop"))
        .expect("undo suggestion");
    assert_eq!(
        e_view.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::In),
        "undo takes the newer out answer back to the earlier in answer"
    );
}

#[test]
fn remembered_direction_refund_and_not_payment_answers_stay_on_one_paper() {
    let _serial = test_lock();
    let engine = TestEngine::fixed("CEDAR MARKET RECEIPT\nTOTAL PHP 25.00\nREFUNDED");
    let fx = fixture_with(Arc::clone(&engine), "ligpit-money-direction-refund-set");
    let (refund, _rel_refund, sha_refund) = import_ready(&fx, "receipt-refund.png", 80);
    file_paper(&fx.state, refund, shop_only_edits("Cedar Market"));
    let answered = fx
        .state
        .money_set(refund, None, None, Some("in"))
        .expect("refund answer");
    assert_eq!(
        answered.money.unwrap().money_direction,
        Some(MoneyDirection::In)
    );
    assert!(answered.direction_saved.is_none());
    assert!(
        !money::read(&fx.root, &sha_refund)
            .unwrap()
            .unwrap()
            .extra
            .contains_key("direction_at_us"),
        "a refund answer is kept for that paper only"
    );
    engine.set_text("CEDAR MARKET RECEIPT\nTOTAL PHP 30.00\nThank you");
    let (next, _rel_next, _sha_next) = import_ready(&fx, "receipt-next.png", 81);
    let next_view = fx
        .state
        .suggest_file_with_edits(next, &shop_only_edits("Cedar Market"))
        .expect("next suggestion");
    assert_eq!(
        next_view.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::Out),
        "one refund answer does not remember the shop as income"
    );

    file_paper(&fx.state, next, shop_only_edits("Cedar Market"));
    let in_view = fx
        .state
        .money_set(next, None, None, Some("in"))
        .expect("in answer");
    assert_eq!(
        in_view.direction_saved.map(|saved| saved.direction),
        Some(MoneyDirection::In)
    );
    let not_payment = fx
        .state
        .money_set(next, None, None, Some("notPayment"))
        .expect("not a payment");
    assert!(not_payment.direction_saved.is_none());
    let (after_not_payment, _rel_after, _sha_after) =
        import_ready(&fx, "receipt-after-not-payment.png", 82);
    let after_view = fx
        .state
        .suggest_file_with_edits(after_not_payment, &shop_only_edits("Cedar Market"))
        .expect("after not payment suggestion");
    assert_eq!(
        after_view.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::In),
        "not a payment neither is remembered nor changes what is remembered"
    );

    engine.set_text("FERN DESK RECEIPT\nTOTAL PHP 15.00\nThank you");
    let (fresh, _rel_fresh, _sha_fresh) = import_ready(&fx, "receipt-fresh.png", 83);
    file_paper(&fx.state, fresh, shop_only_edits("Fern Desk"));
    let fresh_not_payment = fx
        .state
        .money_set(fresh, None, None, Some("notPayment"))
        .expect("fresh not a payment");
    assert!(fresh_not_payment.direction_saved.is_none());
    let (fresh_next, _rel_fresh_next, _sha_fresh_next) =
        import_ready(&fx, "receipt-fresh-next.png", 84);
    let fresh_next_view = fx
        .state
        .suggest_file_with_edits(fresh_next, &shop_only_edits("Fern Desk"))
        .expect("fresh next suggestion");
    assert_eq!(
        fresh_next_view
            .money
            .and_then(|money| money.money_direction),
        Some(MoneyDirection::Out),
        "not a payment is never remembered as a direction"
    );
}

#[test]
fn remembered_direction_legacy_records_without_answer_time_are_not_answers() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-direction-legacy");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let legacy_sha = seed_filed_done(
        &root,
        "Receipts/2026/legacy.png",
        216,
        "PINE MART RECEIPT\nTOTAL PHP 45.00\nThank you",
        "Pine Mart",
    );
    let mut legacy = MoneyRecord::new(
        &legacy_sha,
        "Receipts/2026/legacy.png",
        MoneyDocKind::Receipt,
        MoneySource::Typed,
    );
    legacy.total_minor = Some("4500".to_string());
    legacy.currency = Some("PHP".to_string());
    legacy.places = 2;
    legacy.money_direction = Some(MoneyDirection::In);
    money::write(&root, &legacy).expect("legacy typed record");
    seed_inbox_done(
        &root,
        "Inbox/next.png",
        217,
        "PINE MART RECEIPT\nTOTAL PHP 60.00\nThank you",
    );
    let state = open_existing(&app_data, &root, TestEngine::fixed("TOTAL PHP 45.00"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let next_id = inbox_id_for(&state, "Inbox/next.png");
    let next = state
        .suggest_file_with_edits(next_id, &shop_only_edits("Pine Mart"))
        .expect("next suggestion");
    assert_eq!(
        next.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::Out),
        "an old record without an answer time is not an answer"
    );
}

#[test]
fn remembered_direction_money_page_app_state_shows_both_in_then_undo() {
    let _serial = test_lock();
    let engine = TestEngine::fixed("CORNER SHOP RECEIPT\nTOTAL PHP 45.00\nThank you");
    let fx = fixture_with(Arc::clone(&engine), "ligpit-money-direction-book");
    let (a, _rel_a, _sha_a) = import_ready(&fx, "receipt-a.png", 90);
    file_paper(&fx.state, a, typed_shop_edits("Corner Shop", "4500", "PHP"));
    let answered = fx
        .state
        .money_set(a, None, None, Some("in"))
        .expect("answer in");
    assert_eq!(
        answered
            .direction_saved
            .map(|saved| (saved.direction, saved.name)),
        Some((MoneyDirection::In, "Corner Shop".to_string()))
    );
    engine.set_text("CORNER SHOP CORP. RECEIPT\nTOTAL PHP 60.00\nThank you");
    let (b, _rel_b, _sha_b) = import_ready(&fx, "receipt-b.png", 91);
    let b_view = fx
        .state
        .suggest_file_with_edits(b, &shop_only_edits("CORNER SHOP CORP."))
        .expect("b suggestion");
    assert_eq!(
        b_view.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::In),
        "B is suggested as money in"
    );
    file_paper(&fx.state, b, shop_only_edits("CORNER SHOP CORP."));

    let book = fx.state.money_book().expect("book");
    let a_paper = book.papers.iter().find(|paper| paper.id == a).expect("A");
    let b_paper = book.papers.iter().find(|paper| paper.id == b).expect("B");
    assert_eq!(a_paper.money_direction, Some(MoneyDirection::In));
    assert_eq!(b_paper.money_direction, Some(MoneyDirection::In));
    assert!(
        book.papers
            .iter()
            .all(|paper| paper.money_direction != Some(MoneyDirection::Out)),
        "nothing is under Spending"
    );

    fx.state.money_undo(a).expect("undo the in answer");
    let book = fx.state.money_book().expect("book after undo");
    let a_paper = book.papers.iter().find(|paper| paper.id == a).expect("A");
    let b_paper = book.papers.iter().find(|paper| paper.id == b).expect("B");
    assert_eq!(a_paper.money_direction, Some(MoneyDirection::Out));
    assert_eq!(b_paper.money_direction, Some(MoneyDirection::In));
}

#[test]
fn money_set_refuses_unfiled_and_damaged_or_newer_records_and_no_answer_writes_nothing() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-refuse");
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 61);
    let error = fx
        .state
        .money_set(id, Some("100"), None, None)
        .expect_err("inbox paper");
    assert_eq!(error.code, "notFiled");
    assert!(money::read(&fx.root, &sha).expect("read").is_none());
    let error = fx
        .state
        .money_set(id, None, None, None)
        .expect_err("inbox with no answer");
    assert_eq!(error.code, "notFiled");
    assert!(money::read(&fx.root, &sha).expect("read").is_none());

    file_paper(&fx.state, id, shelf_only("Receipts"));
    let path = money::record_path(&fx.root, &sha);
    money::remove(&fx.root, &sha).expect("remove record");
    assert!(!path.exists());

    // Reading money and saving with no answer both avoid creating a record.
    let read = fx.state.money_get(id).expect("get without record");
    assert_eq!(read.doc_kind, "receipt");
    assert_eq!(
        read.money.expect("money").total_minor.as_deref(),
        Some("125000")
    );
    assert!(!path.exists(), "reading money never writes a record");
    let none = fx.state.money_set(id, None, None, None).expect("no answer");
    assert!(none.money.is_some());
    assert!(!path.exists(), "no answer never writes a record");

    // A damaged record is refused and left untouched.
    std::fs::write(&path, b"{ damaged").expect("write damaged record");
    let bytes = read_file(&path);
    assert_eq!(
        fx.state.money_get(id).expect_err("get damaged").code,
        "moneyFailed"
    );
    assert_eq!(
        fx.state
            .money_set(id, Some("100"), None, None)
            .expect_err("set damaged")
            .code,
        "moneyFailed"
    );
    assert_eq!(read_file(&path), bytes);

    // A newer record is refused and left untouched too.
    std::fs::write(
        &path,
        br#"{"version":2,"sha256":"0000000000000000000000000000000000000000000000000000000000000000"}"#,
    )
    .expect("write newer record");
    let bytes = read_file(&path);
    assert_eq!(
        fx.state.money_get(id).expect_err("get newer").code,
        "newerLigpit"
    );
    assert_eq!(
        fx.state
            .money_set(id, None, Some("USD"), None)
            .expect_err("set newer")
            .code,
        "newerLigpit"
    );
    assert_eq!(read_file(&path), bytes);
}

#[test]
fn shared_sign_asks_once_then_remembers_the_shops_currency_for_dollars_and_yen() {
    let _serial = test_lock();
    let engine = TestEngine::fixed("SUSHI HOUSE\nTOTAL ¥ 980\nThank you");
    let fx = fixture_with(Arc::clone(&engine), "ligpit-q67-shared-sell");
    let (yen_id, _rel, yen_sha) = import_ready(&fx, "yen-1.png", 31);
    let first_yen = fx
        .state
        .suggest_file_with_edits(yen_id, &shop_only_edits("SUSHI HOUSE"))
        .expect("yen suggestion");
    let money = first_yen.money.expect("yen money");
    assert_eq!(money.total_minor.as_deref(), Some("98000"));
    assert_eq!(money.currency, None, "a bare yen sign alone never guesses");
    assert!(!money.currency_is_guess);
    file_paper(
        &fx.state,
        yen_id,
        typed_shop_edits("SUSHI HOUSE", "980", "JPY"),
    );
    let saved_yen = money::read(&fx.root, &yen_sha)
        .expect("read")
        .expect("saved yen record");
    assert_eq!(saved_yen.currency.as_deref(), Some("JPY"));
    assert_eq!(saved_yen.total_minor.as_deref(), Some("980"));
    assert_eq!(saved_yen.places, 0);

    engine.set_text("SUSHI HOUSE\nTOTAL ¥ 1200\nThank you");
    let (same_yen_id, _rel, _sha) = import_ready(&fx, "yen-2.png", 32);
    let same_yen = fx
        .state
        .suggest_file_with_edits(same_yen_id, &shop_only_edits("SUSHI HOUSE"))
        .expect("same yen shop suggestion");
    let money = same_yen.money.expect("same yen money");
    assert_eq!(money.total_minor.as_deref(), Some("1200"));
    assert_eq!(money.currency.as_deref(), Some("JPY"));
    assert!(
        !money.currency_is_guess,
        "the second yen paper from the same shop arrives without asking"
    );

    engine.set_text("OTHER SHOP\nTOTAL ¥ 500\nThank you");
    let (other_yen_id, _rel, _sha) = import_ready(&fx, "yen-other.png", 33);
    let other_yen = fx
        .state
        .suggest_file_with_edits(other_yen_id, &shop_only_edits("OTHER SHOP"))
        .expect("other yen suggestion");
    let money = other_yen.money.expect("other yen money");
    // A guess is in hundredths, as it is saved.
    assert_eq!(money.total_minor.as_deref(), Some("50000"));
    assert_eq!(money.currency.as_deref(), Some("JPY"));
    assert!(money.currency_is_guess, "another yen shop still asks");

    engine.set_text("PINE MART\nTOTAL $12.50\nThank you");
    let (dollar_id, _rel, dollar_sha) = import_ready(&fx, "dollar-1.png", 34);
    let first = fx
        .state
        .suggest_file_with_edits(dollar_id, &shop_only_edits("PINE MART"))
        .expect("dollar suggestion");
    let money = first.money.expect("dollar money");
    assert_eq!(money.total_minor.as_deref(), Some("1250"));
    assert_eq!(money.currency, None, "a bare dollar alone never guesses");
    assert!(!money.currency_is_guess);
    file_paper(
        &fx.state,
        dollar_id,
        typed_shop_edits("PINE MART", "1250", "USD"),
    );
    let saved = money::read(&fx.root, &dollar_sha)
        .expect("read")
        .expect("saved dollar record");
    assert_eq!(saved.currency.as_deref(), Some("USD"));
    assert_eq!(saved.total_minor.as_deref(), Some("1250"));
    assert_eq!(saved.places, 2);

    engine.set_text("PINE MART\nTOTAL $7.00\nThank you");
    let (same_id, _rel, _sha) = import_ready(&fx, "dollar-2.png", 35);
    let same = fx
        .state
        .suggest_file_with_edits(same_id, &shop_only_edits("PINE MART"))
        .expect("same shop suggestion");
    let money = same.money.expect("same shop money");
    assert_eq!(money.total_minor.as_deref(), Some("700"));
    assert_eq!(money.currency.as_deref(), Some("USD"));
    assert!(
        !money.currency_is_guess,
        "the second paper from the same shop arrives without asking"
    );

    engine.set_text("CEDAR CAFE\nTOTAL $9.00\nThank you");
    let (other_id, _rel, _sha) = import_ready(&fx, "dollar-other.png", 36);
    let other = fx
        .state
        .suggest_file_with_edits(other_id, &shop_only_edits("CEDAR CAFE"))
        .expect("other shop suggestion");
    let money = other.money.expect("other shop money");
    assert_eq!(money.total_minor.as_deref(), Some("900"));
    assert_eq!(money.currency.as_deref(), Some("USD"));
    assert!(
        money.currency_is_guess,
        "another shop still asks even with a usual dollar currency"
    );
}

#[test]
fn unknown_currency_hundredths_cover_filing_currency_choice_rereading_and_backfill() {
    let _serial = test_lock();
    let engine = TestEngine::fixed("SAKURA MART\nTOTAL ¥ 980\nCash ¥ 1,000");
    let fx = fixture_with(Arc::clone(&engine), "ligpit-q67-hundredths");
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 37);
    let suggested = fx.state.suggest_file(id).expect("suggestion");
    let money = suggested.money.expect("money");
    assert_eq!(money.total_minor.as_deref(), Some("98000"));
    assert_eq!(money.currency, None);
    file_paper(&fx.state, id, shelf_only("Receipts"));
    let saved = money::read(&fx.root, &sha)
        .expect("read")
        .expect("saved record");
    assert_eq!(saved.total_minor.as_deref(), Some("98000"));
    assert_eq!(saved.places, 2);
    assert_eq!(saved.currency, None);
    assert!(!saved.amount_needs_check);
    assert_eq!(saved.source, MoneySource::Read);

    fx.state.money_set_currency(id, Some("JPY")).expect("yen");
    let chosen = money::read(&fx.root, &sha)
        .expect("read")
        .expect("chosen record");
    assert_eq!(chosen.total_minor.as_deref(), Some("980"));
    assert_eq!(chosen.places, 0);
    assert_eq!(chosen.currency.as_deref(), Some("JPY"));
    assert!(!chosen.amount_needs_check);
    assert_eq!(chosen.source, MoneySource::Typed);

    engine.set_text("SAKURA MART\nTOTAL ¥ 1,500\nCash ¥ 2,000");
    fx.state.read_again(id).expect("read again");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.total_minor.as_deref() == Some("1500")
                        && record.places == 0
                        && record.currency.as_deref() == Some("JPY")
                        && record.source == MoneySource::Typed
                        && !record.amount_needs_check
                })
        }),
        "re-reading keeps hundredths then scales to the chosen yen: {:?}",
        money::read(&fx.root, &sha)
    );

    let temp = temp_dir("ligpit-q67-backfill-hundredths");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let old_sha = seed_filed_done(
        &root,
        "Receipts/2026/old.png",
        221,
        "SAKURA MART\nTOTAL ¥ 980\nCash ¥ 1,000",
        "Sakura Mart",
    );
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("SAKURA MART\nTOTAL ¥ 980"),
    );
    assert!(
        wait_until(WAIT_TIMEOUT, || money::read(&root, &old_sha)
            .ok()
            .flatten()
            .is_some()),
        "backfill finishes the old paper"
    );
    let backfilled = money::read(&root, &old_sha)
        .expect("read")
        .expect("backfill record");
    assert_eq!(backfilled.source, MoneySource::Backfill);
    assert_eq!(backfilled.total_minor.as_deref(), Some("98000"));
    assert_eq!(backfilled.places, 2);
    assert_eq!(backfilled.currency, None);
    assert!(backfilled.amount_needs_check);
    let old_id = filed_id_for(&state, "Receipts", "Receipts/2026/old.png");
    state
        .money_set_currency(old_id, Some("JPY"))
        .expect("old yen");
    let old_chosen = money::read(&root, &old_sha)
        .expect("read")
        .expect("old chosen record");
    assert_eq!(old_chosen.total_minor.as_deref(), Some("980"));
    assert_eq!(old_chosen.places, 0);
    assert_eq!(old_chosen.currency.as_deref(), Some("JPY"));
}

#[test]
fn backfill_fills_only_filed_papers_and_keeps_typed_records() {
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
    drop(state);
    // A later saved reading replaces the read amount; unchanged reopening
    // after that leaves the record alone.
    std::thread::sleep(Duration::from_millis(30));
    seed_ocr(
        &root,
        &old_sha,
        "ACME HARDWARE\nTOTAL PHP 999.00\nThank you",
    );
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("ACME HARDWARE\nTOTAL PHP 999.00\nThank you"),
    );
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&root, &old_sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.total_minor.as_deref() == Some("99900")
                        && record.currency.as_deref() == Some("PHP")
                        && record.source == MoneySource::Backfill
                })
        }),
        "a newer saved reading replaces the old backfill amount: {:?}",
        money::read(&root, &old_sha)
    );
    drop(state);
    let updated_bytes = read_file(&money::record_path(&root, &old_sha));
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("ACME HARDWARE\nTOTAL PHP 999.00\nThank you"),
    );
    assert!(wait_until(WAIT_TIMEOUT, || state.vault_status().state
        == VaultState::Ready));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        read_file(&money::record_path(&root, &old_sha)),
        updated_bytes,
        "an unchanged record is not rewritten"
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
        mark_as_currency_answer(&mut record, 1_700_000_000_000_000 + index as i64);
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
    mark_as_currency_answer(&mut a_record, 1_700_000_000_000_000);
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
    // The records below are written without the app's gates, so the background reading of b must be over.
    assert!(state.wait_until_money_idle(WAIT_TIMEOUT));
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
    mark_as_currency_answer(&mut b_record, 1_700_000_001_000_000);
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
fn filing_during_a_rebuild_scan_does_not_wait_and_stays_indexed() {
    let _serial = test_lock();
    let fx = fixture_with(
        TestEngine::fixed(RECEIPT_TEXT),
        "ligpit-rebuild-filing-wait",
    );
    let (id, rel, _sha) = import_ready(&fx, "receipt.png", 201);
    assert_eq!(rel, "Inbox/receipt.png");

    let pause = ligpit_lib::vault::testing::pause_next_rebuild_after_scan();
    let (rebuild_tx, rebuild_rx) = mpsc::channel();
    let rebuild_state = Arc::clone(&fx.state);
    let rebuilder = std::thread::spawn(move || {
        let result = rebuild_state.rebuild_index().map(|_| ()).map_err(|_| ());
        let _ = rebuild_tx.send(result);
    });
    if !pause.wait_reached(WAIT_TIMEOUT) {
        pause.release();
        let _ = rebuilder.join();
        panic!("rebuild did not reach the pause after its scan");
    }

    let (file_tx, file_rx) = mpsc::channel();
    let file_state = Arc::clone(&fx.state);
    let filer = std::thread::spawn(move || {
        let result = file_state.file_file(
            id,
            money_edits("Receipts", "12345", Some("PHP"), Some("out")),
        );
        let _ = file_tx.send(result);
    });
    let early = file_rx.recv_timeout(Duration::from_millis(750));
    let filing_arrived_before_release = early.is_ok();
    pause.release();
    let filing = match early {
        Ok(result) => result,
        Err(_) => file_rx
            .recv_timeout(WAIT_TIMEOUT)
            .expect("filing result after rebuild releases"),
    };
    filer.join().expect("filer finishes");
    rebuilder.join().expect("rebuilder finishes");
    let rebuild_result = rebuild_rx
        .recv_timeout(WAIT_TIMEOUT)
        .expect("rebuild result");

    assert!(
        filing_arrived_before_release,
        "filing during a rebuild scan must not wait for the rebuild"
    );
    assert!(rebuild_result.is_ok(), "rebuild succeeds");
    let filed = filing.expect("filing succeeds");
    assert_eq!(filed.file.path, "Receipts/2026/receipt.png");
    assert!(fx.root.join("Receipts/2026/receipt.png").is_file());
    assert!(
        fx.state.list_inbox().expect("inbox").is_empty(),
        "the filed paper leaves the inbox"
    );
    let rows = fx.state.list_shelf("Receipts").expect("shelf");
    assert_eq!(rows.len(), 1, "the rebuild indexes the filed paper once");
    assert_eq!(rows[0].path, "Receipts/2026/receipt.png");
    assert_eq!(rows[0].store.as_deref(), Some("Acme Hardware"));
}

#[cfg(debug_assertions)]
#[test]
fn filing_does_not_wait_for_a_rebuild_waiting_on_an_import() {
    let _serial = test_lock();
    let fx = fixture_with(
        TestEngine::fixed(RECEIPT_TEXT),
        "ligpit-rebuild-import-filing-wait",
    );
    let (id, rel, _sha) = import_ready(&fx, "receipt.png", 220);
    assert_eq!(rel, "Inbox/receipt.png");

    let source = fx.temp.path().join("long.png");
    write_file(&source, &synthetic_png(221));
    let import_pause = ligpit_lib::commands::testing::pause_next_import("long.png");
    let (import_tx, import_rx) = mpsc::channel();
    let import_state = Arc::clone(&fx.state);
    let importer = std::thread::spawn(move || {
        let result = import_state.import_paths(vec![source.to_string_lossy().into_owned()]);
        let _ = import_tx.send(result);
    });
    if !import_pause.wait_started(WAIT_TIMEOUT) {
        import_pause.release();
        let _ = importer.join();
        panic!("import did not reach the pause");
    }

    let rebuild_pause = ligpit_lib::vault::testing::pause_next_rebuild_after_scan();
    let (rebuild_tx, rebuild_rx) = mpsc::channel();
    let rebuild_state = Arc::clone(&fx.state);
    let rebuilder = std::thread::spawn(move || {
        let result = rebuild_state.rebuild_index().map(|_| ()).map_err(|_| ());
        let _ = rebuild_tx.send(result);
    });
    if !rebuild_pause.wait_reached(WAIT_TIMEOUT) {
        import_pause.release();
        rebuild_pause.release();
        let _ = importer.join();
        let _ = rebuilder.join();
        panic!("rebuild did not reach the pause after its scan");
    }
    rebuild_pause.release();
    std::thread::sleep(Duration::from_millis(500));

    let (file_tx, file_rx) = mpsc::channel();
    let file_state = Arc::clone(&fx.state);
    let filer = std::thread::spawn(move || {
        let result = file_state.file_file(
            id,
            money_edits("Receipts", "12345", Some("PHP"), Some("out")),
        );
        let _ = file_tx.send(result);
    });
    let early = file_rx.recv_timeout(Duration::from_millis(750));
    let filing_arrived_before_import_released = early.is_ok();
    import_pause.release();
    let imported = import_rx
        .recv_timeout(WAIT_TIMEOUT)
        .expect("import result after release");
    let filing = match early {
        Ok(result) => result,
        Err(_) => file_rx
            .recv_timeout(WAIT_TIMEOUT)
            .expect("filing result after import releases"),
    };
    filer.join().expect("filer finishes");
    importer.join().expect("importer finishes");
    rebuilder.join().expect("rebuilder finishes");
    let rebuild_result = rebuild_rx
        .recv_timeout(WAIT_TIMEOUT)
        .expect("rebuild result");

    assert!(
        filing_arrived_before_import_released,
        "filing must not wait for an import while a rebuild waits for that import"
    );
    assert!(rebuild_result.is_ok(), "rebuild succeeds");
    let imported = imported.expect("import succeeds");
    assert_eq!(imported.len(), 1);
    let filed = filing.expect("filing succeeds");
    assert_eq!(filed.file.path, "Receipts/2026/receipt.png");
    let rows = fx.state.list_shelf("Receipts").expect("shelf");
    assert_eq!(rows.len(), 1, "the rebuild indexes the filed paper once");
    assert_eq!(rows[0].path, "Receipts/2026/receipt.png");
}

#[cfg(debug_assertions)]
#[test]
fn amount_save_during_a_rebuild_scan_does_not_wait_and_keeps_the_amount() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-rebuild-money-wait");
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 202);
    file_paper(
        &fx.state,
        id,
        money_edits("Receipts", "12345", Some("PHP"), Some("out")),
    );
    let paper_id = fx
        .state
        .list_shelf("Receipts")
        .expect("shelf")
        .into_iter()
        .find(|row| row.sha256 == sha)
        .expect("filed row")
        .id;

    let pause = ligpit_lib::vault::testing::pause_next_rebuild_after_scan();
    let (rebuild_tx, rebuild_rx) = mpsc::channel();
    let rebuild_state = Arc::clone(&fx.state);
    let rebuilder = std::thread::spawn(move || {
        let result = rebuild_state.rebuild_index().map(|_| ()).map_err(|_| ());
        let _ = rebuild_tx.send(result);
    });
    if !pause.wait_reached(WAIT_TIMEOUT) {
        pause.release();
        let _ = rebuilder.join();
        panic!("rebuild did not reach the pause after its scan");
    }

    let (money_tx, money_rx) = mpsc::channel();
    let money_state = Arc::clone(&fx.state);
    let saver = std::thread::spawn(move || {
        let result = money_state.money_set(paper_id, Some("54321"), None, None);
        let _ = money_tx.send(result);
    });
    let early = money_rx.recv_timeout(Duration::from_millis(750));
    let amount_arrived_before_release = early.is_ok();
    pause.release();
    let saved = match early {
        Ok(result) => result,
        Err(_) => money_rx
            .recv_timeout(WAIT_TIMEOUT)
            .expect("amount result after rebuild releases"),
    };
    saver.join().expect("amount saver finishes");
    rebuilder.join().expect("rebuilder finishes");
    let rebuild_result = rebuild_rx
        .recv_timeout(WAIT_TIMEOUT)
        .expect("rebuild result");

    assert!(
        amount_arrived_before_release,
        "saving an amount during a rebuild scan must not wait for the rebuild"
    );
    assert!(rebuild_result.is_ok(), "rebuild succeeds");
    let saved = saved.expect("amount save succeeds");
    assert_eq!(
        saved.money.and_then(|money| money.total_minor).as_deref(),
        Some("54321")
    );
    let rows = fx.state.list_shelf("Receipts").expect("shelf");
    assert_eq!(rows.len(), 1, "the rebuild keeps the paper once");
    assert_eq!(rows[0].path, "Receipts/2026/receipt.png");
    assert_eq!(rows[0].sha256, sha);
    let read = fx.state.money_get(rows[0].id).expect("money get");
    assert_eq!(
        read.money.and_then(|money| money.total_minor).as_deref(),
        Some("54321")
    );
    let record = money::read(&fx.root, &sha)
        .expect("read money")
        .expect("money record");
    assert_eq!(record.total_minor.as_deref(), Some("54321"));
}

#[cfg(debug_assertions)]
#[test]
fn rebuild_index_finishes_when_storage_changes_after_every_scan() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-rebuild-retry-cap");
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 203);
    file_paper(
        &fx.state,
        id,
        money_edits("Receipts", "10000", Some("PHP"), Some("out")),
    );
    let paper_id = fx
        .state
        .list_shelf("Receipts")
        .expect("shelf")
        .into_iter()
        .find(|row| row.sha256 == sha)
        .expect("filed row")
        .id;
    let spawn_amount_save = |amount: &'static str| {
        let (tx, rx) = mpsc::channel();
        let state = Arc::clone(&fx.state);
        let saver = std::thread::spawn(move || {
            let result = state.money_set(paper_id, Some(amount), None, None);
            let _ = tx.send(result);
        });
        (saver, rx)
    };

    let pause1 = ligpit_lib::vault::testing::pause_next_rebuild_after_scan();
    let (rebuild_tx, rebuild_rx) = mpsc::channel();
    let rebuild_state = Arc::clone(&fx.state);
    let rebuilder = std::thread::spawn(move || {
        let result = rebuild_state.rebuild_index().map(|_| ()).map_err(|_| ());
        let _ = rebuild_tx.send(result);
    });
    if !pause1.wait_reached(WAIT_TIMEOUT) {
        pause1.release();
        let _ = rebuilder.join();
        panic!("rebuild did not reach the pause after its first scan");
    }
    let pause2 = ligpit_lib::vault::testing::pause_next_rebuild_after_scan();
    let (saver1, rx1) = spawn_amount_save("11111");
    let saved1 = rx1
        .recv_timeout(WAIT_TIMEOUT)
        .expect("amount saves after the first scan");
    saver1.join().expect("first saver finishes");
    saved1.expect("first amount save succeeds");
    pause1.release();

    if !pause2.wait_reached(WAIT_TIMEOUT) {
        pause2.release();
        let _ = rebuilder.join();
        panic!("rebuild did not reach the pause after its second scan");
    }
    let pause3 = ligpit_lib::vault::testing::pause_next_rebuild_after_scan();
    let (saver2, rx2) = spawn_amount_save("22222");
    let saved2 = rx2
        .recv_timeout(WAIT_TIMEOUT)
        .expect("amount saves after the second scan");
    saver2.join().expect("second saver finishes");
    saved2.expect("second amount save succeeds");
    pause2.release();

    if !pause3.wait_reached(WAIT_TIMEOUT) {
        pause3.release();
        let _ = rebuilder.join();
        panic!("rebuild did not reach the pause after its third scan");
    }
    let (saver3, rx3) = spawn_amount_save("33333");
    let third_early = rx3.recv_timeout(Duration::from_millis(750));
    let third_waited_for_lock = third_early.is_err();
    pause3.release();
    let rebuild_result = rebuild_rx
        .recv_timeout(WAIT_TIMEOUT)
        .expect("rebuild finishes");
    let saved3 = match third_early {
        Ok(result) => result,
        Err(_) => rx3
            .recv_timeout(WAIT_TIMEOUT)
            .expect("third amount saves after rebuild releases the lock"),
    };
    saver3.join().expect("third saver finishes");
    rebuilder.join().expect("rebuilder finishes");

    assert!(
        third_waited_for_lock,
        "the third rebuild scan must hold the storage lock, so storage changes wait for it"
    );
    assert!(rebuild_result.is_ok(), "rebuild succeeds");
    saved3.expect("third amount save succeeds");
    let rows = fx.state.list_shelf("Receipts").expect("shelf");
    assert_eq!(rows.len(), 1, "the rebuild keeps the paper once");
    assert_eq!(rows[0].path, "Receipts/2026/receipt.png");
    assert_eq!(rows[0].sha256, sha);
    let read = fx.state.money_get(rows[0].id).expect("money get");
    assert_eq!(
        read.money.and_then(|money| money.total_minor).as_deref(),
        Some("33333")
    );
    let record = money::read(&fx.root, &sha)
        .expect("read money")
        .expect("money record");
    assert_eq!(record.total_minor.as_deref(), Some("33333"));
}

#[cfg(debug_assertions)]
#[test]
fn photo_import_during_a_rebuild_scan_does_not_wait_and_stays_indexed() {
    let _serial = test_lock();
    let fx = fixture_with(
        TestEngine::fixed(RECEIPT_TEXT),
        "ligpit-rebuild-import-wait",
    );
    let pause = ligpit_lib::vault::testing::pause_next_rebuild_after_scan();
    let (rebuild_tx, rebuild_rx) = mpsc::channel();
    let rebuild_state = Arc::clone(&fx.state);
    let rebuilder = std::thread::spawn(move || {
        let result = rebuild_state.rebuild_index().map(|_| ()).map_err(|_| ());
        let _ = rebuild_tx.send(result);
    });
    if !pause.wait_reached(WAIT_TIMEOUT) {
        pause.release();
        let _ = rebuilder.join();
        panic!("rebuild did not reach the pause after its scan");
    }

    let photo_source = fx.temp.path().join("phone-photo.png");
    write_file(&photo_source, &synthetic_png(204));
    let (import_tx, import_rx) = mpsc::channel();
    let import_state = Arc::clone(&fx.state);
    let importer = std::thread::spawn(move || {
        let result = import_state.import_paths(vec![photo_source.to_string_lossy().into_owned()]);
        let _ = import_tx.send(result);
    });
    let early = import_rx.recv_timeout(Duration::from_millis(750));
    let import_arrived_before_release = early.is_ok();
    pause.release();
    let imported = match early {
        Ok(result) => result,
        Err(_) => import_rx
            .recv_timeout(WAIT_TIMEOUT)
            .expect("import result after rebuild releases"),
    };
    importer.join().expect("importer finishes");
    rebuilder.join().expect("rebuilder finishes");
    let rebuild_result = rebuild_rx
        .recv_timeout(WAIT_TIMEOUT)
        .expect("rebuild result");

    assert!(
        import_arrived_before_release,
        "importing a photo during a rebuild scan must not wait for the rebuild"
    );
    assert!(rebuild_result.is_ok(), "rebuild succeeds");
    let imported = imported.expect("import succeeds");
    assert_eq!(imported.len(), 1);
    assert_eq!(
        imported[0].status,
        ligpit_lib::intake::ImportStatus::Imported
    );
    let rel = imported[0].path.clone().expect("imported path");
    let sha = imported[0].sha256.clone().expect("imported sha");
    assert_eq!(rel, "Inbox/phone-photo.png");
    assert!(fx.root.join(&rel).is_file());
    assert!(
        fx.state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "OCR should finish"
    );
    let inbox = fx.state.list_inbox().expect("inbox");
    let rows: Vec<_> = inbox.iter().filter(|row| row.sha256 == sha).collect();
    assert_eq!(rows.len(), 1, "the rebuild keeps the imported photo once");
    assert_eq!(rows[0].path, rel);
}

#[cfg(debug_assertions)]
#[test]
fn money_totals_and_saved_amounts_stay_correct_after_changes_during_a_rebuild_scan() {
    let _serial = test_lock();
    let fx = fixture_with(
        TestEngine::fixed(RECEIPT_TEXT),
        "ligpit-rebuild-money-totals",
    );
    let (a_id, _rel, a_sha) = import_ready(&fx, "first.png", 210);
    file_paper(
        &fx.state,
        a_id,
        FileEdits {
            filename: Some("first.png".to_string()),
            ..money_edits("Receipts", "1000", Some("PHP"), Some("out"))
        },
    );
    let (b_id, _rel, b_sha) = import_ready(&fx, "second.png", 211);
    file_paper(
        &fx.state,
        b_id,
        FileEdits {
            filename: Some("second.png".to_string()),
            ..money_edits("Receipts", "2000", Some("PHP"), Some("out"))
        },
    );
    let (_c_id, c_rel, c_sha) = import_ready(&fx, "third.png", 212);
    assert_eq!(c_rel, "Inbox/third.png");
    write_file(
        &vault_path(&fx.root, "Inbox/source.pdf"),
        &build_text_pages(&["TOTAL PHP 1,250.00"]),
    );
    fx.state.rebuild_index().expect("initial rebuild");
    assert!(
        fx.state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "OCR should finish"
    );
    assert!(
        fx.state.wait_until_money_idle(WAIT_TIMEOUT),
        "money work should finish"
    );

    let paper_a = fx
        .state
        .list_shelf("Receipts")
        .expect("shelf")
        .into_iter()
        .find(|row| row.sha256 == a_sha)
        .expect("first filed paper")
        .id;
    let paper_c = fx
        .state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|row| row.sha256 == c_sha)
        .expect("third paper in inbox")
        .id;
    let source_id = fx
        .state
        .list_pdfs()
        .expect("PDFs")
        .into_iter()
        .find(|paper| paper.name == "source.pdf")
        .expect("source PDF")
        .id;
    let opened = fx
        .state
        .open_pdf(&source_id, None)
        .expect("open source PDF");
    assert_eq!(opened.pages.len(), 1);
    assert!(!opened.pages[0].damaged);

    let pause = ligpit_lib::vault::testing::pause_next_rebuild_after_scan();
    let (rebuild_tx, rebuild_rx) = mpsc::channel();
    let rebuild_state = Arc::clone(&fx.state);
    let rebuilder = std::thread::spawn(move || {
        let result = rebuild_state.rebuild_index().map(|_| ()).map_err(|_| ());
        let _ = rebuild_tx.send(result);
    });
    if !pause.wait_reached(WAIT_TIMEOUT) {
        pause.release();
        let _ = rebuilder.join();
        panic!("rebuild did not reach the pause after its scan");
    }

    let saved = fx
        .state
        .money_set(paper_a, Some("5000"), None, None)
        .expect("amount save during rebuild scan");
    assert_eq!(
        saved.money.and_then(|money| money.total_minor).as_deref(),
        Some("5000")
    );

    let filed = file_paper(
        &fx.state,
        paper_c,
        FileEdits {
            filename: Some("third.png".to_string()),
            ..money_edits("Receipts", "3000", Some("PHP"), Some("out"))
        },
    );
    assert_eq!(filed.file.path, "Receipts/2026/third.png");

    let photo_source = fx.temp.path().join("phone-photo.png");
    write_file(&photo_source, &synthetic_png(213));
    let imported = fx
        .state
        .import_paths(vec![photo_source.to_string_lossy().into_owned()])
        .expect("photo import during rebuild scan");
    assert_eq!(imported.len(), 1);
    assert_eq!(
        imported[0].status,
        ligpit_lib::intake::ImportStatus::Imported
    );
    let photo_rel = imported[0].path.clone().expect("photo path");
    let photo_sha = imported[0].sha256.clone().expect("photo sha");
    assert_eq!(photo_rel, "Inbox/phone-photo.png");

    let saved_pdfs = fx
        .state
        .save_pdfs(
            &[NewPdfFile {
                name: "saved.pdf".to_string(),
                folder: "Saved/2026".to_string(),
                pages: vec![NewPdfPage {
                    paper: source_id,
                    index: 0,
                    turn: 0,
                }],
            }],
            "job-rebuild-scan",
        )
        .expect("PDF save during rebuild scan");
    assert_eq!(saved_pdfs, vec!["saved.pdf"]);

    pause.release();
    let rebuild_result = rebuild_rx
        .recv_timeout(WAIT_TIMEOUT)
        .expect("rebuild result");
    rebuilder.join().expect("rebuilder finishes");
    assert!(rebuild_result.is_ok(), "rebuild succeeds");
    assert!(
        fx.state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "OCR should finish after rebuild"
    );
    assert!(
        fx.state.wait_until_money_idle(WAIT_TIMEOUT),
        "money work should finish after rebuild"
    );

    let shelf = fx.state.list_shelf("Receipts").expect("Receipts shelf");
    assert_eq!(shelf.len(), 3, "filed papers stay indexed once each");
    let mut shelf_shas: Vec<&str> = shelf.iter().map(|row| row.sha256.as_str()).collect();
    shelf_shas.sort_unstable();
    let mut expected_shas = vec![a_sha.as_str(), b_sha.as_str(), c_sha.as_str()];
    expected_shas.sort_unstable();
    assert_eq!(shelf_shas, expected_shas);

    let inbox = fx.state.list_inbox().expect("inbox");
    let photos: Vec<_> = inbox.iter().filter(|row| row.sha256 == photo_sha).collect();
    assert_eq!(photos.len(), 1, "the imported photo is indexed once");
    assert_eq!(photos[0].path, photo_rel);
    assert!(fx.root.join(&photo_rel).is_file());
    assert_eq!(
        inbox
            .iter()
            .filter(|row| row.path == "Inbox/source.pdf")
            .count(),
        1,
        "the source PDF stays indexed once"
    );

    let pdfs = fx.state.list_pdfs().expect("PDFs");
    let saved_rows: Vec<_> = pdfs
        .iter()
        .filter(|paper| paper.name == "saved.pdf")
        .collect();
    assert_eq!(saved_rows.len(), 1, "the saved PDF is indexed once");
    assert_eq!(saved_rows[0].folder, "Saved/2026");
    assert_eq!(
        pdfs.iter()
            .filter(|paper| paper.name == "source.pdf")
            .count(),
        1
    );

    let record_a = money::read(&fx.root, &a_sha)
        .expect("read first record")
        .expect("first record");
    assert_eq!(record_a.total_minor.as_deref(), Some("5000"));
    assert_eq!(record_a.currency.as_deref(), Some("PHP"));
    let record_b = money::read(&fx.root, &b_sha)
        .expect("read second record")
        .expect("second record");
    assert_eq!(record_b.total_minor.as_deref(), Some("2000"));
    assert_eq!(record_b.currency.as_deref(), Some("PHP"));
    let record_c = money::read(&fx.root, &c_sha)
        .expect("read third record")
        .expect("third record");
    assert_eq!(record_c.total_minor.as_deref(), Some("3000"));
    assert_eq!(record_c.currency.as_deref(), Some("PHP"));

    for row in &shelf {
        let view = fx.state.money_get(row.id).expect("money view");
        let total = view
            .money
            .and_then(|money| money.total_minor)
            .expect("saved total");
        let expected = if row.sha256 == a_sha {
            "5000"
        } else if row.sha256 == b_sha {
            "2000"
        } else {
            "3000"
        };
        assert_eq!(total, expected, "money view for {}", row.path);
    }

    let book = fx.state.money_book().expect("money book");
    assert!(book.problems.is_empty(), "problems: {:?}", book.problems);
    assert_eq!(
        book.papers.len(),
        3,
        "only the three filed receipts are money"
    );
    let mut amounts: Vec<(String, String, String)> = book
        .papers
        .iter()
        .map(|paper| {
            (
                paper.total_minor.clone().expect("amount"),
                paper.currency.clone().expect("currency"),
                paper.drawer.clone().expect("drawer"),
            )
        })
        .collect();
    amounts.sort();
    assert_eq!(
        amounts,
        vec![
            (
                "2000".to_string(),
                "PHP".to_string(),
                "Receipts".to_string()
            ),
            (
                "3000".to_string(),
                "PHP".to_string(),
                "Receipts".to_string()
            ),
            (
                "5000".to_string(),
                "PHP".to_string(),
                "Receipts".to_string()
            ),
        ]
    );
    let total_minor: i64 = book
        .papers
        .iter()
        .map(|paper| {
            paper
                .total_minor
                .as_deref()
                .expect("amount")
                .parse::<i64>()
                .expect("whole minor units")
        })
        .sum();
    assert_eq!(total_minor, 10_000, "Money's PHP total");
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
    typed.total_typed = Some(true);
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
    mark_as_currency_answer(&mut a_record, 1_700_000_000_000_000);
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
    mark_as_currency_answer(&mut b_record, 1_700_000_001_000_000);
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
        mark_as_currency_answer(&mut record, 1_700_000_000_000_000 + index as i64);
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

fn seed_inbox_done(root: &Path, rel: &str, seed: u8, text: &str) -> String {
    write_file(&vault_path(root, rel), &synthetic_png(seed));
    let sha = fsops::sha256_file(&vault_path(root, rel)).expect("hash");
    seed_ocr(root, &sha, text);
    sha
}

fn seed_filed_done(root: &Path, rel: &str, seed: u8, text: &str, store: &str) -> String {
    write_file(&vault_path(root, rel), &synthetic_png(seed));
    let sha = fsops::sha256_file(&vault_path(root, rel)).expect("hash");
    seed_ocr(root, &sha, text);
    filed_metadata(root, &sha, rel, store);
    sha
}

fn inbox_id_for(state: &AppState, rel: &str) -> i64 {
    state
        .list_inbox()
        .expect("inbox")
        .iter()
        .find(|row| row.path == rel)
        .unwrap_or_else(|| panic!("missing inbox row {rel}"))
        .id
}

fn filed_id_for(state: &AppState, shelf: &str, rel: &str) -> i64 {
    state
        .list_shelf(shelf)
        .expect("shelf")
        .iter()
        .find(|row| row.path == rel)
        .unwrap_or_else(|| panic!("missing filed row {rel}"))
        .id
}

fn typed_shop_edits(store: &str, total: &str, currency: &str) -> FileEdits {
    FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        store: Some(store.to_string()),
        total_minor: Some(total.to_string()),
        currency: Some(currency.to_string()),
        money_direction: Some("out".to_string()),
        ..FileEdits::default()
    }
}

fn shop_only_edits(store: &str) -> FileEdits {
    FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        store: Some(store.to_string()),
        ..FileEdits::default()
    }
}

fn mark_as_currency_answer(record: &mut MoneyRecord, at_us: i64) {
    record
        .extra
        .insert("typed_at_us".to_string(), serde_json::json!(at_us));
}

fn write_open_money_record(root: &Path, sha: &str, rel: &str, total: &str) {
    let mut record = MoneyRecord::new(sha, rel, MoneyDocKind::Receipt, MoneySource::Read);
    record.total_minor = Some(total.to_string());
    record.places = 2;
    record.currency = None;
    record.amount_needs_check = true;
    money::write(root, &record).expect("open money record");
}

fn seed_typed_answer(
    root: &Path,
    rel: &str,
    seed: u8,
    text: &str,
    store: &str,
    currency: &str,
    typed_at_us: i64,
) -> String {
    let sha = seed_filed_done(root, rel, seed, text, store);
    let places = if currency == "JPY" { 0 } else { 2 };
    let mut record = MoneyRecord::new(sha.as_str(), rel, MoneyDocKind::Receipt, MoneySource::Typed);
    record.total_minor = Some(if places == 0 { "45" } else { "4500" }.to_string());
    record.currency = Some(currency.to_string());
    record.places = places;
    mark_as_currency_answer(&mut record, typed_at_us);
    money::write(root, &record).expect("typed answer record");
    sha
}

fn unique_synthetic_png(index: u32) -> Vec<u8> {
    let image = RgbImage::from_fn(16, 16, |x, y| {
        let mixed = index
            .wrapping_mul(2654435761)
            .wrapping_add(x * 31)
            .wrapping_add(y * 131);
        Rgb([
            (mixed & 0xff) as u8,
            ((mixed >> 8) & 0xff) as u8,
            ((mixed >> 16) & 0xff) as u8,
        ])
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("unique synthetic PNG encodes");
    cursor.into_inner()
}

#[cfg(debug_assertions)]
struct ShopFillFixture {
    _temp: TempDir,
    root: PathBuf,
    app_data: PathBuf,
    state: AppState,
    target_sha: String,
    after_sha: Option<String>,
    answer_id: i64,
    answer2_id: Option<i64>,
}

#[cfg(debug_assertions)]
fn shop_fill_fixture(name: &str, with_after: bool, with_second_answer: bool) -> ShopFillFixture {
    let temp = temp_dir(name);
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let target_sha = seed_filed_done(
        &root,
        "Receipts/2026/target.png",
        40,
        "Pine Mart\nTOTAL 45.00\nThank you",
        "Pine Mart",
    );
    write_open_money_record(&root, &target_sha, "Receipts/2026/target.png", "4500");
    let after_sha = with_after.then(|| {
        let sha = seed_filed_done(
            &root,
            "Receipts/2026/after.png",
            41,
            "Pine Mart\nTOTAL 60.00\nThank you",
            "Pine Mart",
        );
        write_open_money_record(&root, &sha, "Receipts/2026/after.png", "6000");
        sha
    });
    seed_inbox_done(&root, "Inbox/answer.png", 42, "TOTAL 45.00\nThank you");
    if with_second_answer {
        seed_inbox_done(&root, "Inbox/answer2.png", 43, "TOTAL 45.00\nThank you");
    }
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_until(WAIT_TIMEOUT, || money::testing::choice_cache_ready(&root)),
        "the choice cache loads"
    );
    let answer_id = inbox_id_for(&state, "Inbox/answer.png");
    let answer2_id = with_second_answer.then(|| inbox_id_for(&state, "Inbox/answer2.png"));
    ShopFillFixture {
        _temp: temp,
        root,
        app_data,
        state,
        target_sha,
        after_sha,
        answer_id,
        answer2_id,
    }
}

#[test]
fn backfill_uses_each_shops_remembered_answer_never_the_usual_currency() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-backfill-shop-answers");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    seed_typed_answer(
        &root,
        "Receipts/2026/answer-php.png",
        50,
        "TOTAL 45.00\nThank you",
        "Pine Mart",
        "PHP",
        1_000,
    );
    seed_typed_answer(
        &root,
        "Receipts/2026/answer-usd.png",
        51,
        "TOTAL 45.00\nThank you",
        "Other Shop",
        "USD",
        2_000,
    );
    let old_a = seed_filed_done(
        &root,
        "Receipts/2026/old-a.png",
        52,
        "TOTAL 45.00\nThank you",
        "Pine Mart",
    );
    let old_b = seed_filed_done(
        &root,
        "Receipts/2026/old-b.png",
        53,
        "TOTAL 45.00\nThank you",
        "Other Shop",
    );
    let old_c = seed_filed_done(
        &root,
        "Receipts/2026/old-c.png",
        54,
        "TOTAL 45.00\nThank you",
        "No Answer Shop",
    );
    let old_existing = seed_filed_done(
        &root,
        "Receipts/2026/old-existing.png",
        55,
        "TOTAL 50.00\nThank you",
        "Pine Mart Store",
    );
    write_open_money_record(
        &root,
        &old_existing,
        "Receipts/2026/old-existing.png",
        "5000",
    );
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_until(Duration::from_secs(10), || {
            let old_a = money::read(&root, &old_a).ok().flatten();
            let old_b = money::read(&root, &old_b).ok().flatten();
            let old_c = money::read(&root, &old_c).ok().flatten();
            let old_existing = money::read(&root, &old_existing).ok().flatten();
            old_a.as_ref().and_then(|record| record.currency.as_deref()) == Some("PHP")
                && old_b.as_ref().and_then(|record| record.currency.as_deref()) == Some("USD")
                && old_c
                    .as_ref()
                    .is_some_and(|record| record.currency.is_none())
                && old_existing
                    .as_ref()
                    .and_then(|record| record.currency.as_deref())
                    == Some("PHP")
        }),
        "backfill uses each shop's remembered answer and not the usual currency"
    );
    let old_a_record = money::read(&root, &old_a).expect("read").expect("record");
    assert_eq!(old_a_record.source, MoneySource::Backfill);
    assert_eq!(old_a_record.currency.as_deref(), Some("PHP"));
    let old_b_record = money::read(&root, &old_b).expect("read").expect("record");
    assert_eq!(old_b_record.currency.as_deref(), Some("USD"));
    let old_c_record = money::read(&root, &old_c).expect("read").expect("record");
    assert_eq!(
        old_c_record.currency, None,
        "a shop without an answer must not borrow the newest usual currency"
    );
    let old_existing_record = money::read(&root, &old_existing)
        .expect("read")
        .expect("existing record");
    assert_eq!(old_existing_record.source, MoneySource::Read);
    assert_eq!(old_existing_record.currency.as_deref(), Some("PHP"));
    assert_eq!(old_existing_record.total_minor.as_deref(), Some("5000"));
}

#[cfg(debug_assertions)]
#[test]
fn paused_shop_fill_does_not_overwrite_a_typed_amount() {
    let _serial = test_lock();
    let fx = shop_fill_fixture("ligpit-money-shop-fill-typed", true, false);
    let pause = ligpit_lib::money_backfill::testing::pause_before_fill(&fx.target_sha);
    ligpit_lib::money_backfill::testing::reset_fills_done();
    file_paper(
        &fx.state,
        fx.answer_id,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    assert!(
        pause.wait_reached(Duration::from_secs(10)),
        "the background shop fill pauses before the target"
    );
    let mut typed = money::read(&fx.root, &fx.target_sha)
        .expect("read")
        .expect("open record");
    typed.total_minor = Some("4321".to_string());
    typed.source = MoneySource::Typed;
    money::write(&fx.root, &typed).expect("type a different amount");
    pause.release();
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            ligpit_lib::money_backfill::testing::fills_done() >= 1
        }),
        "the shop fill finishes after the pause"
    );
    let after = money::read(&fx.root, &fx.target_sha)
        .expect("read")
        .expect("final record");
    assert_eq!(after.total_minor.as_deref(), Some("4321"));
    assert_eq!(
        after.currency, None,
        "a typed amount stays untyped for fill"
    );
    assert_eq!(after.source, MoneySource::Typed);
    if let Some(after_sha) = fx.after_sha.as_deref() {
        let other = money::read(&fx.root, after_sha)
            .expect("read")
            .expect("other open record");
        assert_eq!(other.currency.as_deref(), Some("PHP"));
    }
    ligpit_lib::money_backfill::testing::clear();
}

#[cfg(debug_assertions)]
#[test]
fn paused_shop_fill_stops_when_the_answer_is_undone() {
    let _serial = test_lock();
    let fx = shop_fill_fixture("ligpit-money-shop-fill-undo", false, false);
    let pause = ligpit_lib::money_backfill::testing::pause_before_fill(&fx.target_sha);
    ligpit_lib::money_backfill::testing::reset_fills_done();
    file_paper(
        &fx.state,
        fx.answer_id,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    assert!(
        pause.wait_reached(Duration::from_secs(10)),
        "the background shop fill pauses before the target"
    );
    fx.state.undo_filing(fx.answer_id).expect("undo answer");
    pause.release();
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            ligpit_lib::money_backfill::testing::fills_done() >= 1
        }),
        "the stopped shop fill finishes"
    );
    let after = money::read(&fx.root, &fx.target_sha)
        .expect("read")
        .expect("open record");
    assert_eq!(after.currency, None, "Undo before its turn wins");
    assert_eq!(after.source, MoneySource::Read);
    ligpit_lib::money_backfill::testing::clear();
}

#[cfg(debug_assertions)]
#[test]
fn paused_shop_fill_does_not_recreate_a_removed_record() {
    let _serial = test_lock();
    let fx = shop_fill_fixture("ligpit-money-shop-fill-removed", true, false);
    let pause = ligpit_lib::money_backfill::testing::pause_before_fill(&fx.target_sha);
    ligpit_lib::money_backfill::testing::reset_fills_done();
    file_paper(
        &fx.state,
        fx.answer_id,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    assert!(
        pause.wait_reached(Duration::from_secs(10)),
        "the background shop fill pauses before the target"
    );
    assert!(money::remove(&fx.root, &fx.target_sha).expect("remove record"));
    pause.release();
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            ligpit_lib::money_backfill::testing::fills_done() >= 1
        }),
        "the shop fill finishes after skipping the removed paper"
    );
    assert!(
        money::read(&fx.root, &fx.target_sha)
            .expect("read")
            .is_none(),
        "a removed money record is not recreated"
    );
    if let Some(after_sha) = fx.after_sha.as_deref() {
        let other = money::read(&fx.root, after_sha)
            .expect("read")
            .expect("other open record");
        assert_eq!(other.currency.as_deref(), Some("PHP"));
    }
    ligpit_lib::money_backfill::testing::clear();
}

#[cfg(debug_assertions)]
#[test]
fn paused_shop_fill_abandons_an_older_answer_when_a_newer_one_arrives() {
    let _serial = test_lock();
    let fx = shop_fill_fixture("ligpit-money-shop-fill-newer", false, true);
    let pause = ligpit_lib::money_backfill::testing::pause_before_fill(&fx.target_sha);
    ligpit_lib::money_backfill::testing::reset_fills_done();
    file_paper(
        &fx.state,
        fx.answer_id,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    assert!(
        pause.wait_reached(Duration::from_secs(10)),
        "the older shop fill pauses before the target"
    );
    file_paper(
        &fx.state,
        fx.answer2_id.expect("second answer"),
        typed_shop_edits("Pine Mart", "4500", "USD"),
    );
    pause.release();
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            money::read(&fx.root, &fx.target_sha)
                .ok()
                .flatten()
                .is_some_and(|record| record.currency.as_deref() == Some("USD"))
        }),
        "the newer answer wins after the older fill pauses"
    );
    let after = money::read(&fx.root, &fx.target_sha)
        .expect("read")
        .expect("filled record");
    assert_eq!(after.currency.as_deref(), Some("USD"));
    assert_eq!(after.source, MoneySource::Read);
    ligpit_lib::money_backfill::testing::clear();
}

#[cfg(debug_assertions)]
#[test]
fn closing_during_a_paused_shop_fill_finishes_on_the_next_opening() {
    let _serial = test_lock();
    let ShopFillFixture {
        _temp,
        root,
        app_data,
        state,
        target_sha,
        after_sha,
        answer_id,
        answer2_id: _,
    } = shop_fill_fixture("ligpit-money-shop-fill-close", true, false);
    let pause = ligpit_lib::money_backfill::testing::pause_before_fill(&target_sha);
    file_paper(
        &state,
        answer_id,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    assert!(
        pause.wait_reached(Duration::from_secs(10)),
        "the background shop fill pauses before closing"
    );
    let started = Instant::now();
    drop(state);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "closing the folder stops the paused money worker quickly"
    );
    pause.release();
    assert_eq!(
        money::read(&root, &target_sha)
            .expect("read")
            .expect("open record")
            .currency,
        None,
        "closing before the paused fill writes leaves the target open"
    );
    let reopened = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
    let after_sha = after_sha.expect("after record");
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            [&target_sha, &after_sha].iter().all(|sha| {
                money::read(&root, sha)
                    .ok()
                    .flatten()
                    .is_some_and(|record| record.currency.as_deref() == Some("PHP"))
            })
        }),
        "the next opening finishes the remaining fills with the remembered answer"
    );
    let target = money::read(&root, &target_sha)
        .expect("read")
        .expect("filled record");
    assert_eq!(target.currency.as_deref(), Some("PHP"));
    ligpit_lib::money_backfill::testing::clear();
}

#[test]
fn amount_only_correction_on_a_signed_paper_is_not_a_shop_answer() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-signed-amount-only");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let old_open = seed_filed_done(
        &root,
        "Receipts/2026/old-open.png",
        60,
        "Pine Mart\nTOTAL 45.00\nThank you",
        "Pine Mart",
    );
    write_open_money_record(&root, &old_open, "Receipts/2026/old-open.png", "4500");
    seed_inbox_done(
        &root,
        "Inbox/signed.png",
        61,
        "Pine Mart\nTOTAL USD 10.00\nThank you",
    );
    seed_inbox_done(
        &root,
        "Inbox/next.png",
        62,
        "Pine Mart\nTOTAL 45.00\nThank you",
    );
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("Pine Mart\nTOTAL USD 10.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::testing::choice_cache_ready(&root)
    }));
    let signed_id = inbox_id_for(&state, "Inbox/signed.png");
    let signed_sha = seed_inbox_done_sha(&root, "Inbox/signed.png");
    let edits = FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        store: Some("Pine Mart".to_string()),
        total_minor: Some("1200".to_string()),
        money_direction: Some("out".to_string()),
        ..FileEdits::default()
    };
    file_paper(&state, signed_id, edits);
    let signed = money::read(&root, &signed_sha)
        .expect("read")
        .expect("signed record");
    assert_eq!(signed.source, MoneySource::Typed);
    assert_eq!(signed.currency.as_deref(), Some("USD"));
    assert_eq!(signed.total_minor.as_deref(), Some("1200"));
    assert!(
        signed.extra.get("typed_at_us").is_none(),
        "correcting only the amount does not mark a currency answer"
    );
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        money::read(&root, &old_open)
            .expect("read")
            .expect("old record")
            .currency,
        None,
        "accidental currency from the sign must not fill other papers"
    );
    let next_id = inbox_id_for(&state, "Inbox/next.png");
    let next_view = state
        .suggest_file_with_edits(next_id, &shop_only_edits("Pine Mart"))
        .expect("next suggestion");
    let next_money = next_view.money.expect("next money");
    assert!(
        next_money.currency.as_deref() != Some("USD") || next_money.currency_is_guess,
        "the signed amount correction is not remembered for the shop"
    );
}

#[test]
fn amount_only_correction_on_a_guessed_paper_is_not_a_shop_answer() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-guessed-amount-only");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    seed_typed_answer(
        &root,
        "Receipts/2026/other.png",
        63,
        "TOTAL 45.00\nThank you",
        "Other Shop",
        "PHP",
        1_000,
    );
    let old_open = seed_filed_done(
        &root,
        "Receipts/2026/old-open.png",
        64,
        "Pine Mart\nTOTAL 45.00\nThank you",
        "Pine Mart",
    );
    write_open_money_record(&root, &old_open, "Receipts/2026/old-open.png", "4500");
    seed_inbox_done(
        &root,
        "Inbox/guessed.png",
        65,
        "Pine Mart\nTOTAL 45.00\nThank you",
    );
    seed_inbox_done(
        &root,
        "Inbox/next.png",
        74,
        "Pine Mart\nTOTAL 45.00\nThank you",
    );
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("Pine Mart\nTOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::testing::choice_cache_ready(&root)
    }));
    let guessed_id = inbox_id_for(&state, "Inbox/guessed.png");
    let guessed_sha = seed_inbox_done_sha(&root, "Inbox/guessed.png");
    let guessed_edits = FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        store: Some("Pine Mart".to_string()),
        total_minor: Some("5000".to_string()),
        ..FileEdits::default()
    };
    file_paper(&state, guessed_id, guessed_edits);
    let guessed = money::read(&root, &guessed_sha)
        .expect("read")
        .expect("guessed record");
    assert_eq!(guessed.source, MoneySource::Typed);
    assert_eq!(guessed.currency, None, "the guessed currency is not saved");
    assert_eq!(guessed.total_minor.as_deref(), Some("5000"));
    assert!(guessed.extra.get("typed_at_us").is_none());
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        money::read(&root, &old_open)
            .expect("read")
            .expect("old record")
            .currency,
        None
    );
    let next_id = inbox_id_for(&state, "Inbox/next.png");
    let next = state
        .suggest_file_with_edits(next_id, &shop_only_edits("Pine Mart"))
        .expect("next suggestion");
    let next_money = next.money.expect("next money");
    assert!(
        next_money.currency.as_deref() != Some("PHP") || next_money.currency_is_guess,
        "the guessed currency was not remembered for Pine Mart"
    );
}

#[test]
fn confirming_a_guessed_currency_when_filing_counts_as_an_answer() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-guessed-confirm");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    seed_typed_answer(
        &root,
        "Receipts/2026/other.png",
        66,
        "TOTAL 45.00\nThank you",
        "Other Shop",
        "PHP",
        1_000,
    );
    let old_open = seed_filed_done(
        &root,
        "Receipts/2026/old-open.png",
        67,
        "Pine Mart\nTOTAL 45.00\nThank you",
        "Pine Mart",
    );
    write_open_money_record(&root, &old_open, "Receipts/2026/old-open.png", "4500");
    seed_inbox_done(
        &root,
        "Inbox/confirm.png",
        68,
        "Pine Mart\nTOTAL 45.00\nThank you",
    );
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("Pine Mart\nTOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::testing::choice_cache_ready(&root)
    }));
    let confirm_id = inbox_id_for(&state, "Inbox/confirm.png");
    let confirm_sha = seed_inbox_done_sha(&root, "Inbox/confirm.png");
    let confirm_edits = FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        store: Some("Pine Mart".to_string()),
        total_minor: Some("5000".to_string()),
        currency: Some("PHP".to_string()),
        money_direction: Some("out".to_string()),
        ..FileEdits::default()
    };
    file_paper(&state, confirm_id, confirm_edits);
    let confirm = money::read(&root, &confirm_sha)
        .expect("read")
        .expect("confirmed record");
    assert_eq!(confirm.source, MoneySource::Typed);
    assert_eq!(confirm.currency.as_deref(), Some("PHP"));
    assert!(confirm.extra.get("typed_at_us").is_some());
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&root, &old_open)
                .ok()
                .flatten()
                .and_then(|record| record.currency)
                .as_deref()
                == Some("PHP")
        }),
        "confirming the shown guessed currency fills older same-shop papers"
    );
}

#[test]
fn legacy_typed_records_without_an_answer_time_are_not_remembered() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-legacy-answer");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let legacy_sha = seed_filed_done(
        &root,
        "Receipts/2026/legacy.png",
        70,
        "Pine Mart\nTOTAL USD 10.00\nThank you",
        "Pine Mart",
    );
    let mut legacy = MoneyRecord::new(
        &legacy_sha,
        "Receipts/2026/legacy.png",
        MoneyDocKind::Receipt,
        MoneySource::Typed,
    );
    legacy.total_minor = Some("1000".to_string());
    legacy.currency = Some("USD".to_string());
    legacy.places = 2;
    money::write(&root, &legacy).expect("legacy typed record");
    let old_open = seed_filed_done(
        &root,
        "Receipts/2026/old-open.png",
        71,
        "Pine Mart\nTOTAL 45.00\nThank you",
        "Pine Mart",
    );
    write_open_money_record(&root, &old_open, "Receipts/2026/old-open.png", "4500");
    let sentinel = seed_filed_done(
        &root,
        "Receipts/2026/sentinel.png",
        72,
        "TOTAL 45.00\nThank you",
        "Sentinel Shop",
    );
    seed_inbox_done(
        &root,
        "Inbox/guess.png",
        73,
        "Pine Mart\nTOTAL 45.00\nThank you",
    );
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("Pine Mart\nTOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(wait_until(Duration::from_secs(10), || {
        money::read(&root, &sentinel).ok().flatten().is_some()
    }));
    assert_eq!(
        money::read(&root, &old_open)
            .expect("read")
            .expect("old record")
            .currency,
        None,
        "a legacy typed record does not fill same-shop papers"
    );
    let guess_id = inbox_id_for(&state, "Inbox/guess.png");
    let guess = state
        .suggest_file_with_edits(guess_id, &shop_only_edits("Pine Mart"))
        .expect("guess suggestion");
    let guess_money = guess.money.expect("guess money");
    assert!(
        guess_money.currency.as_deref() != Some("USD") || guess_money.currency_is_guess,
        "a legacy typed record is not remembered as a shop answer"
    );
}

#[test]
#[ignore = "manual release timing for a new shop answer in a 5,000 paper folder"]
fn measure_filing_with_new_shop_answer_in_5000_paper_folder() {
    for run in 1..=3 {
        let temp = temp_dir(&format!("ligpit-money-measure-5000-{run}"));
        let root = temp.path().join("Vault");
        let app_data = temp.path().join("app-data");
        ligpit_lib::vault::create_vault(&root).expect("vault");
        let mut old_shas = Vec::with_capacity(5000);
        for index in 0..5000u32 {
            let rel = format!("Receipts/2026/old-{index:04}.png");
            write_file(&vault_path(&root, &rel), &unique_synthetic_png(index));
            let sha = fsops::sha256_file(&vault_path(&root, &rel)).expect("hash");
            seed_ocr(&root, &sha, "Pine Mart\nTOTAL 45.00\nThank you");
            filed_metadata(&root, &sha, &rel, "Pine Mart");
            old_shas.push(sha);
        }
        seed_inbox_done(&root, "Inbox/answer.png", 251, "TOTAL 45.00\nThank you");
        let state = open_existing(
            &app_data,
            &root,
            TestEngine::fixed("TOTAL 45.00\nThank you"),
        );
        assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
        let last_sha = old_shas.last().expect("old papers");
        assert!(
            wait_until(Duration::from_secs(180), || {
                money::read(&root, last_sha).ok().flatten().is_some()
            }),
            "initial backfill creates all old records"
        );
        let answer_id = inbox_id_for(&state, "Inbox/answer.png");
        let started = Instant::now();
        file_paper(
            &state,
            answer_id,
            typed_shop_edits("Pine Mart", "4500", "PHP"),
        );
        let elapsed = started.elapsed();
        println!(
            "5000-paper new shop answer filing run {run}: {:.1} ms",
            elapsed.as_secs_f64() * 1000.0
        );
        drop(state);
        drop(temp);
    }
}

#[test]
fn shop_answer_settles_next_papers_and_variants_without_a_question() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-shop-answer");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    seed_inbox_done(&root, "Inbox/answer.png", 170, "TOTAL 45.00\nThank you");
    seed_inbox_done(&root, "Inbox/variant.png", 171, "TOTAL 60.00\nThank you");
    seed_inbox_done(&root, "Inbox/other.png", 172, "TOTAL 70.00\nThank you");
    seed_inbox_done(&root, "Inbox/suffix.png", 173, "TOTAL 50.00\nThank you");
    seed_inbox_done(&root, "Inbox/nameless-1.png", 174, "TOTAL 45.00\nThank you");
    seed_inbox_done(&root, "Inbox/nameless-2.png", 175, "TOTAL 46.00\nThank you");
    seed_inbox_done(&root, "Inbox/after.png", 176, "TOTAL 80.00\nThank you");
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let answer_id = inbox_id_for(&state, "Inbox/answer.png");
    file_paper(
        &state,
        answer_id,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );

    let variant_id = inbox_id_for(&state, "Inbox/variant.png");
    let variant = state
        .suggest_file_with_edits(variant_id, &shop_only_edits(" PINE  MART CORP. "))
        .expect("variant suggestion");
    let variant_money = variant.money.expect("variant money");
    assert_eq!(variant_money.currency.as_deref(), Some("PHP"));
    assert!(
        !variant_money.currency_is_guess,
        "a remembered shop answer settles its next paper without a guess mark"
    );
    assert_eq!(variant_money.total_minor.as_deref(), Some("6000"));
    let variant_sha = seed_inbox_done_sha(&root, "Inbox/variant.png");
    file_paper(&state, variant_id, shop_only_edits("PINE MART CORP."));
    let variant_record = money::read(&root, &variant_sha)
        .expect("read")
        .expect("record");
    assert_eq!(variant_record.currency.as_deref(), Some("PHP"));
    assert_eq!(variant_record.source, MoneySource::Read);

    let other_id = inbox_id_for(&state, "Inbox/other.png");
    let other = state
        .suggest_file_with_edits(other_id, &shop_only_edits("Pine Mart Pharmacy"))
        .expect("other suggestion");
    let other_money = other.money.expect("other money");
    assert!(
        other_money.currency_is_guess,
        "a neighbouring shop name must ask instead of settling"
    );
    let other_sha = seed_inbox_done_sha(&root, "Inbox/other.png");
    file_paper(&state, other_id, shop_only_edits("Pine Mart Pharmacy"));
    let other_record = money::read(&root, &other_sha)
        .expect("read")
        .expect("record");
    assert_eq!(other_record.currency, None);
    assert_eq!(other_record.source, MoneySource::Read);

    let suffix_id = inbox_id_for(&state, "Inbox/suffix.png");
    let suffix = state
        .suggest_file_with_edits(suffix_id, &shop_only_edits("Store"))
        .expect("suffix suggestion");
    let suffix_money = suffix.money.expect("suffix money");
    assert!(
        suffix_money.currency_is_guess,
        "a suffix alone cannot name a shop"
    );
    let suffix_sha = seed_inbox_done_sha(&root, "Inbox/suffix.png");
    file_paper(&state, suffix_id, shop_only_edits("Store"));
    assert_eq!(
        money::read(&root, &suffix_sha)
            .expect("read")
            .expect("record")
            .currency,
        None
    );

    for rel in ["Inbox/nameless-1.png", "Inbox/nameless-2.png"] {
        let sha = seed_inbox_done_sha(&root, rel);
        let id = inbox_id_for(&state, rel);
        let suggested = state.suggest_file(id).expect("nameless suggestion");
        let nameless_money = suggested.money.expect("nameless money");
        assert_eq!(
            nameless_money.currency.as_deref(),
            Some("PHP"),
            "the usual currency is offered first for a paper with no shop name"
        );
        assert!(
            nameless_money.currency_is_guess,
            "a paper with no shop name must ask every time"
        );
        file_paper(&state, id, shelf_only("Receipts"));
        let record = money::read(&root, &sha).expect("read").expect("record");
        assert_eq!(record.currency, None);
    }

    drop(state);
    let reopened = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
    let after_id = inbox_id_for(&reopened, "Inbox/after.png");
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            reopened
                .suggest_file_with_edits(after_id, &shop_only_edits("Pine Mart (Makati)"))
                .ok()
                .and_then(|view| view.money)
                .is_some_and(|money| {
                    money.currency.as_deref() == Some("PHP") && !money.currency_is_guess
                })
        }),
        "the shop answer still settles a variant after closing and opening again"
    );
    let other_after = reopened
        .suggest_file_with_edits(other_id, &shop_only_edits("Pine Mart Pharmacy"))
        .expect("other after reopen");
    assert!(
        other_after.money.expect("money").currency_is_guess,
        "the neighbouring shop still asks after reopening"
    );
}

fn seed_inbox_done_sha(root: &Path, rel: &str) -> String {
    fsops::sha256_file(&vault_path(root, rel)).expect("hash")
}

#[test]
fn two_folders_keep_shop_answers_separate_and_reopen_each() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-two-folders-shop");
    let root_a = temp.path().join("Vault-A");
    let root_b = temp.path().join("Vault-B");
    let app_a = temp.path().join("app-data-a");
    let app_b = temp.path().join("app-data-b");
    for root in [&root_a, &root_b] {
        ligpit_lib::vault::create_vault(root).expect("vault");
        seed_inbox_done(root, "Inbox/answer.png", 177, "TOTAL 45.00\nThank you");
        seed_inbox_done(root, "Inbox/next.png", 178, "TOTAL 60.00\nThank you");
    }
    let state_a = open_existing(&app_a, &root_a, TestEngine::fixed("TOTAL 45.00\nThank you"));
    let state_b = open_existing(&app_b, &root_b, TestEngine::fixed("TOTAL 45.00\nThank you"));
    assert!(state_a.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(state_b.wait_until_ocr_idle(WAIT_TIMEOUT));
    let answer_a = inbox_id_for(&state_a, "Inbox/answer.png");
    file_paper(
        &state_a,
        answer_a,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    let next_b = inbox_id_for(&state_b, "Inbox/next.png");
    let b_view = state_b
        .suggest_file_with_edits(next_b, &shop_only_edits("Pine Mart"))
        .expect("folder b suggestion");
    let b_money = b_view.money.expect("folder b money");
    assert!(
        b_money.currency != Some("PHP".to_string()) || b_money.currency_is_guess,
        "folder A's shop answer must not settle folder B"
    );
    let b_sha = seed_inbox_done_sha(&root_b, "Inbox/next.png");
    file_paper(&state_b, next_b, shop_only_edits("Pine Mart"));
    let b_record = money::read(&root_b, &b_sha).expect("read").expect("record");
    assert_eq!(b_record.currency, None);

    drop(state_a);
    let reopened_a = open_existing(&app_a, &root_a, TestEngine::fixed("TOTAL 45.00\nThank you"));
    assert!(reopened_a.wait_until_ocr_idle(WAIT_TIMEOUT));
    let next_a = inbox_id_for(&reopened_a, "Inbox/next.png");
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            reopened_a
                .suggest_file_with_edits(next_a, &shop_only_edits("Pine Mart Store"))
                .ok()
                .and_then(|view| view.money)
                .is_some_and(|money| {
                    money.currency.as_deref() == Some("PHP") && !money.currency_is_guess
                })
        }),
        "folder A keeps its answer after reopening"
    );
    let b_after = state_b
        .suggest_file_with_edits(next_b, &shop_only_edits("Pine Mart"))
        .expect("folder b after a reopen");
    let b_after_money = b_after.money.expect("money");
    assert!(
        b_after_money.currency != Some("PHP".to_string()) || b_after_money.currency_is_guess,
        "folder B still asks while folder A is open again"
    );
    let b_record_after = money::read(&root_b, &b_sha).expect("read").expect("record");
    assert_eq!(b_record_after.currency, None);
}

#[test]
fn newest_shop_answer_applies_to_new_papers_and_older_papers_stay() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-newest-shop");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    for (rel, seed) in [
        ("Inbox/answer.png", 179u8),
        ("Inbox/older.png", 180),
        ("Inbox/new.png", 181),
    ] {
        seed_inbox_done(&root, rel, seed, "TOTAL 45.00\nThank you");
    }
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let answer_id = inbox_id_for(&state, "Inbox/answer.png");
    file_paper(
        &state,
        answer_id,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    let older_id = inbox_id_for(&state, "Inbox/older.png");
    let older_sha = seed_inbox_done_sha(&root, "Inbox/older.png");
    file_paper(&state, older_id, shop_only_edits("Pine Mart"));
    let older_before = money::read(&root, &older_sha)
        .expect("read")
        .expect("record");
    assert_eq!(older_before.currency.as_deref(), Some("PHP"));
    assert_eq!(older_before.source, MoneySource::Read);

    state
        .money_set_currency(answer_id, Some("JPY"))
        .expect("newest answer");
    assert!(
        wait_currency(&root, &older_sha, Some("JPY"), "45", 0),
        "a marked paper follows the newest shop answer"
    );
    let older_after = money::read(&root, &older_sha)
        .expect("read")
        .expect("record");
    assert_eq!(older_after.source, MoneySource::Read);

    let new_id = inbox_id_for(&state, "Inbox/new.png");
    let new_view = state
        .suggest_file_with_edits(new_id, &shop_only_edits("PINE MART INC."))
        .expect("new suggestion");
    let new_money = new_view.money.expect("new money");
    assert_eq!(new_money.currency.as_deref(), Some("JPY"));
    assert!(
        !new_money.currency_is_guess,
        "new papers get the newest shop answer without a guess mark"
    );

    drop(state);
    let reopened = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
    let new_id = inbox_id_for(&reopened, "Inbox/new.png");
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            reopened
                .suggest_file_with_edits(new_id, &shop_only_edits("PINE MART INC."))
                .ok()
                .and_then(|view| view.money)
                .is_some_and(|money| {
                    money.currency.as_deref() == Some("JPY") && !money.currency_is_guess
                })
        }),
        "the newest answer survives closing and opening"
    );
}

#[test]
fn clear_sign_paper_follows_its_sign_and_only_typed_changes_update_memory() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-sign-rule");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    for (rel, seed, text) in [
        ("Inbox/answer.png", 182u8, "TOTAL 45.00\nThank you"),
        ("Inbox/signed.png", 183, "TOTAL USD 10.00\nThank you"),
        ("Inbox/next.png", 184, "TOTAL 55.00\nThank you"),
        ("Inbox/signed-picked.png", 185, "TOTAL USD 20.00\nThank you"),
        ("Inbox/after-pick.png", 186, "TOTAL 65.00\nThank you"),
    ] {
        seed_inbox_done(&root, rel, seed, text);
    }
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let answer_id = inbox_id_for(&state, "Inbox/answer.png");
    file_paper(
        &state,
        answer_id,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    let signed_id = inbox_id_for(&state, "Inbox/signed.png");
    let signed = state
        .suggest_file_with_edits(signed_id, &shop_only_edits("Pine Mart"))
        .expect("signed suggestion");
    let signed_money = signed.money.expect("signed money");
    assert_eq!(signed_money.currency.as_deref(), Some("USD"));
    assert!(
        !signed_money.currency_is_guess,
        "the paper's own clear sign wins over the remembered shop answer"
    );
    let signed_sha = seed_inbox_done_sha(&root, "Inbox/signed.png");
    file_paper(&state, signed_id, shop_only_edits("Pine Mart"));
    let signed_record = money::read(&root, &signed_sha)
        .expect("read")
        .expect("record");
    assert_eq!(signed_record.currency.as_deref(), Some("USD"));
    assert_eq!(signed_record.source, MoneySource::Read);
    assert_eq!(signed_record.total_minor.as_deref(), Some("1000"));

    let next_id = inbox_id_for(&state, "Inbox/next.png");
    let next = state
        .suggest_file_with_edits(next_id, &shop_only_edits("Pine Mart"))
        .expect("next suggestion");
    let next_money = next.money.expect("next money");
    assert_eq!(next_money.currency.as_deref(), Some("PHP"));
    assert!(
        !next_money.currency_is_guess,
        "filing a signed paper does not change the remembered answer"
    );

    let picked_id = inbox_id_for(&state, "Inbox/signed-picked.png");
    file_paper(&state, picked_id, shop_only_edits("Pine Mart"));
    state
        .money_set_currency(picked_id, Some("JPY"))
        .expect("typed currency change");
    let after_id = inbox_id_for(&state, "Inbox/after-pick.png");
    let after = state
        .suggest_file_with_edits(after_id, &shop_only_edits("Pine Mart"))
        .expect("after pick suggestion");
    let after_money = after.money.expect("after pick money");
    assert_eq!(after_money.currency.as_deref(), Some("JPY"));
    assert!(
        !after_money.currency_is_guess,
        "a person's new typed choice changes the remembered answer"
    );
}

#[test]
fn remembered_direction_at_filing_starts_new_papers_and_does_not_feed_itself() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-direction-filing");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let b_sha = seed_inbox_done(
        &root,
        "Inbox/b.png",
        210,
        "PINE MART RECEIPT\nTOTAL PHP 60.00\nThank you",
    );
    seed_inbox_done(
        &root,
        "Inbox/voided.png",
        211,
        "PINE MART RECEIPT\nTOTAL PHP 40.00\nVOIDED",
    );
    seed_inbox_done(
        &root,
        "Inbox/after.png",
        212,
        "PINE MART RECEIPT\nTOTAL PHP 70.00\nThank you",
    );
    seed_inbox_done(
        &root,
        "Inbox/answer.png",
        213,
        "PINE MART RECEIPT\nTOTAL PHP 45.00\nThank you",
    );
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("PINE MART RECEIPT\nTOTAL PHP 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let answer_id = inbox_id_for(&state, "Inbox/answer.png");
    file_paper(
        &state,
        answer_id,
        FileEdits {
            shelf: Some("Receipts".to_string()),
            date: Some("2026-03-14".to_string()),
            store: Some("Pine Mart".to_string()),
            total_minor: Some("4500".to_string()),
            currency: Some("PHP".to_string()),
            money_direction: Some("in".to_string()),
            ..FileEdits::default()
        },
    );

    let b_id = inbox_id_for(&state, "Inbox/b.png");
    let b_view = state
        .suggest_file_with_edits(b_id, &shop_only_edits("PINE MART CORP."))
        .expect("variant suggestion");
    assert_eq!(
        b_view.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::In),
        "a new paper from a shape of the same name starts as Money in"
    );
    let touched = state
        .suggest_file_with_edits(
            b_id,
            &FileEdits {
                money_direction: Some("out".to_string()),
                ..shop_only_edits("PINE MART CORP.")
            },
        )
        .expect("touched suggestion");
    assert_eq!(
        touched.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::Out),
        "a waiting paper the person touched keeps their answer"
    );

    let voided_id = inbox_id_for(&state, "Inbox/voided.png");
    let voided = state
        .suggest_file_with_edits(voided_id, &shop_only_edits("Pine Mart"))
        .expect("voided suggestion");
    assert_eq!(
        voided.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::Out),
        "a voided paper keeps what the page says"
    );

    file_paper(&state, b_id, shop_only_edits("PINE MART CORP."));
    let b_record = money::read(&root, &b_sha).expect("read").expect("record");
    assert_eq!(b_record.money_direction, Some(MoneyDirection::In));
    assert!(
        b_record.extra.get("direction_at_us").is_none(),
        "a paper filed with the remembered direction untouched is not an answer"
    );

    state.undo_filing(answer_id).expect("undo the answer");
    let after_id = inbox_id_for(&state, "Inbox/after.png");
    let after = state
        .suggest_file_with_edits(after_id, &shop_only_edits("Pine Mart"))
        .expect("after undo suggestion");
    assert_eq!(
        after.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::Out),
        "the untouched paper did not feed the memory after the answer was taken back"
    );
}

#[test]
fn remembered_direction_terms_on_a_filed_receipt_do_not_stop_remembering_money_in() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-direction-terms");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    seed_inbox_done(
        &root,
        "Inbox/terms.png",
        216,
        "STILLWATER CAFE RECEIPT\nTOTAL PHP 45.00\nReturns accepted within 7 days with receipt",
    );
    seed_inbox_done(
        &root,
        "Inbox/next.png",
        217,
        "STILLWATER CAFE RECEIPT\nTOTAL PHP 60.00\nThank you",
    );
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("STILLWATER CAFE RECEIPT\nTOTAL PHP 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let terms_id = inbox_id_for(&state, "Inbox/terms.png");
    file_paper(&state, terms_id, shop_only_edits("Stillwater Cafe"));
    let answered = state
        .money_set(terms_id, None, None, Some("in"))
        .expect("terms answer");
    assert_eq!(
        answered.direction_saved.map(|saved| saved.direction),
        Some(MoneyDirection::In),
        "shop terms on the receipt must not stop the answer from being remembered"
    );
    let next_id = inbox_id_for(&state, "Inbox/next.png");
    let next = state
        .suggest_file_with_edits(next_id, &shop_only_edits("Stillwater Cafe"))
        .expect("next suggestion");
    assert_eq!(
        next.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::In),
        "the next paper of the name starts as Money in"
    );
}

#[test]
fn remembered_direction_answer_on_refund_paper_is_kept_for_that_paper_only() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-direction-refund");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let refund_sha = seed_inbox_done(
        &root,
        "Inbox/refund.png",
        214,
        "CEDAR MARKET RECEIPT\nTOTAL PHP 25.00\nREFUNDED",
    );
    seed_inbox_done(
        &root,
        "Inbox/next.png",
        215,
        "CEDAR MARKET RECEIPT\nTOTAL PHP 30.00\nThank you",
    );
    let state = open_existing(&app_data, &root, TestEngine::fixed("TOTAL 45.00"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let refund_id = inbox_id_for(&state, "Inbox/refund.png");
    file_paper(
        &state,
        refund_id,
        FileEdits {
            shelf: Some("Receipts".to_string()),
            date: Some("2026-03-14".to_string()),
            store: Some("Cedar Market".to_string()),
            money_direction: Some("in".to_string()),
            ..FileEdits::default()
        },
    );
    let refund_record = money::read(&root, &refund_sha)
        .expect("read")
        .expect("record");
    assert_eq!(refund_record.money_direction, Some(MoneyDirection::In));
    assert!(refund_record.extra.get("direction_at_us").is_none());
    let next_id = inbox_id_for(&state, "Inbox/next.png");
    let next = state
        .suggest_file_with_edits(next_id, &shop_only_edits("Cedar Market"))
        .expect("next suggestion");
    assert_eq!(
        next.money.and_then(|money| money.money_direction),
        Some(MoneyDirection::Out),
        "one refund answer must not turn the shop into income"
    );
}

#[test]
fn backfill_leaves_currency_open_and_an_answer_fills_untyped_same_shop_papers() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-backfill-shop");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let old1_sha = seed_filed_done(
        &root,
        "Receipts/2026/old1.png",
        187,
        "PINE MART\nQuezon City\nTOTAL 45.00\nThank you",
        "Pine Mart",
    );
    let old2_sha = seed_filed_done(
        &root,
        "Receipts/2026/old2.png",
        188,
        "Pine Mart Inc.\nTOTAL 60.00\nThank you",
        "Pine Mart Inc.",
    );
    let old3_sha = seed_filed_done(
        &root,
        "Receipts/2026/old3.png",
        189,
        "Pine Mart Pharmacy\nQuezon City\nTOTAL 70.00\nThank you",
        "Pine Mart Pharmacy",
    );
    let old4_sha = seed_filed_done(
        &root,
        "Receipts/2026/old4.png",
        190,
        "Pine Mart\nTOTAL PHP 100.00\nThank you",
        "Pine Mart",
    );
    let old5_sha = seed_filed_done(
        &root,
        "Receipts/2026/typed.png",
        191,
        "Pine Mart\nTOTAL 90.00\nThank you",
        "Pine Mart",
    );
    let old6_sha = seed_filed_done(
        &root,
        "Receipts/2026/read-open.png",
        201,
        "Pine Mart\nTOTAL 80.00\nThank you",
        "Pine Mart Store",
    );
    let mut old6 = MoneyRecord::new(
        &old6_sha,
        "Receipts/2026/read-open.png",
        MoneyDocKind::Receipt,
        MoneySource::Read,
    );
    old6.total_minor = Some("8000".to_string());
    old6.places = 2;
    old6.currency = None;
    old6.amount_needs_check = true;
    money::write(&root, &old6).expect("read record with open currency");
    let mut old5 = MoneyRecord::new(
        &old5_sha,
        "Receipts/2026/typed.png",
        MoneyDocKind::Receipt,
        MoneySource::Typed,
    );
    old5.total_minor = Some("9000".to_string());
    old5.places = 2;
    old5.currency = Some("PHP".to_string());
    money::write(&root, &old5).expect("typed record");
    seed_inbox_done(&root, "Inbox/answer.png", 192, "TOTAL 45.00\nThank you");
    seed_inbox_done(&root, "Inbox/after.png", 193, "TOTAL 80.00\nThank you");
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            [&old1_sha, &old2_sha, &old3_sha, &old4_sha]
                .iter()
                .all(|sha| money::read(&root, sha).ok().flatten().is_some())
        }),
        "backfill finishes all old papers"
    );
    for (name, sha) in [
        ("old1", &old1_sha),
        ("old2", &old2_sha),
        ("old3", &old3_sha),
    ] {
        let record = money::read(&root, sha).expect("read").expect("record");
        assert_eq!(record.source, MoneySource::Backfill, "{name}");
        assert_eq!(
            record.currency, None,
            "backfill leaves currency open: {name}"
        );
        assert!(
            record.amount_needs_check,
            "backfill marks the amount to be checked: {name}"
        );
    }
    let old4 = money::read(&root, &old4_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old4.source, MoneySource::Backfill);
    assert_eq!(old4.currency.as_deref(), Some("PHP"));
    assert_eq!(old4.total_minor.as_deref(), Some("10000"));

    let answer_id = inbox_id_for(&state, "Inbox/answer.png");
    file_paper(
        &state,
        answer_id,
        typed_shop_edits("PINE MART", "4500", "JPY"),
    );
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            [&old1_sha, &old2_sha, &old6_sha].iter().all(|sha| {
                money::read(&root, sha)
                    .ok()
                    .flatten()
                    .is_some_and(|record| record.currency.as_deref() == Some("JPY"))
            })
        }),
        "the answer fills older untyped papers in the background"
    );
    let old1 = money::read(&root, &old1_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old1.currency.as_deref(), Some("JPY"));
    assert_eq!(old1.places, 0);
    assert_eq!(old1.total_minor.as_deref(), Some("45"));
    assert_eq!(old1.source, MoneySource::Backfill);
    let old2 = money::read(&root, &old2_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old2.currency.as_deref(), Some("JPY"));
    assert_eq!(old2.total_minor.as_deref(), Some("60"));
    assert_eq!(old2.source, MoneySource::Backfill);
    let old3 = money::read(&root, &old3_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old3.currency, None, "a different shop is not filled");
    let old4 = money::read(&root, &old4_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old4.currency.as_deref(), Some("PHP"));
    assert_eq!(old4.total_minor.as_deref(), Some("10000"));
    let old5_after = money::read(&root, &old5_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old5_after.source, MoneySource::Typed);
    assert_eq!(old5_after.currency.as_deref(), Some("PHP"));
    assert_eq!(old5_after.total_minor.as_deref(), Some("9000"));
    let old6_after = money::read(&root, &old6_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old6_after.currency.as_deref(), Some("JPY"));
    assert_eq!(old6_after.places, 0);
    assert_eq!(old6_after.total_minor.as_deref(), Some("80"));
    assert_eq!(old6_after.source, MoneySource::Read);

    let old1_id = filed_id_for(&state, "Receipts", "Receipts/2026/old1.png");
    state
        .money_set_currency(old1_id, Some("PHP"))
        .expect("change one filled paper");
    let old1_after = money::read(&root, &old1_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old1_after.currency.as_deref(), Some("PHP"));
    assert_eq!(old1_after.places, 2);
    assert_eq!(old1_after.total_minor.as_deref(), Some("4500"));
    assert_eq!(old1_after.source, MoneySource::Typed);
    assert!(
        wait_currency(&root, &old2_sha, Some("PHP"), "6000", 2)
            && wait_currency(&root, &old6_sha, Some("PHP"), "8000", 2),
        "the new typed answer changes other shop-marked papers"
    );
    let old2_after = money::read(&root, &old2_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old2_after.currency.as_deref(), Some("PHP"));
    assert_eq!(old2_after.total_minor.as_deref(), Some("6000"));

    let after_id = inbox_id_for(&state, "Inbox/after.png");
    let after = state
        .suggest_file_with_edits(after_id, &shop_only_edits("Pine Mart Store"))
        .expect("after suggestion");
    let after_money = after.money.expect("after money");
    assert_eq!(after_money.currency.as_deref(), Some("PHP"));
    assert!(!after_money.currency_is_guess);

    drop(state);
    let reopened = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
    let old1_reopened = money::read(&root, &old1_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old1_reopened.currency.as_deref(), Some("PHP"));
    assert_eq!(old1_reopened.source, MoneySource::Typed);
    let old2_reopened = money::read(&root, &old2_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old2_reopened.currency.as_deref(), Some("PHP"));
    assert_eq!(old2_reopened.total_minor.as_deref(), Some("6000"));
    let old3_reopened = money::read(&root, &old3_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old3_reopened.currency, None);
    let old6_reopened = money::read(&root, &old6_sha)
        .expect("read")
        .expect("record");
    assert_eq!(old6_reopened.currency.as_deref(), Some("PHP"));
    assert_eq!(old6_reopened.total_minor.as_deref(), Some("8000"));
    let after_id = inbox_id_for(&reopened, "Inbox/after.png");
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            reopened
                .suggest_file_with_edits(after_id, &shop_only_edits("Pine Mart Store"))
                .ok()
                .and_then(|view| view.money)
                .is_some_and(|money| {
                    money.currency.as_deref() == Some("PHP") && !money.currency_is_guess
                })
        }),
        "the newest shop answer and filled papers survive reopening"
    );
}

#[test]
fn undo_of_the_answer_filing_removes_the_shop_answer_only_when_no_other_has_it() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-undo-shop");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let old1_sha = seed_filed_done(
        &root,
        "Receipts/2026/old1.png",
        194,
        "PINE MART\nTOTAL 45.00\nThank you",
        "Pine Mart",
    );
    let old2_sha = seed_filed_done(
        &root,
        "Receipts/2026/old2.png",
        195,
        "PINE MART INC.\nTOTAL 55.00\nThank you",
        "Pine Mart Inc.",
    );
    seed_inbox_done(&root, "Inbox/answer1.png", 196, "TOTAL 45.00\nThank you");
    seed_inbox_done(&root, "Inbox/answer2.png", 197, "TOTAL 45.00\nThank you");
    seed_inbox_done(&root, "Inbox/answer3.png", 198, "TOTAL 45.00\nThank you");
    seed_inbox_done(&root, "Inbox/next1.png", 199, "TOTAL 65.00\nThank you");
    seed_inbox_done(&root, "Inbox/next2.png", 200, "TOTAL 75.00\nThank you");
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::read(&root, &old1_sha).ok().flatten().is_some()
            && money::read(&root, &old2_sha).ok().flatten().is_some()
    }));
    let answer1 = inbox_id_for(&state, "Inbox/answer1.png");
    file_paper(
        &state,
        answer1,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            [&old1_sha, &old2_sha].iter().all(|sha| {
                money::read(&root, sha)
                    .ok()
                    .flatten()
                    .is_some_and(|record| record.currency.as_deref() == Some("PHP"))
            })
        }),
        "the answer fills older untyped papers in the background"
    );
    state.undo_filing(answer1).expect("undo sole answer");
    let next1 = inbox_id_for(&state, "Inbox/next1.png");
    let next1_view = state
        .suggest_file_with_edits(next1, &shop_only_edits("Pine Mart"))
        .expect("next1 suggestion");
    let next1_money = next1_view.money.expect("next1 money");
    assert!(
        next1_money.currency != Some("PHP".to_string()) || next1_money.currency_is_guess,
        "undoing the only answer means the next paper asks again"
    );
    let next1_sha = seed_inbox_done_sha(&root, "Inbox/next1.png");
    file_paper(&state, next1, shop_only_edits("Pine Mart"));
    assert_eq!(
        money::read(&root, &next1_sha)
            .expect("read")
            .expect("record")
            .currency,
        None
    );

    let answer2 = inbox_id_for(&state, "Inbox/answer2.png");
    file_paper(
        &state,
        answer2,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    let answer3 = inbox_id_for(&state, "Inbox/answer3.png");
    file_paper(
        &state,
        answer3,
        typed_shop_edits("Pine Mart", "4500", "JPY"),
    );
    state.undo_filing(answer3).expect("undo second answer");
    drop(state);
    let reopened = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
    let next2 = inbox_id_for(&reopened, "Inbox/next2.png");
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            reopened
                .suggest_file_with_edits(next2, &shop_only_edits("Pine Mart"))
                .ok()
                .and_then(|view| view.money)
                .is_some_and(|money| {
                    money.currency.as_deref() == Some("PHP") && !money.currency_is_guess
                })
        }),
        "the answer from another paper remains after undo and reopening"
    );
}

fn money_json(root: &Path, sha: &str) -> serde_json::Value {
    serde_json::from_slice(
        &std::fs::read(money::record_path(root, sha)).expect("saved money record"),
    )
    .expect("money JSON")
}

fn wait_currency(root: &Path, sha: &str, currency: Option<&str>, total: &str, places: u8) -> bool {
    wait_until(WAIT_TIMEOUT, || {
        money::read(root, sha).ok().flatten().is_some_and(|record| {
            record.currency.as_deref() == currency
                && record.total_minor.as_deref() == Some(total)
                && record.places == places
        })
    })
}

#[test]
fn shop_currency_marks_follow_answers_and_leave_paper_read_and_typed_currencies() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-shop-marks");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let old1_sha = seed_filed_done(
        &root,
        "Receipts/2026/old1.png",
        211,
        "Pine Mart\nTOTAL 45.00\nThank you",
        "Pine Mart",
    );
    write_open_money_record(&root, &old1_sha, "Receipts/2026/old1.png", "4500");
    let old2_sha = seed_filed_done(
        &root,
        "Receipts/2026/old2.png",
        212,
        "Pine Mart Inc.\nTOTAL 60.00\nThank you",
        "Pine Mart Inc.",
    );
    write_open_money_record(&root, &old2_sha, "Receipts/2026/old2.png", "6000");
    let paper_usd_sha = seed_filed_done(
        &root,
        "Receipts/2026/paper-usd.png",
        213,
        "Pine Mart\nTOTAL USD 20.00\nThank you",
        "Pine Mart",
    );
    let typed_other_sha = seed_typed_answer(
        &root,
        "Receipts/2026/typed-other.png",
        214,
        "Other Shop\nTOTAL 45.00\nThank you",
        "Other Shop",
        "PHP",
        1,
    );
    seed_inbox_done(&root, "Inbox/answer.png", 215, "TOTAL 45.00\nThank you");
    seed_inbox_done(&root, "Inbox/next.png", 216, "TOTAL 45.00\nThank you");
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::testing::choice_cache_ready(&root)
            && money::read(&root, &paper_usd_sha).ok().flatten().is_some()
    }));
    let answer_id = inbox_id_for(&state, "Inbox/answer.png");
    file_paper(
        &state,
        answer_id,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    assert!(
        wait_currency(&root, &old1_sha, Some("PHP"), "4500", 2)
            && wait_currency(&root, &old2_sha, Some("PHP"), "6000", 2),
        "the shop answer fills marked papers"
    );
    let marked = money_json(&root, &old1_sha);
    assert_eq!(
        marked
            .get("currencyFrom")
            .and_then(serde_json::Value::as_str),
        Some("shop"),
        "a filled currency says it came from the shop"
    );
    let paper_usd = money::read(&root, &paper_usd_sha)
        .expect("read")
        .expect("paper-read record");
    assert_eq!(paper_usd.currency.as_deref(), Some("USD"));
    assert_eq!(paper_usd.total_minor.as_deref(), Some("2000"));
    assert!(money_json(&root, &paper_usd_sha)
        .get("currencyFrom")
        .is_none());
    let typed_other = money::read(&root, &typed_other_sha)
        .expect("read")
        .expect("typed record");
    assert_eq!(typed_other.source, MoneySource::Typed);
    assert_eq!(typed_other.currency.as_deref(), Some("PHP"));

    state
        .money_set_currency(answer_id, Some("JPY"))
        .expect("different shop answer");
    assert!(
        wait_currency(&root, &old1_sha, Some("JPY"), "45", 0)
            && wait_currency(&root, &old2_sha, Some("JPY"), "60", 0),
        "marked papers follow a different shop answer and rescale"
    );
    assert_eq!(
        money_json(&root, &old1_sha)
            .get("currencyFrom")
            .and_then(serde_json::Value::as_str),
        Some("shop")
    );
    let paper_usd = money::read(&root, &paper_usd_sha)
        .expect("read")
        .expect("paper-read record");
    assert_eq!(paper_usd.currency.as_deref(), Some("USD"));
    assert_eq!(paper_usd.total_minor.as_deref(), Some("2000"));
    let typed_other = money::read(&root, &typed_other_sha)
        .expect("read")
        .expect("typed record");
    assert_eq!(typed_other.currency.as_deref(), Some("PHP"));
    assert_eq!(typed_other.total_minor.as_deref(), Some("4500"));

    state
        .money_set_currency(answer_id, None)
        .expect("take the answer back");
    assert!(
        wait_currency(&root, &old1_sha, None, "4500", 2)
            && wait_currency(&root, &old2_sha, None, "6000", 2),
        "without an answer marked papers go back to hundredths exactly"
    );
    assert!(
        money_json(&root, &old1_sha).get("currencyFrom").is_none(),
        "a reverted paper no longer claims a shop currency"
    );
    let next_id = inbox_id_for(&state, "Inbox/next.png");
    let next = state
        .suggest_file_with_edits(next_id, &shop_only_edits("Pine Mart"))
        .expect("next suggestion");
    let next_money = next.money.expect("next money");
    assert!(
        next_money.currency.is_none() || next_money.currency_is_guess,
        "the next paper asks again instead of using a removed answer"
    );
}

#[test]
fn two_shop_answers_undo_newer_follow_older_and_undo_jpy_exactly() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-shop-two-answers");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let old1_sha = seed_filed_done(
        &root,
        "Receipts/2026/old1.png",
        221,
        "Pine Mart\nTOTAL 45.00\nThank you",
        "Pine Mart",
    );
    write_open_money_record(&root, &old1_sha, "Receipts/2026/old1.png", "4500");
    let old2_sha = seed_filed_done(
        &root,
        "Receipts/2026/old2.png",
        222,
        "Pine Mart\nTOTAL 60.00\nThank you",
        "Pine Mart",
    );
    write_open_money_record(&root, &old2_sha, "Receipts/2026/old2.png", "6000");
    seed_inbox_done(&root, "Inbox/answer1.png", 223, "TOTAL 45.00\nThank you");
    seed_inbox_done(&root, "Inbox/answer2.png", 224, "TOTAL 45.00\nThank you");
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::testing::choice_cache_ready(&root)
            && money::read(&root, &old1_sha).ok().flatten().is_some()
            && money::read(&root, &old2_sha).ok().flatten().is_some()
    }));
    let answer1 = inbox_id_for(&state, "Inbox/answer1.png");
    let answer2 = inbox_id_for(&state, "Inbox/answer2.png");
    file_paper(
        &state,
        answer1,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    assert!(
        wait_currency(&root, &old1_sha, Some("PHP"), "4500", 2)
            && wait_currency(&root, &old2_sha, Some("PHP"), "6000", 2),
        "the first answer fills marked papers"
    );
    file_paper(
        &state,
        answer2,
        typed_shop_edits("Pine Mart", "4500", "JPY"),
    );
    assert!(
        wait_currency(&root, &old1_sha, Some("JPY"), "45", 0)
            && wait_currency(&root, &old2_sha, Some("JPY"), "60", 0),
        "a newer answer changes marked papers"
    );
    state.undo_filing(answer2).expect("undo newer answer");
    assert!(
        wait_currency(&root, &old1_sha, Some("PHP"), "4500", 2)
            && wait_currency(&root, &old2_sha, Some("PHP"), "6000", 2),
        "undoing the newer answer makes marked papers follow the older answer"
    );
    state.undo_filing(answer1).expect("undo only answer");
    assert!(
        wait_currency(&root, &old1_sha, None, "4500", 2)
            && wait_currency(&root, &old2_sha, None, "6000", 2),
        "taking the last answer back restores the exact old hundredths"
    );

    file_paper(
        &state,
        answer2,
        typed_shop_edits("Pine Mart", "4500", "JPY"),
    );
    assert!(
        wait_currency(&root, &old1_sha, Some("JPY"), "45", 0)
            && wait_currency(&root, &old2_sha, Some("JPY"), "60", 0),
        "a zero-decimal answer fills marked papers"
    );
    state.undo_filing(answer2).expect("undo sole JPY answer");
    assert!(
        wait_currency(&root, &old1_sha, None, "4500", 2)
            && wait_currency(&root, &old2_sha, None, "6000", 2),
        "undoing a JPY answer gives the exact old amounts back"
    );
}

#[test]
fn typed_amounts_on_marked_papers_follow_exact_changes_and_stop_when_digits_would_be_lost() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-marked-typed-amount");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let exact_sha = seed_filed_done(
        &root,
        "Receipts/2026/exact.png",
        241,
        "Pine Mart\nTOTAL 45.00\nThank you",
        "Pine Mart",
    );
    write_open_money_record(&root, &exact_sha, "Receipts/2026/exact.png", "4500");
    let lossy_sha = seed_filed_done(
        &root,
        "Receipts/2026/lossy.png",
        242,
        "Pine Mart\nTOTAL 50.05\nThank you",
        "Pine Mart",
    );
    write_open_money_record(&root, &lossy_sha, "Receipts/2026/lossy.png", "5005");
    seed_inbox_done(&root, "Inbox/answer.png", 243, "TOTAL 45.00\nThank you");
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::testing::choice_cache_ready(&root)
            && money::read(&root, &exact_sha).ok().flatten().is_some()
            && money::read(&root, &lossy_sha).ok().flatten().is_some()
    }));
    let answer_id = inbox_id_for(&state, "Inbox/answer.png");
    file_paper(
        &state,
        answer_id,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    assert!(
        wait_currency(&root, &exact_sha, Some("PHP"), "4500", 2)
            && wait_currency(&root, &lossy_sha, Some("PHP"), "5005", 2),
        "the shop answer fills both marked papers"
    );
    let exact_id = filed_id_for(&state, "Receipts", "Receipts/2026/exact.png");
    let lossy_id = filed_id_for(&state, "Receipts", "Receipts/2026/lossy.png");
    state
        .money_set(exact_id, Some("4600"), None, None)
        .expect("type exact amount");
    state
        .money_set(lossy_id, Some("5005"), None, None)
        .expect("type lossy amount");
    for (sha, total) in [(&exact_sha, "4600"), (&lossy_sha, "5005")] {
        let record = money::read(&root, sha).expect("read").expect("record");
        assert_eq!(record.source, MoneySource::Typed);
        assert_eq!(record.currency.as_deref(), Some("PHP"));
        assert_eq!(record.total_minor.as_deref(), Some(total));
        assert_eq!(
            money_json(&root, sha)
                .get("currencyFrom")
                .and_then(serde_json::Value::as_str),
            Some("shop"),
            "typing only an amount leaves the shop mark"
        );
    }

    state
        .money_set_currency(answer_id, Some("JPY"))
        .expect("change answer to zero decimals");
    assert!(
        wait_currency(&root, &exact_sha, Some("JPY"), "46", 0),
        "a typed amount with exact conversion follows the shop answer"
    );
    let exact = money::read(&root, &exact_sha)
        .expect("read")
        .expect("exact record");
    assert_eq!(exact.source, MoneySource::Typed);
    assert_eq!(exact.currency_from, Some(money::CurrencyFrom::Shop));
    let lossy = money::read(&root, &lossy_sha)
        .expect("read")
        .expect("lossy record");
    assert_eq!(lossy.currency.as_deref(), Some("PHP"));
    assert_eq!(lossy.total_minor.as_deref(), Some("5005"));
    assert_eq!(lossy.places, 2);
    assert_eq!(lossy.source, MoneySource::Typed);
    assert_eq!(lossy.currency_from, Some(money::CurrencyFrom::Shop));
    assert!(lossy.amount_needs_check, "lossy conversion asks to check");

    state
        .money_set_currency(answer_id, None)
        .expect("take answer back");
    assert!(
        wait_currency(&root, &exact_sha, None, "4600", 2)
            && wait_currency(&root, &lossy_sha, None, "5005", 2),
        "typed amounts keep their value when the answer goes away"
    );
}

#[cfg(debug_assertions)]
#[test]
fn closing_halfway_through_a_shop_fill_and_reopening_finishes_correctly() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-shop-reopen");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let old_sha = seed_filed_done(
        &root,
        "Receipts/2026/old.png",
        231,
        "Pine Mart\nTOTAL 45.00\nThank you",
        "Pine Mart",
    );
    write_open_money_record(&root, &old_sha, "Receipts/2026/old.png", "4500");
    seed_inbox_done(&root, "Inbox/answer.png", 232, "TOTAL 45.00\nThank you");
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(wait_until(WAIT_TIMEOUT, || {
        money::testing::choice_cache_ready(&root)
    }));
    let answer_id = inbox_id_for(&state, "Inbox/answer.png");
    let pause = ligpit_lib::money_backfill::testing::pause_before_fill(&old_sha);
    file_paper(
        &state,
        answer_id,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    assert!(pause.wait_reached(WAIT_TIMEOUT), "shop fill paused");
    let before_close = money::read(&root, &old_sha).expect("read").expect("record");
    assert_eq!(before_close.currency, None, "the fill has not written yet");
    drop(state);
    pause.release();
    ligpit_lib::money_backfill::testing::clear();

    let reopened = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_currency(&root, &old_sha, Some("PHP"), "4500", 2),
        "reopening finishes the interrupted shop fill"
    );
    reopened
        .money_set_currency(answer_id, Some("JPY"))
        .expect("changed shop answer after reopen");
    assert!(
        wait_currency(&root, &old_sha, Some("JPY"), "45", 0),
        "marks written after reopening still follow the answer"
    );
    drop(reopened);
    let third = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("TOTAL 45.00\nThank you"),
    );
    assert!(third.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_currency(&root, &old_sha, Some("JPY"), "45", 0),
        "the marked currency survives another open"
    );
    third
        .money_set_currency(answer_id, None)
        .expect("take answer back after reopen");
    assert!(
        wait_currency(&root, &old_sha, None, "4500", 2),
        "taking the answer back after a reopen restores exact hundredths"
    );
}

#[test]
fn reading_trust_new_reading_replaces_read_amount_and_check_mark() {
    let _serial = test_lock();
    let engine =
        TestEngine::fixed("STORE\nSUBTOTAL\nVAT\nTOTAL\nCASH\n100.00\n10.00\n110.00\n110.00");
    let fx = fixture_with(Arc::clone(&engine), "ligpit-q62-new-reading");
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 101);
    file_paper(&fx.state, id, shelf_only("Receipts"));
    let old = money::read(&fx.root, &sha)
        .expect("read")
        .expect("old record");
    assert_eq!(old.total_minor.as_deref(), Some("11000"));
    assert!(
        old.amount_needs_check,
        "the old reading was marked to check"
    );

    engine.set_text("SHOP\nTOTAL PHP 125.00\nPAID");
    fx.state.read_again(id).expect("read again");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.total_minor.as_deref() == Some("12500")
                        && record.currency.as_deref() == Some("PHP")
                        && !record.amount_needs_check
                        && record.source == MoneySource::Read
                })
        }),
        "the newest reading replaces the amount, currency and check mark"
    );
}

#[test]
fn reading_trust_turned_paper_uses_new_reading() {
    let _serial = test_lock();
    let engine = TestEngine::fixed("SHOP\nTOTAL 45.00\nThank you");
    let fx = fixture_with(Arc::clone(&engine), "ligpit-q62-turned");
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 102);
    file_paper(&fx.state, id, shelf_only("Receipts"));
    assert_eq!(
        money::read(&fx.root, &sha)
            .expect("read")
            .expect("old record")
            .total_minor
            .as_deref(),
        Some("4500")
    );

    engine.set_text("SHOP\nTOTAL PHP 125.00\nThank you");
    fx.state.rotate_file(id, true).expect("turn");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.total_minor.as_deref() == Some("12500")
                        && record.currency.as_deref() == Some("PHP")
                })
        }),
        "turning the paper follows its new reading"
    );
}

#[test]
fn reading_trust_no_amount_removes_old_read_amount() {
    let _serial = test_lock();
    let engine = TestEngine::fixed("SHOP\nTOTAL PHP 45.00\nThank you");
    let fx = fixture_with(Arc::clone(&engine), "ligpit-q62-no-amount");
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 103);
    file_paper(&fx.state, id, shelf_only("Receipts"));
    assert_eq!(
        money::read(&fx.root, &sha)
            .expect("read")
            .expect("old record")
            .total_minor
            .as_deref(),
        Some("4500")
    );

    engine.set_text("SHOP\nThank you for visiting\nPlease come again");
    fx.state.read_again(id).expect("read again");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| record.total_minor.is_none() && record.currency.is_none())
        }),
        "an amount the new words no longer support is removed: {:?}",
        money::read(&fx.root, &sha)
    );
    let after = money::read(&fx.root, &sha)
        .expect("read")
        .expect("updated record");
    assert_eq!(after.currency, None);
    assert_eq!(after.source, MoneySource::Read);
}

#[cfg(debug_assertions)]
#[test]
fn reading_trust_typed_amount_left_quiet() {
    let _serial = test_lock();
    let engine = TestEngine::fixed("SHOP\nTOTAL PHP 125.00\nThank you");
    let fx = fixture_with(Arc::clone(&engine), "ligpit-q62-typed-quiet");
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 104);
    file_paper(
        &fx.state,
        id,
        money_edits("Receipts", "777", Some("PHP"), Some("in")),
    );
    let before_bytes = read_file(&money::record_path(&fx.root, &sha));

    engine.set_text("SHOP\nTOTAL PHP 980.00\nThank you");
    ligpit_lib::money_backfill::testing::reset_fills_done();
    fx.state.read_again(id).expect("read again");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_until(Duration::from_secs(10), || {
            ligpit_lib::money_backfill::testing::fills_done() >= 1
        }),
        "the finished reading is handled"
    );
    assert_eq!(
        read_file(&money::record_path(&fx.root, &sha)),
        before_bytes,
        "a typed amount and currency stay exactly as typed, without a check mark"
    );
}

#[test]
fn reading_trust_chosen_paper_currency_wins() {
    let _serial = test_lock();
    let engine = TestEngine::fixed("SHOP\nTOTAL 45.00\nThank you");
    let fx = fixture_with(Arc::clone(&engine), "ligpit-q62-chosen-currency");
    let (id, _rel, sha) = import_ready(&fx, "receipt.png", 105);
    file_paper(&fx.state, id, shelf_only("Receipts"));
    fx.state
        .money_set_currency(id, Some("PHP"))
        .expect("choose paper currency");
    let chosen = money::read(&fx.root, &sha)
        .expect("read")
        .expect("chosen record");
    assert_eq!(chosen.total_minor.as_deref(), Some("4500"));
    assert_eq!(chosen.currency.as_deref(), Some("PHP"));
    assert_eq!(chosen.source, MoneySource::Typed);

    engine.set_text("SHOP\nTOTAL USD 60.00\nThank you");
    fx.state.read_again(id).expect("read again");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.total_minor.as_deref() == Some("6000")
                        && record.currency.as_deref() == Some("PHP")
                        && record.source == MoneySource::Typed
                        && !record.amount_needs_check
                })
        }),
        "the chosen currency stays while the read amount follows the newest reading"
    );
}

#[cfg(debug_assertions)]
#[test]
fn reading_trust_shop_currency_wins() {
    let _serial = test_lock();
    let engine = TestEngine::fixed("TOTAL 45.00\nThank you");
    let temp = temp_dir("ligpit-q62-shop-currency");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let target_sha = seed_filed_done(
        &root,
        "Receipts/2026/target.png",
        106,
        "TOTAL 45.00\nThank you",
        "Pine Mart",
    );
    write_open_money_record(&root, &target_sha, "Receipts/2026/target.png", "4500");
    seed_inbox_done(&root, "Inbox/answer.png", 107, "TOTAL 45.00\nThank you");
    let state = open_existing(
        &app_data,
        &root,
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(wait_until(Duration::from_secs(10), || {
        money::testing::choice_cache_ready(&root)
    }));
    let answer_id = inbox_id_for(&state, "Inbox/answer.png");
    file_paper(
        &state,
        answer_id,
        typed_shop_edits("Pine Mart", "4500", "PHP"),
    );
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&root, &target_sha)
                .ok()
                .flatten()
                .is_some_and(|record| record.currency.as_deref() == Some("PHP"))
        }),
        "the shop answer fills the open paper"
    );
    let target_id = filed_id_for(&state, "Receipts", "Receipts/2026/target.png");
    engine.set_text("TOTAL 60.00\nThank you");
    state.read_again(target_id).expect("read again");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&root, &target_sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.total_minor.as_deref() == Some("6000")
                        && record.currency.as_deref() == Some("PHP")
                })
        }),
        "the shop answer stays while the read amount follows the newest reading"
    );
}

#[test]
fn reading_trust_changed_saved_reading_applied_on_open() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-q62-open-sync");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let rel = "Receipts/2026/old.png";
    write_file(&vault_path(&root, rel), &synthetic_png(110));
    let sha = fsops::sha256_file(&vault_path(&root, rel)).expect("hash");
    filed_metadata(&root, &sha, rel, "Acme Hardware");
    seed_ocr(&root, &sha, "SHOP\nTOTAL PHP 120.00\nThank you");
    let mut old = MoneyRecord::new(&sha, rel, MoneyDocKind::Receipt, MoneySource::Backfill);
    old.total_minor = Some("12000".to_string());
    old.currency = Some("PHP".to_string());
    old.places = 2;
    old.amount_needs_check = true;
    money::write(&root, &old).expect("old backfill record");
    let only_in_hardware = format!(
        "SHOP\nTOTAL PHP 999.00\nThank you\nhardware ref {}",
        "X".repeat(4)
    );
    std::thread::sleep(Duration::from_millis(30));
    seed_ocr(&root, &sha, &only_in_hardware);

    let state = open_existing(&app_data, &root, TestEngine::fixed(&only_in_hardware));
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.total_minor.as_deref() == Some("99900")
                        && record.currency.as_deref() == Some("PHP")
                        && !record.amount_needs_check
                        && record.source == MoneySource::Backfill
                })
        }),
        "an existing backfill record follows a newer saved reading on open"
    );
    drop(state);
    let unchanged_bytes = read_file(&money::record_path(&root, &sha));
    let reopened = open_existing(&app_data, &root, TestEngine::fixed(&only_in_hardware));
    assert!(reopened.vault_status().state == VaultState::Ready);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        read_file(&money::record_path(&root, &sha)),
        unchanged_bytes,
        "an unchanged folder leaves the record alone"
    );
    drop(reopened);
}

#[cfg(debug_assertions)]
#[test]
fn reading_trust_interrupted_update_finishes_on_open() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-q62-interrupted-sync");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let rel = "Receipts/2026/old.png";
    write_file(&vault_path(&root, rel), &synthetic_png(111));
    let sha = fsops::sha256_file(&vault_path(&root, rel)).expect("hash");
    filed_metadata(&root, &sha, rel, "Acme Hardware");
    seed_ocr(&root, &sha, "SHOP\nTOTAL PHP 120.00\nThank you");
    let mut old = MoneyRecord::new(&sha, rel, MoneyDocKind::Receipt, MoneySource::Read);
    old.total_minor = Some("12000".to_string());
    old.currency = Some("PHP".to_string());
    old.places = 2;
    money::write(&root, &old).expect("old read record");
    let old_bytes = read_file(&money::record_path(&root, &sha));
    std::thread::sleep(Duration::from_millis(30));
    seed_ocr(&root, &sha, "SHOP\nTOTAL PHP 999.00\nThank you");

    let pause = ligpit_lib::money_backfill::testing::pause_at_index(0);
    let state = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("SHOP\nTOTAL PHP 999.00\nThank you"),
    );
    assert!(
        pause.wait_reached(WAIT_TIMEOUT),
        "the update pauses before writing"
    );
    drop(state);
    pause.release();
    assert_eq!(
        read_file(&money::record_path(&root, &sha)),
        old_bytes,
        "closing while the update is paused leaves the old record"
    );
    ligpit_lib::money_backfill::testing::clear();

    let reopened = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("SHOP\nTOTAL PHP 999.00\nThank you"),
    );
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.total_minor.as_deref() == Some("99900")
                        && record.currency.as_deref() == Some("PHP")
                        && record.source == MoneySource::Read
                })
        }),
        "the next opening finishes the interrupted update"
    );
    drop(reopened);
}

#[test]
fn reading_trust_reading_before_filing_and_undo_exact() {
    let _serial = test_lock();
    let engine = TestEngine::fixed("SHOP\nTOTAL PHP 125.00\nThank you");
    let fx = fixture_with(Arc::clone(&engine), "ligpit-q62-before-filing");
    let (id, rel, sha) = import_ready(&fx, "receipt.png", 112);
    let mut old = MoneyRecord::new(&sha, &rel, MoneyDocKind::Receipt, MoneySource::Read);
    old.total_minor = Some("12500".to_string());
    old.currency = Some("PHP".to_string());
    old.places = 2;
    money::write(&fx.root, &old).expect("old inbox read record");

    engine.set_text("SHOP\nTOTAL PHP 980.00\nThank you");
    fx.state.read_again(id).expect("read again");
    assert!(fx.state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.total_minor.as_deref() == Some("98000")
                        && record.currency.as_deref() == Some("PHP")
                })
        }),
        "a reading that ends before filing updates the waiting record"
    );
    let before_filing = read_file(&money::record_path(&fx.root, &sha));

    file_paper(&fx.state, id, shelf_only("Receipts"));
    let filed = money::read(&fx.root, &sha)
        .expect("read")
        .expect("filed record");
    assert_eq!(filed.total_minor.as_deref(), Some("98000"));
    fx.state.undo_filing(id).expect("undo");
    assert_eq!(
        read_file(&money::record_path(&fx.root, &sha)),
        before_filing,
        "undo restores the record exactly as it was before filing"
    );
    assert!(metadata::read_metadata(&fx.root, &sha)
        .expect("read")
        .is_none());
}

#[cfg(debug_assertions)]
#[test]
fn reading_trust_reading_during_filing_updates_without_reopen() {
    let _serial = test_lock();
    let engine = GatedEngine::new("SHOP\nTOTAL PHP 125.00\nThank you");
    let fx = fixture_with_any(
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
        "ligpit-q62-during-filing",
    );
    let (id, rel, sha) = import_no_wait(&fx, "receipt.png", 113);
    assert!(engine.wait_started(WAIT_TIMEOUT), "reading started");
    let mut old = MoneyRecord::new(&sha, &rel, MoneyDocKind::Receipt, MoneySource::Read);
    old.total_minor = Some("12500".to_string());
    old.currency = Some("PHP".to_string());
    old.places = 2;
    money::write(&fx.root, &old).expect("old inbox read record");
    let state = Arc::clone(&fx.state);
    let pause = ligpit_lib::commands::testing::pause_next_filing_after_reading("receipt.png");
    let filer = std::thread::spawn(move || state.file_file(id, shelf_only("Receipts")));
    assert!(
        pause.wait_started(WAIT_TIMEOUT),
        "filing paused after checking the reading"
    );
    engine.set_text("SHOP\nTOTAL PHP 980.00\nThank you");
    ligpit_lib::money_backfill::testing::reset_fills_done();
    engine.release();
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            metadata::read_ocr_record(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| record.state == "done" && record.text.contains("980.00"))
        }),
        "the new reading finishes during filing"
    );
    pause.release();
    let filed = filer.join().expect("join").expect("filing succeeds");
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.total_minor.as_deref() == Some("98000")
                        && record.currency.as_deref() == Some("PHP")
                })
        }),
        "the reading that finishes during filing replaces the old amount without reopening"
    );
}

#[cfg(debug_assertions)]
#[test]
fn reading_trust_reading_finished_while_closing_finishes_on_open() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-q62-close");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let rel = "Receipts/2026/target.png";
    write_file(&vault_path(&root, rel), &synthetic_png(114));
    let sha = fsops::sha256_file(&vault_path(&root, rel)).expect("hash");
    filed_metadata(&root, &sha, rel, "Acme Hardware");
    seed_ocr(&root, &sha, "SHOP\nTOTAL PHP 125.00\nThank you");
    let mut old = MoneyRecord::new(&sha, rel, MoneyDocKind::Receipt, MoneySource::Read);
    old.total_minor = Some("12500".to_string());
    old.currency = Some("PHP".to_string());
    old.places = 2;
    money::write(&root, &old).expect("old read record");
    let old_bytes = read_file(&money::record_path(&root, &sha));
    let engine = TestEngine::fixed("SHOP\nTOTAL PHP 980.00\nThank you");
    let state = open_existing(
        &app_data,
        &root,
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let id = filed_id_for(&state, "Receipts", rel);
    let pause = ligpit_lib::money_backfill::testing::pause_before_fill(&sha);
    ligpit_lib::money_backfill::testing::reset_fills_done();
    state.read_again(id).expect("read again");
    assert!(
        pause.wait_reached(WAIT_TIMEOUT),
        "the fill pauses after the new reading finished"
    );
    let started = Instant::now();
    drop(state);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "closing stops the paused worker quickly"
    );
    pause.release();
    assert_eq!(
        read_file(&money::record_path(&root, &sha)),
        old_bytes,
        "closing before the fill writes keeps the old record"
    );
    ligpit_lib::money_backfill::testing::clear();
    let reopened = open_existing(
        &app_data,
        &root,
        TestEngine::fixed("SHOP\nTOTAL PHP 980.00\nThank you"),
    );
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.total_minor.as_deref() == Some("98000")
                        && record.currency.as_deref() == Some("PHP")
                        && !record.amount_needs_check
                })
        }),
        "the next opening finishes the reading that ended while closing"
    );
    drop(reopened);
}

#[cfg(debug_assertions)]
#[test]
fn reading_trust_undo_after_reading_during_filing_removes_auto_record() {
    let _serial = test_lock();
    let engine = GatedEngine::new(RECEIPT_TEXT);
    let fx = fixture_with_any(
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
        "ligpit-q62-undo-during-auto",
    );
    let (id, rel, sha) = import_no_wait(&fx, "receipt.png", 115);
    assert!(engine.wait_started(WAIT_TIMEOUT), "reading started");
    let state = Arc::clone(&fx.state);
    let pause = ligpit_lib::commands::testing::pause_next_filing_after_reading("receipt.png");
    let filer = std::thread::spawn(move || state.file_file(id, shelf_only("Receipts")));
    assert!(
        pause.wait_started(WAIT_TIMEOUT),
        "filing paused after checking the reading"
    );
    engine.release();
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            metadata::read_ocr_record(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| record.state == "done")
        }),
        "reading finishes during filing"
    );
    pause.release();
    filer.join().expect("join").expect("filing succeeds");
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| record.total_minor.as_deref() == Some("125000"))
        }),
        "the auto read record is saved after the reading"
    );
    fx.state.undo_filing(id).expect("undo");
    assert!(
        money::read(&fx.root, &sha).expect("read").is_none(),
        "undo removes the automatic read record created during filing"
    );
    assert!(metadata::read_metadata(&fx.root, &sha)
        .expect("read")
        .is_none());
    let inbox = fx.state.list_inbox().expect("inbox");
    assert!(inbox.iter().any(|row| row.path == rel));
}

#[cfg(debug_assertions)]
#[test]
fn reading_trust_undo_after_reading_during_filing_restores_previous_read_record() {
    let _serial = test_lock();
    let engine = GatedEngine::new("SHOP\nTOTAL PHP 125.00\nThank you");
    let fx = fixture_with_any(
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
        "ligpit-q62-undo-during-old",
    );
    let (id, rel, sha) = import_no_wait(&fx, "receipt.png", 116);
    assert!(engine.wait_started(WAIT_TIMEOUT), "reading started");
    let mut old = MoneyRecord::new(&sha, &rel, MoneyDocKind::Receipt, MoneySource::Read);
    old.total_minor = Some("12500".to_string());
    old.currency = Some("PHP".to_string());
    old.places = 2;
    money::write(&fx.root, &old).expect("old inbox read record");
    let old_bytes = read_file(&money::record_path(&fx.root, &sha));
    let state = Arc::clone(&fx.state);
    let pause = ligpit_lib::commands::testing::pause_next_filing_after_reading("receipt.png");
    let filer = std::thread::spawn(move || state.file_file(id, shelf_only("Receipts")));
    assert!(
        pause.wait_started(WAIT_TIMEOUT),
        "filing paused after checking the reading"
    );
    engine.set_text("SHOP\nTOTAL PHP 980.00\nThank you");
    engine.release();
    assert!(
        wait_until(WAIT_TIMEOUT, || {
            metadata::read_ocr_record(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| record.state == "done" && record.text.contains("980.00"))
        }),
        "the newer reading finishes during filing"
    );
    pause.release();
    filer.join().expect("join").expect("filing succeeds");
    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&fx.root, &sha)
                .ok()
                .flatten()
                .is_some_and(|record| record.total_minor.as_deref() == Some("98000"))
        }),
        "the newer reading replaces the old amount"
    );
    fx.state.undo_filing(id).expect("undo");
    assert_eq!(
        read_file(&money::record_path(&fx.root, &sha)),
        old_bytes,
        "undo restores the previous read record exactly"
    );
}

#[cfg(debug_assertions)]
#[ignore = "manual timing for opening an unchanged 3,000 paper folder"]
#[test]
fn measure_opening_unchanged_3000_filed_paper_folder() {
    let temp = temp_dir("ligpit-q62-measure-3000");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");
    let mut sample_sha = String::new();
    for index in 0..3000u32 {
        let rel = format!("Receipts/2026/paper-{index:04}.png");
        write_file(&vault_path(&root, &rel), &unique_synthetic_png(index));
        let sha = fsops::sha256_file(&vault_path(&root, &rel)).expect("hash");
        seed_ocr(&root, &sha, "SHOP\nTOTAL PHP 45.00\nThank you");
        filed_metadata(&root, &sha, &rel, "Pine Mart");
        let mut record = MoneyRecord::new(&sha, &rel, MoneyDocKind::Receipt, MoneySource::Read);
        record.total_minor = Some("4500".to_string());
        record.currency = Some("PHP".to_string());
        record.places = 2;
        money::write(&root, &record).expect("read money record");
        if index == 0 {
            sample_sha = sha;
        }
    }
    let sample_bytes = read_file(&money::record_path(&root, &sample_sha));
    for run in 1..=3 {
        let before_waits = ligpit_lib::money_backfill::testing::worker_waits();
        let started = Instant::now();
        let state = AppState::new(&app_data, TestEngine::fixed("TOTAL PHP 45.00"));
        state.vault_use_existing(&root).expect("open vault");
        let open = started.elapsed();
        let idle_started = Instant::now();
        assert!(
            wait_until(Duration::from_secs(60), || {
                ligpit_lib::money_backfill::testing::worker_waits() > before_waits
            }),
            "the money worker finishes its backfill pass"
        );
        let idle = idle_started.elapsed();
        println!(
            "3000-paper open run {run}: open_ms={:.1} worker_idle_ms={:.1} total_ms={:.1}",
            open.as_secs_f64() * 1000.0,
            idle.as_secs_f64() * 1000.0,
            started.elapsed().as_secs_f64() * 1000.0
        );
        drop(state);
        assert_eq!(
            read_file(&money::record_path(&root, &sample_sha)),
            sample_bytes,
            "an unchanged paper record is not rewritten"
        );
    }
}

#[test]
fn undo_filing_after_a_later_money_change_moves_the_money_record_path_back_too() {
    let _serial = test_lock();
    let fx = fixture_with(TestEngine::fixed(RECEIPT_TEXT), "ligpit-money-undo-path");
    let (id, rel, sha) = import_ready(&fx, "receipt.png", 81);
    let filed = file_paper(
        &fx.state,
        id,
        money_edits("Receipts", "700", Some("PHP"), Some("out")),
    );
    let filed_path = filed.file.path.clone();
    assert_ne!(filed_path, rel);
    fx.state
        .money_set_currency(id, Some("JPY"))
        .expect("change currency after filing");
    let changed = money::read(&fx.root, &sha)
        .expect("read changed money")
        .expect("changed money record");
    assert_eq!(changed.last_known_rel_path, filed_path);
    let undone = fx
        .state
        .undo_filing(id)
        .expect("undo filing after money change");
    assert_eq!(undone.file.path, rel);
    let kept = money::read(&fx.root, &sha)
        .expect("read kept money")
        .expect("kept money record");
    assert_eq!(kept.currency.as_deref(), Some("JPY"));
    assert_eq!(kept.total_minor, changed.total_minor);
    assert_eq!(
        kept.last_known_rel_path, rel,
        "a money record kept after Undo must point at the file's restored path"
    );
}

#[test]
fn undo_filing_keeps_a_later_typed_amount_and_moves_its_record_back_to_inbox() {
    let _serial = test_lock();
    let fx = fixture_with(
        TestEngine::fixed("Passport\nTOTAL 12.50\nThank you"),
        "ligpit-money-typed-after-filing-undo",
    );
    let (id, _rel, sha) = import_ready(&fx, "id.png", 71);
    file_paper(&fx.state, id, shelf_only("Receipts"));
    assert!(
        money::read(&fx.root, &sha).expect("read").is_none(),
        "the paper starts without a money record"
    );
    let filed = fx
        .state
        .money_set(id, Some("1250"), Some("USD"), None)
        .expect("type an amount after filing");
    assert_eq!(
        filed.money.expect("money").total_minor.as_deref(),
        Some("1250")
    );
    let filed_path = fx.state.get_file(id).expect("filed row").path;
    assert_eq!(
        money::read(&fx.root, &sha)
            .unwrap()
            .unwrap()
            .last_known_rel_path,
        filed_path
    );
    let undone = fx.state.undo_filing(id).expect("undo filing");
    assert_ne!(undone.file.path, filed_path);
    let kept = money::read(&fx.root, &sha)
        .expect("read money")
        .expect("typed amount is kept");
    assert_eq!(kept.source, MoneySource::Typed);
    assert_eq!(kept.total_minor.as_deref(), Some("1250"));
    assert_eq!(kept.currency.as_deref(), Some("USD"));
    assert_eq!(
        kept.last_known_rel_path, undone.file.path,
        "the typed record must follow the paper back to Inbox"
    );
}

#[test]
fn vault_switch_during_a_paused_filing_reports_vault_changed_and_keeps_the_old_inbox_file() {
    let _serial = test_lock();
    let fx = fixture_with(
        TestEngine::fixed(RECEIPT_TEXT),
        "ligpit-money-switch-paused-filing",
    );
    let (id, rel, sha) = import_ready(&fx, "receipt.png", 83);
    let pause = ligpit_lib::commands::testing::pause_next_filing_after_reading("receipt.png");
    let worker_state = Arc::clone(&fx.state);
    let worker = std::thread::spawn(move || {
        worker_state.file_file(id, money_edits("Receipts", "700", Some("PHP"), Some("out")))
    });
    assert!(pause.wait_started(WAIT_TIMEOUT), "filing should pause");
    let other_root = fx.temp.path().join("OtherVault");
    let switched = fx.state.vault_choose(&other_root).expect("switch away");
    assert_eq!(PathBuf::from(switched.vault), other_root);
    pause.release();
    let result = worker.join().expect("filing join");
    let error = result.expect_err("a late filing must not succeed on the old vault");
    assert_eq!(
        error.code, "vaultChanged",
        "late filing should return vaultChanged: {error:?}"
    );
    assert!(
        fx.root.join(&rel).is_file(),
        "the old vault paper must stay in Inbox"
    );
    let receipts = fx.root.join("Receipts").join("2026");
    if receipts.is_dir() {
        assert!(
            std::fs::read_dir(&receipts)
                .expect("receipts")
                .next()
                .is_none(),
            "the late filing must not publish a file in the old vault"
        );
    }
    assert!(
        metadata::read_metadata(&fx.root, &sha)
            .expect("read metadata")
            .is_none(),
        "the late filing must not save details in the old vault"
    );
    assert!(
        money::read(&fx.root, &sha).expect("read money").is_none(),
        "the late filing must not save a money record in the old vault"
    );
}

#[test]
fn a_guessed_amount_is_in_hundredths_with_and_without_a_saved_record() {
    let _serial = test_lock();
    // Usual currency, its own total, the same total in hundredths, the total as
    // saved once chosen, and whether hundredths had to drop a digit.
    for (seed, code, typed, text, hundredths, chosen, lossy) in [
        (61, "JPY", "980", "1,500", "150000", "1500", false),
        (63, "KWD", "2000", "1.500", "150", "1500", false),
        (65, "KWD", "2000", "1.235", "123", "1230", true),
    ] {
        let engine = TestEngine::fixed("FIRST SHOP\nTOTAL 9\nThank you");
        let fx = fixture_with(Arc::clone(&engine), "ligpit-money-guess-places");
        let (first, _, _) = import_ready(&fx, "first.png", seed);
        file_paper(
            &fx.state,
            first,
            money_edits("Receipts", typed, Some(code), Some("out")),
        );

        engine.set_text(&format!(
            "CORNER SHOP\nOFFICIAL RECEIPT\nTOTAL {text}\nThank you"
        ));
        let (id, _, sha) = import_ready(&fx, "guess.png", seed + 1);
        let shown = || {
            let found = fx.state.suggest_file(id).expect("suggest");
            found
                .money
                .unwrap_or_else(|| panic!("no money for {code} {text}: {}", found.doc_kind))
        };
        let waiting = shown();
        assert!(waiting.currency_is_guess, "{code} {text}");
        assert_eq!(waiting.currency.as_deref(), Some(code), "{code} {text}");
        assert_eq!(
            waiting.total_minor.as_deref(),
            Some(hundredths),
            "{code} {text}"
        );
        assert_eq!(waiting.amount_needs_check, lossy, "{code} {text}");

        file_paper(&fx.state, id, shelf_only("Receipts"));
        let saved = money::read(&fx.root, &sha).expect("read").expect("record");
        assert_eq!(
            fx.state.money_get(id).expect("get").money,
            Some(waiting.clone())
        );

        // A filed paper with no record says the same as one with it.
        money::remove(&fx.root, &sha).expect("remove record");
        assert_eq!(
            fx.state.money_get(id).expect("get").money,
            Some(waiting.clone())
        );

        // A record made from that view keeps the same total.
        fx.state
            .money_set(id, None, None, Some("out"))
            .expect("direction");
        let made = money::read(&fx.root, &sha).expect("read").expect("made");
        assert_eq!(
            made.total_minor.as_deref(),
            Some(hundredths),
            "{code} {text}"
        );
        assert_eq!(made.places, 2);
        assert_eq!(made.currency, None);
        fx.state.money_set_currency(id, Some(code)).expect("choose");
        let after = money::read(&fx.root, &sha).expect("read").expect("chosen");
        assert_eq!(after.total_minor.as_deref(), Some(chosen), "{code} {text}");

        // Waiting again after Undo, with a record beside it or without.
        money::remove(&fx.root, &sha).expect("drop the typed record");
        money::write(&fx.root, &saved).expect("as filed");
        fx.state.undo_filing(id).expect("undo");
        money::write(&fx.root, &saved).expect("record beside a waiting paper");
        let with_record = shown();
        assert_eq!(with_record, waiting, "{code} {text}");
    }
}

#[test]
fn a_saved_total_is_shown_in_the_places_of_its_currency() {
    let _serial = test_lock();
    // The text's total, the currency chosen, what is saved, what is shown.
    for (seed, text, code, saved_total, saved_places, shown, lossy) in [
        (71, "12.50", "JPY", "1250", 2, "12", true),
        (72, "12.50", "KRW", "1250", 2, "12", true),
        (73, "1,500.00", "JPY", "1500", 0, "1500", false),
    ] {
        let engine = TestEngine::fixed(&format!(
            "CORNER SHOP\nOFFICIAL RECEIPT\nTOTAL {text}\nThank you"
        ));
        let fx = fixture_with(engine, "ligpit-money-shown-places");
        let (id, _, sha) = import_ready(&fx, "receipt.png", seed);
        file_paper(&fx.state, id, shelf_only("Receipts"));
        fx.state.money_set_currency(id, Some(code)).expect("choose");
        let saved = money::read(&fx.root, &sha).expect("read").expect("record");
        assert_eq!(
            saved.total_minor.as_deref(),
            Some(saved_total),
            "{text} {code}"
        );
        assert_eq!(saved.places, saved_places, "{text} {code}");
        let view = fx.state.money_get(id).expect("get").money.expect("money");
        assert_eq!(view.total_minor.as_deref(), Some(shown), "{text} {code}");
        assert_eq!(view.amount_needs_check, lossy, "{text} {code}");
        let kept = money::read(&fx.root, &sha).expect("read").expect("record");
        assert_eq!(kept, saved, "showing it changes nothing saved");
    }
}

#[test]
fn old_empty_code_check_one_receipt_gets_words_and_amount_on_next_start() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-money-old-empty-code-check");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    ligpit_lib::vault::create_vault(&root).expect("vault");

    let empty_rel = "Receipts/2026/empty-receipt.png";
    write_file(&vault_path(&root, empty_rel), &synthetic_png(71));
    let empty_sha = fsops::sha256_file(&vault_path(&root, empty_rel)).expect("hash");
    filed_metadata(&root, &empty_sha, empty_rel, "Acme Hardware");
    let empty = MoneyRecord::new(
        &empty_sha,
        empty_rel,
        MoneyDocKind::Receipt,
        MoneySource::Read,
    );
    money::write(&root, &empty).expect("empty money record");
    metadata::write_ocr_record_checked_with_qr(
        &root,
        &empty_sha,
        &metadata::OcrRecord {
            engine: Some("mock".to_string()),
            state: "no_text".to_string(),
            text: String::new(),
        },
        None,
        Some(1),
        Some(false),
    )
    .expect("old empty record");

    let typed_rel = "Receipts/2026/typed-receipt.png";
    write_file(&vault_path(&root, typed_rel), &synthetic_png(72));
    let typed_sha = fsops::sha256_file(&vault_path(&root, typed_rel)).expect("hash");
    filed_metadata(&root, &typed_sha, typed_rel, "Acme Hardware");
    let mut typed = MoneyRecord::new(
        &typed_sha,
        typed_rel,
        MoneyDocKind::Receipt,
        MoneySource::Typed,
    );
    typed.total_minor = Some("777".to_string());
    typed.places = 2;
    typed.currency = Some("PHP".to_string());
    typed.money_direction = Some(MoneyDirection::Out);
    money::write(&root, &typed).expect("typed money record");
    metadata::write_ocr_record_checked_with_qr(
        &root,
        &typed_sha,
        &metadata::OcrRecord {
            engine: Some("mock".to_string()),
            state: "no_text".to_string(),
            text: String::new(),
        },
        None,
        Some(1),
        Some(false),
    )
    .expect("old empty record beside typed amount");

    let state = open_existing(&app_data, &root, TestEngine::fixed(RECEIPT_TEXT));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR finishes");
    assert!(state.wait_until_money_idle(WAIT_TIMEOUT), "money finishes");

    assert!(
        wait_until(Duration::from_secs(10), || {
            metadata::read_ocr_record(&root, &empty_sha)
                .ok()
                .flatten()
                .is_some_and(|record| record.state == "done" && record.text == RECEIPT_TEXT)
        }),
        "the old empty receipt gets its words: {:?}",
        metadata::read_ocr_record(&root, &empty_sha)
    );
    for sha in [&empty_sha, &typed_sha] {
        let (record, _, code_check) = metadata::read_ocr_record_full(&root, sha)
            .expect("record read")
            .expect("record");
        assert_eq!(record.state, "done");
        assert_eq!(record.text, RECEIPT_TEXT);
        assert_eq!(code_check, Some(metadata::OCR_CODE_CHECK_VERSION));
    }
    assert_eq!(
        state.search("ACME HARDWARE").expect("search").len(),
        2,
        "both receipts are searchable by their words"
    );

    assert!(
        wait_until(Duration::from_secs(10), || {
            money::read(&root, &empty_sha)
                .ok()
                .flatten()
                .is_some_and(|record| {
                    record.total_minor.as_deref() == Some("125000")
                        && record.currency.as_deref() == Some("PHP")
                })
        }),
        "the old empty receipt gets its amount in Money: {:?}",
        money::read(&root, &empty_sha)
    );
    let filled = money::read(&root, &empty_sha)
        .expect("read")
        .expect("filled record");
    assert_eq!(filled.total_minor.as_deref(), Some("125000"));
    assert_eq!(filled.currency.as_deref(), Some("PHP"));
    assert_eq!(filled.source, MoneySource::Read);

    let kept = money::read(&root, &typed_sha)
        .expect("read")
        .expect("typed record");
    assert_eq!(
        kept.total_minor.as_deref(),
        Some("777"),
        "typed amount stays"
    );
    assert_eq!(kept.currency.as_deref(), Some("PHP"));
    assert_eq!(kept.source, MoneySource::Typed);

    let book = state.money_book().expect("money book");
    assert!(book.problems.is_empty(), "problems: {:?}", book.problems);
    let mut totals: Vec<(Option<String>, Option<String>)> = book
        .papers
        .iter()
        .map(|paper| (paper.total_minor.clone(), paper.currency.clone()))
        .collect();
    totals.sort();
    assert_eq!(
        totals,
        vec![
            (Some("125000".to_string()), Some("PHP".to_string())),
            (Some("777".to_string()), Some("PHP".to_string())),
        ]
    );
    drop(state);
}

#[cfg(debug_assertions)]
#[test]
fn example_a_pdf_is_suggested_filed_and_counted_in_october() {
    let _serial = test_lock();
    const EXAMPLE_A_LINES: &[&str] = &[
        "OFFICIAL RECEIPT",
        "GARDEN CARE, DESIGN & MAINTENANCE",
        "PAYMENT CONFIRMED",
        "PAID IN FULL",
        "RECEIVED FROM",
        "Sample Hills Homeowners Assoc., Inc.",
        "ISSUED BY",
        "Dalisay M. Halimbawa",
        "Lead Gardener",
        "Receipt no.",
        "OR-SH-20261013",
        "Billing period",
        "October 2026",
        "Payment method",
        "GCash",
        "Date paid",
        "OCTOBER-13-2026",
        "Ref: 1000 200 300400",
        "DESCRIPTION RATE STATUS AMOUNT",
        "Lawn Design & Updates",
        "Standard No Charge ₱0.00",
        "Tools & Storage",
        "Garden Plan Included ₱0.00",
        "Monthly Garden Care",
        "Monthly Paid ₱2,500.00",
        "Total Amount Paid: ₱2,500.00",
        "Balance Due: ₱0.00",
        "AUTHORIZED SIGNATURE",
        "Dalisay M. Halimbawa",
        "Lead Gardener",
    ];
    let fx = fixture_with(TestEngine::fixed(""), "ligpit-example-a-pdf");
    let source = fx.temp.path().join("garden-care-receipt.pdf");
    write_file(&source, &build_text_lines_page(EXAMPLE_A_LINES));
    let imported = fx
        .state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import should succeed");
    assert_eq!(imported.len(), 1);
    let id = imported[0].id.expect("imported id");
    let rel = imported[0].path.clone().expect("imported path");
    let sha = imported[0].sha256.clone().expect("sha");
    assert!(rel.ends_with(".pdf"), "imported PDF path {rel}");
    assert!(
        fx.state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "PDF OCR should finish"
    );
    assert!(
        fx.state.wait_until_money_idle(WAIT_TIMEOUT),
        "money work should finish"
    );

    let suggestion = fx.state.suggest_file(id).expect("suggestion");
    assert_eq!(suggestion.date, "2026-10-13");
    assert_eq!(suggestion.shelf.as_deref(), Some("Receipts"));
    assert_eq!(suggestion.doc_kind, "receipt");
    assert_eq!(
        suggestion.store.as_deref(),
        Some("Dalisay M. Halimbawa"),
        "the issuer label names the shop, not the service subtitle"
    );
    assert_eq!(suggestion.item.as_deref(), Some("Monthly Garden Care"));
    let suggested_money = suggestion.money.expect("suggested money");
    assert_eq!(suggested_money.total_minor.as_deref(), Some("250000"));
    assert_eq!(suggested_money.currency.as_deref(), Some("PHP"));
    assert_eq!(
        suggested_money.money_direction,
        Some(MoneyDirection::Out),
        "a paid receipt with zero balance is money out"
    );
    assert!(!suggested_money.amount_needs_check);
    assert!(!suggested_money.currency_is_guess);

    let filed = file_paper(
        &fx.state,
        id,
        FileEdits {
            shelf: Some("Receipts".to_string()),
            date: Some(suggestion.date.clone()),
            store: suggestion.store.clone(),
            item: suggestion.item.clone(),
            filename: Some(suggestion.filename.clone()),
            ..FileEdits::default()
        },
    );
    assert_eq!(
        filed.file.path,
        "Receipts/2026/2026-10-13_Dalisay-M.-Halimbawa_monthly-garden-care-receipt.pdf"
    );

    let record = money::read(&fx.root, &sha)
        .expect("read money record")
        .expect("money record saved at filing");
    assert_eq!(record.total_minor.as_deref(), Some("250000"));
    assert_eq!(record.currency.as_deref(), Some("PHP"));
    assert_eq!(record.money_direction, Some(MoneyDirection::Out));
    assert!(!record.amount_needs_check);

    let book = fx.state.money_book().expect("money book");
    assert!(book.problems.is_empty(), "problems: {:?}", book.problems);
    assert_eq!(book.papers.len(), 1, "papers: {:?}", book.papers);
    let paper = &book.papers[0];
    assert_eq!(paper.date.as_deref(), Some("2026-10-13"));
    assert_eq!(paper.drawer.as_deref(), Some("Receipts"));
    assert_eq!(paper.store.as_deref(), Some("Dalisay M. Halimbawa"));
    assert_eq!(paper.item.as_deref(), Some("Monthly Garden Care"));
    assert_eq!(paper.total_minor.as_deref(), Some("250000"));
    assert_eq!(paper.currency.as_deref(), Some("PHP"));
    assert_eq!(paper.money_direction, Some(MoneyDirection::Out));
    assert!(!paper.amount_needs_check);
    let october_php_out: i64 = book
        .papers
        .iter()
        .filter(|paper| {
            paper
                .date
                .as_deref()
                .is_some_and(|date| date.starts_with("2026-10"))
                && paper.currency.as_deref() == Some("PHP")
                && paper.money_direction == Some(MoneyDirection::Out)
                && !paper.amount_needs_check
        })
        .map(|paper| {
            paper
                .total_minor
                .as_deref()
                .expect("amount")
                .parse::<i64>()
                .expect("whole minor units")
        })
        .sum();
    assert_eq!(
        october_php_out, 250_000,
        "October counts this receipt as ₱2,500.00"
    );
}
