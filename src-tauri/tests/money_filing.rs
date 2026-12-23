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
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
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
}

impl TestEngine {
    fn fixed(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: text.to_string(),
        })
    }
}

impl OcrEngine for TestEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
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
    let temp = temp_dir(prefix);
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = Arc::new(AppState::new(&app_data, engine));
    choose_vault(&state, &root);
    Fixture { temp, root, state }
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

fn open_existing(app_data: &Path, root: &Path, engine: Arc<TestEngine>) -> AppState {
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
