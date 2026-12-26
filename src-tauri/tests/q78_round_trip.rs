//! Regression tests for the real v0.1.0 folder round trip.

mod common;

use chrono::{FixedOffset, TimeZone};
use common::{temp_dir, write_file};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, FileView, OcrState, VaultState};
use ligpit_lib::intake::ImportStatus;
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::money::{self, DocKind, MoneyDirection, MoneyRecord, MoneySource};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::qr::QrKind;
use ligpit_lib::reminder_settings::ReminderPermission;
use ligpit_lib::reminder_timer::testing::FakeTimerClock;
use ligpit_lib::reminder_timer::{PermissionAsker, ReminderNotificationSystem};
use ligpit_lib::reminders::{Notice, Notifier};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(20);

struct QuietEngine;

impl OcrEngine for QuietEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: String::new(),
            lines: Vec::new(),
            engine: "q78-test".to_string(),
            duration_ms: 0,
        })
    }
}

fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn open_existing(vault: &Path, app_data: &Path) -> AppState {
    fs::create_dir_all(app_data).expect("app data dir");
    let state = AppState::new(app_data, Arc::new(QuietEngine));
    state.vault_use_existing(vault).expect("vault opens");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    state
}

#[test]
fn opening_a_vault_after_v010_moves_a_paper_updates_its_money_record_path() {
    let temp = temp_dir("ligpit-q78-money-follows-010-move");
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    write_file(&vault.join("Inbox/.keep"), b"");
    let old_path = "Bills/2026/invented-bill.png";
    let new_path = "Receipts/2025/invented-bill.png";
    let bytes = b"invented bill bytes";
    let sha = sha256(bytes);
    write_file(&vault.join(old_path), bytes);

    let mut meta = Metadata::new(&sha, old_path);
    meta.store = Some("Corner Shop".to_string());
    meta.item = Some("Invented Bill".to_string());
    meta.date = Some("2026-08-08".to_string());
    metadata::write_metadata(&vault, &meta).expect("old metadata");

    let mut record = MoneyRecord::new(&sha, old_path, DocKind::Bill, MoneySource::Typed);
    record.total_minor = Some("98765".to_string());
    record.places = 2;
    record.currency = Some("USD".to_string());
    record.money_direction = Some(MoneyDirection::Out);
    record.amount_needs_check = false;
    money::write(&vault, &record).expect("typed money record");

    // v0.1.0 moves the paper and updates its details, leaving the money path stale.
    fs::create_dir_all(vault.join("Receipts").join("2025")).expect("new folder");
    fs::rename(vault.join(old_path), vault.join(new_path)).expect("old move");
    meta.last_known_rel_path = new_path.to_string();
    metadata::write_metadata(&vault, &meta).expect("moved metadata");

    let state = open_existing(&vault, &app_data);
    let _ = state.wait_until_money_idle(Duration::from_secs(5));
    let _ = state.wait_until_ocr_idle(Duration::from_secs(5));

    let saved = money::read(&vault, &sha)
        .expect("read money")
        .expect("money record kept");
    assert_eq!(saved.last_known_rel_path, new_path);
    assert_eq!(saved.total_minor.as_deref(), Some("98765"));
    assert_eq!(saved.currency.as_deref(), Some("USD"));
    assert_eq!(saved.source, MoneySource::Typed);
}

struct RecordingNotifier(Arc<Mutex<Vec<String>>>);

impl Notifier for RecordingNotifier {
    fn notify(&mut self, notice: &Notice) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(format!("{notice:?}"));
        true
    }
}

struct Granted;

impl PermissionAsker for Granted {
    fn request_permission(&self) -> ReminderPermission {
        ReminderPermission::Granted
    }
}

fn fixture_clock() -> Arc<FakeTimerClock> {
    FakeTimerClock::new(
        FixedOffset::west_opt(8)
            .expect("offset")
            .with_ymd_and_hms(2026, 12, 26, 9, 0, 0)
            .single()
            .expect("clock time"),
    )
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create copied dir");
    for entry in fs::read_dir(from).expect("read fixture dir") {
        let entry = entry.expect("fixture entry");
        let kind = entry.file_type().expect("fixture entry kind");
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy fixture file");
        }
    }
}

fn tree_size(path: &Path) -> u64 {
    let mut total = 0;
    for entry in fs::read_dir(path).expect("read tree dir") {
        let entry = entry.expect("tree entry");
        let kind = entry.file_type().expect("tree entry kind");
        if kind.is_dir() {
            total += tree_size(&entry.path());
        } else {
            total += entry.metadata().expect("entry metadata").len();
        }
    }
    total
}

fn file_map(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).expect("read map dir") {
            let entry = entry.expect("map entry");
            let kind = entry.file_type().expect("map kind");
            if kind.is_dir() {
                walk(root, &entry.path(), out);
            } else {
                let rel = entry
                    .path()
                    .strip_prefix(root)
                    .expect("relative path")
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, common::read_file(&entry.path()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn paper_map(vault: &Path) -> BTreeMap<String, Vec<u8>> {
    file_map(vault)
        .into_iter()
        .filter(|(rel, _)| !rel.starts_with(".ligpit/"))
        .collect()
}

fn ocr_body(bytes: &[u8]) -> &[u8] {
    match bytes.windows(2).position(|window| window == b"\n\n") {
        Some(index) => &bytes[index + 2..],
        None => bytes,
    }
}

fn all_rows(state: &AppState) -> Vec<FileView> {
    let mut rows = state.list_inbox().expect("list inbox");
    for summary in state.shelf_summary().expect("shelf summary") {
        rows.extend(state.list_shelf(&summary.shelf).expect("list shelf"));
    }
    rows
}

fn row_by_path<'a>(rows: &'a [FileView], path: &str) -> &'a FileView {
    rows.iter()
        .find(|row| row.path == path)
        .unwrap_or_else(|| panic!("missing row {path}"))
}

fn row_by_sha<'a>(rows: &'a [FileView], sha: &str) -> &'a FileView {
    rows.iter()
        .find(|row| row.sha256 == sha)
        .unwrap_or_else(|| panic!("missing row for {sha}"))
}

fn fixture_vault() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v010-round-trip-q78/Vault")
}

fn write_fixture_settings(app_data: &Path, vault: &Path, extra: Option<(&str, serde_json::Value)>) {
    fs::create_dir_all(app_data).expect("app data dir");
    let mut settings = serde_json::json!({
        "vault_path": vault.to_string_lossy(),
        "mute": true,
        "text_size": 150,
    });
    if let Some((key, value)) = extra {
        settings[key] = value;
    }
    fs::write(
        app_data.join("settings.json"),
        serde_json::to_vec_pretty(&settings).expect("settings json"),
    )
    .expect("write settings");
}

fn open_fixture_with_settings(
    vault: &Path,
    app_data: &Path,
    extra: Option<(&str, serde_json::Value)>,
) -> (AppState, Arc<Mutex<Vec<String>>>) {
    if !app_data.join("settings.json").exists() {
        write_fixture_settings(app_data, vault, extra);
    }
    let notices = Arc::new(Mutex::new(Vec::new()));
    let system = ReminderNotificationSystem::new(
        Box::new(RecordingNotifier(Arc::clone(&notices))),
        Box::new(Granted),
    );
    let state = AppState::new_with_reminder_runtime(
        app_data.to_path_buf(),
        Arc::new(QuietEngine),
        system,
        fixture_clock(),
    );
    assert_eq!(state.vault_status().state, VaultState::Ready);
    assert!(state.wait_until_ocr_idle(WAIT));
    assert!(state.wait_until_money_idle(WAIT));
    (state, notices)
}

fn fixture_copy(temp: &tempfile::TempDir) -> (PathBuf, PathBuf) {
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    copy_tree(&fixture_vault(), &vault);
    (vault, app_data)
}

fn small_png(seed: u32) -> Vec<u8> {
    let image = RgbImage::from_fn(24, 24, |x, y| {
        Rgb([
            (seed & 0xff) as u8 ^ (x as u8),
            ((seed >> 8) & 0xff) as u8 ^ (y as u8),
            ((seed >> 16) & 0xff) as u8 ^ (x + y) as u8,
        ])
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("png bytes");
    cursor.into_inner()
}

#[test]
fn checked_in_q78_v010_folder_opens_with_details_reminders_and_amounts() {
    let fixture = fixture_vault();
    assert!(
        tree_size(&fixture) < 300 * 1024,
        "q78 fixture must stay under 300 KB"
    );
    for (rel, bytes) in file_map(&fixture) {
        for needle in [
            b"/Users/".as_slice(),
            b"/private/tmp/".as_slice(),
            b"/tmp/".as_slice(),
        ] {
            assert!(
                !bytes.windows(needle.len()).any(|window| window == needle),
                "fixture file {rel} must not contain personal paths"
            );
        }
    }

    let temp = temp_dir("ligpit-q78-fixture-open");
    let (vault, app_data) = fixture_copy(&temp);
    let papers_before: BTreeMap<String, Vec<u8>> = paper_map(&vault);
    let metadata_before: BTreeMap<String, Vec<u8>> = file_map(&vault)
        .into_iter()
        .filter(|(rel, _)| rel.starts_with(".ligpit/metadata/"))
        .collect();
    let ocr_before: BTreeMap<String, Vec<u8>> = file_map(&vault)
        .into_iter()
        .filter(|(rel, _)| rel.starts_with(".ligpit/ocr/"))
        .collect();
    assert_eq!(papers_before.len(), 8);
    assert_eq!(metadata_before.len(), 6);
    assert_eq!(ocr_before.len(), 8);

    let (state, notices) = open_fixture_with_settings(&vault, &app_data, None);
    let status = state.vault_status();
    assert_eq!(status.recovery.len(), 1);
    let issue = &status.recovery[0];
    assert_eq!(issue.kind, ligpit_lib::vault::IssueKind::CorruptMetadata);
    assert!(issue
        .rel_path
        .as_deref()
        .unwrap_or("")
        .contains("793ebcf37ac011bb9e92aa63648a62e9809ef5cd3dc2cd428ecfe7273d511c37"));
    assert!(
        !state
            .get_reminder_settings()
            .expect("reminder settings")
            .notices
    );
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        notices.lock().unwrap().is_empty(),
        "no reminder notices on first open"
    );

    let rows = all_rows(&state);
    assert_eq!(rows.len(), 8);
    let bill_path = "Bills/2026/invented-bill.png";
    let receipt_path = "Receipts/2025/reçu-été.png";
    let locked_path = "Important/2026/locked-passport.pdf";
    let code_path = "IDs/2026/plain-code-card.png";
    let qr_path = "Inbox/invented-code.png";
    let inbox_pdf = "Inbox/src-fixture-inbox.pdf";
    let hand_path = "Warranties/2024/hand-moved-in-finder.png";
    let damaged_path = "Receipts/2025/damaged.png";
    let bill = row_by_path(&rows, bill_path);
    assert_eq!(bill.store.as_deref(), Some("Corner Shop"));
    assert_eq!(bill.item.as_deref(), Some("Invented Kettle"));
    assert_eq!(bill.date.as_deref(), Some("2026-08-08"));
    assert_eq!(bill.due_date.as_deref(), Some("2027-04-04"));
    assert_eq!(
        bill.reminder_note.as_deref(),
        Some("Invented bill reminder")
    );
    assert_eq!(bill.state.as_deref(), Some("pending"));
    assert_eq!(bill.ocr_state, OcrState::Done);
    let receipt = row_by_path(&rows, receipt_path);
    assert_eq!(receipt.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(receipt.item.as_deref(), Some("Invented Ladder"));
    assert_eq!(receipt.date.as_deref(), Some("2025-09-09"));
    assert_eq!(receipt.due_date.as_deref(), Some("2025-12-31"));
    assert_eq!(
        receipt.reminder_note.as_deref(),
        Some("Invented past reminder")
    );
    assert_eq!(receipt.state.as_deref(), Some("pending"));
    assert_eq!(receipt.ocr_state, OcrState::Done);
    let locked = row_by_path(&rows, locked_path);
    assert_eq!(locked.store.as_deref(), Some("Example Office"));
    assert_eq!(locked.item.as_deref(), Some("Invented Locked Passport"));
    assert_eq!(locked.date.as_deref(), Some("2026-07-04"));
    assert_eq!(locked.due_date.as_deref(), Some("2027-07-04"));
    assert_eq!(
        locked.reminder_note.as_deref(),
        Some("Invented locked reminder")
    );
    assert_eq!(locked.state.as_deref(), Some("pending"));
    assert_eq!(locked.ocr_state, OcrState::NeedsPassword);
    assert!(locked
        .ocr_detail
        .as_deref()
        .unwrap_or("")
        .contains("password"));
    let code = row_by_path(&rows, code_path);
    assert_eq!(code.store.as_deref(), Some("Invented Code Store"));
    assert_eq!(code.item.as_deref(), Some("Invented Plain Code Card"));
    assert_eq!(code.date.as_deref(), Some("2026-03-04"));
    assert_eq!(code.due_date, None);
    assert_eq!(code.state.as_deref(), Some("none"));
    assert_eq!(code.ocr_state, OcrState::Done);
    let qr_row = row_by_path(&rows, qr_path);
    assert_eq!(qr_row.state.as_deref(), Some("none"));
    assert_eq!(qr_row.store, None);
    assert_eq!(qr_row.item, None);
    let inbox = row_by_path(&rows, inbox_pdf);
    assert_eq!(inbox.state.as_deref(), Some("none"));
    assert_eq!(inbox.ocr_state, OcrState::Done);
    assert_eq!(inbox.ocr_engine.as_deref(), Some("pdf_text"));
    let hand = row_by_path(&rows, hand_path);
    assert_eq!(hand.store.as_deref(), Some("Sample Clinic"));
    assert_eq!(hand.item.as_deref(), Some("Invented Hand Moved"));
    assert_eq!(hand.date.as_deref(), Some("2024-05-05"));
    assert_eq!(hand.due_date.as_deref(), Some("2027-11-05"));
    assert_eq!(
        hand.reminder_note.as_deref(),
        Some("Invented moved reminder")
    );
    assert_eq!(hand.state.as_deref(), Some("pending"));
    assert_eq!(hand.ocr_state, OcrState::Done);
    let damaged = row_by_path(&rows, damaged_path);
    assert_eq!(damaged.state.as_deref(), Some("none"));
    assert_eq!(damaged.store, None);
    assert_eq!(damaged.item, None);
    assert_eq!(damaged.date, None);
    assert_eq!(damaged.due_date, None);
    assert_eq!(damaged.ocr_state, OcrState::Done);

    let reminders = state.list_reminders("2026-12-26").expect("reminders");
    let mut reminder_paths: Vec<(String, String, String)> = reminders
        .iter()
        .map(|row| {
            (
                row.path.clone(),
                row.due_date.to_string(),
                row.state.clone(),
            )
        })
        .collect();
    reminder_paths.sort();
    assert_eq!(
        reminder_paths,
        vec![
            (
                "Bills/2026/invented-bill.png".to_string(),
                "2027-04-04".to_string(),
                "pending".to_string()
            ),
            (
                "Important/2026/locked-passport.pdf".to_string(),
                "2027-07-04".to_string(),
                "pending".to_string()
            ),
            (
                "Receipts/2025/reçu-été.png".to_string(),
                "2025-12-31".to_string(),
                "pending".to_string()
            ),
            (
                "Warranties/2024/hand-moved-in-finder.png".to_string(),
                "2027-11-05".to_string(),
                "pending".to_string()
            ),
        ]
    );

    // Amounts are filled from the old readings; the paper with no amount gets
    // an empty filed record, while Inbox and the locked PDF get none.
    let money_files: Vec<String> = fs::read_dir(vault.join(".ligpit/money"))
        .expect("money dir")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| !name.starts_with('.'))
        .collect();
    assert_eq!(
        money_files.len(),
        5,
        "five filed papers get a money record; Inbox papers and the locked PDF do not"
    );
    for (path, total) in [
        (bill_path, "125000"),
        (receipt_path, "42050"),
        (hand_path, "78000"),
        (code_path, "19900"),
    ] {
        let row = row_by_path(&rows, path);
        let record = money::read(&vault, &row.sha256)
            .expect("read money")
            .unwrap_or_else(|| panic!("missing money record for {path}"));
        assert_eq!(
            record.total_minor.as_deref(),
            Some(total),
            "amount for {path}"
        );
        assert_eq!(
            record.currency.as_deref(),
            Some("PHP"),
            "currency for {path}"
        );
        assert_eq!(record.last_known_rel_path, path, "money path for {path}");
    }
    let damaged_money = money::read(&vault, &damaged.sha256)
        .expect("read damaged money")
        .expect("damaged paper still gets an empty filed record");
    assert_eq!(damaged_money.total_minor, None);
    assert_eq!(damaged_money.currency, None);
    assert_eq!(damaged_money.last_known_rel_path, damaged_path);
    for row in [locked, qr_row, inbox] {
        assert!(
            money::read(&vault, &row.sha256)
                .expect("read no-amount money")
                .is_none(),
            "no money record for {}",
            row.path
        );
    }

    // User papers stay byte for byte at their places; only the hand-moved
    // metadata path catches up and OCR records gain the code-check header.
    assert_eq!(paper_map(&vault), papers_before);
    let metadata_after: BTreeMap<String, Vec<u8>> = file_map(&vault)
        .into_iter()
        .filter(|(rel, _)| rel.starts_with(".ligpit/metadata/"))
        .collect();
    assert_eq!(metadata_after.len(), metadata_before.len());
    let hand_meta_rel = format!(".ligpit/metadata/{}.json", hand.sha256);
    let damaged_meta_rel = format!(".ligpit/metadata/{}.json", damaged.sha256);
    for (rel, before) in &metadata_before {
        let after = metadata_after
            .get(rel)
            .unwrap_or_else(|| panic!("missing metadata {rel}"));
        if rel == &hand_meta_rel {
            let mut before_value: serde_json::Value =
                serde_json::from_slice(before).expect("meta json");
            before_value["last_known_rel_path"] = serde_json::json!(hand_path);
            let after_value: serde_json::Value = serde_json::from_slice(after).expect("meta json");
            assert_eq!(after_value, before_value);
        } else if rel == &damaged_meta_rel {
            assert_eq!(
                after, before,
                "damaged metadata stays as the old app left it"
            );
        } else {
            assert_eq!(after, before, "old metadata {rel} stays unchanged");
        }
    }
    let ocr_after: BTreeMap<String, Vec<u8>> = file_map(&vault)
        .into_iter()
        .filter(|(rel, _)| rel.starts_with(".ligpit/ocr/"))
        .collect();
    assert_eq!(ocr_after.len(), ocr_before.len());
    for (rel, before) in &ocr_before {
        let after = ocr_after
            .get(rel)
            .unwrap_or_else(|| panic!("missing OCR record {rel}"));
        assert_eq!(ocr_body(after), ocr_body(before), "OCR text body for {rel}");
    }
    let settings: serde_json::Value =
        serde_json::from_slice(&fs::read(app_data.join("settings.json")).expect("settings"))
            .expect("json");
    let mut expected_settings = serde_json::json!({
        "vault_path": vault.to_string_lossy(),
        "mute": true,
        "text_size": 150,
    });
    if cfg!(windows) {
        expected_settings["hidden_ligpit_folders"] = serde_json::json!([vault.to_string_lossy()]);
        // Remembering the hidden folder saves the settings, so the updater's
        // values are written too, all still off or empty.
        for off in ["updates_asked", "updates_checking", "updates_next_open"] {
            expected_settings[off] = serde_json::json!(false);
        }
        for empty in [
            "updates_first_opened_day",
            "updates_installed",
            "updates_last_attempt_day",
            "updates_last_checked",
        ] {
            expected_settings[empty] = serde_json::Value::Null;
        }
    }
    assert_eq!(settings, expected_settings);
    drop(state);
}

#[test]
fn using_02_on_q78_v010_folder_and_old_style_move_keeps_details_and_money() {
    let temp = temp_dir("ligpit-q78-fixture-use");
    let (vault, app_data) = fixture_copy(&temp);
    let original_papers = paper_map(&vault);
    let (state, _notices) = open_fixture_with_settings(
        &vault,
        &app_data,
        Some(("invented_future_setting", serde_json::json!({"keep": true}))),
    );
    let rows = all_rows(&state);
    let bill_path = "Bills/2026/invented-bill.png";
    let receipt_path = "Receipts/2025/reçu-été.png";
    let hand_path = "Warranties/2024/hand-moved-in-finder.png";
    let qr_path = "Inbox/invented-code.png";
    let bill = row_by_path(&rows, bill_path).clone();
    let receipt = row_by_path(&rows, receipt_path).clone();
    let hand = row_by_path(&rows, hand_path).clone();
    let qr_row = row_by_path(&rows, qr_path).clone();

    // Typed amount on the bill and answer the unknown currency of the receipt.
    state
        .money_set(bill.id, Some("98765"), Some("USD"), Some("out"))
        .expect("typed bill amount");
    state
        .money_set_currency(receipt.id, Some("JPY"))
        .expect("answer receipt currency");
    assert!(state.wait_until_money_idle(WAIT));
    let bill_money = money::read(&vault, &bill.sha256)
        .expect("read bill money")
        .expect("bill money");
    assert_eq!(bill_money.total_minor.as_deref(), Some("98765"));
    assert_eq!(bill_money.currency.as_deref(), Some("USD"));
    assert_eq!(bill_money.money_direction, Some(MoneyDirection::Out));
    assert_eq!(bill_money.source, MoneySource::Typed);
    let receipt_money = money::read(&vault, &receipt.sha256)
        .expect("read receipt money")
        .expect("receipt money");
    assert_eq!(receipt_money.currency.as_deref(), Some("JPY"));
    assert_eq!(receipt_money.total_minor.as_deref(), Some("42050"));

    // Finish the bill reminder and snooze the overdue receipt reminder.
    state
        .done_reminder(&bill.sha256)
        .expect("done bill reminder");
    state
        .snooze_reminder(&receipt.sha256, "2027-01-15")
        .expect("snooze receipt reminder");
    let rows = all_rows(&state);
    assert_eq!(row_by_path(&rows, bill_path).state.as_deref(), Some("done"));
    let bill_reminder = row_by_path(&rows, bill_path);
    assert_eq!(bill_reminder.due_date.as_deref(), Some("2027-04-04"));
    let receipt_row = row_by_path(&rows, receipt_path);
    assert_eq!(receipt_row.state.as_deref(), Some("snoozed"));
    assert_eq!(receipt_row.snoozed_until.as_deref(), Some("2027-01-15"));
    assert_eq!(receipt_row.due_date.as_deref(), Some("2025-12-31"));
    assert!(state
        .list_reminders("2026-12-26")
        .expect("today reminders")
        .iter()
        .all(|row| row.path != receipt_path));
    assert!(state
        .list_reminders("2027-01-15")
        .expect("snooze day reminders")
        .iter()
        .any(|row| row.path == receipt_path && row.state == "snoozed"));

    // Keep the Wi-Fi QR picture and label it.
    let kept = state.qr_keep(qr_row.id).expect("keep QR picture");
    assert_eq!(kept.path, "QR Codes/Wi-Fi/invented-code.png");
    let qr_record = state
        .qr_set_labels(
            &qr_row.sha256,
            QrKind::Wifi,
            Some("Invented Lobby"),
            Some("Invented App"),
        )
        .expect("QR labels");
    let qr_new_path = "QR Codes/Wi-Fi/Invented-Lobby_Invented-App_QR.png";
    assert_eq!(qr_record.kind, QrKind::Wifi);
    assert_eq!(qr_record.person_label.as_deref(), Some("Invented Lobby"));
    assert_eq!(qr_record.app_label.as_deref(), Some("Invented App"));
    assert_eq!(qr_record.last_known_rel_path, qr_new_path);
    assert_eq!(
        common::read_file(&vault.join(qr_new_path)),
        original_papers[qr_path],
        "kept QR picture keeps its bytes"
    );
    assert!(!vault.join(qr_path).exists());

    // File a new invented paper and Undo it; the new paper stays in Inbox.
    let source = temp.path().join("invented-new.png");
    let new_bytes = small_png(0x5142);
    fs::write(&source, &new_bytes).expect("write new source");
    let imported = state.import_paths(vec![source]).expect("import new paper");
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].status, ImportStatus::Imported);
    let new_id = imported[0].id.expect("new id");
    let new_sha = imported[0].sha256.clone().expect("new sha");
    assert!(state.wait_until_ocr_idle(WAIT));
    let filed = state
        .file_file(
            new_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-12-01".to_string()),
                store: Some("Invented New Store".to_string()),
                item: Some("Invented New Paper".to_string()),
                filename: Some("invented-new.png".to_string()),
                due_date: Some("2027-05-05".to_string()),
                reminder_note: Some("Invented new reminder".to_string()),
                ..Default::default()
            },
        )
        .expect("file new paper");
    assert_eq!(filed.file.path, "Receipts/2026/invented-new.png");
    let undone = state.undo_filing(new_id).expect("undo filing");
    assert_eq!(undone.file.path, "Inbox/invented-new.png");
    assert_eq!(
        common::read_file(&vault.join("Inbox/invented-new.png")),
        new_bytes
    );

    // Turn updates checking on without disturbing the old settings keys.
    ligpit_lib::updates::save_checking(&app_data, true).expect("save checking");
    let settings: serde_json::Value =
        serde_json::from_slice(&fs::read(app_data.join("settings.json")).expect("settings"))
            .expect("settings json");
    assert_eq!(settings["mute"], true);
    assert_eq!(settings["text_size"], 150);
    assert_eq!(settings["updates_checking"], true);
    assert_eq!(
        settings["invented_future_setting"],
        serde_json::json!({"keep": true})
    );

    // A 0.2 rename leaves the money record bytes alone (existing rule). Then
    // a v0.1.0 rename/move rewrites the metadata path only; the money record
    // still points at the old place until 0.2 opens the folder again.
    let renamed = state
        .rename_file(hand.id, "renamed-hand.png")
        .expect("rename hand-moved paper");
    let renamed_path = "Warranties/2024/renamed-hand.png";
    assert_eq!(renamed.file.path, renamed_path);
    assert_eq!(
        money::read(&vault, &hand.sha256)
            .expect("read renamed money")
            .expect("renamed money")
            .last_known_rel_path,
        hand_path,
        "0.2 rename keeps the money record bytes"
    );
    let old_moved_path = "Important/2026/old-moved-hand.png";
    fs::create_dir_all(vault.join("Important/2026")).expect("old move dir");
    fs::rename(vault.join(renamed_path), vault.join(old_moved_path)).expect("old move");
    let mut old_meta = metadata::read_metadata(&vault, &hand.sha256)
        .expect("read hand metadata")
        .expect("hand metadata exists");
    old_meta.last_known_rel_path = old_moved_path.to_string();
    metadata::write_metadata(&vault, &old_meta).expect("old move metadata");
    assert_eq!(
        money::read(&vault, &hand.sha256)
            .expect("read stale money")
            .expect("stale money")
            .last_known_rel_path,
        hand_path,
        "old move leaves the old money path"
    );
    drop(state);

    let (reopened, _notices) = open_fixture_with_settings(
        &vault,
        &app_data,
        Some(("invented_future_setting", serde_json::json!({"keep": true}))),
    );
    let rows = all_rows(&reopened);
    let hand_row = row_by_sha(&rows, &hand.sha256);
    assert_eq!(hand_row.path, old_moved_path);
    assert_eq!(hand_row.state.as_deref(), Some("pending"));
    assert_eq!(hand_row.due_date.as_deref(), Some("2027-11-05"));
    assert_eq!(
        hand_row.reminder_note.as_deref(),
        Some("Invented moved reminder")
    );
    let hand_money = money::read(&vault, &hand.sha256)
        .expect("read moved money")
        .expect("moved money kept");
    assert_eq!(hand_money.last_known_rel_path, old_moved_path);
    assert_eq!(hand_money.total_minor.as_deref(), Some("78000"));
    assert_eq!(hand_money.currency.as_deref(), Some("PHP"));
    let hand_meta = metadata::read_metadata(&vault, &hand.sha256)
        .expect("read reopened metadata")
        .expect("reopened metadata exists");
    assert_eq!(hand_meta.last_known_rel_path, old_moved_path);
    assert!(reopened
        .list_reminders("2026-12-26")
        .expect("reopened reminders")
        .iter()
        .any(|row| row.path == old_moved_path && row.due_date == "2027-11-05"));
    let bill_row = row_by_sha(&rows, &bill.sha256);
    assert_eq!(bill_row.state.as_deref(), Some("done"));
    assert_eq!(bill_row.path, bill_path);
    let bill_money = money::read(&vault, &bill.sha256)
        .expect("read bill again")
        .expect("bill money");
    assert_eq!(bill_money.total_minor.as_deref(), Some("98765"));
    assert_eq!(bill_money.currency.as_deref(), Some("USD"));
    assert_eq!(bill_money.last_known_rel_path, bill_path);
    let receipt_row = row_by_sha(&rows, &receipt.sha256);
    assert_eq!(receipt_row.path, receipt_path);
    assert_eq!(receipt_row.state.as_deref(), Some("snoozed"));
    assert_eq!(receipt_row.snoozed_until.as_deref(), Some("2027-01-15"));
    let receipt_money = money::read(&vault, &receipt.sha256)
        .expect("read receipt again")
        .expect("receipt money");
    assert_eq!(receipt_money.currency.as_deref(), Some("JPY"));
    assert_eq!(receipt_money.last_known_rel_path, receipt_path);
    let qr_records = reopened.qr_list().expect("qr list");
    assert_eq!(qr_records.len(), 1);
    assert_eq!(qr_records[0].kind, QrKind::Wifi);
    assert_eq!(qr_records[0].last_known_rel_path, qr_new_path);
    assert_eq!(
        common::read_file(&vault.join(qr_new_path)),
        original_papers[qr_path]
    );
    let new_row = row_by_sha(&rows, &new_sha);
    assert_eq!(new_row.path, "Inbox/invented-new.png");
    assert_eq!(
        common::read_file(&vault.join("Inbox/invented-new.png")),
        new_bytes
    );
    let settings: serde_json::Value = serde_json::from_slice(
        &fs::read(app_data.join("settings.json")).expect("settings after reopen"),
    )
    .expect("settings json");
    assert_eq!(settings["mute"], true);
    assert_eq!(settings["text_size"], 150);
    assert_eq!(settings["updates_checking"], true);
    assert_eq!(
        settings["invented_future_setting"],
        serde_json::json!({"keep": true})
    );

    // Every original invented paper still exists once with the same bytes.
    let mut current_by_sha: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (rel, bytes) in paper_map(&vault) {
        if rel == "Inbox/invented-new.png" {
            continue;
        }
        let sha = sha256(&bytes);
        assert!(
            current_by_sha.insert(sha, bytes).is_none(),
            "duplicate paper copy found at {rel}"
        );
    }
    for (rel, bytes) in &original_papers {
        let original_sha = sha256(bytes);
        if rel == qr_path {
            continue;
        }
        assert_eq!(
            current_by_sha.get(&original_sha),
            Some(bytes),
            "original paper {rel} keeps its bytes"
        );
    }
    drop(reopened);
}

fn reopen_saved_vault(app_data: &Path) -> AppState {
    let state = AppState::new(app_data, Arc::new(QuietEngine));
    assert_eq!(state.vault_status().state, VaultState::Ready);
    state
}

fn seed_typed_money(vault: &Path, sha: &str, rel: &str) {
    let mut record = MoneyRecord::new(sha, rel, DocKind::Receipt, MoneySource::Typed);
    record.total_minor = Some("43210".to_string());
    record.places = 2;
    record.currency = Some("PHP".to_string());
    record.money_direction = Some(MoneyDirection::Out);
    record.amount_needs_check = false;
    money::write(vault, &record).expect("typed money record");
}

fn seed_moved_paper(
    temp: &tempfile::TempDir,
    prefix: &str,
    old_rel: &str,
) -> (PathBuf, PathBuf, String, PathBuf, String) {
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    write_file(&vault.join("Inbox/.keep"), b"");
    let bytes = b"invented moved money paper";
    let sha = sha256(bytes);
    write_file(&vault.join(old_rel), bytes);
    let mut meta = Metadata::new(&sha, old_rel);
    meta.store = Some("Invented Move Shop".to_string());
    meta.item = Some("Invented Move Item".to_string());
    meta.date = Some("2026-05-05".to_string());
    metadata::write_metadata(&vault, &meta).expect("old metadata");
    seed_typed_money(&vault, &sha, old_rel);
    let state = open_existing(&vault, &app_data);
    assert!(state.wait_until_money_idle(WAIT));
    drop(state);
    let _ = prefix;
    (
        vault,
        app_data,
        sha,
        temp.path().to_path_buf(),
        old_rel.to_string(),
    )
}

#[cfg(debug_assertions)]
#[test]
fn a_failed_money_path_heal_is_retried_on_the_next_open_even_after_the_index_was_saved() {
    let temp = temp_dir("ligpit-q88-money-heal-retry");
    let old_rel = "Receipts/2025/invented-retry.png";
    let new_rel = "Bills/2026/invented-retry.png";
    let (vault, app_data, sha, _, _) = seed_moved_paper(&temp, "retry", old_rel);
    fs::create_dir_all(vault.join("Bills").join("2026")).expect("new folder");
    fs::rename(vault.join(old_rel), vault.join(new_rel)).expect("move paper");
    let mut meta = metadata::read_metadata(&vault, &sha)
        .expect("read metadata")
        .expect("metadata exists");
    meta.last_known_rel_path = new_rel.to_string();
    metadata::write_metadata(&vault, &meta).expect("moved metadata");

    // The first heal fails once (like a held file or full disk); the index
    // still records the new path at the end of this open.
    ligpit_lib::money::testing::fail_next_write_for(&vault, &sha);
    let first = reopen_saved_vault(&app_data);
    assert!(first.wait_until_money_idle(WAIT));
    let still_old = money::read(&vault, &sha)
        .expect("read money")
        .expect("money record kept");
    assert_eq!(still_old.last_known_rel_path, old_rel);
    drop(first);
    let db = ligpit_lib::db::Db::open(&app_data).expect("index opens");
    let row = db
        .files_by_sha(&sha)
        .expect("rows by sha")
        .into_iter()
        .next()
        .expect("indexed row");
    assert_eq!(row.vault_rel_path, new_rel, "the index saved the new path");
    drop(db);

    ligpit_lib::money::testing::clear_write_failures();
    let second = reopen_saved_vault(&app_data);
    assert!(second.wait_until_money_idle(WAIT));
    let healed = money::read(&vault, &sha)
        .expect("read money")
        .expect("money record kept");
    assert_eq!(
        healed.last_known_rel_path, new_rel,
        "the next open must retry the failed path heal even though the index already has the new path"
    );
    assert_eq!(healed.total_minor.as_deref(), Some("43210"));
    assert_eq!(healed.currency.as_deref(), Some("PHP"));
    assert_eq!(healed.source, MoneySource::Typed);
}

#[test]
fn a_010_move_recorded_in_the_index_still_heals_the_money_path_on_reopen() {
    let temp = temp_dir("ligpit-q88-money-heal-index");
    let old_rel = "Receipts/2025/invented-index.png";
    let new_rel = "Warranties/2024/invented-index.png";
    let (vault, app_data, sha, _, _) = seed_moved_paper(&temp, "index", old_rel);
    fs::create_dir_all(vault.join("Warranties").join("2024")).expect("new folder");
    fs::rename(vault.join(old_rel), vault.join(new_rel)).expect("move paper");
    let mut meta = metadata::read_metadata(&vault, &sha)
        .expect("read metadata")
        .expect("metadata exists");
    meta.last_known_rel_path = new_rel.to_string();
    metadata::write_metadata(&vault, &meta).expect("moved metadata");
    let db = ligpit_lib::db::Db::open(&app_data).expect("index opens");
    assert!(db
        .relocate_file_path(
            &sha,
            &[old_rel.to_string()],
            new_rel,
            Some("Warranties"),
            Some(2024),
        )
        .expect("relocate 0.1.0 index row"));
    drop(db);

    let state = reopen_saved_vault(&app_data);
    assert!(state.wait_until_money_idle(WAIT));
    let healed = money::read(&vault, &sha)
        .expect("read money")
        .expect("money record kept");
    assert_eq!(
        healed.last_known_rel_path, new_rel,
        "a 0.1.0 move that already updated the index must still heal the money path"
    );
    assert_eq!(healed.total_minor.as_deref(), Some("43210"));
    assert_eq!(healed.currency.as_deref(), Some("PHP"));
    assert_eq!(healed.source, MoneySource::Typed);
}

#[test]
fn a_typed_amount_is_still_there_after_a_healed_paper_is_changed_and_moved_again() {
    let temp = temp_dir("ligpit-q88-money-heal-then-change");
    let first_rel = "Receipts/2025/invented-change.png";
    let second_rel = "Warranties/2024/invented-change.png";
    let third_rel = "Important/2026/invented-change.png";
    let (vault, app_data, old_sha, _, _) = seed_moved_paper(&temp, "change", first_rel);
    fs::create_dir_all(vault.join("Warranties").join("2024")).expect("second folder");
    fs::rename(vault.join(first_rel), vault.join(second_rel)).expect("move paper");
    let mut meta = metadata::read_metadata(&vault, &old_sha)
        .expect("read metadata")
        .expect("metadata exists");
    meta.last_known_rel_path = second_rel.to_string();
    metadata::write_metadata(&vault, &meta).expect("moved metadata");
    let db = ligpit_lib::db::Db::open(&app_data).expect("index opens");
    assert!(db
        .relocate_file_path(
            &old_sha,
            &[first_rel.to_string()],
            second_rel,
            Some("Warranties"),
            Some(2024),
        )
        .expect("relocate index row"));
    drop(db);
    let healed_state = reopen_saved_vault(&app_data);
    assert!(healed_state.wait_until_money_idle(WAIT));
    let healed = money::read(&vault, &old_sha)
        .expect("read money")
        .expect("money record kept");
    assert_eq!(healed.last_known_rel_path, second_rel);
    assert_eq!(healed.total_minor.as_deref(), Some("43210"));
    drop(healed_state);

    let new_bytes = b"invented moved money paper with changed bytes";
    let new_sha = sha256(new_bytes);
    fs::write(vault.join(second_rel), new_bytes).expect("change paper content");
    fs::create_dir_all(vault.join("Important").join("2026")).expect("third folder");
    fs::rename(vault.join(second_rel), vault.join(third_rel)).expect("move changed paper");
    let mut newer_meta = Metadata::new(&old_sha, third_rel);
    newer_meta.store = Some("Invented Move Shop".to_string());
    newer_meta.item = Some("Invented Move Item".to_string());
    newer_meta.date = Some("2026-05-05".to_string());
    metadata::write_metadata(&vault, &newer_meta).expect("moved changed metadata");

    let state = reopen_saved_vault(&app_data);
    assert!(state.wait_until_money_idle(WAIT));
    let carried = money::read(&vault, &new_sha)
        .expect("read new money")
        .expect("typed money followed the changed paper");
    assert_eq!(carried.last_known_rel_path, third_rel);
    assert_eq!(carried.total_minor.as_deref(), Some("43210"));
    assert_eq!(carried.currency.as_deref(), Some("PHP"));
    assert_eq!(carried.source, MoneySource::Typed);
}

#[test]
fn money_path_heal_keeps_the_rule_for_several_copies_of_one_paper() {
    let temp = temp_dir("ligpit-q88-money-heal-copies");
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    write_file(&vault.join("Inbox/.keep"), b"");
    let bytes = b"invented copy rule paper";
    let sha = sha256(bytes);
    let first = "Inbox/invented-copy.png";
    let second = "Receipts/2025/invented-copy.png";
    let stale = "Bills/2026/invented-copy.png";
    write_file(&vault.join(first), bytes);
    write_file(&vault.join(second), bytes);
    let mut meta = Metadata::new(&sha, first);
    meta.store = Some("Invented Copy Shop".to_string());
    meta.item = Some("Invented Copy Item".to_string());
    metadata::write_metadata(&vault, &meta).expect("metadata");
    seed_typed_money(&vault, &sha, first);
    let initial = open_existing(&vault, &app_data);
    assert!(initial.wait_until_money_idle(WAIT));
    drop(initial);

    // Both copy paths are already in the saved index. The metadata path names
    // the second copy while the money record points at a path no copy uses.
    let mut moved_meta = metadata::read_metadata(&vault, &sha)
        .expect("metadata read")
        .expect("metadata");
    moved_meta.last_known_rel_path = second.to_string();
    metadata::write_metadata(&vault, &moved_meta).expect("metadata moved");
    let mut record = money::read(&vault, &sha)
        .expect("money read")
        .expect("money");
    record.last_known_rel_path = stale.to_string();
    money::write(&vault, &record).expect("record path stale");
    let state = reopen_saved_vault(&app_data);
    assert!(state.wait_until_money_idle(WAIT));
    let healed = money::read(&vault, &sha)
        .expect("read money")
        .expect("money record");
    assert_eq!(
        healed.last_known_rel_path, second,
        "the record follows the metadata path when the old path is not one of the copies"
    );
    assert_eq!(healed.total_minor.as_deref(), Some("43210"));
    drop(state);

    // When the record's path is still one of the copies, it stays there.
    let mut record = money::read(&vault, &sha)
        .expect("money read")
        .expect("money");
    record.last_known_rel_path = first.to_string();
    money::write(&vault, &record).expect("record path at a copy");
    let state = reopen_saved_vault(&app_data);
    assert!(state.wait_until_money_idle(WAIT));
    let kept = money::read(&vault, &sha)
        .expect("read money")
        .expect("money record");
    assert_eq!(
        kept.last_known_rel_path, first,
        "a record path that is still one of the copies is left alone"
    );
}

#[cfg(debug_assertions)]
#[test]
fn money_path_heal_keeps_a_newer_amount_written_on_disk() {
    let temp = temp_dir("ligpit-q88-money-heal-newer-disk");
    let old_rel = "Receipts/2025/invented-newer.png";
    let new_rel = "Bills/2026/invented-newer.png";
    let (vault, app_data, sha, _, _) = seed_moved_paper(&temp, "newer", old_rel);
    fs::create_dir_all(vault.join("Bills").join("2026")).expect("new folder");
    fs::rename(vault.join(old_rel), vault.join(new_rel)).expect("move paper");
    let mut meta = metadata::read_metadata(&vault, &sha)
        .expect("read metadata")
        .expect("metadata exists");
    meta.last_known_rel_path = new_rel.to_string();
    metadata::write_metadata(&vault, &meta).expect("moved metadata");
    let db = ligpit_lib::db::Db::open(&app_data).expect("index opens");
    assert!(db
        .relocate_file_path(
            &sha,
            &[old_rel.to_string()],
            new_rel,
            Some("Bills"),
            Some(2026),
        )
        .expect("relocate index row"));
    drop(db);

    let pause = ligpit_lib::money::testing::pause_next_choice_cache_load_for(&vault);
    let state = reopen_saved_vault(&app_data);
    assert!(
        pause.wait_reached(WAIT),
        "the background choice list should pause after reading the old record"
    );
    let mut newer = money::read(&vault, &sha)
        .expect("read money")
        .expect("money record");
    assert_eq!(newer.last_known_rel_path, old_rel);
    assert_eq!(newer.total_minor.as_deref(), Some("43210"));
    newer.total_minor = Some("99999".to_string());
    let mut bytes = serde_json::to_vec_pretty(&newer).expect("serialize newer money");
    bytes.push(b'\n');
    fs::write(money::record_path(&vault, &sha), bytes)
        .expect("another writer saved a newer amount");
    pause.release();
    assert!(state.wait_until_money_idle(WAIT));
    let saved = money::read(&vault, &sha)
        .expect("read healed money")
        .expect("money record kept");
    assert_eq!(saved.last_known_rel_path, new_rel);
    assert_eq!(
        saved.total_minor.as_deref(),
        Some("99999"),
        "the heal must change only the path and keep the newer amount on disk"
    );
    assert_eq!(saved.currency.as_deref(), Some("PHP"));
    assert_eq!(saved.source, MoneySource::Typed);
}
