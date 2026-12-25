//! One Vault doing QR, money and reminders together, across rebuild and reopen.
//! Every payload, label, amount and secret is invented.

mod common;

use common::{read_file, sorted_tree, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, VaultState};
use ligpit_lib::intake::ImportStatus;
use ligpit_lib::money::{self, MoneyDirection, MoneySource};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::qr::QrKind;
use qrcode::{types::Color, EcLevel, QrCode};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct WidthEngine {
    by_width: HashMap<u32, String>,
}

impl WidthEngine {
    fn new(items: &[(u32, String)]) -> Self {
        Self {
            by_width: items.iter().cloned().collect(),
        }
    }
}

impl OcrEngine for WidthEngine {
    fn ocr_image(&self, image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        let text = self
            .by_width
            .get(&image.width())
            .cloned()
            .unwrap_or_default();
        Ok(OcrOutput {
            text: text.clone(),
            lines: if text.is_empty() {
                Vec::new()
            } else {
                text.lines()
                    .map(|line| OcrLine {
                        text: line.to_string(),
                        bbox: None,
                        confidence: Some(0.9),
                    })
                    .collect()
            },
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

fn png_bytes(image: &RgbImage) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image.clone())
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("PNG encodes");
    cursor.into_inner()
}

fn paper_image(width: u32, height: u32, seed: u8) -> RgbImage {
    let mut page = RgbImage::from_pixel(width, height, Rgb([246, 245, 240]));
    for row in 0..6u32 {
        let y = 35 + row * 34;
        for x in 30..(width - 30) {
            page.put_pixel(x, y, Rgb([seed, 25, 30]));
            page.put_pixel(x, y + 1, Rgb([seed, 25, 30]));
        }
    }
    page
}

/// Draws a centred QR code on a plain invented page. `side` is the page width
/// and height; the code fills a large part of it.
fn qr_image(payload: &str, side: u32) -> RgbImage {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::Q)
        .expect("invented QR encodes");
    let modules = code.width() as u32;
    let colors = code.to_colors();
    let quiet = 4u32;
    let total = modules + quiet * 2;
    let module = (side / total).max(1);
    let drawn = total * module;
    let offset = (side - drawn) / 2;
    let mut page = RgbImage::from_pixel(side, side, Rgb([250, 250, 250]));
    for my in 0..modules {
        for mx in 0..modules {
            if colors[(my * modules + mx) as usize] != Color::Dark {
                continue;
            }
            for dy in 0..module {
                for dx in 0..module {
                    let px = offset + (mx + quiet) * module + dx;
                    let py = offset + (my + quiet) * module + dy;
                    if px < side && py < side {
                        page.put_pixel(px, py, Rgb([12, 12, 12]));
                    }
                }
            }
        }
    }
    page
}

fn wait_money(state: &AppState) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if state.wait_until_money_idle(Duration::from_millis(100)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("money background work did not finish");
}

fn import_bytes(
    state: &AppState,
    temp: &tempfile::TempDir,
    name: &str,
    bytes: &[u8],
) -> ligpit_lib::intake::ImportedFile {
    let source = temp.path().join("source").join(name);
    write_file(&source, bytes);
    let mut results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import answers");
    assert_eq!(results.len(), 1);
    let result = results.pop().expect("one result");
    assert_eq!(result.status, ImportStatus::Imported, "{result:?}");
    result
}

fn assert_tree_has_no_bytes(root: &std::path::Path, needle: &str) {
    let needle = needle.as_bytes();
    for path in sorted_tree(root) {
        if !path.is_file() {
            continue;
        }
        let bytes = read_file(&path);
        assert!(
            !bytes.windows(needle.len()).any(|window| window == needle),
            "secret leaked into {}",
            path.display()
        );
    }
}

fn open_existing(
    app_data: &PathBuf,
    root: &PathBuf,
    engine: Arc<dyn OcrEngine + Send + Sync>,
) -> AppState {
    let state = AppState::new(app_data, engine);
    state.vault_use_existing(root).expect("vault opens");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    state
}

#[test]
fn one_vault_keeps_qr_labels_typed_amount_and_bill_reminder_after_rebuild_and_reopen() {
    let temp = temp_dir("ligpit-q66-one-vault");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let secret = "INVENTED-WIFI-SECRET-9911";
    let wifi = format!("WIFI:T:WPA;S:Sample Home;P:{secret};H:false;;");
    let receipt_text = "ACME HARDWARE\nTOTAL PHP 1,250.00\nThank you";
    let bill_text = "SAMPLE POWER\nTOTAL PHP 950.00\nThank you";
    let engine: Arc<dyn OcrEngine + Send + Sync> = Arc::new(WidthEngine::new(&[
        (
            360,
            format!("Guest Wi-Fi\nPassword below\n{secret}\nConnect here"),
        ),
        (400, receipt_text.to_string()),
        (420, bill_text.to_string()),
    ]));
    let state = AppState::new(&app_data, Arc::clone(&engine));
    state.vault_choose(&root).expect("choose vault");
    assert_eq!(state.vault_status().state, VaultState::Ready);

    let qr_import = import_bytes(
        &state,
        &temp,
        "wifi-code.png",
        &png_bytes(&qr_image(&wifi, 360)),
    );
    assert!(qr_import.in_qr_codes, "{qr_import:?}");
    let qr_sha = qr_import.sha256.clone().expect("qr sha");
    let qr_id = qr_import.id.expect("qr id");
    assert!(qr_import
        .path
        .as_deref()
        .is_some_and(|path| path.starts_with("QR Codes/Wi-Fi/")));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let labelled = state
        .qr_set_labels(
            &qr_sha,
            QrKind::Wifi,
            Some("Lobby Wi-Fi"),
            Some("Sample App"),
        )
        .expect("label QR picture");
    let qr_path = labelled.last_known_rel_path.clone();
    assert!(qr_path.starts_with("QR Codes/Wi-Fi/"));

    let receipt = import_bytes(
        &state,
        &temp,
        "receipt.png",
        &png_bytes(&paper_image(400, 520, 10)),
    );
    assert!(!receipt.in_qr_codes, "{receipt:?}");
    let receipt_id = receipt.id.expect("receipt id");
    let receipt_sha = receipt.sha256.clone().expect("receipt sha");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let receipt_filed = state
        .file_file(
            receipt_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Invented Hammer".to_string()),
                total_minor: Some("125000".to_string()),
                currency: Some("PHP".to_string()),
                money_direction: Some("out".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file receipt with typed amount");
    let receipt_path = receipt_filed.file.path.clone();

    let bill = import_bytes(
        &state,
        &temp,
        "bill.png",
        &png_bytes(&paper_image(420, 540, 20)),
    );
    assert!(!bill.in_qr_codes, "{bill:?}");
    let bill_id = bill.id.expect("bill id");
    let bill_sha = bill.sha256.clone().expect("bill sha");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let bill_filed = state
        .file_file(
            bill_id,
            FileEdits {
                shelf: Some("Bills".to_string()),
                date: Some("2026-03-15".to_string()),
                store: Some("Sample Power".to_string()),
                item: Some("Invented Power Bill".to_string()),
                total_minor: Some("95000".to_string()),
                currency: Some("PHP".to_string()),
                money_direction: Some("out".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file bill");
    let bill_path = bill_filed.file.path.clone();
    state
        .set_reminder(&bill_sha, "2027-04-01", Some("Pay before cutoff"))
        .expect("set bill reminder");

    assert_tree_has_no_bytes(&root, secret);
    assert_tree_has_no_bytes(&app_data, secret);

    state.rebuild_index().expect("rebuild");
    wait_money(&state);
    assert_tree_has_no_bytes(&root, secret);
    assert_tree_has_no_bytes(&app_data, secret);

    drop(state);
    let reopened = open_existing(&app_data, &root, Arc::clone(&engine));
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
    wait_money(&reopened);
    assert_tree_has_no_bytes(&root, secret);
    assert_tree_has_no_bytes(&app_data, secret);

    // QR picture and its labels survive rebuild and reopen.
    assert!(root.join(&qr_path).is_file());
    let records = reopened.qr_list().expect("qr list after reopen");
    let record = records
        .iter()
        .find(|record| record.sha256 == qr_sha)
        .expect("qr record after reopen");
    assert_eq!(record.kind, QrKind::Wifi);
    assert_eq!(record.person_label.as_deref(), Some("Lobby Wi-Fi"));
    assert_eq!(record.app_label.as_deref(), Some("Sample App"));
    assert_eq!(record.last_known_rel_path, qr_path);
    let hits = reopened.search("Lobby Wi-Fi").expect("search labels");
    assert!(
        hits.results.iter().any(|hit| hit.path == qr_path),
        "search finds the QR label after reopen: {hits:?}"
    );
    let opened = reopened.qr_open(&qr_sha).expect("open QR after reopen");
    assert!(opened.codes.iter().any(|code| code.kind == QrKind::Wifi));

    // Typed receipt amount survives rebuild and reopen.
    let saved_receipt = money::read(&root, &receipt_sha)
        .expect("read receipt money")
        .expect("receipt money record");
    assert_eq!(saved_receipt.total_minor.as_deref(), Some("125000"));
    assert_eq!(saved_receipt.currency.as_deref(), Some("PHP"));
    assert_eq!(saved_receipt.places, 2);
    assert_eq!(saved_receipt.money_direction, Some(MoneyDirection::Out));
    assert_eq!(saved_receipt.source, MoneySource::Typed);
    assert_eq!(saved_receipt.last_known_rel_path, receipt_path);
    let receipt_row = reopened
        .list_shelf("Receipts")
        .expect("list receipts")
        .into_iter()
        .find(|row| row.path == receipt_path)
        .expect("receipt row after reopen");
    assert_eq!(receipt_row.sha256, receipt_sha);
    assert_eq!(receipt_row.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(receipt_row.item.as_deref(), Some("Invented Hammer"));
    assert_eq!(receipt_row.date.as_deref(), Some("2026-03-14"));

    // Typed bill amount and its reminder survive rebuild and reopen.
    let saved_bill = money::read(&root, &bill_sha)
        .expect("read bill money")
        .expect("bill money record");
    assert_eq!(saved_bill.total_minor.as_deref(), Some("95000"));
    assert_eq!(saved_bill.currency.as_deref(), Some("PHP"));
    assert_eq!(saved_bill.source, MoneySource::Typed);
    assert_eq!(saved_bill.last_known_rel_path, bill_path);
    let today = "2026-12-25";
    let listed = reopened.list_reminders(today).expect("list reminders");
    let reminder = listed
        .iter()
        .find(|row| row.sha256 == bill_sha)
        .expect("bill reminder after reopen");
    assert_eq!(reminder.path, bill_path);
    assert_eq!(reminder.due_date, "2027-04-01");
    assert_eq!(reminder.note.as_deref(), Some("Pay before cutoff"));
    let bill_row = reopened
        .list_shelf("Bills")
        .expect("list bills")
        .into_iter()
        .find(|row| row.path == bill_path)
        .expect("bill row after reopen");
    assert_eq!(bill_row.store.as_deref(), Some("Sample Power"));
    assert_eq!(bill_row.item.as_deref(), Some("Invented Power Bill"));
    let _ = (qr_id, temp);
}

#[test]
fn a_shop_answer_waiting_for_a_sign_in_mark_finishes_without_a_lock_cycle() {
    let temp = temp_dir("ligpit-q66-qr-shop-lock-order");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let otp_secret = "INVENTEDOTPLOCKSECRET5533";
    let otp =
        format!("otpauth://totp/InventedIssuer:demo?secret={otp_secret}&issuer=InventedIssuer");
    let engine: Arc<dyn OcrEngine + Send + Sync> = Arc::new(WidthEngine::new(&[
        (360, "LOGIN PICTURE".to_string()),
        (400, "CORNER SHOP\nTOTAL 50.00\nThank you".to_string()),
    ]));
    let state = AppState::new(&app_data, Arc::clone(&engine));
    state.vault_choose(&root).expect("choose vault");
    assert_eq!(state.vault_status().state, VaultState::Ready);

    // A sign-in picture is taken in and filed as a receipt of a shop.
    let a = import_bytes(
        &state,
        &temp,
        "sign-in-picture.png",
        &png_bytes(&qr_image(&otp, 360)),
    );
    assert!(a.in_qr_codes, "{a:?}");
    let a_id = a.id.expect("picture id");
    let a_sha = a.sha256.clone().expect("picture sha");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let a_record = ligpit_lib::qr::read_record(&root, &a_sha)
        .expect("record reads")
        .expect("record exists");
    assert_eq!(a_record.contains_sign_in_code, Some(true));
    state
        .file_file(
            a_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-06-01".to_string()),
                store: Some("Corner Shop".to_string()),
                total_minor: Some("5000".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file sign-in picture as a receipt");
    wait_money(&state);
    let filed_rel = state.get_file(a_id).expect("filed picture").path;
    let record = ligpit_lib::qr::read_record(&root, &a_sha)
        .expect("record reads")
        .expect("record exists");
    assert_eq!(
        record.last_known_rel_path, filed_rel,
        "the QR record follows the picture into Receipts"
    );
    let mut older_record = record;
    older_record.contains_sign_in_code = Some(false);
    ligpit_lib::qr::write_record(&root, &older_record).expect("seed an older answer");

    // A second receipt of the same shop gives the shop answer its start.
    let b = import_bytes(
        &state,
        &temp,
        "second-receipt.png",
        &png_bytes(&paper_image(400, 520, 20)),
    );
    assert!(!b.in_qr_codes, "{b:?}");
    let b_id = b.id.expect("receipt id");
    let b_sha = b.sha256.clone().expect("receipt sha");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    state
        .file_file(
            b_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-06-02".to_string()),
                store: Some("Corner Shop".to_string()),
                total_minor: Some("7000".to_string()),
                currency: Some("USD".to_string()),
                money_direction: Some("out".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file second receipt");
    wait_money(&state);
    assert_eq!(
        money::read(&root, &b_sha)
            .expect("read second")
            .expect("second record")
            .currency
            .as_deref(),
        Some("USD")
    );
    assert_eq!(
        money::read(&root, &a_sha)
            .expect("read first")
            .expect("first record")
            .currency
            .as_deref(),
        Some("USD"),
        "the first shop answer reaches the waiting paper before the mark runs"
    );

    // Drop the saved reading so "Read again" runs the code check again on the
    // picture. The check pauses while saving the sign-in mark and holds the
    // content gate.
    std::fs::remove_file(ligpit_lib::metadata::ocr_path(&root, &a_sha)).expect("remove OCR record");
    let pause = ligpit_lib::qr::testing::pause_next_sign_in_save(&a_sha);
    state.read_again(a_id).expect("read again");
    assert!(
        pause.wait_started(Duration::from_secs(10)),
        "the reading did not reach the sign-in mark save"
    );

    // A shop answer arrives while the mark is being saved. The money worker
    // must be able to wait for the content gate and finish once the mark is done.
    let started = Instant::now();
    let changed = state
        .money_set(b_id, None, Some("CAD"), None)
        .expect("change shop currency");
    assert_eq!(
        changed.money.expect("money view").currency.as_deref(),
        Some("CAD")
    );
    assert!(
        !state.wait_until_money_idle(Duration::from_millis(120)),
        "the money worker should be waiting on the sign-in mark's content gate"
    );
    assert_eq!(
        money::read(&root, &a_sha)
            .expect("read waiting record")
            .expect("waiting record")
            .currency
            .as_deref(),
        Some("USD"),
        "the waiting paper is unchanged while the mark holds the gate"
    );
    pause.release();
    assert!(
        state.wait_until_money_idle(Duration::from_secs(10)),
        "shop answer and sign-in mark did not finish together"
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "the shop answer and sign-in mark took too long"
    );

    let a_money = money::read(&root, &a_sha)
        .expect("read first")
        .expect("first record");
    assert_eq!(a_money.currency.as_deref(), Some("CAD"));
    assert_eq!(a_money.total_minor.as_deref(), Some("5000"));
    assert_eq!(
        a_money.currency_from,
        Some(money::CurrencyFrom::Shop),
        "the waiting paper followed the shop answer"
    );
    let a_record = ligpit_lib::qr::read_record(&root, &a_sha)
        .expect("read record")
        .expect("record");
    assert_eq!(a_record.contains_sign_in_code, Some(true));
    assert_eq!(a_record.last_known_rel_path, filed_rel);
    let b_money = money::read(&root, &b_sha)
        .expect("read second")
        .expect("second record");
    assert_eq!(b_money.currency.as_deref(), Some("CAD"));
}
