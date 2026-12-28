//! Tests for reading words before filing a QR picture, and for the secret
//! check when code marks are seen but cannot be read.
//! Every payload, picture, word and secret below is invented in test code.

mod common;

use common::{
    make_dir_link, read_file, remove_dir_link, sorted_tree, temp_dir, write_file, WAIT_TIMEOUT,
};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, VaultState};
use ligpit_lib::intake::ImportStatus;
use ligpit_lib::ocr::{OcrEngine, OcrError, OcrLine, OcrOutput};
use qrcode::{types::Color, EcLevel, QrCode};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct WidthTextEngine {
    text_by_width: HashMap<u32, String>,
    calls: AtomicUsize,
    delay: Mutex<Option<Duration>>,
    fail: bool,
    unavailable: bool,
}

impl WidthTextEngine {
    fn new(items: &[(u32, &str)]) -> Arc<Self> {
        Arc::new(Self {
            text_by_width: items
                .iter()
                .map(|(width, text)| (*width, text.to_string()))
                .collect(),
            calls: AtomicUsize::new(0),
            delay: Mutex::new(None),
            fail: false,
            unavailable: false,
        })
    }

    fn with_delay(item: (u32, &str), delay: Duration) -> Arc<Self> {
        let engine = Self::new(&[item]);
        *engine.delay.lock().expect("delay lock") = Some(delay);
        engine
    }

    fn failing(item: (u32, &str)) -> Arc<Self> {
        let mut engine = Arc::try_unwrap(Self::new(&[item]))
            .ok()
            .expect("single owner");
        engine.fail = true;
        Arc::new(engine)
    }

    fn unavailable(item: (u32, &str)) -> Arc<Self> {
        let mut engine = Arc::try_unwrap(Self::new(&[item]))
            .ok()
            .expect("single owner");
        engine.unavailable = true;
        Arc::new(engine)
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl OcrEngine for WidthTextEngine {
    fn ocr_image(&self, image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(delay) = *self.delay.lock().expect("delay lock") {
            std::thread::sleep(delay);
        }
        if self.unavailable {
            return Err(OcrError::Unavailable);
        }
        if self.fail {
            return Err(OcrError::Engine);
        }
        let text = self
            .text_by_width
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

fn qr_colors(payload: &str) -> (QrCode, Vec<Color>) {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::Q)
        .expect("invented QR encodes");
    let colors = code.to_colors();
    (code, colors)
}

fn draw_qr(image: &mut RgbImage, payload: &str, module: u32, left: u32, top: u32) {
    let (code, colors) = qr_colors(payload);
    let modules = code.width() as u32;
    let quiet = 4u32;
    let total = modules + quiet * 2;
    for my in 0..total {
        for mx in 0..total {
            let dark = mx >= quiet
                && my >= quiet
                && mx < modules + quiet
                && my < modules + quiet
                && colors[((my - quiet) * modules + (mx - quiet)) as usize] == Color::Dark;
            if !dark {
                continue;
            }
            for dy in 0..module {
                for dx in 0..module {
                    let px = left + mx * module + dx;
                    let py = top + my * module + dy;
                    if px < image.width() && py < image.height() {
                        image.put_pixel(px, py, Rgb([10, 10, 10]));
                    }
                }
            }
        }
    }
}

fn paper_with_code(width: u32, payload: &str) -> RgbImage {
    let height = width + 160;
    let mut page = RgbImage::from_pixel(width, height, Rgb([250, 250, 250]));
    let (code, _) = qr_colors(payload);
    let module = 4u32;
    let side = (code.width() as u32 + 8) * module;
    let left = width.saturating_sub(side) / 2;
    let top = height.saturating_sub(side + 12);
    draw_qr(&mut page, payload, module, left, top);
    page
}

fn scaled_qr_square(payload: &str, side: u32) -> RgbImage {
    let (code, _) = qr_colors(payload);
    let modules = code.width() as u32;
    let colors = code.to_colors();
    let total = modules + 8;
    let mut image = RgbImage::from_pixel(side, side, Rgb([250, 250, 250]));
    for y in 0..side {
        let my = ((y as u64 * total as u64) / side as u64) as u32;
        for x in 0..side {
            let mx = ((x as u64 * total as u64) / side as u64) as u32;
            let dark = mx >= 4
                && my >= 4
                && mx < modules + 4
                && my < modules + 4
                && colors[((my - 4) * modules + (mx - 4)) as usize] == Color::Dark;
            if dark {
                image.put_pixel(x, y, Rgb([10, 10, 10]));
            }
        }
    }
    image
}

fn large_card_image(width: u32, height: u32, qr_side: u32, payload: &str) -> RgbImage {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::M)
        .expect("invented QR encodes");
    let modules = code.width() as u32;
    let colors = code.to_colors();
    let total = modules + 8;
    let mut qr = RgbImage::from_pixel(qr_side, qr_side, Rgb([250, 250, 250]));
    for y in 0..qr_side {
        let my = ((y as u64 * total as u64) / qr_side as u64) as u32;
        for x in 0..qr_side {
            let mx = ((x as u64 * total as u64) / qr_side as u64) as u32;
            let dark = mx >= 4
                && my >= 4
                && mx < modules + 4
                && my < modules + 4
                && colors[((my - 4) * modules + (mx - 4)) as usize] == Color::Dark;
            if dark {
                qr.put_pixel(x, y, Rgb([10, 10, 10]));
            }
        }
    }
    let mut page = RgbImage::from_pixel(width, height, Rgb([235, 242, 248]));
    for row in 0..4u32 {
        for py in (20 + row * 18)..(28 + row * 18) {
            for x in 40..(width - 40) {
                page.put_pixel(x, py, Rgb([20, 20, 20]));
            }
        }
    }
    let left = (width - qr_side) / 2;
    let top = (height - qr_side) / 2;
    for y in 0..qr_side {
        for x in 0..qr_side {
            page.put_pixel(left + x, top + y, *qr.get_pixel(x, y));
        }
    }
    page
}

fn jpeg_bytes(image: &RgbImage, quality: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut cursor = Cursor::new(&mut bytes);
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut cursor, quality);
    encoder
        .encode_image(&DynamicImage::ImageRgb8(image.clone()))
        .expect("JPEG encodes");
    bytes
}

fn png_bytes(image: &RgbImage) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image.clone())
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("PNG encodes");
    cursor.into_inner()
}

fn setup(engine: Arc<dyn OcrEngine + Send + Sync>) -> (tempfile::TempDir, AppState, PathBuf) {
    ligpit_lib::qr_detect::testing::allow_detect_seconds(60);
    let temp = temp_dir("qr-words");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine);
    state.vault_choose(&root).expect("choose vault");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    (temp, state, root)
}

fn import_one(
    state: &AppState,
    temp: &tempfile::TempDir,
    name: &str,
    image: &RgbImage,
) -> ligpit_lib::intake::ImportedFile {
    let source = temp.path().join("source").join(name);
    write_file(&source, &png_bytes(image));
    let mut results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import should answer");
    assert_eq!(results.len(), 1);
    results.pop().expect("one result")
}

fn payment_payload(account: &str, name: &str) -> String {
    let tlv = |id: &str, value: &str| format!("{id}{:02}{value}", value.len());
    let mut body = String::new();
    body.push_str(&tlv("00", "01"));
    body.push_str(&tlv("01", "12"));
    body.push_str(&tlv(
        "26",
        &format!("{}{}", tlv("00", "com.example.pay"), tlv("01", account)),
    ));
    body.push_str(&tlv("53", "608"));
    body.push_str(&tlv("58", "PH"));
    body.push_str(&tlv("59", name));
    body.push_str(&tlv("60", "Quezon City"));
    let with_header = format!("{body}6304");
    let mut crc: u16 = 0xFFFF;
    for byte in with_header.as_bytes() {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    format!("{with_header}{crc:04X}")
}

fn wifi_payload(ssid: &str, password: &str) -> String {
    format!("WIFI:T:WPA;S:{ssid};P:{password};H:false;;")
}

#[test]
fn every_short_paper_sign_keeps_a_candidate_in_inbox() {
    let patterns = [
        ("coffee", "KAPE NI JUAN\nCoffee 120.00\nMuffin 85.00\nTotal 205.00\nApril 10 2026"),
        ("sent", "Payment sent\nAmount ₱500.00\nDate Apr 10 2026\nReference No. 778899"),
        ("parking", "PARKING TICKET\nTicket No. 12345\nIn 08:00 Out 10:00\nPaid 60.00"),
        ("warranty", "WARRANTY CARD\nSerial No. ABC123\nValid until 2027-01-01"),
        ("water", "WATER BILL\nAccount No. 001122\nDue Date 2026-04-30\nAmount Due ₱450.00"),
        ("library", "LIBRARY CARD\nBorrower: Invented Person\nDue Date 2026-05-01"),
        ("repair", "REPAIR SLIP\nDeposit 100.00\nBalance 250.00\nDate 2026-04-10"),
        ("hardware", "HARDWARE RECEIPT\nScrews 25.00\nNails 30.00\nPaint 180.00\nBrush 45.00\nTotal 280.00\nCash 500.00\nChange 220.00\nOR No. 12345\nDate of purchase 2026-04-10"),
        ("filipino_receipt", "RESIBO NG KAPE\nKabuuang Halaga 205.00\nPetsa ng Pagbili 2026-04-10"),
        ("filipino_water", "SINGIL SA TUBIG\nNumero ng Account 001122\nTakdang Petsa 2026-04-30\nHalagang Dapat Bayaran 450.00"),
        ("filipino_warranty", "GARANTIYA\nSerial 12345\nValid Hanggang 2027-01-01"),
        ("filipino_repair", "REPAIR SLIP\nDeposito 100.00\nBalanse 250.00"),
        ("filipino_paid", "Bayad na 100.00\nSukli 20.00"),
        ("total", "Total 12.00"),
        ("amount_due", "Amount due 25.00"),
        ("paid", "Paid 50.00"),
        ("change", "Change 10.00"),
        ("balance", "Balance 100.00"),
        ("deposit", "Deposit 50.00"),
        ("receipt", "Receipt"),
        ("invoice", "Invoice"),
        ("or_no", "OR No. 7788"),
        ("bill", "Bill"),
        ("account_no", "Account No. 4455"),
        ("due", "Due 2026-05-01"),
        ("warranty_word", "Warranty"),
        ("serial", "Serial X123"),
        ("valid_until", "Valid until 2027-01-01"),
        ("reference_no", "Reference No. 9911"),
        ("ticket_no", "Ticket No. 2233"),
        ("job_no", "Job No. 4455"),
        ("purchase_date", "Date of purchase 2026-04-10"),
        ("amount_label", "Amount ₱250.00"),
        ("amount_label_en", "Fee 25.00"),
        ("filipino_amount_label", "Halaga 250.00"),
    ];
    let mut items: Vec<(u32, &str)> = Vec::new();
    let payload = "https://example.test/invented-paper-code";
    let mut widths = Vec::new();
    for (index, (name, text)) in patterns.iter().enumerate() {
        let width = 300 + index as u32;
        widths.push((name, width));
        items.push((width, *text));
    }
    let engine = WidthTextEngine::new(&items);
    let (temp, state, _root) = setup(engine.clone());
    for (name, width) in widths {
        let image = paper_with_code(width, payload);
        let result = import_one(&state, &temp, &format!("{name}.png"), &image);
        assert_eq!(result.status, ImportStatus::Imported, "{name}: {result:?}");
        assert!(
            !result.in_qr_codes,
            "{name}: short paper must stay in Inbox: {result:?}"
        );
        assert!(
            result
                .path
                .as_deref()
                .is_some_and(|p| p.starts_with("Inbox/")),
            "{name}: {result:?}"
        );
    }
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
}

#[test]
fn code_card_words_go_to_qr_codes() {
    let wifi = wifi_payload("Sample Home", "Sample Pass 77");
    let payment = payment_payload("INVENTEDACCOUNT-7788", "Ate Joy");
    let contact =
        "BEGIN:VCARD\nVERSION:3.0\nFN:Invented Person\nORG:Invented Shop\nTEL:555-0100\nEND:VCARD";
    let link = "https://example.test/invented-menu";
    let items = [
        (
            320u32,
            "Guest Wi-Fi\nPassword below",
            wifi.as_str(),
            "Wi-Fi",
        ),
        (
            321u32,
            "Pay here,\nall banks and wallets",
            payment.as_str(),
            "Payment",
        ),
        (322u32, "Scan to connect\nInvented Shop", contact, "Contact"),
        (323u32, "Scan for our menu", link, "Link"),
        (324u32, "", link, "Link"),
    ];
    let engine = WidthTextEngine::new(
        &items
            .iter()
            .map(|(width, text, _, _)| (*width, *text))
            .collect::<Vec<_>>(),
    );
    let (temp, state, root) = setup(engine.clone());
    for (width, _text, payload, kind) in items {
        let (code, colors) = qr_colors(payload);
        let module = 4u32;
        let side = (code.width() as u32 + 8) * module;
        let mut page = RgbImage::from_pixel(width, side + 24, Rgb([250, 250, 250]));
        draw_qr(&mut page, payload, module, 12, 12);
        let _ = colors;
        let result = import_one(&state, &temp, &format!("{kind}-{width}.png"), &page);
        assert_eq!(result.status, ImportStatus::Imported, "{kind}: {result:?}");
        assert!(
            result.in_qr_codes,
            "{kind}: code card should go to QR Codes: {result:?}"
        );
        assert!(
            result
                .path
                .as_deref()
                .is_some_and(|path| path.starts_with(&format!("QR Codes/{kind}/"))),
            "{kind}: {result:?}"
        );
        assert!(root.join(result.path.as_deref().unwrap()).is_file());
    }
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls(), items.len(), "each candidate is read once");
}

#[test]
fn unready_or_failed_reader_keeps_a_candidate_in_inbox() {
    let payload = "https://example.test/invented-unready";
    let unavailable = WidthTextEngine::unavailable((350, "Guest Wi-Fi"));
    let (temp, state, _) = setup(unavailable.clone());
    let result = import_one(
        &state,
        &temp,
        "unavailable.png",
        &paper_with_code(350, payload),
    );
    assert!(
        !result.in_qr_codes,
        "reader unavailable means Inbox: {result:?}"
    );
    assert!(result
        .path
        .as_deref()
        .is_some_and(|p| p.starts_with("Inbox/")));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        unavailable.calls(),
        1,
        "an unavailable reading is not called twice"
    );

    let failing = WidthTextEngine::failing((351, "Guest Wi-Fi"));
    let (temp, state, _) = setup(failing.clone());
    let result = import_one(&state, &temp, "failing.png", &paper_with_code(351, payload));
    assert!(
        !result.in_qr_codes,
        "reader failure means Inbox: {result:?}"
    );
    assert!(result
        .path
        .as_deref()
        .is_some_and(|p| p.starts_with("Inbox/")));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(failing.calls(), 1, "a failed reading is not called twice");
}

#[test]
fn slow_reader_decides_inbox_within_three_seconds_and_is_read_once() {
    let payload = wifi_payload("Sample Home", "Sample Pass 77");
    let engine = WidthTextEngine::with_delay((360, "Guest Wi-Fi"), Duration::from_secs(8));
    let (temp, state, _) = setup(engine.clone());
    let source = temp.path().join("source").join("slow.png");
    write_file(&source, &png_bytes(&paper_with_code(360, &payload)));
    let started = Instant::now();
    let mut results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("slow reader import answers");
    let elapsed = started.elapsed();
    // Three seconds, and room for a busy computer; the reader needs eight.
    assert!(
        elapsed < Duration::from_secs(5),
        "the decision must not wait for the slow reader: {elapsed:?}"
    );
    let result = results.pop().expect("one result");
    assert!(!result.in_qr_codes, "slow reader means Inbox: {result:?}");
    assert!(result
        .path
        .as_deref()
        .is_some_and(|p| p.starts_with("Inbox/")));
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "the one reading finishes in the background"
    );
    assert_eq!(
        engine.calls(),
        1,
        "the slow candidate must not be read a second time"
    );
}

#[test]
fn candidate_reading_is_handed_to_the_queue_and_secrets_are_taken_out() {
    let secret = "INVENTED-WIFI-PASSWORD-5533";
    let wifi = wifi_payload("Sample Home", secret);
    let paper_words = "Total 25.00\nThank you";
    let card_words = format!("Guest Wi-Fi\nPassword below\n{secret}\nConnect here");
    let engine = WidthTextEngine::new(&[(370, paper_words), (371, &card_words)]);
    let (temp, state, root) = setup(engine.clone());
    let paper = import_one(
        &state,
        &temp,
        "paper.png",
        &paper_with_code(370, "https://example.test/invented-paper"),
    );
    assert!(!paper.in_qr_codes);
    let card = import_one(&state, &temp, "card.png", &paper_with_code(371, &wifi));
    assert!(card.in_qr_codes, "{card:?}");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        engine.calls(),
        2,
        "each candidate is read once, not once for deciding and again for the queue"
    );
    let paper_id = paper.id.expect("paper id");
    let preview = state.get_preview_text(paper_id).expect("preview");
    assert!(preview.text.contains("Total 25.00"), "{}", preview.text);
    for path in sorted_tree(&root) {
        if path.is_file() {
            let bytes = read_file(&path);
            let text = String::from_utf8_lossy(&bytes);
            assert!(
                !text.contains(secret),
                "secret leaked into {}",
                path.display()
            );
        }
    }
}

fn finder_only_page() -> RgbImage {
    let mut page = RgbImage::from_pixel(360, 360, Rgb([250, 250, 250]));
    let pattern = [
        [1u8, 1, 1, 1, 1, 1, 1],
        [1, 0, 0, 0, 0, 0, 1],
        [1, 0, 1, 1, 1, 0, 1],
        [1, 0, 1, 1, 1, 0, 1],
        [1, 0, 1, 1, 1, 0, 1],
        [1, 0, 0, 0, 0, 0, 1],
        [1, 1, 1, 1, 1, 1, 1],
    ];
    let module = 6u32;
    for (left, top) in [(36u32, 36u32), (278, 36), (36, 278)] {
        for (row, cells) in pattern.iter().enumerate() {
            for (col, dark) in cells.iter().enumerate() {
                if *dark == 0 {
                    continue;
                }
                for dy in 0..module {
                    for dx in 0..module {
                        page.put_pixel(
                            left + col as u32 * module + dx,
                            top + row as u32 * module + dy,
                            Rgb([10, 10, 10]),
                        );
                    }
                }
            }
        }
    }
    page
}

#[test]
fn marks_seen_but_unreadable_clears_saved_words_like_a_secret() {
    let secret = "INVENTED-SETUP-KEY-8826";
    let engine =
        WidthTextEngine::new(&[(360, &format!("Setup key {secret}\nWithheld safe words"))]);
    let (temp, state, _root) = setup(engine);
    let result = import_one(&state, &temp, "marks.png", &finder_only_page());
    let id = result.id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, ligpit_lib::commands::OcrState::NoText);
    assert_eq!(preview.text, "");
    assert!(state.search(secret).expect("search secret").is_empty());
    assert!(state
        .search("Withheld")
        .expect("search withheld")
        .is_empty());
}

#[test]
fn slow_candidate_keeps_adding_progress_moving() {
    let payload = wifi_payload("Sample Home", "Sample Pass 77");
    let engine = WidthTextEngine::with_delay((361, "Guest Wi-Fi"), Duration::from_millis(450));
    let temp = temp_dir("qr-words-progress");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let events: Arc<Mutex<Vec<(Instant, ligpit_lib::commands::ImportProgressPayload)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let sink_events = Arc::clone(&events);
    let sink: ligpit_lib::commands::ImportProgressSink = Arc::new(move |payload| {
        sink_events
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((Instant::now(), payload));
    });
    let state = AppState::new_with_sinks(&app_data, engine, Arc::new(|_| {}), sink);
    state.vault_choose(&root).expect("choose vault");
    let source = temp.path().join("source").join("progress.png");
    write_file(&source, &png_bytes(&paper_with_code(361, &payload)));
    let results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import answers");
    assert!(results[0].in_qr_codes, "{results:?}");
    let captured = events.lock().unwrap_or_else(|p| p.into_inner()).clone();
    assert!(
        captured.len() >= 3,
        "heartbeat progress should keep arriving during the reading: {captured:?}"
    );
    assert!(captured
        .iter()
        .all(|(_, payload)| payload.total == 1 && payload.done <= 1));
    let last = captured.last().expect("last progress");
    assert_eq!(last.1.done, 1);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
}

#[test]
fn plain_link_with_words_it_cannot_place_stays_in_inbox() {
    let link = "https://example.test/invented-link";
    let engine = WidthTextEngine::new(&[
        (380, "Payment sent"),
        (381, "Visit us 2026-04-10"),
        (382, "Scan for our menu"),
    ]);
    let (temp, state, _) = setup(engine);
    for (width, expected_qr) in [(380u32, false), (381, false), (382, true)] {
        let result = import_one(
            &state,
            &temp,
            &format!("link-{width}.png"),
            &paper_with_code(width, link),
        );
        assert_eq!(result.in_qr_codes, expected_qr, "{width}: {result:?}");
        assert_eq!(
            result
                .path
                .as_deref()
                .is_some_and(|p| p.starts_with("QR Codes/")),
            expected_qr,
            "{width}: {result:?}"
        );
    }
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
}

#[test]
fn new_papers_and_money_or_dates_send_every_kind_to_inbox() {
    let payment = payment_payload("INVENTEDACCOUNT-7788", "Ate Joy");
    let wifi = wifi_payload("Sample Home", "Sample Pass 77");
    let contact = "BEGIN:VCARD\nVERSION:3.0\nFN:Invented Person\nTEL:555-0100\nEND:VCARD";
    let link = "https://example.test/invented-link";
    let other = "INVENTED TRACKING 991122";
    let cases = [
        (390u32, "COURIER SLIP\nReceiver: Invented Person\nStreet: 123 Sample St\nCOD PHP 499.00\nWeight 2 kg", other, false),
        (391, "BOARDING PASS\nFrom: MNL\nTo: CEB\nSeat 12A\nGate 4\nBoarding 08:30\n28 Oct 2026", other, false),
        (392, "POWER BILL\nOctober 2026\nP1,250.00\nBayaran bago mag 28 Dis", payment.as_str(), false),
        (393, "Scan to pay\nPHP 499.00", payment.as_str(), false),
        (394, "Scan to pay\n28/12/2026", wifi.as_str(), false),
        (395, "Join our network\nDecember 28, 2026", contact, false),
        (396, "Scan for our menu\n$12.50", link, false),
        (397, "Scan for our menu\n2026-12-28", other, false),
        (398, "Scan for our menu", other, true),
        (399, "Hello there", other, false),
    ];
    let engine = WidthTextEngine::new(
        &cases
            .iter()
            .map(|(width, text, _, _)| (*width, *text))
            .collect::<Vec<_>>(),
    );
    let (temp, state, _) = setup(engine);
    for (width, _text, payload, expected_qr) in cases {
        let result = import_one(
            &state,
            &temp,
            &format!("case-{width}.png"),
            &paper_with_code(width, payload),
        );
        assert_eq!(result.in_qr_codes, expected_qr, "{width}: {result:?}");
        assert_eq!(
            result
                .path
                .as_deref()
                .is_some_and(|path| path.starts_with("QR Codes/")),
            expected_qr,
            "{width}: {result:?}"
        );
    }
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
}

#[test]
fn phone_and_hidden_account_numbers_are_not_paper_signs_for_code_cards() {
    let payment = payment_payload("INVENTEDACCOUNT-7788", "Ate Joy");
    let wifi = wifi_payload("Sample Home", "Sample Pass 77");
    let contact =
        "BEGIN:VCARD\nVERSION:3.0\nFN:Invented Person\nTEL:555-0100\nEND:VCARD".to_string();
    let cases = [
        (
            410u32,
            payment.as_str(),
            "Pay here\nPhone 0917 555 0100\nAccount ending 7788",
            "Payment",
        ),
        (
            411,
            wifi.as_str(),
            "Guest Wi-Fi\nPassword below\nAccount No. ••••7788",
            "Wi-Fi",
        ),
        (
            412,
            contact.as_str(),
            "Scan to connect\nPhone +63 917 555 0100\nAccount ending 1234",
            "Contact",
        ),
    ];
    let engine = WidthTextEngine::new(
        &cases
            .iter()
            .map(|(width, _, text, _)| (*width, *text))
            .collect::<Vec<_>>(),
    );
    let (temp, state, _) = setup(engine);
    for (width, payload, _text, kind) in cases {
        let result = import_one(
            &state,
            &temp,
            &format!("card-{width}.png"),
            &paper_with_code(width, payload),
        );
        assert!(
            result.in_qr_codes,
            "{kind} code card should stay a code: {result:?}"
        );
        assert!(
            result
                .path
                .as_deref()
                .is_some_and(|path| path.starts_with(&format!("QR Codes/{kind}/"))),
            "{kind}: {result:?}"
        );
    }
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
}

#[test]
fn large_double_size_jpeg_code_card_is_read_after_quick_look_sees_only_marks() {
    let payload = "https://example.test/scan-to-pay-invented-card";
    let engine = WidthTextEngine::new(&[(1400, "Scan to pay")]);
    let temp = temp_dir("qr-words-large-jpeg");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine);
    state.vault_choose(&root).expect("choose vault");
    let source = temp.path().join("source").join("scan-to-pay.jpg");
    write_file(
        &source,
        &jpeg_bytes(&large_card_image(1400, 1000, 300, payload), 70),
    );
    // This checks which looks are taken, not how fast an unoptimised build is.
    ligpit_lib::qr_detect::testing::allow_detect_seconds(60);
    ligpit_lib::qr_detect::testing::reset_fallback_looks();
    let results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import answers");
    assert!(
        results[0].in_qr_codes,
        "the full-size look should read this code: {:?}",
        results[0]
    );
    assert!(
        ligpit_lib::qr_detect::testing::full_looks() >= 1,
        "the quick look saw marks, so the full look must have run once"
    );
    assert!(results[0]
        .path
        .as_deref()
        .is_some_and(|path| path.starts_with("QR Codes/")));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
}

#[test]
fn full_check_cleans_words_when_quick_look_missed_a_second_secret_code() {
    let secret = "INVENTED-SECOND-WIFI-PASSWORD-6622";
    let menu = "https://example.test/invented-menu";
    let wifi = wifi_payload("Net", "Pass");
    // At full size both a menu link and a smaller Wi-Fi code fit the page.
    // The turned-down quick look reads only the menu link.
    let mut page = RgbImage::from_pixel(1400, 1000, Rgb([250, 250, 250]));
    let menu_qr = scaled_qr_square(menu, 340);
    let wifi_qr = scaled_qr_square(&wifi, 180);
    for y in 0..menu_qr.height() {
        for x in 0..menu_qr.width() {
            page.put_pixel(50 + x, 80 + y, *menu_qr.get_pixel(x, y));
        }
    }
    for y in 0..wifi_qr.height() {
        for x in 0..wifi_qr.width() {
            page.put_pixel(900 + x, 120 + y, *wifi_qr.get_pixel(x, y));
        }
    }
    let engine = WidthTextEngine::new(&[(
        1400,
        "Scan for our menu\nWi-Fi password INVENTED-SECOND-WIFI-PASSWORD-6622",
    )]);
    let (temp, state, root) = setup(engine.clone());
    let source = temp.path().join("source").join("two-codes.png");
    write_file(&source, &png_bytes(&page));
    let probe = ligpit_lib::qr::probe_picture_classification(&source);
    assert!(
        probe.as_ref().is_some_and(|(_, _, kind)| kind == "link"),
        "the quick look should see only the menu link: {probe:?}"
    );
    let decoded = image::load_from_memory(&png_bytes(&page)).expect("PNG decodes");
    assert!(
        ligpit_lib::qr_detect::detect_codes(&decoded)
            .map(|codes| codes.len())
            .unwrap_or(0)
            >= 2,
        "the full look must find both codes"
    );
    let results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import answers");
    let result = &results[0];
    assert!(result.in_qr_codes, "{result:?}");
    let id = result.id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let preview = state.get_preview_text(id).expect("preview");
    assert!(
        !preview.text.contains(secret),
        "saved words leaked secret: {}",
        preview.text
    );
    assert!(state.search(secret).expect("search").is_empty());
    for path in sorted_tree(&root) {
        if path.is_file() {
            let bytes = read_file(&path);
            assert!(
                !String::from_utf8_lossy(&bytes).contains(secret),
                "secret leaked into {}",
                path.display()
            );
        }
    }
}

#[test]
fn candidate_reading_is_discarded_when_copy_fails() {
    let payload = wifi_payload("Sample Home", "Sample Pass 77");
    let engine = WidthTextEngine::new(&[(430, "Guest Wi-Fi")]);
    let temp = temp_dir("qr-words-discard-copy");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&root).expect("choose vault");
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(&outside).expect("outside folder");
    if make_dir_link(&outside, &root.join("QR Codes")).is_err() {
        return;
    }
    let source = temp.path().join("source").join("copy-fails.png");
    write_file(&source, &png_bytes(&paper_with_code(430, &payload)));
    let raw = source.to_string_lossy().into_owned();
    let first = state
        .import_paths(vec![raw.clone()])
        .expect("first import answers");
    assert_eq!(first[0].status, ImportStatus::NotAdded, "{first:?}");
    assert_eq!(engine.calls(), 1, "first candidate was read once");
    remove_dir_link(&root.join("QR Codes"));
    let second = state
        .import_paths(vec![raw])
        .expect("second import answers");
    assert!(second[0].in_qr_codes, "{second:?}");
    assert_eq!(
        engine.calls(),
        2,
        "a failed copy must not leave its reading in memory"
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
}

#[test]
fn candidate_reading_is_discarded_when_the_paper_never_reaches_the_queue() {
    let payload = wifi_payload("Sample Home", "Sample Pass 77");
    let engine = WidthTextEngine::new(&[(431, "Guest Wi-Fi")]);
    let (temp, state, _) = setup(engine.clone());
    let source = temp.path().join("source").join("index-fails.png");
    write_file(&source, &png_bytes(&paper_with_code(431, &payload)));
    let raw = source.to_string_lossy().into_owned();
    ligpit_lib::commands::testing::fail_next_import_index_insert();
    let first = state
        .import_paths(vec![raw.clone()])
        .expect("first import answers");
    assert_eq!(first[0].status, ImportStatus::Imported);
    assert!(first[0].id.is_none(), "{first:?}");
    assert_eq!(engine.calls(), 1);
    let second = state
        .import_paths(vec![raw])
        .expect("second import answers");
    assert_eq!(second[0].status, ImportStatus::Imported, "{second:?}");
    assert_eq!(
        engine.calls(),
        2,
        "a paper that never reached the queue must not leave its reading in memory"
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
}

#[test]
fn ordinary_photo_without_marks_does_not_take_the_full_look() {
    let temp = temp_dir("qr-words-ordinary-photo");
    let mut image = RgbImage::new(400, 300);
    for y in 0..300u32 {
        for x in 0..400u32 {
            image.put_pixel(
                x,
                y,
                Rgb([
                    ((x * 3 + y * 2) % 256) as u8,
                    (y * 5 % 256) as u8,
                    (x * 7 % 256) as u8,
                ]),
            );
        }
    }
    let source = temp.path().join("ordinary.jpg");
    write_file(&source, &jpeg_bytes(&image, 75));
    ligpit_lib::qr_detect::testing::reset_fallback_looks();
    let candidate = ligpit_lib::qr::probe_picture_classification(&source);
    assert!(
        candidate.is_none(),
        "ordinary photo is not a candidate: {candidate:?}"
    );
    assert_eq!(
        ligpit_lib::qr_detect::testing::full_looks(),
        0,
        "ordinary photos without marks must not take a full-size look"
    );
}

fn rotate_nearest(image: &RgbImage, degrees: f32) -> RgbImage {
    let radians = degrees.to_radians();
    let (sin, cos) = radians.sin_cos();
    let width = image.width() as f32;
    let height = image.height() as f32;
    let cx = width / 2.0;
    let cy = height / 2.0;
    let mut out = RgbImage::from_pixel(image.width(), image.height(), Rgb([250, 250, 250]));
    for y in 0..image.height() {
        for x in 0..image.width() {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let sx = (dx * cos + dy * sin + cx).floor() as i32;
            let sy = (-dx * sin + dy * cos + cy).floor() as i32;
            if sx >= 0 && sy >= 0 && sx < image.width() as i32 && sy < image.height() as i32 {
                out.put_pixel(x, y, *image.get_pixel(sx as u32, sy as u32));
            }
        }
    }
    out
}

#[test]
fn unknown_codes_with_short_names_or_payment_words_file_and_short_papers_stay_in_inbox() {
    let link = "https://example.test/invented-counter-pay";
    let codes: Vec<(u32, &str, String, &str)> = vec![
        (
            300,
            "Pay here",
            "INVENTED:WALLET:1001".to_string(),
            "Unknown",
        ),
        (
            301,
            "Pay dito",
            "INVENTED:WALLET:1002".to_string(),
            "Unknown",
        ),
        (
            302,
            "Magbayad dito",
            "INVENTED:WALLET:1003".to_string(),
            "Unknown",
        ),
        (
            303,
            "Bayad dito",
            "INVENTED:WALLET:1004".to_string(),
            "Unknown",
        ),
        (
            304,
            "Send money",
            "INVENTED:WALLET:1005".to_string(),
            "Unknown",
        ),
        (
            305,
            "Bank transfer",
            "INVENTED:WALLET:1006".to_string(),
            "Unknown",
        ),
        (
            306,
            "Wallet top up",
            "INVENTED:WALLET:1007".to_string(),
            "Unknown",
        ),
        (
            307,
            "Receive payment",
            "INVENTED:WALLET:1008".to_string(),
            "Unknown",
        ),
        (
            308,
            "Merchant QR",
            "INVENTED:WALLET:1009".to_string(),
            "Unknown",
        ),
        (
            309,
            "Tumanggap ng bayad",
            "INVENTED:WALLET:1010".to_string(),
            "Unknown",
        ),
        (
            310,
            "Ate Joy",
            "INVENTED:WALLET:1011".to_string(),
            "Unknown",
        ),
        (
            311,
            "Mang Ben",
            "INVENTED:WALLET:1012".to_string(),
            "Unknown",
        ),
        (
            312,
            "Aling Nena Store",
            "INVENTED:WALLET:1013".to_string(),
            "Unknown",
        ),
        (
            313,
            "Sari-sari Store",
            "INVENTED:WALLET:1014".to_string(),
            "Unknown",
        ),
        (314, "Scan to pay", link.to_string(), "Link"),
        (
            331,
            "Mang Ben\nStore",
            "INVENTED:WALLET:1015".to_string(),
            "Unknown",
        ),
    ];
    let papers: Vec<(u32, &str, String, &str)> = vec![
        (
            315,
            "Claim stub",
            "INVENTED:WALLET:1101".to_string(),
            "Unknown",
        ),
        (
            316,
            "Claim stub 12",
            "INVENTED:WALLET:1102".to_string(),
            "Unknown",
        ),
        (
            317,
            "Parking ticket",
            "INVENTED:WALLET:1103".to_string(),
            "Unknown",
        ),
        (
            318,
            "Parking 30",
            "INVENTED:WALLET:1104".to_string(),
            "Unknown",
        ),
        (
            319,
            "Admit one",
            "INVENTED:WALLET:1105".to_string(),
            "Unknown",
        ),
        (
            320,
            "ID card",
            "INVENTED:WALLET:1106".to_string(),
            "Unknown",
        ),
        (
            321,
            "Warranty card",
            "INVENTED:WALLET:1107".to_string(),
            "Unknown",
        ),
        (
            322,
            "Repair slip",
            "INVENTED:WALLET:1108".to_string(),
            "Unknown",
        ),
        (
            323,
            "Queue slip",
            "INVENTED:WALLET:1109".to_string(),
            "Unknown",
        ),
        (
            324,
            "Pickup stub",
            "INVENTED:WALLET:1110".to_string(),
            "Unknown",
        ),
        (
            325,
            "Name label",
            "INVENTED:WALLET:1111".to_string(),
            "Unknown",
        ),
        (
            326,
            "Locker 15",
            "INVENTED:WALLET:1112".to_string(),
            "Unknown",
        ),
        (
            327,
            "Bayad slip",
            "INVENTED:WALLET:1113".to_string(),
            "Unknown",
        ),
        (
            328,
            "Receipt",
            "INVENTED:WALLET:1114".to_string(),
            "Unknown",
        ),
        (
            329,
            "Hello there",
            "INVENTED:WALLET:1115".to_string(),
            "Unknown",
        ),
        (
            330,
            "Claim stub",
            "https://example.test/invented-paper-stub".to_string(),
            "Link",
        ),
        (
            332,
            "Call 0917 555 0100",
            "https://example.test/invented-phone-sign".to_string(),
            "Link",
        ),
        (
            333,
            "Order 1234567",
            "INVENTED:WALLET:1116".to_string(),
            "Unknown",
        ),
    ];
    let mut items: Vec<(u32, &str)> = Vec::new();
    for (width, text, _, _) in &codes {
        items.push((*width, *text));
    }
    for (width, text, _, _) in &papers {
        items.push((*width, *text));
    }
    let engine = WidthTextEngine::new(&items);
    let (temp, state, _root) = setup(engine);
    let mut failures: Vec<String> = Vec::new();
    for (width, text, payload, kind) in &codes {
        let result = import_one(
            &state,
            &temp,
            &format!("code-{width}.png"),
            &paper_with_code(*width, payload),
        );
        let got = result.in_qr_codes;
        let nl = text.lines().count();
        let lens: Vec<usize> = text.lines().map(|line| line.chars().count()).collect();
        eprintln!(
            "TABLE code width={width} expected=true got={got} lines={nl} lens={lens:?} text={text:?} path={:?}",
            result.path
        );
        if !got
            || !result
                .path
                .as_deref()
                .is_some_and(|path| path.starts_with(&format!("QR Codes/{kind}/")))
        {
            failures.push(format!("code {width} {text:?} -> {result:?}"));
        }
    }
    for (width, text, payload, _kind) in &papers {
        let result = import_one(
            &state,
            &temp,
            &format!("paper-{width}.png"),
            &paper_with_code(*width, payload),
        );
        let got = result.in_qr_codes;
        let nl = text.lines().count();
        let lens: Vec<usize> = text.lines().map(|line| line.chars().count()).collect();
        eprintln!(
            "TABLE paper width={width} expected=false got={got} lines={nl} lens={lens:?} text={text:?} path={:?}",
            result.path
        );
        if got
            || !result
                .path
                .as_deref()
                .is_some_and(|path| path.starts_with("Inbox/"))
        {
            failures.push(format!("paper {width} {text:?} -> {result:?}"));
        }
    }
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "all readings finish"
    );
    assert!(failures.is_empty(), "misclassified examples: {failures:#?}");
}

#[test]
fn valid_payment_counter_sign_large_jpeg_and_tilted_card_go_to_payment_folder() {
    let payment = payment_payload("INVENTED-PAYMENT-ACCT-6501", "Ate Joy");
    let words = "Pay here\nScan to pay";
    let engine = WidthTextEngine::new(&[(1400, words)]);
    let (temp, state, root) = setup(engine);
    let large = large_card_image(1400, 1000, 300, &payment);
    let large_source = temp.path().join("source").join("counter-large.jpg");
    write_file(&large_source, &jpeg_bytes(&large, 70));
    let results = state
        .import_paths(vec![large_source.to_string_lossy().into_owned()])
        .expect("import large payment sign");
    assert_eq!(results.len(), 1);
    let large_result = &results[0];
    eprintln!(
        "PAYMENT large in_qr={} path={:?} status={:?}",
        large_result.in_qr_codes, large_result.path, large_result.status
    );
    assert!(
        large_result.in_qr_codes,
        "large counter sign payment code should file: {large_result:?}"
    );
    assert!(
        large_result
            .path
            .as_deref()
            .is_some_and(|path| path.starts_with("QR Codes/Payment/")),
        "large counter sign path: {:?}",
        large_result.path
    );
    let tilted = rotate_nearest(&large_card_image(1400, 1000, 300, &payment), 8.0);
    let tilted_source = temp.path().join("source").join("counter-tilted.png");
    write_file(&tilted_source, &png_bytes(&tilted));
    let results = state
        .import_paths(vec![tilted_source.to_string_lossy().into_owned()])
        .expect("import tilted payment card");
    assert_eq!(results.len(), 1);
    let tilted_result = &results[0];
    eprintln!(
        "PAYMENT tilted in_qr={} path={:?} status={:?}",
        tilted_result.in_qr_codes, tilted_result.path, tilted_result.status
    );
    assert!(
        tilted_result.in_qr_codes,
        "tilted payment card should file: {tilted_result:?}"
    );
    assert!(
        tilted_result
            .path
            .as_deref()
            .is_some_and(|path| path.starts_with("QR Codes/Payment/")),
        "tilted payment card path: {:?}",
        tilted_result.path
    );
    assert!(root
        .join(large_result.path.as_deref().unwrap_or("missing"))
        .is_file());
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
}

#[test]
fn quick_look_leaves_a_sign_in_code_unknown_and_the_full_check_writes_true() {
    let payment = payment_payload("INVENTEDACCOUNT-QUICKSIGNIN-7788", "Ate Joy");
    let otp =
        "otpauth://totp/InventedIssuer:demo?secret=INVENTEDSIGNINSECRET4422&issuer=InventedIssuer";
    let mut page = RgbImage::from_pixel(1400, 1000, Rgb([250, 250, 250]));
    let pay_qr = scaled_qr_square(&payment, 340);
    let otp_qr = scaled_qr_square(otp, 180);
    for y in 0..pay_qr.height() {
        for x in 0..pay_qr.width() {
            page.put_pixel(50 + x, 80 + y, *pay_qr.get_pixel(x, y));
        }
    }
    for y in 0..otp_qr.height() {
        for x in 0..otp_qr.width() {
            page.put_pixel(900 + x, 120 + y, *otp_qr.get_pixel(x, y));
        }
    }
    let engine = WidthTextEngine::new(&[(1400, "Scan to pay\nAll banks and wallets")]);
    let (temp, state, root) = setup(engine);
    let source = temp.path().join("source").join("quick-signin.png");
    write_file(&source, &png_bytes(&page));
    let probe = ligpit_lib::qr::probe_picture_classification(&source);
    assert!(
        probe.as_ref().is_some_and(|(_, _, kind)| kind == "payment"),
        "the quick look should see only the payment code: {probe:?}"
    );
    let decoded = image::load_from_memory(&png_bytes(&page)).expect("PNG decodes");
    let all = ligpit_lib::qr_detect::detect_codes(&decoded).expect("full look works");
    assert!(all.len() >= 2, "the full look must read both codes");
    assert!(all.iter().any(|code| {
        ligpit_lib::qr::understand(code.payload.expose()).kind == ligpit_lib::qr::QrKind::SignInCode
    }));
    let results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import answers");
    let result = &results[0];
    assert!(result.in_qr_codes, "{result:?}");
    let sha = result.sha256.clone().expect("sha");
    let immediate = ligpit_lib::qr::read_record(&root, &sha)
        .expect("record readable")
        .expect("record present");
    assert_ne!(
        immediate.contains_sign_in_code,
        Some(false),
        "the quick look alone must not save false"
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let after = ligpit_lib::qr::read_record(&root, &sha)
        .expect("record readable")
        .expect("record present");
    assert_eq!(after.contains_sign_in_code, Some(true));
}

#[test]
fn ordinary_payment_code_is_saved_false_only_after_the_full_check() {
    let payment = payment_payload("INVENTEDACCOUNT-ORDINARY-7788", "Ate Joy");
    let engine = WidthTextEngine::new(&[(360, "Scan to pay\nAll banks and wallets")]);
    let (temp, state, root) = setup(engine);
    let source = temp.path().join("source").join("ordinary-payment.png");
    write_file(&source, &png_bytes(&paper_with_code(360, &payment)));
    let results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import answers");
    let result = &results[0];
    assert!(result.in_qr_codes, "{result:?}");
    let sha = result.sha256.clone().expect("sha");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let after = ligpit_lib::qr::read_record(&root, &sha)
        .expect("record readable")
        .expect("record present");
    assert_eq!(after.contains_sign_in_code, Some(false));
}

#[test]
fn unreadable_picture_kept_by_hand_stays_unknown_after_the_full_check() {
    let engine = WidthTextEngine::new(&[(360, "A paper with marks, not words")]);
    let (temp, state, root) = setup(engine);
    let result = import_one(&state, &temp, "marks.png", &finder_only_page());
    assert!(!result.in_qr_codes, "{result:?}");
    let id = result.id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let kept = state.qr_keep(id).expect("keep");
    assert!(kept.path.starts_with("QR Codes/"), "{}", kept.path);
    let sha = kept.sha256.clone();
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let record = ligpit_lib::qr::read_record(&root, &sha)
        .expect("record readable")
        .expect("record present");
    assert_eq!(record.contains_sign_in_code, None);
}

#[test]
fn unreadable_picture_repaired_into_qr_codes_stays_unknown() {
    let (temp, state, root) = setup(WidthTextEngine::new(&[(360, "Nothing readable")]));
    drop(state);
    let rel = "QR Codes/Other/marks.png";
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("folder");
    }
    write_file(&path, &png_bytes(&finder_only_page()));
    let reopened = AppState::new(temp.path().join("app-data"), WidthTextEngine::new(&[]));
    reopened.vault_use_existing(&root).expect("vault reopens");
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
    let record =
        ligpit_lib::qr::read_record(&root, &ligpit_lib::fsops::sha256_file(&path).expect("hash"))
            .expect("record readable")
            .expect("record repaired");
    assert_eq!(record.contains_sign_in_code, None);
}

#[test]
fn labels_typed_between_import_and_the_full_check_are_kept() {
    let payment = payment_payload("INVENTEDACCOUNT-TYPEDLABEL-7788", "Ate Joy");
    let otp =
        "otpauth://totp/InventedIssuer:demo?secret=INVENTEDTYPEDSECRET4422&issuer=InventedIssuer";
    let mut page = RgbImage::from_pixel(1400, 1000, Rgb([250, 250, 250]));
    let pay_qr = scaled_qr_square(&payment, 340);
    let otp_qr = scaled_qr_square(otp, 180);
    for y in 0..pay_qr.height() {
        for x in 0..pay_qr.width() {
            page.put_pixel(50 + x, 80 + y, *pay_qr.get_pixel(x, y));
        }
    }
    for y in 0..otp_qr.height() {
        for x in 0..otp_qr.width() {
            page.put_pixel(900 + x, 120 + y, *otp_qr.get_pixel(x, y));
        }
    }
    let engine = WidthTextEngine::new(&[(1400, "Scan to pay\nAll banks and wallets")]);
    let (temp, state, root) = setup(engine);
    let source = temp.path().join("source").join("typed-labels.png");
    write_file(&source, &png_bytes(&page));
    let results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import answers");
    let result = &results[0];
    assert!(result.in_qr_codes, "{result:?}");
    let sha = result.sha256.clone().expect("sha");
    state
        .qr_set_labels(
            &sha,
            ligpit_lib::qr::QrKind::Payment,
            Some("Typed Name"),
            Some("Typed App"),
        )
        .expect("labels save");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let record = ligpit_lib::qr::read_record(&root, &sha)
        .expect("record readable")
        .expect("record present");
    assert_eq!(record.person_label.as_deref(), Some("Typed Name"));
    assert_eq!(record.app_label.as_deref(), Some("Typed App"));
    assert_eq!(record.kind, ligpit_lib::qr::QrKind::Payment);
    assert_eq!(record.contains_sign_in_code, Some(true));
}

#[test]
fn undo_of_import_works_after_the_full_check_updates_the_record() {
    let payment = payment_payload("INVENTEDACCOUNT-UNDOCHECK-7788", "Ate Joy");
    let otp =
        "otpauth://totp/InventedIssuer:demo?secret=INVENTEDUNDOSECRET4422&issuer=InventedIssuer";
    let mut page = RgbImage::from_pixel(1400, 1000, Rgb([250, 250, 250]));
    let pay_qr = scaled_qr_square(&payment, 340);
    let otp_qr = scaled_qr_square(otp, 180);
    for y in 0..pay_qr.height() {
        for x in 0..pay_qr.width() {
            page.put_pixel(50 + x, 80 + y, *pay_qr.get_pixel(x, y));
        }
    }
    for y in 0..otp_qr.height() {
        for x in 0..otp_qr.width() {
            page.put_pixel(900 + x, 120 + y, *otp_qr.get_pixel(x, y));
        }
    }
    let engine = WidthTextEngine::new(&[(1400, "Scan to pay\nAll banks and wallets")]);
    let (temp, state, root) = setup(engine);
    let source = temp.path().join("source").join("undo-check.png");
    write_file(&source, &png_bytes(&page));
    let results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import answers");
    let result = &results[0];
    assert!(result.in_qr_codes, "{result:?}");
    let id = result.id.expect("id");
    let sha = result.sha256.clone().expect("sha");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let after = ligpit_lib::qr::read_record(&root, &sha)
        .expect("record readable")
        .expect("record present");
    assert_eq!(after.contains_sign_in_code, Some(true));
    let undone = state.undo_import(vec![id]).expect("undo import");
    assert_eq!(undone.removed, vec![id]);
    assert!(undone.stayed.is_empty());
    assert!(!ligpit_lib::qr::record_path(&root, &sha).exists());
}
