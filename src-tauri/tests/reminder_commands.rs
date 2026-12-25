//! Reminder commands, gates, index updates and speed. All fixtures are synthetic.

mod common;

use common::{read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, CommandError, FileEdits, VaultState};
use ligpit_lib::db::Db;
use ligpit_lib::fsops;
use ligpit_lib::metadata;
use ligpit_lib::money::{DocKind as MoneyDocKind, MoneyRecord, MoneySource};
use ligpit_lib::ocr::{OcrEngine, OcrError, OcrLine, OcrOutput};
use ligpit_lib::vault;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const RECEIPT_TEXT: &str = "ACME HARDWARE\nTOTAL PHP 1,250.00\nThank you";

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

fn local_today() -> chrono::NaiveDate {
    chrono::Local::now().date_naive()
}

fn date_text(date: chrono::NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

fn future_day(days: u64) -> String {
    date_text(local_today() + chrono::Days::new(days))
}

fn past_day(days: u64) -> String {
    date_text(local_today() - chrono::Days::new(days))
}

fn vault_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn metadata_fields(
    root: &Path,
    sha: &str,
    rel: &str,
    store: &str,
    item: &str,
) -> metadata::Metadata {
    let mut record = metadata::Metadata::new(sha, rel);
    record.store = Some(store.to_string());
    record.item = Some(item.to_string());
    record.date = Some("2026-03-14".to_string());
    record.state = "none".to_string();
    record.filed_at_us = Some(1_700_000_000_000_000);
    metadata::write_metadata(root, &record).expect("seed metadata");
    record
}

fn seed_indexed(root: &Path, rel: &str, bytes: &[u8], store: &str, item: &str) -> String {
    let path = root.join(rel);
    write_file(&path, bytes);
    let sha = fsops::sha256_file(&path).expect("hash");
    metadata::write_ocr_text_with_engine(root, &sha, "mock", "synthetic reading")
        .expect("seed OCR");
    metadata_fields(root, &sha, rel, store, item);
    sha
}

struct Fixture {
    _temp: Option<TempDir>,
    root: PathBuf,
    app_data: PathBuf,
    state: Arc<AppState>,
    _prefix: String,
}

fn new_fixture(prefix: &str) -> Fixture {
    let temp = temp_dir(prefix);
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    let state = Arc::new(AppState::new(&app_data, TestEngine::fixed(RECEIPT_TEXT)));
    state.vault_choose(&root).expect("vault should be chosen");
    Fixture {
        _temp: Some(temp),
        root,
        app_data,
        state,
        _prefix: prefix.to_string(),
    }
}

/// Closes the first Ligpit before the second opens, as the app itself does:
/// Windows does not let an index be replaced while another copy has it open.
fn reopen_fixture(fixture: Fixture, engine: Arc<dyn OcrEngine + Send + Sync>) -> Fixture {
    let Fixture {
        _temp,
        root,
        app_data,
        state,
        _prefix,
    } = fixture;
    assert_eq!(Arc::strong_count(&state), 1, "nothing else keeps it open");
    drop(state);
    let state = Arc::new(AppState::new(&app_data, engine));
    state.vault_use_existing(&root).expect("vault opens");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    Fixture {
        _temp,
        root,
        app_data,
        state,
        _prefix,
    }
}

fn import_ready(fixture: &Fixture, name: &str, seed: u8) -> (i64, String, String) {
    let source = fixture.root.parent().expect("temp").join(name);
    write_file(&source, &synthetic_png(seed));
    let imports = fixture
        .state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import should succeed");
    assert_eq!(imports.len(), 1);
    let id = imports[0].id.expect("imported id");
    let rel = imports[0].path.clone().expect("imported path");
    let sha = imports[0].sha256.clone().expect("sha");
    assert!(
        fixture.state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "OCR should finish"
    );
    (id, rel, sha)
}

fn file_everything(
    state: &AppState,
    id: i64,
    shelf: &str,
    filename: &str,
) -> ligpit_lib::commands::FileResult {
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some(shelf.to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Claw Hammer".to_string()),
                filename: Some(filename.to_string()),
                ..FileEdits::default()
            },
        )
        .expect("filing should succeed")
}

fn metadata_of(root: &Path, sha: &str) -> metadata::Metadata {
    metadata::read_metadata(root, sha)
        .expect("metadata read")
        .expect("metadata exists")
}

fn shelf_row(state: &AppState, shelf: &str, sha: &str) -> ligpit_lib::commands::FileView {
    state
        .list_shelf(shelf)
        .expect("list shelf")
        .into_iter()
        .find(|view| view.sha256 == sha)
        .expect("row in shelf")
}

#[test]
fn coming_up_and_list_reminders_return_rows_and_refuse_bad_dates() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-list");
    let overdue = seed_indexed(
        &fx.root,
        "Bills/2026/overdue.pdf",
        b"overdue",
        "Acme",
        "Overdue item",
    );
    let soon = seed_indexed(
        &fx.root,
        "Bills/2026/soon.pdf",
        b"soon",
        "Acme",
        "Soon item",
    );
    let far = seed_indexed(&fx.root, "Bills/2026/far.pdf", b"far", "Acme", "Far item");
    let done = seed_indexed(
        &fx.root,
        "Bills/2026/done.pdf",
        b"done",
        "Acme",
        "Done item",
    );
    let none = seed_indexed(
        &fx.root,
        "Bills/2026/none.pdf",
        b"none",
        "Acme",
        "None item",
    );
    fx.state.rebuild_index().expect("index");
    let today = date_text(local_today());
    let overdue_day = past_day(4);
    let soon_day = future_day(5);
    let far_day = future_day(100);
    fx.state
        .set_reminder(&overdue, &overdue_day, Some("  Overdue note  "))
        .expect("overdue");
    fx.state
        .set_reminder(&soon, &soon_day, Some("Soon note"))
        .expect("soon");
    fx.state.set_reminder(&far, &far_day, None).expect("far");
    fx.state.set_reminder(&done, &soon_day, None).expect("done");
    fx.state.done_reminder(done).expect("done command");
    let _ = none;

    let soon_rows = fx.state.coming_up(&today).expect("coming up");
    assert_eq!(
        soon_rows
            .iter()
            .map(|row| row.sha256.as_str())
            .collect::<Vec<_>>(),
        vec![overdue.as_str(), soon.as_str()]
    );
    assert_eq!(soon_rows[0].path, "Bills/2026/overdue.pdf");
    assert_eq!(soon_rows[0].title, "Overdue item, Acme");
    assert_eq!(soon_rows[0].shelf.as_deref(), Some("Bills"));
    assert_eq!(soon_rows[0].due_date, overdue_day);
    assert_eq!(soon_rows[0].state, "pending");
    assert_eq!(soon_rows[0].note.as_deref(), Some("Overdue note"));

    let all_rows = fx.state.list_reminders(&today).expect("list reminders");
    assert_eq!(
        all_rows
            .iter()
            .map(|row| row.sha256.as_str())
            .collect::<Vec<_>>(),
        vec![overdue.as_str(), soon.as_str(), far.as_str()]
    );

    let json = serde_json::to_value(&all_rows[0]).expect("row json");
    let object = json.as_object().expect("object");
    for key in [
        "sha256", "path", "title", "shelf", "dueDate", "state", "note",
    ] {
        assert!(object.contains_key(key), "missing camelCase key {key}");
    }
    assert!(!object.contains_key("due_date"));

    for (result, command) in [
        (fx.state.coming_up("not-a-date"), "coming_up"),
        (fx.state.list_reminders("2026-02-30"), "list_reminders"),
    ] {
        let error = result.expect_err("bad date should fail");
        assert_eq!(error.code, "invalidDate", "{command}");
        assert!(
            error.message.contains("date"),
            "{command}: {}",
            error.message
        );
        assert!(!error.message.contains('/'), "{command} leaked path");
    }
}

#[test]
fn set_reminder_validates_input_finds_the_paper_without_scanning_and_ignores_other_records() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-set");
    let paper = seed_indexed(
        &fx.root,
        "Bills/2026/paper.pdf",
        b"paper bytes",
        "Acme",
        "Claw Hammer",
    );
    let other = seed_indexed(
        &fx.root,
        "Bills/2026/other.pdf",
        b"other bytes",
        "Acme",
        "Other",
    );
    fx.state.rebuild_index().expect("index");
    let _ = other;

    let bad = fx
        .state
        .set_reminder(paper.clone(), "2026-13-01", Some("Note"))
        .expect_err("bad date");
    assert_eq!(bad.code, "invalidDate");

    let unknown = fx
        .state
        .set_reminder("0".repeat(64), future_day(3), None)
        .expect_err("unknown paper");
    assert_eq!(unknown.code, "notFound");
    assert!(!unknown.message.contains('/'));

    let invalid_sha = fx
        .state
        .set_reminder("not-a-hash", future_day(3), None)
        .expect_err("invalid hash");
    assert_eq!(invalid_sha.code, "invalidSha");
    assert!(!invalid_sha.message.contains("not-a-hash"));

    let too_long = "x".repeat(metadata::MAX_FIELD_BYTES + 1);
    let bad_note = fx
        .state
        .set_reminder(paper.clone(), future_day(3), Some(&too_long))
        .expect_err("long note");
    assert_eq!(bad_note.code, "invalidNote");

    // Add a money record and fake saved text that must never be opened by a reminder command.
    let mut money_record = MoneyRecord::new(
        paper.clone(),
        "Bills/2026/paper.pdf",
        MoneyDocKind::Receipt,
        MoneySource::Read,
    );
    money_record.total_minor = Some("125000".to_string());
    money_record.currency = Some("PHP".to_string());
    ligpit_lib::money::write(&fx.root, &money_record).expect("write money");
    metadata::write_ocr_text_with_engine(&fx.root, &paper, "mock", "SECRET PAPER TEXT 9999")
        .expect("write ocr");

    let due = future_day(7);
    vault::testing::reset_hash_calls();
    vault::testing::reset_scan_calls();
    metadata::testing::reset_reads();
    ligpit_lib::money::testing::reset_reads();
    fx.state
        .set_reminder(paper.clone(), &due, Some("Keep the receipt"))
        .expect("set reminder");
    assert_eq!(
        vault::testing::scan_calls(),
        0,
        "set must not scan the vault"
    );
    assert_eq!(
        vault::testing::hash_calls(),
        0,
        "set must use the index path"
    );
    assert_eq!(ligpit_lib::money::testing::read_count(), 0);
    assert_eq!(
        metadata::testing::read_count(),
        3,
        "only this paper's record is read while setting its reminder"
    );
    let saved = metadata_of(&fx.root, &paper);
    assert_eq!(saved.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(saved.reminder_note.as_deref(), Some("Keep the receipt"));
    assert_eq!(saved.state, "pending");
    let row = shelf_row(&fx.state, "Bills", &paper);
    assert_eq!(row.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(row.reminder_note.as_deref(), Some("Keep the receipt"));
    assert_eq!(row.state.as_deref(), Some("pending"));

    metadata::testing::reset_reads();
    ligpit_lib::money::testing::reset_reads();
    vault::testing::reset_hash_calls();
    vault::testing::reset_scan_calls();
    let rows = fx
        .state
        .list_reminders(date_text(local_today()))
        .expect("list");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, paper);
    assert_eq!(
        metadata::testing::read_count(),
        1,
        "one open reminder is read"
    );
    assert_eq!(ligpit_lib::money::testing::read_count(), 0);
    assert_eq!(vault::testing::hash_calls(), 0);
    assert_eq!(vault::testing::scan_calls(), 0);
    let _ = read_file(&vault_path(&fx.root, "Bills/2026/paper.pdf"));
}

#[test]
fn every_reminder_command_updates_metadata_and_the_drawer_list() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-index");
    let paper = seed_indexed(
        &fx.root,
        "Bills/2026/paper.pdf",
        b"paper",
        "Acme",
        "Claw Hammer",
    );
    fx.state.rebuild_index().expect("index");
    let today = date_text(local_today());
    let due = future_day(5);
    let until = future_day(9);

    fx.state
        .set_reminder(paper.clone(), &due, Some("  Keep receipt  "))
        .expect("set");
    let row = shelf_row(&fx.state, "Bills", &paper);
    assert_eq!(row.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(row.reminder_note.as_deref(), Some("Keep receipt"));
    assert_eq!(row.state.as_deref(), Some("pending"));
    assert_eq!(row.snoozed_until, None);
    assert_eq!(fx.state.coming_up(&today).expect("coming").len(), 1);
    assert_eq!(fx.state.list_reminders(&today).expect("list").len(), 1);

    fx.state
        .snooze_reminder(paper.clone(), &until)
        .expect("snooze");
    let row = shelf_row(&fx.state, "Bills", &paper);
    assert_eq!(row.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(row.reminder_note.as_deref(), Some("Keep receipt"));
    assert_eq!(row.state.as_deref(), Some("snoozed"));
    assert_eq!(row.snoozed_until.as_deref(), Some(until.as_str()));
    assert!(fx.state.coming_up(&today).expect("coming").is_empty());
    assert!(fx.state.list_reminders(&today).expect("list").is_empty());
    let until_rows = fx.state.coming_up(&until).expect("coming on snooze day");
    assert_eq!(until_rows.len(), 1);
    assert_eq!(until_rows[0].state, "snoozed");

    fx.state.undo_snooze(paper.clone()).expect("undo snooze");
    let row = shelf_row(&fx.state, "Bills", &paper);
    assert_eq!(row.state.as_deref(), Some("pending"));
    assert_eq!(row.snoozed_until, None);
    assert_eq!(fx.state.coming_up(&today).expect("coming").len(), 1);

    fx.state.done_reminder(paper.clone()).expect("done");
    let row = shelf_row(&fx.state, "Bills", &paper);
    assert_eq!(row.state.as_deref(), Some("done"));
    assert_eq!(row.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(row.reminder_note.as_deref(), Some("Keep receipt"));
    assert!(fx.state.coming_up(&today).expect("coming").is_empty());
    assert!(fx.state.list_reminders(&today).expect("list").is_empty());

    fx.state.undo_done(paper.clone()).expect("undo done");
    let row = shelf_row(&fx.state, "Bills", &paper);
    assert_eq!(row.state.as_deref(), Some("pending"));
    assert_eq!(fx.state.coming_up(&today).expect("coming").len(), 1);

    // Snooze again then remove clears the snooze as well as the date and note.
    fx.state
        .snooze_reminder(paper.clone(), &until)
        .expect("snooze again");
    fx.state.remove_reminder(paper.clone()).expect("remove");
    let row = shelf_row(&fx.state, "Bills", &paper);
    assert_eq!(row.due_date, None);
    assert_eq!(row.reminder_note, None);
    assert_eq!(row.state.as_deref(), Some("none"));
    assert_eq!(row.snoozed_until, None);
    assert!(fx.state.coming_up(&today).expect("coming").is_empty());
    assert!(fx.state.list_reminders(&today).expect("list").is_empty());
    let saved = metadata_of(&fx.root, &paper);
    assert_eq!(saved.due_date, None);
    assert_eq!(saved.reminder_note, None);
    assert_eq!(saved.state, "none");
    assert_eq!(saved.snoozed_until, None);
}

#[test]
fn reminder_commands_refuse_no_reminder_nothing_to_undo_bad_snooze_and_no_vault() {
    let _serial = test_lock();
    let no_vault_temp = temp_dir("ligpit-reminder-commands-novault");
    let no_vault = Arc::new(AppState::new(
        no_vault_temp.path().join("app"),
        TestEngine::fixed(RECEIPT_TEXT),
    ));
    assert_eq!(
        no_vault
            .coming_up(date_text(local_today()))
            .expect_err("no vault")
            .code,
        "noVault"
    );
    assert_eq!(
        no_vault
            .set_reminder("0".repeat(64), future_day(1), None)
            .expect_err("no vault")
            .code,
        "noVault"
    );

    let fx = new_fixture("ligpit-reminder-commands-refuse");
    let paper = seed_indexed(
        &fx.root,
        "Bills/2026/paper.pdf",
        b"paper",
        "Acme",
        "Claw Hammer",
    );
    fx.state.rebuild_index().expect("index");
    let today = date_text(local_today());
    let yesterday = past_day(1);
    let due = future_day(5);
    let until = future_day(9);

    for (error, code) in [
        (
            fx.state
                .snooze_reminder(paper.clone(), &today)
                .expect_err("today"),
            "invalidDate",
        ),
        (
            fx.state
                .snooze_reminder(paper.clone(), &yesterday)
                .expect_err("past"),
            "invalidDate",
        ),
        (
            fx.state
                .snooze_reminder(paper.clone(), "2026-02-30")
                .expect_err("bad"),
            "invalidDate",
        ),
        (
            fx.state
                .snooze_reminder(paper.clone(), &until)
                .expect_err("none"),
            "noReminder",
        ),
        (
            fx.state.done_reminder(paper.clone()).expect_err("none"),
            "noReminder",
        ),
        (
            fx.state.undo_done(paper.clone()).expect_err("nothing"),
            "nothingToUndo",
        ),
        (
            fx.state.undo_snooze(paper.clone()).expect_err("nothing"),
            "nothingToUndo",
        ),
        (
            fx.state.remove_reminder(paper.clone()).expect_err("none"),
            "noReminder",
        ),
    ] {
        assert_eq!(error.code, code);
        assert!(
            !error.message.contains('/'),
            "plain message: {}",
            error.message
        );
    }
    assert_eq!(metadata_of(&fx.root, &paper).state, "none");

    fx.state
        .set_reminder(paper.clone(), &due, Some("Note"))
        .expect("set");
    let before = read_file(&vault_path(
        &fx.root,
        &format!(".ligpit/metadata/{paper}.json"),
    ));
    let refused = fx
        .state
        .snooze_reminder(paper.clone(), past_day(2))
        .expect_err("past snooze");
    assert_eq!(refused.code, "invalidDate");
    assert_eq!(
        read_file(&vault_path(
            &fx.root,
            &format!(".ligpit/metadata/{paper}.json")
        )),
        before,
        "refused snooze must leave metadata untouched"
    );
}

#[test]
fn set_reminder_refuses_a_paper_the_index_does_not_know_without_searching_the_disk() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-unindexed");
    let indexed = seed_indexed(
        &fx.root,
        "Bills/2026/indexed.pdf",
        b"indexed",
        "Acme",
        "Indexed",
    );
    fx.state.rebuild_index().expect("index");
    let rel = "Bills/2026/later-added.pdf";
    write_file(&fx.root.join(rel), b"later added bytes");
    let sha = fsops::sha256_file(&fx.root.join(rel)).expect("hash");
    metadata::write_ocr_text_with_engine(&fx.root, &sha, "mock", "synthetic").expect("ocr");
    metadata_fields(&fx.root, &sha, rel, "Acme", "Later");
    vault::testing::reset_hash_calls();
    vault::testing::reset_scan_calls();
    let error = fx
        .state
        .set_reminder(&sha, future_day(4), None)
        .expect_err("unindexed paper");
    assert_eq!(error.code, "notFound");
    assert_eq!(vault::testing::scan_calls(), 0);
    assert_eq!(vault::testing::hash_calls(), 0);
    assert_eq!(metadata_of(&fx.root, &sha).state, "none");
    assert_eq!(
        fx.state
            .list_reminders(date_text(local_today()))
            .expect("list")
            .len(),
        0
    );
    let _ = indexed;
}

#[test]
fn damaged_and_newer_details_records_are_left_untouched_and_reported_plainly() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-damaged");
    let paper = seed_indexed(
        &fx.root,
        "Bills/2026/paper.pdf",
        b"paper",
        "Acme",
        "Claw Hammer",
    );
    fx.state.rebuild_index().expect("index");
    let metadata_path = vault_path(&fx.root, &format!(".ligpit/metadata/{paper}.json"));
    let damaged = b"this is damaged saved details SECRET WORDS".to_vec();
    std::fs::write(&metadata_path, &damaged).expect("write damaged metadata");
    let due = future_day(5);
    let calls: Vec<(&str, CommandError)> = vec![
        (
            "set",
            fx.state
                .set_reminder(paper.clone(), &due, Some("Note"))
                .expect_err("damaged"),
        ),
        (
            "snooze",
            fx.state
                .snooze_reminder(paper.clone(), future_day(9))
                .expect_err("damaged"),
        ),
        (
            "done",
            fx.state.done_reminder(paper.clone()).expect_err("damaged"),
        ),
        (
            "undo_done",
            fx.state.undo_done(paper.clone()).expect_err("damaged"),
        ),
        (
            "undo_snooze",
            fx.state.undo_snooze(paper.clone()).expect_err("damaged"),
        ),
        (
            "remove",
            fx.state
                .remove_reminder(paper.clone())
                .expect_err("damaged"),
        ),
    ];
    for (name, error) in calls {
        assert_eq!(error.code, "metadataFailed", "{name}");
        assert!(
            error.message.contains("damaged"),
            "{name}: {}",
            error.message
        );
        assert!(!error.message.contains('/'), "{name} leaked path");
        assert!(!error.message.contains("SECRET"), "{name} leaked text");
        assert!(!error.message.contains(&paper), "{name} leaked hash");
    }
    assert_eq!(read_file(&metadata_path), damaged, "damaged record changed");

    let newer = br#"{"version": 2, "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "last_known_rel_path": "Bills/2026/paper.pdf", "state": "pending", "due_date": "2099-01-01", "secret": "SECRET PAPER TEXT"}"#.to_vec();
    std::fs::write(&metadata_path, &newer).expect("write newer metadata");
    let calls: Vec<(&str, CommandError)> = vec![
        (
            "set",
            fx.state
                .set_reminder(paper.clone(), &due, Some("Note"))
                .expect_err("newer"),
        ),
        (
            "snooze",
            fx.state
                .snooze_reminder(paper.clone(), future_day(9))
                .expect_err("newer"),
        ),
        (
            "done",
            fx.state.done_reminder(paper.clone()).expect_err("newer"),
        ),
        (
            "undo_done",
            fx.state.undo_done(paper.clone()).expect_err("newer"),
        ),
        (
            "undo_snooze",
            fx.state.undo_snooze(paper.clone()).expect_err("newer"),
        ),
        (
            "remove",
            fx.state.remove_reminder(paper.clone()).expect_err("newer"),
        ),
    ];
    for (name, error) in calls {
        assert_eq!(error.code, "newerLigpit", "{name}");
        assert!(
            error.message.contains("newer Ligpit"),
            "{name}: {}",
            error.message
        );
        assert!(!error.message.contains('/'), "{name} leaked path");
        assert!(!error.message.contains("SECRET"), "{name} leaked text");
    }
    assert_eq!(read_file(&metadata_path), newer, "newer record changed");
}

#[test]
fn set_reminder_and_lists_find_a_paper_renamed_outside_ligpit_by_content() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-renamed-outside");
    let paper = seed_indexed(
        &fx.root,
        "Bills/2026/old-name.pdf",
        b"renamed outside bytes",
        "Acme",
        "Claw Hammer",
    );
    fx.state.rebuild_index().expect("index");
    let today = date_text(local_today());
    let due = future_day(5);
    fx.state
        .set_reminder(paper.clone(), &due, Some("Keep note"))
        .expect("set");
    let from = vault_path(&fx.root, "Bills/2026/old-name.pdf");
    let to = vault_path(&fx.root, "Bills/2026/new-name.pdf");
    std::fs::rename(&from, &to).expect("rename outside Ligpit");

    vault::testing::reset_hash_calls();
    vault::testing::reset_scan_calls();
    ligpit_lib::money::testing::reset_reads();
    let rows = fx.state.coming_up(&today).expect("coming up renamed");
    assert!(
        rows.is_empty(),
        "a missing path is left out of the first answer"
    );
    let started = Instant::now();
    let rows = loop {
        let rows = fx
            .state
            .coming_up(&today)
            .expect("coming up while search finds");
        if !rows.is_empty() {
            break rows;
        }
        assert!(
            started.elapsed() < WAIT_TIMEOUT,
            "background search should find the renamed paper"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "Bills/2026/new-name.pdf");
    let listed = fx.state.list_reminders(&today).expect("list renamed");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].path, "Bills/2026/new-name.pdf");
    assert_eq!(vault::testing::scan_calls(), 0, "must not scan the folder");
    assert_eq!(ligpit_lib::money::testing::read_count(), 0);

    let new_due = future_day(12);
    fx.state
        .set_reminder(paper.clone(), &new_due, Some("Moved note"))
        .expect("set on renamed paper");
    let saved = metadata_of(&fx.root, &paper);
    assert_eq!(saved.last_known_rel_path, "Bills/2026/new-name.pdf");
    assert_eq!(saved.due_date.as_deref(), Some(new_due.as_str()));
    assert_eq!(saved.reminder_note.as_deref(), Some("Moved note"));
    assert_eq!(vault::testing::scan_calls(), 0);
    let rows = fx.state.coming_up(&today).expect("coming up after set");
    assert_eq!(rows[0].path, "Bills/2026/new-name.pdf");
    let shelf = shelf_row(&fx.state, "Bills", &paper);
    assert_eq!(shelf.due_date.as_deref(), Some(new_due.as_str()));
    assert_eq!(shelf.reminder_note.as_deref(), Some("Moved note"));
}

#[test]
fn reminders_survive_restart_and_index_rebuild() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-restart");
    let pending = seed_indexed(
        &fx.root,
        "Bills/2026/pending.pdf",
        b"pending",
        "Acme",
        "Pending",
    );
    let snoozed = seed_indexed(
        &fx.root,
        "Bills/2026/snoozed.pdf",
        b"snoozed",
        "Acme",
        "Snoozed",
    );
    let done = seed_indexed(&fx.root, "Bills/2026/done.pdf", b"done", "Acme", "Done");
    fx.state.rebuild_index().expect("index");
    let today = date_text(local_today());
    let due = future_day(5);
    let until = future_day(9);
    fx.state
        .set_reminder(pending.clone(), &due, Some("Pending note"))
        .expect("pending set");
    fx.state
        .set_reminder(snoozed.clone(), &due, Some("Snoozed note"))
        .expect("snoozed set");
    fx.state
        .snooze_reminder(snoozed.clone(), &until)
        .expect("snooze");
    fx.state
        .set_reminder(done.clone(), &due, Some("Done note"))
        .expect("done set");
    fx.state.done_reminder(done.clone()).expect("done");

    let fx = reopen_fixture(fx, TestEngine::fixed(RECEIPT_TEXT));
    let reopened = &fx.state;
    let rows = reopened.list_reminders(&today).expect("list after restart");
    assert_eq!(
        rows.len(),
        1,
        "snoozed is hidden until its snooze day; done is hidden"
    );
    assert_eq!(rows[0].sha256, pending);
    assert_eq!(rows[0].note.as_deref(), Some("Pending note"));
    let all_on_until = reopened.list_reminders(&until).expect("list on snooze day");
    assert_eq!(
        all_on_until
            .iter()
            .map(|row| (row.sha256.as_str(), row.state.as_str()))
            .collect::<Vec<_>>(),
        vec![(pending.as_str(), "pending"), (snoozed.as_str(), "snoozed")]
    );
    let saved_snoozed = metadata_of(&fx.root, &snoozed);
    assert_eq!(saved_snoozed.state, "snoozed");
    assert_eq!(saved_snoozed.snoozed_until.as_deref(), Some(until.as_str()));
    assert_eq!(metadata_of(&fx.root, &done).state, "done");
    let row = shelf_row(reopened, "Bills", &snoozed);
    assert_eq!(row.state.as_deref(), Some("snoozed"));
    assert_eq!(row.snoozed_until.as_deref(), Some(until.as_str()));

    reopened.rebuild_index().expect("rebuild index");
    let rows = reopened.list_reminders(&today).expect("list after rebuild");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, pending);
    let all_on_until = reopened
        .list_reminders(&until)
        .expect("list on snooze day after rebuild");
    assert_eq!(all_on_until.len(), 2);
    let row = shelf_row(reopened, "Bills", &snoozed);
    assert_eq!(row.state.as_deref(), Some("snoozed"));
    assert_eq!(row.reminder_note.as_deref(), Some("Snoozed note"));
    assert_eq!(
        metadata_of(&fx.root, &pending).due_date.as_deref(),
        Some(due.as_str())
    );
    assert_eq!(metadata_of(&fx.root, &done).state, "done");
}

#[test]
fn identical_copies_show_once_and_every_drawer_row_follows_reminder_changes() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-twins");
    let bytes = b"identical invented paper bytes";
    let first = seed_indexed(
        &fx.root,
        "Bills/2026/copy-a.pdf",
        bytes,
        "Acme",
        "Copy item",
    );
    let second_rel = "Important/2026/copy-b.pdf";
    write_file(&fx.root.join(second_rel), bytes);
    let second = fsops::sha256_file(&fx.root.join(second_rel)).expect("hash");
    assert_eq!(first, second);
    metadata::write_ocr_text_with_engine(&fx.root, &second, "mock", "synthetic").expect("ocr");
    fx.state.rebuild_index().expect("index");
    let today = date_text(local_today());
    let due = future_day(7);
    let until = future_day(11);

    fx.state
        .set_reminder(first.clone(), &due, Some("Shared note"))
        .expect("set");
    let rows = fx.state.list_reminders(&today).expect("list");
    assert_eq!(rows.len(), 1, "identical copies show once");
    assert_eq!(rows[0].sha256, first);
    for shelf in ["Bills", "Important"] {
        let row = shelf_row(&fx.state, shelf, &first);
        assert_eq!(row.due_date.as_deref(), Some(due.as_str()));
        assert_eq!(row.reminder_note.as_deref(), Some("Shared note"));
        assert_eq!(row.state.as_deref(), Some("pending"));
    }

    fx.state
        .snooze_reminder(first.clone(), &until)
        .expect("snooze");
    for shelf in ["Bills", "Important"] {
        let row = shelf_row(&fx.state, shelf, &first);
        assert_eq!(row.state.as_deref(), Some("snoozed"));
        assert_eq!(row.snoozed_until.as_deref(), Some(until.as_str()));
    }
    fx.state.done_reminder(first.clone()).expect("done");
    for shelf in ["Bills", "Important"] {
        assert_eq!(
            shelf_row(&fx.state, shelf, &first).state.as_deref(),
            Some("done")
        );
    }
    fx.state.remove_reminder(first.clone()).expect("remove");
    for shelf in ["Bills", "Important"] {
        let row = shelf_row(&fx.state, shelf, &first);
        assert_eq!(row.state.as_deref(), Some("none"));
        assert_eq!(row.due_date, None);
        assert_eq!(row.reminder_note, None);
    }
}

#[test]
fn undo_of_filing_keeps_a_reminder_changed_after_filing() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-undo-keeps");
    let (id, _, sha) = import_ready(&fx, "kept.png", 21);
    file_everything(&fx.state, id, "Bills", "kept.png");
    let due = future_day(5);
    fx.state
        .set_reminder(sha.clone(), &due, Some("Changed after filing"))
        .expect("set after filing");
    let undo = fx.state.undo_filing(id).expect("undo filing");
    assert_eq!(undo.file.path, "Inbox/kept.png");
    let saved = metadata_of(&fx.root, &sha);
    assert_eq!(saved.state, "pending");
    assert_eq!(saved.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(saved.reminder_note.as_deref(), Some("Changed after filing"));
    let row = shelf_row_in_inbox(&fx.state, &sha);
    assert_eq!(row.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(row.reminder_note.as_deref(), Some("Changed after filing"));
    let today = date_text(local_today());
    let rows = fx.state.coming_up(&today).expect("coming up after undo");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "Inbox/kept.png");
}

fn shelf_row_in_inbox(state: &AppState, sha: &str) -> ligpit_lib::commands::FileView {
    state
        .list_inbox()
        .expect("list inbox")
        .into_iter()
        .find(|view| view.sha256 == sha)
        .expect("row in inbox")
}

#[test]
fn snooze_during_a_paused_move_survives_both() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-move");
    let (id, _, sha) = import_ready(&fx, "move-me.png", 22);
    file_everything(&fx.state, id, "Bills", "move-me.png");
    let due = future_day(5);
    let until = future_day(9);
    fx.state
        .set_reminder(sha.clone(), &due, Some("Keep note"))
        .expect("set");
    let pause = ligpit_lib::commands::testing::pause_next_edit("move-me.png");
    let move_state = Arc::clone(&fx.state);
    let move_thread =
        std::thread::spawn(move || move_state.move_file(id, "Receipts", Some("2026-03-14")));
    assert!(pause.wait_started(WAIT_TIMEOUT), "move should pause");
    let (tx, rx) = mpsc::channel();
    let snooze_state = Arc::clone(&fx.state);
    let snooze_sha = sha.clone();
    let snooze_until = until.clone();
    let snooze_thread = std::thread::spawn(move || {
        let result = snooze_state.snooze_reminder(snooze_sha, &snooze_until);
        let _ = tx.send(result);
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "snooze must wait for the move's gates"
    );
    pause.release();
    let moved = move_thread.join().expect("move join").expect("move");
    assert_eq!(moved.file.path, "Receipts/2026/move-me.png");
    let snoozed = rx.recv_timeout(WAIT_TIMEOUT).expect("snooze result");
    assert!(snoozed.is_ok(), "snooze failed: {snoozed:?}");
    snooze_thread.join().expect("snooze join");
    let saved = metadata_of(&fx.root, &sha);
    assert_eq!(saved.last_known_rel_path, "Receipts/2026/move-me.png");
    assert_eq!(saved.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(saved.reminder_note.as_deref(), Some("Keep note"));
    assert_eq!(saved.state, "snoozed");
    assert_eq!(saved.snoozed_until.as_deref(), Some(until.as_str()));
    assert!(fx.state.list_shelf("Bills").expect("bills").is_empty());
    let row = shelf_row(&fx.state, "Receipts", &sha);
    assert_eq!(row.state.as_deref(), Some("snoozed"));
    assert_eq!(row.snoozed_until.as_deref(), Some(until.as_str()));
    assert_eq!(row.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(row.reminder_note.as_deref(), Some("Keep note"));
    let rows = fx.state.coming_up(&until).expect("coming");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "Receipts/2026/move-me.png");
    assert_eq!(rows[0].state, "snoozed");
}

#[test]
fn snooze_during_a_paused_filing_survives_both() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-filing");
    let (id, _, sha) = import_ready(&fx, "filing-paused.png", 23);
    let due = future_day(5);
    let until = future_day(9);
    fx.state
        .set_reminder(sha.clone(), &due, Some("Filed note"))
        .expect("set before filing");
    let pause = ligpit_lib::commands::testing::pause_next_filing("filing-paused.png");
    let filing_state = Arc::clone(&fx.state);
    let filing_thread = std::thread::spawn(move || {
        filing_state.file_file(
            id,
            FileEdits {
                shelf: Some("Bills".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Claw Hammer".to_string()),
                filename: Some("filing-paused.png".to_string()),
                ..FileEdits::default()
            },
        )
    });
    assert!(pause.wait_started(WAIT_TIMEOUT), "filing should pause");
    let (tx, rx) = mpsc::channel();
    let snooze_state = Arc::clone(&fx.state);
    let snooze_sha = sha.clone();
    let snooze_until = until.clone();
    let snooze_thread = std::thread::spawn(move || {
        let result = snooze_state.snooze_reminder(snooze_sha, &snooze_until);
        let _ = tx.send(result);
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "snooze must wait for the filing's gates"
    );
    pause.release();
    let filed = filing_thread.join().expect("filing join").expect("filing");
    assert_eq!(filed.file.path, "Bills/2026/filing-paused.png");
    let snoozed = rx.recv_timeout(WAIT_TIMEOUT).expect("snooze result");
    assert!(snoozed.is_ok(), "snooze failed: {snoozed:?}");
    snooze_thread.join().expect("snooze join");
    let saved = metadata_of(&fx.root, &sha);
    assert_eq!(saved.last_known_rel_path, "Bills/2026/filing-paused.png");
    assert_eq!(saved.state, "snoozed");
    assert_eq!(saved.snoozed_until.as_deref(), Some(until.as_str()));
    assert_eq!(saved.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(saved.reminder_note.as_deref(), Some("Filed note"));
    let row = shelf_row(&fx.state, "Bills", &sha);
    assert_eq!(row.state.as_deref(), Some("snoozed"));
    assert_eq!(row.snoozed_until.as_deref(), Some(until.as_str()));
    assert!(fx.state.list_inbox().expect("inbox").is_empty());
}

#[test]
fn snooze_during_a_paused_undo_survives_both() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-undo");
    let (id, _, sha) = import_ready(&fx, "undo-paused.png", 24);
    file_everything(&fx.state, id, "Bills", "undo-paused.png");
    let due = future_day(5);
    let until = future_day(9);
    fx.state
        .set_reminder(sha.clone(), &due, Some("Undo note"))
        .expect("set after filing");
    let pause = ligpit_lib::commands::testing::pause_next_undo("undo-paused.png");
    let undo_state = Arc::clone(&fx.state);
    let undo_thread = std::thread::spawn(move || undo_state.undo_filing(id));
    assert!(pause.wait_started(WAIT_TIMEOUT), "undo should pause");
    let (tx, rx) = mpsc::channel();
    let snooze_state = Arc::clone(&fx.state);
    let snooze_sha = sha.clone();
    let snooze_until = until.clone();
    let snooze_thread = std::thread::spawn(move || {
        let result = snooze_state.snooze_reminder(snooze_sha, &snooze_until);
        let _ = tx.send(result);
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "snooze must wait for the undo's gates"
    );
    pause.release();
    let undone = undo_thread.join().expect("undo join").expect("undo");
    assert_eq!(undone.file.path, "Inbox/undo-paused.png");
    let snoozed = rx.recv_timeout(WAIT_TIMEOUT).expect("snooze result");
    assert!(snoozed.is_ok(), "snooze failed: {snoozed:?}");
    snooze_thread.join().expect("snooze join");
    let saved = metadata_of(&fx.root, &sha);
    assert_eq!(saved.state, "snoozed");
    assert_eq!(saved.snoozed_until.as_deref(), Some(until.as_str()));
    assert_eq!(saved.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(saved.reminder_note.as_deref(), Some("Undo note"));
    assert!(fx.state.list_shelf("Bills").expect("bills").is_empty());
    let row = shelf_row_in_inbox(&fx.state, &sha);
    assert_eq!(row.state.as_deref(), Some("snoozed"));
    assert_eq!(row.snoozed_until.as_deref(), Some(until.as_str()));
    assert_eq!(row.due_date.as_deref(), Some(due.as_str()));
    let rows = fx.state.coming_up(&until).expect("coming");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "Inbox/undo-paused.png");
}

#[test]
fn set_reminder_during_a_paused_rename_survives_both() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-rename");
    let (id, _, sha) = import_ready(&fx, "rename-me.png", 25);
    file_everything(&fx.state, id, "Bills", "rename-me.png");
    let pause = ligpit_lib::commands::testing::pause_next_edit("rename-me.png");
    let rename_state = Arc::clone(&fx.state);
    let rename_thread = std::thread::spawn(move || rename_state.rename_file(id, "renamed-now.png"));
    assert!(pause.wait_started(WAIT_TIMEOUT), "rename should pause");
    let due = future_day(6);
    let set_state = Arc::clone(&fx.state);
    let set_sha = sha.clone();
    let set_due = due.clone();
    let set_thread =
        std::thread::spawn(move || set_state.set_reminder(set_sha, &set_due, Some("Renamed note")));
    pause.release();
    let renamed = rename_thread.join().expect("rename join").expect("rename");
    assert_eq!(renamed.file.path, "Bills/2026/renamed-now.png");
    let set_result = set_thread.join().expect("set join");
    assert!(set_result.is_ok(), "set failed: {set_result:?}");
    let saved = metadata_of(&fx.root, &sha);
    assert_eq!(saved.last_known_rel_path, "Bills/2026/renamed-now.png");
    assert_eq!(saved.state, "pending");
    assert_eq!(saved.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(saved.reminder_note.as_deref(), Some("Renamed note"));
    let row = shelf_row(&fx.state, "Bills", &sha);
    assert_eq!(row.path, "Bills/2026/renamed-now.png");
    assert_eq!(row.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(row.reminder_note.as_deref(), Some("Renamed note"));
}

#[test]
fn reminder_change_during_reading_survives_both() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-reminder-commands-reading");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    let engine = GatedEngine::new(RECEIPT_TEXT);
    let state = Arc::new(AppState::new(&app_data, Arc::clone(&engine) as _));
    state.vault_choose(&root).expect("vault");
    let source = temp.path().join("reading.png");
    write_file(&source, &synthetic_png(26));
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imports[0].id.expect("id");
    let sha = imports[0].sha256.clone().expect("sha");
    assert!(engine.wait_started(WAIT_TIMEOUT), "reading should start");
    let due = future_day(5);
    let until = future_day(9);
    state
        .set_reminder(sha.clone(), &due, Some("Reading note"))
        .expect("set while reading");
    state
        .snooze_reminder(sha.clone(), &until)
        .expect("snooze while reading");
    engine.release();
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "reading finishes");
    let row = shelf_row_in_inbox(&state, &sha);
    assert_eq!(row.ocr_state, ligpit_lib::commands::OcrState::Done);
    assert_eq!(row.state.as_deref(), Some("snoozed"));
    assert_eq!(row.snoozed_until.as_deref(), Some(until.as_str()));
    assert_eq!(row.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(row.reminder_note.as_deref(), Some("Reading note"));
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.text, RECEIPT_TEXT);
    let saved = metadata_of(&root, &sha);
    assert_eq!(saved.state, "snoozed");
    assert_eq!(saved.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(saved.reminder_note.as_deref(), Some("Reading note"));
}

#[test]
fn opening_another_folder_drops_reminder_snooze_undo_state() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-switch");
    let paper = seed_indexed(&fx.root, "Bills/2026/paper.pdf", b"paper", "Acme", "Claw");
    fx.state.rebuild_index().expect("index");
    let due = future_day(5);
    let until = future_day(9);
    fx.state
        .set_reminder(paper.clone(), &due, Some("Note"))
        .expect("set");
    fx.state
        .snooze_reminder(paper.clone(), &until)
        .expect("snooze");
    let other_root = fx.root.parent().expect("temp").join("OtherVault");
    fx.state.vault_choose(&other_root).expect("switch away");
    fx.state.vault_choose(&fx.root).expect("switch back");
    let rows = fx
        .state
        .list_reminders(date_text(local_today()))
        .expect("list");
    assert!(
        rows.is_empty(),
        "snoozed remains hidden until its snooze day"
    );
    let errors = fx
        .state
        .undo_snooze(paper.clone())
        .expect_err("undo state dropped");
    assert_eq!(errors.code, "nothingToUndo");
    let saved = metadata_of(&fx.root, &paper);
    assert_eq!(saved.state, "snoozed");
    assert_eq!(saved.snoozed_until.as_deref(), Some(until.as_str()));
    assert_eq!(saved.due_date.as_deref(), Some(due.as_str()));
}

#[test]
#[ignore]
fn timing_five_thousand_papers_and_five_hundred_reminders() {
    let _serial = test_lock();
    let temp = temp_dir("ligpit-reminder-commands-speed");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    vault::create_vault(&root).expect("vault");
    let today = local_today();
    let base_due = today;
    for i in 0..5000u32 {
        let rel = format!("Receipts/{}/paper-{i:05}.pdf", 2020 + i % 5);
        let path = root.join(&rel);
        write_file(&path, format!("paper {i}").as_bytes());
        let sha = fsops::sha256_file(&path).expect("hash");
        metadata::write_ocr_text_with_engine(&root, &sha, "mock", "synthetic reading")
            .expect("ocr");
        if i < 500 {
            let mut record = metadata::Metadata::new(&sha, &rel);
            record.store = Some(format!("Shop {i}"));
            record.item = Some(format!("Item {i}"));
            record.date = Some("2026-03-14".to_string());
            record.due_date = Some(date_text(base_due + chrono::Days::new((i % 25) as u64)));
            record.state = "pending".to_string();
            record.reminder_note = Some(format!("Note {i}"));
            record.filed_at_us = Some(1_700_000_000_000_000 + i as i64);
            metadata::write_metadata(&root, &record).expect("metadata");
        }
    }
    let db = Db::open(&app_data).expect("db");
    vault::reconcile_index(&root, &db).expect("initial index");
    drop(db);
    let state = Arc::new(AppState::new(&app_data, TestEngine::fixed(RECEIPT_TEXT)));
    state.vault_choose(&root).expect("open");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let today_text = date_text(today);

    let started = Instant::now();
    let first = state.coming_up(&today_text).expect("first coming up");
    let first_coming = started.elapsed();
    assert_eq!(first.len(), 500, "all 500 reminders are within 30 days");
    let started = Instant::now();
    let first_list = state.list_reminders(&today_text).expect("first list");
    let first_list_time = started.elapsed();
    assert_eq!(first_list.len(), 500);

    let mut coming_timings = Vec::new();
    let mut list_timings = Vec::new();
    for _ in 0..5 {
        let started = Instant::now();
        let rows = state.coming_up(&today_text).expect("coming up");
        coming_timings.push(started.elapsed());
        assert_eq!(rows.len(), first.len());
        let started = Instant::now();
        let rows = state.list_reminders(&today_text).expect("list");
        list_timings.push(started.elapsed());
        assert_eq!(rows.len(), 500);
    }
    let warm_summary = |mut timings: Vec<Duration>| {
        timings.sort();
        let first = timings[0];
        let median = timings[timings.len() / 2];
        let last = timings[timings.len() - 1];
        (first, median, last)
    };
    let (coming_min, coming, coming_max) = warm_summary(coming_timings);
    let (list_min, list, list_max) = warm_summary(list_timings);
    println!(
        "5000 papers, 500 reminders: coming_up first {:?}, warm min/median/max {:?}/{:?}/{:?} (rows {}); list_reminders first {:?}, warm min/median/max {:?}/{:?}/{:?} (rows 500)",
        first_coming,
        coming_min,
        coming,
        coming_max,
        first.len(),
        first_list_time,
        list_min,
        list,
        list_max
    );
    assert!(
        coming_max < Duration::from_millis(100),
        "coming_up took {coming_max:?}"
    );
    assert!(
        list_max < Duration::from_millis(100),
        "list_reminders took {list_max:?}"
    );
}

#[test]
fn undo_filing_after_a_reminder_change_moves_the_saved_metadata_path_back_too() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-undo-path");
    let (id, rel, sha) = import_ready(&fx, "kept.png", 31);
    let filed = file_everything(&fx.state, id, "Bills", "kept.png");
    let filed_path = filed.file.path.clone();
    assert_ne!(filed_path, rel);
    let due = future_day(5);
    fx.state
        .set_reminder(sha.clone(), &due, Some("Changed after filing"))
        .expect("set reminder after filing");
    assert_eq!(metadata_of(&fx.root, &sha).last_known_rel_path, filed_path);
    let undone = fx
        .state
        .undo_filing(id)
        .expect("undo filing after reminder change");
    assert_eq!(undone.file.path, rel);
    let saved = metadata_of(&fx.root, &sha);
    assert_eq!(saved.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(saved.reminder_note.as_deref(), Some("Changed after filing"));
    assert_eq!(
        saved.last_known_rel_path, rel,
        "metadata kept after Undo must point at the file's restored path"
    );
    let row = shelf_row_in_inbox(&fx.state, &sha);
    assert_eq!(row.path, rel);
}

#[test]
fn vault_switch_during_a_paused_rename_reports_vault_changed_and_leaves_old_vault_as_it_was() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-commands-switch-rename");
    let (id, _, _sha) = import_ready(&fx, "rename-me.png", 27);
    let filed = file_everything(&fx.state, id, "Bills", "rename-me.png");
    let old_path = filed.file.path.clone();
    let pause = ligpit_lib::commands::testing::pause_next_edit("rename-me.png");
    let rename_state = Arc::clone(&fx.state);
    let rename_thread = std::thread::spawn(move || rename_state.rename_file(id, "renamed-now.png"));
    assert!(pause.wait_started(WAIT_TIMEOUT), "rename should pause");

    let other_root = fx.root.parent().expect("temp").join("OtherVault");
    let switched = fx.state.vault_choose(&other_root).expect("switch away");
    assert_eq!(PathBuf::from(switched.vault), other_root);
    pause.release();
    let result = rename_thread.join().expect("rename join");
    let error = result.expect_err("a late rename must not succeed on the old vault");
    assert_eq!(
        error.code, "vaultChanged",
        "late call should return vaultChanged: {error:?}"
    );
    assert!(
        fx.root.join(&old_path).is_file(),
        "the old vault file must stay at its old path"
    );
    assert!(
        !fx.root.join("Bills/2026/renamed-now.png").exists(),
        "the late call must not move a file in the old vault"
    );
}

#[test]
fn setting_a_reminder_when_the_vault_drive_is_gone_says_vault_missing_and_changes_nothing() {
    let _serial = test_lock();
    let fx = new_fixture("ligpit-reminder-missing-vault");
    let (id, _, sha) = import_ready(&fx, "missing-vault.png", 28);
    file_everything(&fx.state, id, "Bills", "missing-vault.png");
    let due = future_day(4);
    fx.state
        .set_reminder(sha.clone(), &due, Some("Before unplug"))
        .expect("set before unplug");
    let before = metadata_of(&fx.root, &sha);
    let moved = fx.root.parent().expect("temp").join("DetachedVault");
    std::fs::rename(&fx.root, &moved).expect("unplug vault");
    let other_due = future_day(9);
    let result = fx
        .state
        .set_reminder(sha.clone(), &other_due, Some("While unplugged"));
    std::fs::rename(&moved, &fx.root).expect("replug vault");
    let error = result.expect_err("reminder cannot be saved while the vault is gone");
    assert_eq!(error.code, "vaultMissing", "{error:?}");
    let after = metadata_of(&fx.root, &sha);
    assert_eq!(after.due_date, before.due_date);
    assert_eq!(after.reminder_note, before.reminder_note);
}
