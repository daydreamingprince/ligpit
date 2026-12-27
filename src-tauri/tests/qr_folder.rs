//! Integration tests for QR pictures getting their own folder and record.
//! Every code, picture, label and secret below is invented in test code.

mod common;

use common::{
    entry_names, make_dir_link, read_file, remove_dir_link, sorted_tree, temp_dir, write_file,
    WAIT_TIMEOUT,
};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, VaultState};
use ligpit_lib::db;
use ligpit_lib::fsops;
use ligpit_lib::intake::ImportStatus;
use ligpit_lib::money::{self, DocKind as MoneyDocKind, MoneyDirection, MoneyRecord, MoneySource};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::qr::{
    qr_dir, read_record, record_path, understand, write_record, QrKind, QrStoreError,
};
use ligpit_lib::trash::{Trash, TrashError};
use ligpit_lib::vault;
use qrcode::{types::Color, EcLevel, QrCode};
use rusqlite::OptionalExtension;
use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Test helpers
// ---------------------------------------------------------------------------

struct FixedEngine {
    text: String,
}

impl FixedEngine {
    fn new(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: text.to_string(),
        })
    }
}

impl OcrEngine for FixedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        let text = self.text.clone();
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

struct WidthEngine {
    by_width: Vec<(u32, String)>,
}

impl WidthEngine {
    fn new(by_width: &[(u32, &str)]) -> Arc<Self> {
        Arc::new(Self {
            by_width: by_width
                .iter()
                .map(|(width, text)| (*width, text.to_string()))
                .collect(),
        })
    }
}

impl OcrEngine for WidthEngine {
    fn ocr_image(&self, image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        let width = image.width();
        let text = self
            .by_width
            .iter()
            .find(|(w, _)| *w == width)
            .map(|(_, text)| text.clone())
            .unwrap_or_default();
        Ok(OcrOutput {
            text: text.clone(),
            lines: if text.is_empty() {
                Vec::new()
            } else {
                vec![OcrLine {
                    text,
                    bbox: None,
                    confidence: Some(0.9),
                }]
            },
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

struct FakeTrash {
    root: PathBuf,
    watched: Mutex<Vec<PathBuf>>,
    present_at_trash: Mutex<Vec<(PathBuf, bool)>>,
    available: AtomicBool,
    silent: AtomicBool,
}

impl FakeTrash {
    fn new(root: PathBuf) -> Arc<Self> {
        fs::create_dir_all(&root).expect("fake Trash folder");
        Arc::new(Self {
            root,
            watched: Mutex::new(Vec::new()),
            present_at_trash: Mutex::new(Vec::new()),
            available: AtomicBool::new(true),
            silent: AtomicBool::new(false),
        })
    }

    fn watch(&self, path: PathBuf) {
        self.watched
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(path);
    }

    fn was_present_when_trashed(&self, path: &Path) -> bool {
        self.present_at_trash
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|(watched, _)| watched == path)
            .map(|(_, present)| *present)
            .unwrap_or(false)
    }

    fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::SeqCst);
    }

    fn set_silent(&self, silent: bool) {
        self.silent.store(silent, Ordering::SeqCst);
    }

    fn items(&self) -> Vec<PathBuf> {
        let mut items: Vec<PathBuf> = fs::read_dir(&self.root)
            .expect("fake Trash should be readable")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                fs::symlink_metadata(path)
                    .map(|m| m.is_file())
                    .unwrap_or(false)
            })
            .collect();
        items.sort();
        items
    }
}

impl Trash for FakeTrash {
    fn can_trash(&self, _path: &Path) -> bool {
        self.available.load(Ordering::SeqCst)
    }

    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
        if !self.available.load(Ordering::SeqCst) {
            return Err(TrashError::Unavailable);
        }
        {
            let watched = self.watched.lock().unwrap_or_else(|p| p.into_inner());
            let mut present = self
                .present_at_trash
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            for watch in watched.iter() {
                present.push((watch.clone(), watch.exists()));
            }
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
                fs::rename(path, &candidate).map_err(|_| TrashError::Failed)?;
                return Ok((!self.silent.load(Ordering::SeqCst)).then_some(candidate));
            }
            number += 1;
        }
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
        ligpit_lib::qr_detect::testing::allow_detect_seconds(60);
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
        Arc::new(AppState::new_with_trash(
            self.app_data.clone(),
            engine,
            trash,
        ))
    }

    fn ready(&self, engine: Arc<dyn OcrEngine + Send + Sync>) -> Arc<AppState> {
        let state = self.open(engine);
        state.vault_choose(&self.root).expect("vault chosen");
        assert_eq!(state.vault_status().state, VaultState::Ready);
        state
    }

    fn src(&self, name: &str) -> PathBuf {
        self.temp.path().join("source").join(name)
    }

    fn path(&self, rel: &str) -> PathBuf {
        rel.split('/')
            .fold(self.root.clone(), |path, part| path.join(part))
    }
}

fn sha256_file(path: &Path) -> String {
    fsops::sha256_file(path).expect("hash file")
}

fn png_bytes(image: &RgbImage) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image.clone())
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("PNG encodes");
    cursor.into_inner()
}

fn jpeg_bytes(image: &RgbImage, quality: u8) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    let mut encoder = JpegEncoder::new_with_quality(&mut cursor, quality);
    encoder
        .encode_image(&DynamicImage::ImageRgb8(image.clone()))
        .expect("JPEG encodes");
    cursor.into_inner()
}

fn qr_colors(payload: &str) -> (QrCode, Vec<Color>) {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::Q)
        .expect("invented QR encodes");
    let colors = code.to_colors();
    (code, colors)
}

/// Draws a QR code with a four-module quiet zone; `left` and `top` are the
/// top-left of the quiet zone.
fn draw_qr(page: &mut RgbImage, payload: &str, module: u32, left: u32, top: u32) {
    let (code, colors) = qr_colors(payload);
    let modules = code.width() as u32;
    let quiet = 4u32;
    let total = modules + quiet * 2;
    for my in 0..total {
        for mx in 0..total {
            let color =
                if mx < quiet || my < quiet || mx >= modules + quiet || my >= modules + quiet {
                    Rgb([250, 250, 250])
                } else {
                    let x = (mx - quiet) as usize;
                    let y = (my - quiet) as usize;
                    if colors[y * code.width() + x] == Color::Dark {
                        Rgb([10, 10, 10])
                    } else {
                        Rgb([250, 250, 250])
                    }
                };
            for dy in 0..module {
                for dx in 0..module {
                    let px = left + mx * module + dx;
                    let py = top + my * module + dy;
                    if px < page.width() && py < page.height() {
                        page.put_pixel(px, py, color);
                    }
                }
            }
        }
    }
}

fn square_qr_image(payload: &str, module: u32) -> RgbImage {
    let (code, _) = qr_colors(payload);
    let side = (code.width() as u32 + 8) * module;
    let mut page = RgbImage::from_pixel(side, side, Rgb([250, 250, 250]));
    draw_qr(&mut page, payload, module, 0, 0);
    page
}

fn qr_on_page(payload: &str, width: u32, height: u32, module: u32) -> RgbImage {
    let (code, _) = qr_colors(payload);
    let side = (code.width() as u32 + 8) * module;
    let mut page = RgbImage::from_pixel(width, height, Rgb([250, 250, 250]));
    let left = width.saturating_sub(side) / 2;
    let top = height.saturating_sub(side) / 2;
    draw_qr(&mut page, payload, module, left, top);
    page
}

/// Adds an invented, clearly readable mark so the same QR payload can be put
/// in a second picture with different bytes.
fn marked_qr_image(payload: &str, module: u32, mark: u8) -> RgbImage {
    let mut image = square_qr_image(payload, module);
    image.put_pixel(0, 0, Rgb([mark, 10, 10]));
    image.put_pixel(1, 0, Rgb([mark, 20, 20]));
    image
}

fn draw_text_lines(
    page: &mut RgbImage,
    x_start: u32,
    x_end: u32,
    y_start: u32,
    y_end: u32,
    line_height: u32,
    gap: u32,
) {
    let ink = Rgb([25, 25, 25]);
    let mut y = y_start;
    let mut row = 0u32;
    while y + line_height <= y_end {
        let fraction = 55 + ((row * 37) % 40);
        let width = (x_end - x_start) * fraction / 100;
        for py in y..y + line_height {
            for px in x_start..x_start + width {
                if px < page.width() && py < page.height() {
                    page.put_pixel(px, py, ink);
                }
            }
        }
        y += line_height + gap;
        row += 1;
    }
}

fn receipt_with_small_qr(payload: &str) -> RgbImage {
    let mut page = RgbImage::from_pixel(600, 900, Rgb([250, 250, 250]));
    draw_text_lines(&mut page, 60, 540, 40, 660, 6, 10);
    let (code, _) = qr_colors(payload);
    let module = 4u32;
    let side = (code.width() as u32 + 8) * module;
    let left = (600 - side) / 2;
    let top = 700.min(900 - side);
    draw_qr(&mut page, payload, module, left, top);
    page
}

fn receipt_with_large_qr(payload: &str) -> RgbImage {
    let mut page = RgbImage::from_pixel(600, 900, Rgb([250, 250, 250]));
    let (code, _) = qr_colors(payload);
    let module = 9u32;
    let side = (code.width() as u32 + 8) * module;
    let left = (600 - side) / 2;
    let top = 10u32;
    draw_qr(&mut page, payload, module, left, top);
    let text_top = top + side + 30;
    draw_text_lines(&mut page, 50, 550, text_top, 880, 7, 9);
    page
}

fn tlv(id: &str, value: &str) -> String {
    assert_eq!(id.len(), 2);
    assert!(!value.is_empty());
    assert!(value.len() <= 99);
    format!("{id}{:02}{value}", value.len())
}

fn crc16_bytes(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for byte in data {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            if crc & 0x8000 != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn payment_payload(account: &str, name: &str) -> String {
    let mut body = String::new();
    body.push_str(&tlv("00", "01"));
    body.push_str(&tlv("01", "12"));
    body.push_str(&tlv(
        "26",
        &format!("{}{}", tlv("00", "com.example.pay"), tlv("01", account)),
    ));
    body.push_str(&tlv("52", "5999"));
    body.push_str(&tlv("53", "608"));
    body.push_str(&tlv("54", "125.50"));
    body.push_str(&tlv("58", "PH"));
    body.push_str(&tlv("59", name));
    body.push_str(&tlv("60", "Quezon City"));
    let with_header = format!("{body}6304");
    format!("{with_header}{:04X}", crc16_bytes(with_header.as_bytes()))
}

fn wifi_payload(ssid: &str, password: &str) -> String {
    format!("WIFI:T:WPA;S:{ssid};P:{password};H:false;;")
}

fn payment_payload_with_nested_fields(guid: &str, fields: &[(&str, &str)], name: &str) -> String {
    let mut template = tlv("00", guid);
    for (id, value) in fields {
        template.push_str(&tlv(id, value));
    }
    let mut body = String::new();
    body.push_str(&tlv("00", "01"));
    body.push_str(&tlv("01", "12"));
    body.push_str(&tlv("26", &template));
    body.push_str(&tlv("52", "5999"));
    body.push_str(&tlv("53", "608"));
    body.push_str(&tlv("59", name));
    body.push_str(&tlv("60", "Quezon City"));
    let with_header = format!("{body}6304");
    format!("{with_header}{:04X}", crc16_bytes(with_header.as_bytes()))
}

fn import_one(state: &AppState, source: &Path) -> (i64, String, String, bool) {
    let raw = source.to_string_lossy().into_owned();
    let results = state
        .import_paths(vec![raw])
        .expect("import should succeed");
    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(
        result.status,
        ImportStatus::Imported,
        "unexpected import result: {result:?}"
    );
    (
        result.id.expect("imported id"),
        result.path.clone().expect("imported path"),
        result.sha256.clone().expect("imported sha"),
        result.in_qr_codes,
    )
}

fn write_source(path: &Path, bytes: &[u8]) {
    write_file(path, bytes);
}

fn tree_snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut snapshot = BTreeMap::new();
    for path in sorted_tree(root) {
        if path.is_dir() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .expect("under root")
            .to_string_lossy()
            .replace('\\', "/");
        snapshot.insert(rel, read_file(&path));
    }
    snapshot
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn assert_tree_has_no_bytes(root: &Path, secret: &str) {
    for path in sorted_tree(root) {
        if path.is_dir() {
            continue;
        }
        // A save still running in the background may finish between the listing
        // and the read, which takes its short-lived file away.
        let bytes = match fs::read(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(bytes) => bytes,
            Err(_) => read_file(&path),
        };
        assert!(
            !contains_bytes(&bytes, secret.as_bytes()),
            "invented secret {secret:?} leaked into {}",
            path.display()
        );
    }
}

// ---------------------------------------------------------------------------
// Point 1: mainly a code goes to QR Codes; receipts stay ordinary
// ---------------------------------------------------------------------------

#[test]
fn mainly_code_pictures_go_to_qr_codes_and_receipts_stay_ordinary() {
    let env = Env::new("qr-folder-mainly-code");
    let wifi_secret = "INVENTED-WIFI-PASSWORD-5533";
    let wifi_payload = wifi_payload("Sample Home", wifi_secret);
    let wifi_source = env.src("invented-photo.png");
    let wifi_image = square_qr_image(&wifi_payload, 5);
    let wifi_width = wifi_image.width();
    let engine = WidthEngine::new(&[
        (wifi_width, "Guest Wi-Fi\nPassword below"),
        (600, "Coffee 120.00\nTotal 205.00\nApril 10 2026\nReceipt"),
    ]);
    let state = env.ready(engine);
    write_source(&wifi_source, &png_bytes(&wifi_image));

    let small_receipt = env.src("invented-receipt.png");
    write_source(
        &small_receipt,
        &png_bytes(&receipt_with_small_qr(
            "https://example.test/invented-receipt",
        )),
    );
    let large_receipt = env.src("invented-bill.png");
    write_source(
        &large_receipt,
        &png_bytes(&receipt_with_large_qr(&payment_payload(
            "INVENTEDACCOUNT-7788",
            "Ate Joy",
        ))),
    );

    let results = state
        .import_paths(vec![
            wifi_source.to_string_lossy().into_owned(),
            small_receipt.to_string_lossy().into_owned(),
            large_receipt.to_string_lossy().into_owned(),
        ])
        .expect("drop should succeed");
    assert_eq!(results.len(), 3);

    let wifi = &results[0];
    assert_eq!(wifi.status, ImportStatus::Imported);
    assert!(
        wifi.in_qr_codes,
        "QR picture should say it went to QR Codes"
    );
    assert_eq!(
        wifi.path.as_deref(),
        Some("QR Codes/Wi-Fi/Sample-Home_QR.png")
    );
    assert!(wifi.id.is_some());
    let wifi_path = env.path("QR Codes/Wi-Fi/Sample-Home_QR.png");
    assert_eq!(read_file(&wifi_path), read_file(&wifi_source));
    let wifi_sha = wifi.sha256.clone().expect("sha");
    let record = read_record(&env.root, &wifi_sha)
        .expect("record readable")
        .expect("record exists");
    assert_eq!(record.kind, QrKind::Wifi);
    assert_eq!(record.person_label.as_deref(), Some("Sample Home"));
    assert_eq!(
        record.last_known_rel_path,
        "QR Codes/Wi-Fi/Sample-Home_QR.png"
    );
    let record_json = serde_json::to_string(&record).expect("record json");
    assert!(!record_json.contains(wifi_secret));

    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 2, "the two receipts stay in Inbox");
    assert!(inbox.iter().all(|file| !file.path.starts_with("QR Codes/")));
    assert!(state
        .shelf_summary()
        .expect("shelves")
        .iter()
        .all(|s| s.count == 0));

    let small = &results[1];
    assert_eq!(small.status, ImportStatus::Imported);
    assert!(!small.in_qr_codes);
    assert!(small
        .path
        .as_deref()
        .is_some_and(|path| path.starts_with("Inbox/")));
    let large = &results[2];
    assert_eq!(large.status, ImportStatus::Imported);
    assert!(!large.in_qr_codes);
    assert!(large
        .path
        .as_deref()
        .is_some_and(|path| path.starts_with("Inbox/")));

    let small_sha = small.sha256.clone().expect("sha");
    let large_sha = large.sha256.clone().expect("sha");
    assert!(read_record(&env.root, &small_sha).expect("read").is_none());
    assert!(read_record(&env.root, &large_sha).expect("read").is_none());
    assert_eq!(state.qr_list().expect("qr list").len(), 1);

    // A receipt that merely carries a code files into its drawer as before.
    let small_id = small.id.expect("small id");
    let filed = state
        .file_file(
            small_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Receipt".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("receipt files");
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    assert!(filed.file.path.contains("Acme-Hardware"));
    let receipts = state.list_shelf("Receipts").expect("receipts");
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].id, small_id);
    assert!(state
        .shelf_summary()
        .expect("shelves")
        .iter()
        .find(|row| row.shelf == "Receipts")
        .is_some_and(|row| row.count == 1));

    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_tree_has_no_bytes(&env.root, wifi_secret);
    assert_tree_has_no_bytes(&env.root, "INVENTEDACCOUNT-7788");
}

// ---------------------------------------------------------------------------
// Point 2: no secret or full payload is saved anywhere
// ---------------------------------------------------------------------------

#[test]
fn secrets_never_reach_saved_files_after_drop_rebuild_remove_and_undo() {
    let env = Env::new("qr-folder-secrets");
    let wifi_secret = "INVENTED-WIFI-PASSWORD-5533";
    let otp_secret = "INVENTEDOTPSECRET9911";
    let account = "INVENTEDACCOUNT7788";

    let width_wifi = 301u32;
    let width_signin = 303u32;
    let width_payment = 305u32;
    let engine = WidthEngine::new(&[
        (width_wifi, "Network password INVENTED-WIFI-PASSWORD-5533"),
        (width_signin, "Sign-in secret INVENTEDOTPSECRET9911"),
        (width_payment, "Payment card words"),
    ]);
    let state = env.ready(engine);

    let wifi_source = env.src("wifi-source.png");
    write_source(
        &wifi_source,
        &png_bytes(&qr_on_page(
            &wifi_payload("Secret Net", wifi_secret),
            width_wifi,
            360,
            4,
        )),
    );
    let signin_source = env.src("INVENTEDOTPSECRET9911-photo.png");
    write_source(
        &signin_source,
        &png_bytes(&qr_on_page(
            &format!(
                "otpauth://totp/InventedIssuer:demo-person?secret={otp_secret}&issuer=InventedIssuer"
            ),
            width_signin,
            360,
            4,
        )),
    );
    let payment_source = env.src("payment-source.png");
    write_source(
        &payment_source,
        &png_bytes(&qr_on_page(
            &payment_payload(account, "Ate Joy"),
            width_payment,
            360,
            4,
        )),
    );

    let results = state
        .import_paths(vec![
            wifi_source.to_string_lossy().into_owned(),
            signin_source.to_string_lossy().into_owned(),
            payment_source.to_string_lossy().into_owned(),
        ])
        .expect("drop should succeed");
    assert_eq!(results.len(), 3);
    for result in &results {
        assert_eq!(result.status, ImportStatus::Imported, "{result:?}");
        assert!(result.in_qr_codes, "{result:?}");
        assert!(result
            .path
            .as_deref()
            .is_some_and(|p| p.starts_with("QR Codes/")));
    }
    let signin_id = results[1].id.expect("sign-in id");
    let signin_sha = results[1].sha256.clone().expect("sign-in sha");

    // A source name is the user's own file name, so it is returned as typed;
    // saved file names, records and the index stay free of secrets.
    assert_eq!(results[1].source_name, "INVENTEDOTPSECRET9911-photo.png");
    for secret in [wifi_secret, otp_secret, account] {
        assert_tree_has_no_bytes(&env.root, secret);
        assert_tree_has_no_bytes(&env.app_data, secret);
    }
    for result in &results {
        let path = result.path.as_deref().unwrap_or_default();
        assert!(!path.contains(otp_secret));
        assert!(!path.contains(wifi_secret));
        assert!(!path.contains(account));
    }
    assert!(!env
        .path("QR Codes/Login code")
        .read_dir()
        .unwrap()
        .any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(otp_secret)));

    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    for secret in [wifi_secret, otp_secret, account] {
        assert_tree_has_no_bytes(&env.root, secret);
        assert_tree_has_no_bytes(&env.app_data, secret);
    }
    let listed = state.qr_list().expect("qr list");
    let list_debug = format!("{listed:?}");
    let list_json = serde_json::to_string(&listed).expect("qr list JSON");
    for secret in [wifi_secret, otp_secret, account] {
        assert!(!list_debug.contains(secret), "qr list leaked {secret}");
        assert!(!list_json.contains(secret), "qr list JSON leaked {secret}");
    }
    for result in &results {
        let opened = state
            .qr_open(result.sha256.as_deref().expect("sha"))
            .expect("open code");
        let open_json = serde_json::to_string(&opened).expect("opened JSON");
        for secret in [wifi_secret, otp_secret, account] {
            assert!(!open_json.contains(secret), "qr open JSON leaked {secret}");
        }
    }

    // Rebuild from the folder.
    state.rebuild_index().expect("rebuild");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    for secret in [wifi_secret, otp_secret, account] {
        assert_tree_has_no_bytes(&env.root, secret);
        assert_tree_has_no_bytes(&env.app_data, secret);
    }
    let records = state.qr_list().expect("qr list after rebuild");
    let signin_record = records
        .iter()
        .find(|record| record.sha256 == signin_sha)
        .expect("sign-in record after rebuild");
    assert_eq!(signin_record.kind, QrKind::SignInCode);

    // Basket removal and its Undo.
    state
        .remove_file(signin_id)
        .expect("remove sign-in picture");
    for secret in [wifi_secret, otp_secret, account] {
        assert_tree_has_no_bytes(&env.root, secret);
        assert_tree_has_no_bytes(&env.app_data, secret);
    }
    state
        .restore_removed(signin_id)
        .expect("restore sign-in picture");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    for secret in [wifi_secret, otp_secret, account] {
        assert_tree_has_no_bytes(&env.root, secret);
        assert_tree_has_no_bytes(&env.app_data, secret);
    }
}

#[test]
fn decoded_payment_amount_never_enters_search_or_app_data() {
    let env = Env::new("qr-folder-payment-amount-search");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let amount = "125.50";
    let payload = payment_payload("INVENTEDACCOUNT-AMOUNT-7788", "Ate Joy");
    assert!(payload.contains(amount));
    let source = env.src("payment.png");
    write_source(&source, &png_bytes(&square_qr_image(&payload, 5)));
    let (_id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    state.rebuild_index().expect("rebuild");

    let found = state.search(amount).expect("search amount");
    assert!(
        found.results.iter().all(|hit| hit.path != rel),
        "decoded QR amount must not make the picture findable: {found:?}"
    );
    assert_tree_has_no_bytes(&env.app_data, amount);

    let safe = state.search("Ate Joy").expect("search safe label");
    assert!(
        safe.results.iter().any(|hit| hit.path == rel),
        "safe label must stay searchable: {safe:?}"
    );
    let _ = sha;
}

#[test]
fn opening_a_folder_with_an_older_index_removes_a_leaked_qr_amount() {
    let env = Env::new("qr-folder-payment-amount-old-index");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let amount = "125.50";
    let payload = payment_payload("INVENTEDACCOUNT-AMOUNT-9901", "Ate Joy");
    let source = env.src("payment.png");
    write_source(&source, &png_bytes(&square_qr_image(&payload, 5)));
    let (id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    state.rebuild_index().expect("rebuild");
    drop(state);

    // Simulate an index written by an older build that put the decoded amount
    // into the QR search stamp and FTS row.
    let db_path = env.app_data.join("index.sqlite3");
    let conn = rusqlite::Connection::open(&db_path).expect("open index");
    let changed_fts = conn
        .execute(
            "UPDATE files_fts SET name = name || ?1 WHERE rowid = ?2",
            rusqlite::params![format!(" {amount}"), id],
        )
        .expect("inject old search name");
    assert_eq!(changed_fts, 1);
    let changed_stamp = conn
        .execute(
            "UPDATE qr_record_stamps SET search_text = search_text || ?1 WHERE sha256 = ?2",
            rusqlite::params![format!(" PHP {amount}"), sha],
        )
        .expect("inject old stamp");
    assert_eq!(changed_stamp, 1);
    conn.execute("DROP TABLE qr_search_marks_2", [])
        .expect("drop clean search marks written by this build");
    drop(conn);

    let reopened = env.open(FixedEngine::new("SCAN FOR MENU"));
    assert_eq!(reopened.vault_status().state, VaultState::Ready);
    let found = reopened
        .search(amount)
        .expect("search amount after reopening older index");
    assert!(
        found.results.iter().all(|hit| hit.path != rel),
        "an older index's leaked amount must be removed on open: {found:?}"
    );
    let safe = reopened.search("Ate Joy").expect("safe label after reopen");
    assert!(
        safe.results.iter().any(|hit| hit.path == rel),
        "safe label must stay searchable after cleaning the older index: {safe:?}"
    );
    drop(reopened);

    let conn = rusqlite::Connection::open(&db_path).expect("open index after clean");
    let stamp: String = conn
        .query_row(
            "SELECT search_text FROM qr_record_stamps WHERE sha256 = ?1",
            [&sha],
            |row| row.get(0),
        )
        .expect("stamp");
    assert!(
        !stamp.contains(amount),
        "older QR stamp must not keep the amount: {stamp}"
    );
    let fts_name: String = conn
        .query_row("SELECT name FROM files_fts WHERE rowid = ?1", [id], |row| {
            row.get(0)
        })
        .expect("fts name");
    assert!(
        !fts_name.contains(amount),
        "older search words must not keep the amount: {fts_name}"
    );
    drop(conn);
    assert_tree_has_no_bytes(&env.app_data, amount);
}

#[test]
fn an_old_build_stamp_for_a_changed_record_is_cleaned_on_open() {
    let env = Env::new("qr-folder-old-stamp-after-clean");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let amount = "125.50";
    let payload = payment_payload("INVENTEDACCOUNT-AMOUNT-4402", "Ate Joy");
    let source = env.src("payment.png");
    write_source(&source, &png_bytes(&square_qr_image(&payload, 5)));
    let (id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    state.rebuild_index().expect("rebuild");
    drop(state);

    // This build wrote a clean stamp and mark for the record. Now the record
    // changes while an older build is running; that older build saves its own
    // fingerprint and leaked words in the index before this build opens again.
    let mut record = read_record(&env.root, &sha)
        .expect("old record reads")
        .expect("old record exists");
    record.person_label = Some("Ate Joy New".to_string());
    ligpit_lib::qr::write_record(&env.root, &record).expect("rewrite record");
    let record_path = record_path(&env.root, &sha);
    let meta = fs::symlink_metadata(&record_path).expect("record metadata");
    let modified = meta
        .modified()
        .expect("record modified")
        .duration_since(std::time::UNIX_EPOCH)
        .expect("record time");
    let mtime_ns = modified.as_nanos().min(i64::MAX as u128) as i64;
    let size = meta.len() as i64;

    let db_path = env.app_data.join("index.sqlite3");
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open index");
        let changed_stamp = conn
            .execute(
                "UPDATE qr_record_stamps SET mtime_ns = ?1, size = ?2, search_text = ?3 WHERE sha256 = ?4",
                rusqlite::params![
                    mtime_ns,
                    size,
                    format!("Ate Joy New PHP {amount}"),
                    sha
                ],
            )
            .expect("inject old stamp");
        assert_eq!(changed_stamp, 1);
        let changed_fts = conn
            .execute(
                "UPDATE files_fts SET name = name || ?1 WHERE rowid = ?2",
                rusqlite::params![format!(" PHP {amount}"), id],
            )
            .expect("inject old name");
        assert_eq!(changed_fts, 1);
    }

    let reopened = env.open(FixedEngine::new("SCAN FOR MENU"));
    assert_eq!(reopened.vault_status().state, VaultState::Ready);
    let found = reopened.search(amount).expect("search amount");
    assert!(
        found.results.iter().all(|hit| hit.path != rel),
        "an old build's leaked amount must be removed: {found:?}"
    );
    let safe = reopened.search("Ate Joy New").expect("search label");
    assert!(
        safe.results.iter().any(|hit| hit.path == rel),
        "the changed label must stay searchable: {safe:?}"
    );
    drop(reopened);

    let conn = rusqlite::Connection::open(&db_path).expect("open index after clean");
    let stamp: String = conn
        .query_row(
            "SELECT search_text FROM qr_record_stamps WHERE sha256 = ?1",
            [&sha],
            |row| row.get(0),
        )
        .expect("stamp");
    assert!(
        !stamp.contains(amount),
        "old stamp kept the amount: {stamp}"
    );
    let fts_name: String = conn
        .query_row("SELECT name FROM files_fts WHERE rowid = ?1", [id], |row| {
            row.get(0)
        })
        .expect("fts name");
    assert!(
        !fts_name.contains(amount),
        "old search name kept the amount: {fts_name}"
    );
    drop(conn);
    assert_tree_has_no_bytes(&env.app_data, amount);
}

// ---------------------------------------------------------------------------
// Point 3: scan, rebuild, counts, and pictures placed by hand
// ---------------------------------------------------------------------------

#[test]
fn scan_and_rebuild_return_the_same_codes_and_never_move_hand_placed_pictures() {
    let env = Env::new("qr-folder-scan-rebuild");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));

    let wifi_payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let source = env.src("photo.png");
    write_source(&source, &png_bytes(&square_qr_image(&wifi_payload, 5)));
    let (id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert_eq!(rel, "QR Codes/Wi-Fi/Sample-Home_QR.png");
    assert!(id > 0);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    assert!(state.list_inbox().expect("inbox").is_empty());
    assert!(state.recent_filings(20).expect("recent").is_empty());
    for shelf in [
        "Receipts",
        "Bills",
        "Warranties",
        "IDs",
        "Medical",
        "Important",
    ] {
        assert!(state.list_shelf(shelf).expect("shelf").is_empty());
        assert_eq!(
            state
                .shelf_summary()
                .expect("summary")
                .into_iter()
                .find(|row| row.shelf == shelf)
                .expect("shelf summary row")
                .count,
            0
        );
    }

    let before = state.qr_list().expect("qr list before rebuild");
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].sha256, sha);
    assert_eq!(before[0].last_known_rel_path, rel);

    let report = state.rebuild_index().expect("rebuild");
    assert_eq!(report.files_indexed, 1, "QR picture is indexed");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let after = state.qr_list().expect("qr list after rebuild");
    assert_eq!(after, before);
    assert!(state.list_inbox().expect("inbox after").is_empty());
    assert!(state
        .shelf_summary()
        .expect("shelves after")
        .iter()
        .all(|row| row.count == 0));

    // A picture placed in QR Codes by hand is listed and stays where it is.
    let hand_payload = payment_payload("INVENTEDACCOUNT-HAND", "Ate Joy");
    let hand_image = square_qr_image(&hand_payload, 5);
    let hand_bytes = png_bytes(&hand_image);
    let hand_rel = "QR Codes/Payment/Hand Placed.png";
    let hand_path = env.path(hand_rel);
    if let Some(parent) = hand_path.parent() {
        fs::create_dir_all(parent).expect("payment folder");
    }
    write_source(&hand_path, &hand_bytes);
    let hand_sha = sha256_file(&hand_path);

    state.rebuild_index().expect("rebuild with hand picture");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(hand_path.is_file(), "hand-placed picture is never moved");
    assert_eq!(read_file(&hand_path), hand_bytes);
    assert_eq!(state.qr_list().expect("qr list with hand picture").len(), 2);
    let hand_record = read_record(&env.root, &hand_sha)
        .expect("hand record readable")
        .expect("hand record exists");
    assert_eq!(hand_record.last_known_rel_path, hand_rel);
    assert_eq!(hand_record.kind, QrKind::Payment);
    assert_eq!(hand_record.person_label.as_deref(), Some("Ate Joy"));
    let qr_files: Vec<PathBuf> = sorted_tree(&env.root.join("QR Codes"))
        .into_iter()
        .filter(|path| path.is_file())
        .collect();
    assert_eq!(qr_files.len(), 2, "no picture was moved or doubled");
}

// ---------------------------------------------------------------------------
// Point 4: collisions, links and newer records
// ---------------------------------------------------------------------------

#[test]
fn taken_qr_names_are_numbered_and_newer_records_are_left_as_they_are() {
    let env = Env::new("qr-folder-collision-newer");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");

    let first_source = env.src("first.png");
    let first_bytes = png_bytes(&marked_qr_image(&payload, 5, 30));
    write_source(&first_source, &first_bytes);
    let (first_id, first_rel, _first_sha, first_qr) = import_one(&state, &first_source);
    assert!(first_qr);
    assert_eq!(first_rel, "QR Codes/Wi-Fi/Sample-Home_QR.png");

    let second_source = env.src("second.png");
    let second_bytes = png_bytes(&marked_qr_image(&payload, 5, 90));
    write_source(&second_source, &second_bytes);
    let (second_id, second_rel, second_sha, second_qr) = import_one(&state, &second_source);
    assert!(second_qr);
    assert_eq!(second_rel, "QR Codes/Wi-Fi/Sample-Home_QR (2).png");
    assert_ne!(first_id, second_id);
    assert_eq!(
        read_file(&env.path(&first_rel)),
        first_bytes,
        "the first file is never overwritten"
    );
    assert_eq!(read_file(&env.path(&second_rel)), second_bytes);

    // A record written by a newer Ligpit is left byte for byte.
    let newer_payload = wifi_payload("Newer Net", "INVENTED-NEWER-PASSWORD");
    let newer_source = env.src("newer.png");
    let newer_bytes = png_bytes(&square_qr_image(&newer_payload, 5));
    write_source(&newer_source, &newer_bytes);
    let newer_sha = sha256_file(&newer_source);
    fs::create_dir_all(qr_dir(&env.root)).expect("qr record folder");
    let newer_record_bytes =
        format!("{{\n  \"version\": 99,\n  \"sha256\": \"{newer_sha}\",\n  \"newer\": true\n}}\n")
            .into_bytes();
    let newer_record_path = record_path(&env.root, &newer_sha);
    fs::write(&newer_record_path, &newer_record_bytes).expect("newer record");

    let (newer_id, newer_rel, _, newer_qr) = import_one(&state, &newer_source);
    assert!(newer_id > 0);
    assert!(newer_qr);
    assert_eq!(newer_rel, "QR Codes/Wi-Fi/Newer-Net_QR.png");
    assert_eq!(
        read_file(&newer_record_path),
        newer_record_bytes,
        "newer record stays byte for byte"
    );
    assert!(matches!(
        read_record(&env.root, &newer_sha),
        Err(QrStoreError::UnsupportedVersion { .. })
    ));
    let listed = state.qr_list().expect("qr list");
    assert!(listed.iter().all(|record| record.sha256 != newer_sha));
    assert_eq!(listed.len(), 2);
    let _ = second_sha;
    assert_eq!(read_file(&newer_source), newer_bytes);
}

#[test]
fn links_in_place_of_qr_folders_are_refused() {
    let env = Env::new("qr-folder-links");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = payment_payload("INVENTEDACCOUNT-7788", "Ate Joy");
    let source_bytes = png_bytes(&square_qr_image(&payload, 5));

    // A link in place of the root QR Codes folder.
    let outside = env.temp.path().join("outside-root");
    fs::create_dir_all(&outside).expect("outside folder");
    let qr_root = env.path("QR Codes");
    let source = env.src("root-link.png");
    write_source(&source, &source_bytes);
    if make_dir_link(&outside, &qr_root).is_ok() {
        let results = state
            .import_paths(vec![source.to_string_lossy().into_owned()])
            .expect("drop returns results");
        assert_eq!(results[0].status, ImportStatus::NotAdded, "{results:?}");
        assert!(!results[0].in_qr_codes);
        assert_eq!(entry_names(&outside), Vec::<String>::new());
        assert_eq!(read_file(&source), source_bytes);
        assert!(entry_names(&env.root.join("Inbox")).is_empty());
        assert!(state.qr_list().expect("qr list").is_empty());
        remove_dir_link(&qr_root);
    }

    // A link in place of a kind folder.
    fs::create_dir_all(&qr_root).expect("qr root");
    let outside_kind = env.temp.path().join("outside-kind");
    fs::create_dir_all(&outside_kind).expect("outside kind folder");
    let payment_dir = qr_root.join("Payment");
    if make_dir_link(&outside_kind, &payment_dir).is_ok() {
        let source2 = env.src("kind-link.png");
        write_source(&source2, &source_bytes);
        let results = state
            .import_paths(vec![source2.to_string_lossy().into_owned()])
            .expect("drop returns results");
        assert_eq!(results[0].status, ImportStatus::NotAdded, "{results:?}");
        assert_eq!(entry_names(&outside_kind), Vec::<String>::new());
        assert_eq!(read_file(&source2), source_bytes);
        assert!(entry_names(&env.root.join("Inbox")).is_empty());
        assert!(state.qr_list().expect("qr list").is_empty());
    }
}

// ---------------------------------------------------------------------------
// Point 5: one Undo for the whole drop
// ---------------------------------------------------------------------------

#[test]
fn one_undo_returns_the_whole_drop_and_removes_created_folders_only() {
    let env = Env::new("qr-folder-undo");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let photo_source = env.src("ordinary-photo.png");
    let photo_bytes = png_bytes(&RgbImage::from_fn(24, 24, |x, y| {
        Rgb([(x * 7) as u8, (y * 11) as u8, 80])
    }));
    write_source(&photo_source, &photo_bytes);
    let link_payload = "https://example.test/invented-only";
    let link_source = env.src("link.png");
    let link_bytes = png_bytes(&square_qr_image(link_payload, 5));
    write_source(&link_source, &link_bytes);
    let wifi_source = env.src("wifi.png");
    let wifi_payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let wifi_bytes = png_bytes(&square_qr_image(&wifi_payload, 5));
    write_source(&wifi_source, &wifi_bytes);

    let results = state
        .import_paths(vec![
            photo_source.to_string_lossy().into_owned(),
            link_source.to_string_lossy().into_owned(),
            wifi_source.to_string_lossy().into_owned(),
        ])
        .expect("drop");
    assert_eq!(results.len(), 3);
    assert!(!results[0].in_qr_codes);
    assert!(results[1].in_qr_codes);
    assert!(results[2].in_qr_codes);
    let ids: Vec<i64> = results.iter().map(|r| r.id.expect("id")).collect();
    let qr_folders_before: Vec<String> = entry_names(&env.root.join("QR Codes"));
    assert!(!qr_folders_before.is_empty());
    assert!(env.path("QR Codes/Link").is_dir());
    assert!(env.path("QR Codes/Wi-Fi").is_dir());
    assert!(env.path("QR Codes/Link/QR.png").is_file());
    assert!(env.path("QR Codes/Wi-Fi/Sample-Home_QR.png").is_file());
    assert!(env.path("Inbox/ordinary-photo.png").is_file());

    let undo = state.undo_import(ids.clone()).expect("undo whole drop");
    assert!(undo.stayed.is_empty(), "unexpected stayed: {undo:?}");
    assert_eq!(undo.removed.len(), 3);
    assert!(undo.message.is_none());
    for id in &ids {
        assert!(undo.removed.contains(id));
    }
    assert!(entry_names(&env.root.join("Inbox")).is_empty());
    assert!(state.list_inbox().expect("inbox").is_empty());
    assert!(state.qr_list().expect("qr list").is_empty());
    assert!(
        !env.path("QR Codes").exists(),
        "folder made by the drop goes"
    );
    assert!(
        !qr_dir(&env.root).exists(),
        "record folder made by the drop goes"
    );
    assert_eq!(read_file(&photo_source), photo_bytes);
    assert_eq!(read_file(&link_source), link_bytes);
    assert_eq!(read_file(&wifi_source), wifi_bytes);

    // A folder that was already there is kept.
    let payment_dir = env.path("QR Codes/Payment");
    fs::create_dir_all(&payment_dir).expect("pre-existing payment folder");
    write_file(&payment_dir.join("Keep.txt"), b"keep me");
    let payment_source = env.src("payment.png");
    let payment_bytes = png_bytes(&square_qr_image(
        &payment_payload("INVENTEDACCOUNT-7788", "Ate Joy"),
        5,
    ));
    write_source(&payment_source, &payment_bytes);
    let (payment_id, payment_rel, _, payment_qr) = import_one(&state, &payment_source);
    assert!(payment_qr);
    assert_eq!(payment_rel, "QR Codes/Payment/Ate-Joy_QR.png");
    let undo = state
        .undo_import(vec![payment_id])
        .expect("undo payment drop");
    assert!(undo.stayed.is_empty());
    assert_eq!(undo.removed, vec![payment_id]);
    assert!(env.path("QR Codes/Payment").is_dir());
    assert_eq!(read_file(&payment_dir.join("Keep.txt")), b"keep me");
    assert!(!env.path(&payment_rel).exists());
    assert_eq!(read_file(&payment_source), payment_bytes);
}

#[test]
fn changed_copy_stays_and_undo_says_so() {
    let env = Env::new("qr-folder-undo-changed");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let link_source = env.src("link.png");
    let link_bytes = png_bytes(&square_qr_image("https://example.test/invented-only", 5));
    write_source(&link_source, &link_bytes);
    let wifi_source = env.src("wifi.png");
    let wifi_bytes = png_bytes(&square_qr_image(
        &wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533"),
        5,
    ));
    write_source(&wifi_source, &wifi_bytes);

    let results = state
        .import_paths(vec![
            link_source.to_string_lossy().into_owned(),
            wifi_source.to_string_lossy().into_owned(),
        ])
        .expect("drop");
    let link_id = results[0].id.expect("link id");
    let wifi_id = results[1].id.expect("wifi id");
    let link_rel = results[0].path.clone().expect("link path");
    let wifi_rel = results[1].path.clone().expect("wifi path");
    let link_sha = results[0].sha256.clone().expect("link sha");

    let link_path = env.path(&link_rel);
    let mut changed = read_file(&link_path);
    changed.extend_from_slice(b"changed after drop\n");
    fs::write(&link_path, &changed).expect("change copy");

    let undo = state
        .undo_import(vec![link_id, wifi_id])
        .expect("undo with changed copy");
    assert_eq!(undo.stayed, vec![link_id]);
    assert_eq!(undo.removed, vec![wifi_id]);
    let message = undo.message.expect("undo explains what stayed");
    assert!(
        message.contains("changed") && message.contains("stays"),
        "plain message should say the copy changed and stays: {message}"
    );
    assert_eq!(read_file(&link_path), changed, "changed copy stays");
    assert!(
        record_path(&env.root, &link_sha).is_file(),
        "its record stays"
    );
    assert!(!env.path(&wifi_rel).exists(), "unchanged copy goes");
    assert!(
        !env.path("QR Codes/Wi-Fi").exists(),
        "empty created folder goes"
    );
    assert_eq!(read_file(&link_source), link_bytes);
    assert_eq!(read_file(&wifi_source), wifi_bytes);
    let listed = state.qr_list().expect("qr list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].sha256, link_sha);
}

// ---------------------------------------------------------------------------
// Point 6: qr_list returns present records with the wire fields
// ---------------------------------------------------------------------------

#[test]
fn qr_list_returns_only_records_whose_picture_is_present_with_safe_fields() {
    let env = Env::new("qr-folder-list");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let wifi_source = env.src("wifi.png");
    let wifi_sha_payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    write_source(
        &wifi_source,
        &png_bytes(&square_qr_image(&wifi_sha_payload, 5)),
    );
    let link_source = env.src("link.png");
    write_source(
        &link_source,
        &png_bytes(&square_qr_image("https://example.test/invented-only", 5)),
    );
    let results = state
        .import_paths(vec![
            wifi_source.to_string_lossy().into_owned(),
            link_source.to_string_lossy().into_owned(),
        ])
        .expect("drop");
    let wifi_path = results[0].path.clone().expect("wifi path");
    let link_path = results[1].path.clone().expect("link path");
    let wifi_sha = results[0].sha256.clone().expect("wifi sha");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    let all = state.qr_list().expect("qr list");
    assert_eq!(all.len(), 2);
    let json = serde_json::to_value(&all[0]).expect("record json");
    let object = json.as_object().expect("record object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "app_label",
            "contains_sign_in_code",
            "kind",
            "last_known_rel_path",
            "marks",
            "masked_details",
            "person_label",
            "sha256",
            "version"
        ]
    );
    let marks = object["marks"].as_object().expect("marks object");
    let mut mark_keys: Vec<&str> = marks.keys().map(String::as_str).collect();
    mark_keys.sort_unstable();
    assert_eq!(
        mark_keys,
        vec!["expiry", "fixed_amount", "looks_single_use"]
    );
    assert_eq!(all[0].version, 1);
    assert_eq!(all[0].kind, QrKind::Link);

    // Remove one picture behind the app's back: qr_list only lists the present one.
    fs::remove_file(env.path(&link_path)).expect("delete link picture");
    let listed = state.qr_list().expect("qr list after delete");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].sha256, wifi_sha);
    assert_eq!(listed[0].last_known_rel_path, wifi_path);
}

// ---------------------------------------------------------------------------
// Point 7: old folders open unchanged and keep schema version 3
// ---------------------------------------------------------------------------

#[test]
fn old_folder_opens_unchanged_without_qr_folders_or_schema_bump() {
    let env = Env::new("qr-folder-old-folder");
    let state = env.ready(FixedEngine::new("OLD PAPER WORDS 4321"));

    let old_source = env.src("old-photo.png");
    let old_bytes = png_bytes(&RgbImage::from_fn(24, 24, |x, y| {
        Rgb([(x * 9) as u8, (y * 13) as u8, 40])
    }));
    write_source(&old_source, &old_bytes);
    let (old_id, old_rel, _, old_qr) = import_one(&state, &old_source);
    assert!(!old_qr);
    assert!(old_rel.starts_with("Inbox/"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let filed = state
        .file_file(
            old_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Old Shop".to_string()),
                item: Some("Old Paper".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("old paper files");
    let filed_path = filed.file.path.clone();
    assert!(filed_path.starts_with("Receipts/2026/"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(!env.path("QR Codes").exists());
    assert!(!qr_dir(&env.root).exists());
    let before = tree_snapshot(&env.root);

    // Close the first state before reopening, as the app does when it starts again.
    drop(state);
    // Reopen the same old folder with a fresh state; nothing moves or appears.
    let reopened = env.open(FixedEngine::new("OLD PAPER WORDS 4321"));
    reopened
        .vault_use_existing(&env.root)
        .expect("old vault opens");
    assert_eq!(reopened.vault_status().state, VaultState::Ready);
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(tree_snapshot(&env.root), before);
    assert!(!env.path("QR Codes").exists());
    assert!(!qr_dir(&env.root).exists());
    assert!(reopened.qr_list().expect("qr list").is_empty());
    let receipts = reopened.list_shelf("Receipts").expect("receipts");
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].path, filed_path);
    assert!(reopened.vault_status().recovery.is_empty());
    assert_eq!(db::SCHEMA_VERSION, 3);
    let conn = rusqlite::Connection::open(db::index_path(&env.app_data))
        .expect("open index to read schema version");
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("read schema version");
    assert_eq!(version, 3);
    let scan = vault::scan_vault(&env.root).expect("scan old vault");
    assert!(scan.migrations.is_empty());
    assert!(scan
        .files
        .iter()
        .all(|file| !file.rel_path.starts_with("QR Codes/")));
}

#[test]
fn legacy_kind_folders_open_list_search_rename_and_stay_put() {
    let env = Env::new("qr-folder-legacy-kind-names");
    vault::create_vault(&env.root).expect("vault folder");
    let login_payload =
        "otpauth://totp/InventedIssuer:demo?secret=INVENTEDSIGNINSECRET4422&issuer=InventedIssuer";
    let unknown_payload = "INVENTED:WALLET:7777";
    let login_rel = "QR Codes/Sign-in code/Signed_QR.png";
    let unknown_rel = "QR Codes/Other/Mystery_QR.png";
    let plain_rel = "QR Codes/Sign-in code/Legacy Name.png";
    let login_bytes = png_bytes(&square_qr_image(login_payload, 5));
    let unknown_bytes = png_bytes(&square_qr_image(unknown_payload, 5));
    let plain_bytes = png_bytes(&RgbImage::from_fn(24, 24, |x, y| {
        Rgb([(x * 9) as u8, (y * 13) as u8, 40])
    }));
    write_source(&env.path(login_rel), &login_bytes);
    write_source(&env.path(unknown_rel), &unknown_bytes);
    write_source(&env.path(plain_rel), &plain_bytes);
    let login_sha = sha256_file(&env.path(login_rel));
    let unknown_sha = sha256_file(&env.path(unknown_rel));
    let plain_sha = sha256_file(&env.path(plain_rel));

    let login_record = understand(login_payload).record(&login_sha, login_rel);
    assert_eq!(login_record.kind, QrKind::SignInCode);
    write_record(&env.root, &login_record).expect("old login record");
    let unknown_record = understand(unknown_payload).record(&unknown_sha, unknown_rel);
    assert_eq!(unknown_record.kind, QrKind::Other);
    write_record(&env.root, &unknown_record).expect("old unknown record");

    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    for rel in [login_rel, unknown_rel, plain_rel] {
        assert!(env.path(rel).is_file(), "old folder picture stays at {rel}");
    }
    assert!(!env.path("QR Codes/Login code").exists());
    assert!(!env.path("QR Codes/Unknown").exists());

    // A missing record in an old folder is rebuilt with the legacy kind name.
    let repaired = read_record(&env.root, &plain_sha)
        .expect("repaired record readable")
        .expect("record repaired");
    assert_eq!(repaired.kind, QrKind::SignInCode);
    assert_eq!(repaired.last_known_rel_path, plain_rel);

    let listed = state.qr_list().expect("qr list old folders");
    assert_eq!(listed.len(), 3);
    let login_listed = listed
        .iter()
        .find(|record| record.sha256 == login_sha)
        .expect("old login picture listed");
    assert_eq!(login_listed.kind, QrKind::SignInCode);
    assert_eq!(login_listed.last_known_rel_path, login_rel);
    let unknown_listed = listed
        .iter()
        .find(|record| record.sha256 == unknown_sha)
        .expect("old unknown picture listed");
    assert_eq!(unknown_listed.kind, QrKind::Other);
    assert_eq!(unknown_listed.last_known_rel_path, unknown_rel);

    let opened_login = state.qr_open(&login_sha).expect("open old login picture");
    assert_eq!(opened_login.codes.len(), 1);
    assert_eq!(opened_login.codes[0].kind, QrKind::SignInCode);
    let opened_unknown = state
        .qr_open(&unknown_sha)
        .expect("open old unknown picture");
    assert_eq!(opened_unknown.codes.len(), 1);
    assert_eq!(opened_unknown.codes[0].kind, QrKind::Other);

    for (query, rel) in [
        ("login", login_rel),
        ("Login code", login_rel),
        ("unknown", unknown_rel),
        ("Unknown", unknown_rel),
    ] {
        let answer = state.search(query).expect("search legacy kind");
        assert!(
            answer.results.iter().any(|hit| hit.path == rel),
            "search {query:?} missed {rel}: {answer:?}"
        );
    }

    // Rebuilding the index never moves old-folder pictures by itself.
    state.rebuild_index().expect("rebuild keeps old folders");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    for rel in [login_rel, unknown_rel, plain_rel] {
        assert!(env.path(rel).is_file(), "rebuild keeps {rel}");
    }
    assert!(!env.path("QR Codes/Login code").exists());
    assert!(!env.path("QR Codes/Unknown").exists());

    // Saving a name and kind moves each picture into the current kind folder.
    let saved_login = state
        .qr_set_labels(&login_sha, QrKind::SignInCode, Some("New Login"), None)
        .expect("rename old login picture");
    let new_login_rel = "QR Codes/Login code/New-Login_QR.png";
    assert_eq!(saved_login.kind, QrKind::SignInCode);
    assert_eq!(saved_login.last_known_rel_path, new_login_rel);
    assert_eq!(read_file(&env.path(new_login_rel)), login_bytes);
    assert!(!env.path(login_rel).exists());

    let saved_unknown = state
        .qr_set_labels(&unknown_sha, QrKind::Other, Some("Mystery"), None)
        .expect("rename old unknown picture");
    let new_unknown_rel = "QR Codes/Unknown/Mystery_QR.png";
    assert_eq!(saved_unknown.kind, QrKind::Other);
    assert_eq!(saved_unknown.last_known_rel_path, new_unknown_rel);
    assert_eq!(read_file(&env.path(new_unknown_rel)), unknown_bytes);
    assert!(!env.path(unknown_rel).exists());
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    for (query, rel) in [("New Login", new_login_rel), ("Mystery", new_unknown_rel)] {
        let answer = state.search(query).expect("search renamed code");
        assert!(
            answer.results.iter().any(|hit| hit.path == rel),
            "search {query:?} missed {rel}: {answer:?}"
        );
    }
}

#[test]
fn old_index_kind_words_refresh_once_when_reopened_and_later_opens_read_no_records() {
    let env = Env::new("qr-folder-legacy-kind-search");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let login_payload =
        "otpauth://totp/InventedIssuer:demo?secret=INVENTEDSIGNINSECRET4422&issuer=InventedIssuer";
    let unknown_payload = "INVENTED:WALLET:7777";
    let login_source = env.src("code-one.png");
    write_source(
        &login_source,
        &png_bytes(&square_qr_image(login_payload, 5)),
    );
    let unknown_source = env.src("code-two.png");
    write_source(
        &unknown_source,
        &png_bytes(&square_qr_image(unknown_payload, 5)),
    );
    let (login_id, login_rel, login_sha, login_qr) = import_one(&state, &login_source);
    let (unknown_id, unknown_rel, unknown_sha, unknown_qr) = import_one(&state, &unknown_source);
    assert!(login_qr && unknown_qr);
    assert!(!login_rel
        .rsplit('/')
        .next()
        .unwrap()
        .to_lowercase()
        .contains("login"));
    assert!(!unknown_rel
        .rsplit('/')
        .next()
        .unwrap()
        .to_lowercase()
        .contains("unknown"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    drop(state);

    // An ordinary open wrote clean stamps and marks. Put the old build's kind
    // words back, rename the marks table back to its old name, and keep the
    // index at schema version 3.
    let db_path = env.app_data.join("index.sqlite3");
    {
        let db = db::Db::open(&env.app_data).expect("open index");
        ligpit_lib::search::refresh_qr_search(&env.root, &db).expect("write stamps and marks");
        drop(db);
        let conn = rusqlite::Connection::open(&db_path).expect("open index sqlite");
        conn.pragma_update(None, "user_version", 3)
            .expect("old schema version");
        for id in [login_id, unknown_id] {
            let changed = conn
                .execute(
                    "UPDATE files_fts SET name = replace(replace(name, 'Login code', 'Sign-in code'), 'Unknown', 'Other') WHERE rowid = ?1",
                    [id],
                )
                .expect("rewrite old FTS words");
            assert_eq!(changed, 1);
        }
        conn.execute(
            "UPDATE qr_record_stamps SET search_text = replace(replace(search_text, 'Login code', 'Sign-in code'), 'Unknown', 'Other')",
            [],
        )
        .expect("rewrite old stamp words");
        conn.execute(
            "ALTER TABLE qr_search_marks_2 RENAME TO qr_search_marks",
            [],
        )
        .expect("rename marks table to its old name");
        let old_words: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM qr_record_stamps WHERE search_text LIKE '%Sign-in code%' OR search_text LIKE '%Other%'",
                [],
                |row| row.get(0),
            )
            .expect("count old kind words");
        assert_eq!(old_words, 2, "the fixture should hold the old kind words");
        let old_marks: i64 = conn
            .query_row("SELECT COUNT(*) FROM qr_search_marks", [], |row| row.get(0))
            .expect("count old marks");
        assert_eq!(old_marks, 2, "the old marks table should hold both marks");
        let version: i32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("read old schema version");
        assert_eq!(version, 3, "the fixture starts at version 3");
        let new_table: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'qr_search_marks_2'",
                [],
                |row| row.get(0),
            )
            .expect("count new marks table");
        assert_eq!(new_table, 0, "the old index has only the old table");
    }

    // The first ordinary open re-reads each record once and rewrites the words.
    ligpit_lib::qr::testing::reset_record_reads();
    let reopened = env.open(FixedEngine::new("SCAN FOR MENU"));
    assert_eq!(reopened.vault_status().state, VaultState::Ready);
    assert_eq!(
        ligpit_lib::qr::testing::record_reads(),
        2,
        "the first open with only the old marks table re-reads each QR record once"
    );
    let answer = reopened.search("login").expect("search login after reopen");
    assert!(
        answer.results.iter().any(|hit| hit.path == login_rel),
        "login did not find the old-word picture: {answer:?}"
    );
    let answer = reopened
        .search("unknown")
        .expect("search unknown after reopen");
    assert!(
        answer.results.iter().any(|hit| hit.path == unknown_rel),
        "unknown did not find the old-word picture: {answer:?}"
    );

    let conn = rusqlite::Connection::open(&db_path).expect("open index after refresh");
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("schema version");
    assert_eq!(version, 3, "the index schema must stay at version 3");
    let old_table: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'qr_search_marks'",
            [],
            |row| row.get(0),
        )
        .expect("check old marks table dropped");
    assert_eq!(
        old_table, 0,
        "the old marks table should be dropped on open"
    );
    let new_marks: i64 = conn
        .query_row("SELECT COUNT(*) FROM qr_search_marks_2", [], |row| {
            row.get(0)
        })
        .expect("count new marks");
    assert_eq!(
        new_marks, 2,
        "the first open should write trusted marks to the new table"
    );
    for (id, sha, old_word, new_word) in [
        (login_id, &login_sha, "Sign-in code", "Login code"),
        (unknown_id, &unknown_sha, "Other", "Unknown"),
    ] {
        let stamp: String = conn
            .query_row(
                "SELECT search_text FROM qr_record_stamps WHERE sha256 = ?1",
                [sha],
                |row| row.get(0),
            )
            .expect("stamp");
        assert!(!stamp.contains(old_word), "old kind word stayed: {stamp}");
        assert!(stamp.contains(new_word), "new kind word missing: {stamp}");
        let fts_name: String = conn
            .query_row("SELECT name FROM files_fts WHERE rowid = ?1", [id], |row| {
                row.get(0)
            })
            .expect("fts name");
        assert!(
            !fts_name.contains(old_word),
            "old kind word stayed in search: {fts_name}"
        );
        assert!(
            fts_name.contains(new_word),
            "new kind word missing from search: {fts_name}"
        );
    }
    drop(conn);
    drop(reopened);

    // Later ordinary opens trust the marks and read no records again.
    ligpit_lib::qr::testing::reset_record_reads();
    let again = env.open(FixedEngine::new("SCAN FOR MENU"));
    assert_eq!(again.vault_status().state, VaultState::Ready);
    assert_eq!(
        ligpit_lib::qr::testing::record_reads(),
        0,
        "a later open must not read every QR record again"
    );
    let answer = again.search("login").expect("search login later open");
    assert!(answer.results.iter().any(|hit| hit.path == login_rel));
    let answer = again.search("unknown").expect("search unknown later open");
    assert!(answer.results.iter().any(|hit| hit.path == unknown_rel));
    drop(again);
}

// ---------------------------------------------------------------------------
// Point 8: Trash order, QR record, other copies, and money record order
// ---------------------------------------------------------------------------

#[test]
fn basket_remove_takes_qr_record_after_trash_and_restores_it_byte_for_byte() {
    let env = Env::new("qr-folder-remove");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("wifi.png");
    let bytes = png_bytes(&square_qr_image(
        &wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533"),
        5,
    ));
    write_source(&source, &bytes);
    let (id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert_eq!(rel, "QR Codes/Wi-Fi/Sample-Home_QR.png");

    let record = read_record(&env.root, &sha)
        .expect("record readable")
        .expect("record exists");
    let custom_bytes = serde_json::to_vec(&record).expect("compact record bytes");
    let record_file = record_path(&env.root, &sha);
    fs::write(&record_file, &custom_bytes).expect("custom record bytes");
    env.trash.watch(record_file.clone());

    state.remove_file(id).expect("remove QR picture");
    assert!(
        env.trash.was_present_when_trashed(&record_file),
        "record must still exist when the picture reaches the Trash"
    );
    assert!(
        !record_file.exists(),
        "record is taken after the file is trashed"
    );
    assert_eq!(
        entry_names(&env.root.join("QR Codes/Wi-Fi")),
        Vec::<String>::new()
    );
    assert_eq!(env.trash.items().len(), 1);
    assert!(state.qr_list().expect("qr list").is_empty());

    let restored = state.restore_removed(id).expect("restore QR picture");
    assert_eq!(restored.file.path, rel);
    assert_eq!(read_file(&env.path(&rel)), bytes);
    assert_eq!(
        read_file(&record_file),
        custom_bytes,
        "record is restored byte for byte"
    );
    let listed = state.qr_list().expect("qr list after restore");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].sha256, sha);
}

#[test]
fn basket_remove_keeps_qr_record_when_another_copy_exists() {
    let env = Env::new("qr-folder-remove-other-copy");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("wifi.png");
    let bytes = png_bytes(&square_qr_image(
        &wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533"),
        5,
    ));
    write_source(&source, &bytes);
    let (_, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let record_file = record_path(&env.root, &sha);
    let record_before = read_file(&record_file);

    let extra = env.root.join("Inbox").join("Extra copy.png");
    write_file(&extra, &bytes);
    state.rebuild_index().expect("rebuild with extra copy");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let qr_id = state
        .search("Sample")
        .expect("search")
        .results
        .into_iter()
        .find(|result| result.path == rel)
        .map(|result| result.id)
        .expect("QR row after rebuild");
    assert!(extra.is_file());

    state.remove_file(qr_id).expect("remove one copy");
    assert_eq!(
        read_file(&record_file),
        record_before,
        "record stays while another copy exists"
    );
    assert!(extra.is_file());
    assert!(!env.path(&rel).exists());

    state.restore_removed(qr_id).expect("restore removed copy");
    assert_eq!(read_file(&env.path(&rel)), bytes);
    assert_eq!(read_file(&record_file), record_before);
}

#[test]
fn basket_remove_takes_money_record_after_trash_and_restores_it_byte_for_byte() {
    let env = Env::new("qr-folder-remove-money");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("ordinary.png");
    let bytes = png_bytes(&RgbImage::from_fn(24, 24, |x, y| {
        Rgb([(x * 5) as u8, (y * 7) as u8, 120])
    }));
    write_source(&source, &bytes);
    let (id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(!in_qr);
    assert!(rel.starts_with("Inbox/"));

    let mut record = MoneyRecord::new(
        sha.clone(),
        rel.clone(),
        MoneyDocKind::Receipt,
        MoneySource::Typed,
    );
    record.total_minor = Some("124000".to_string());
    record.places = 2;
    record.currency = Some("PHP".to_string());
    record.money_direction = Some(MoneyDirection::Out);
    money::write(&env.root, &record).expect("seed money");
    let money_file = money::record_path(&env.root, &sha);
    let custom_bytes = serde_json::to_vec(&record).expect("compact money bytes");
    fs::write(&money_file, &custom_bytes).expect("custom money bytes");
    env.trash.watch(money_file.clone());

    state.remove_file(id).expect("remove ordinary paper");
    assert!(
        env.trash.was_present_when_trashed(&money_file),
        "money record must still exist when the picture reaches the Trash"
    );
    assert!(
        !money_file.exists(),
        "money record is taken after the file is trashed"
    );

    state.restore_removed(id).expect("restore ordinary paper");
    assert_eq!(read_file(&env.path(&rel)), bytes);
    assert_eq!(
        read_file(&money_file),
        custom_bytes,
        "money record is restored byte for byte"
    );
}

// ---------------------------------------------------------------------------
// Point 9: crash halfway repairs on the next opening
// ---------------------------------------------------------------------------

#[test]
fn crash_after_qr_copy_before_record_is_repaired_on_next_open() {
    let env = Env::new("qr-folder-crash-copy");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = payment_payload("INVENTEDACCOUNT-7788", "Ate Joy");
    let bytes = png_bytes(&square_qr_image(&payload, 5));
    let rel = "QR Codes/Payment/Ate-Joy_QR.png";
    let path = env.path(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("payment folder");
    }
    write_source(&path, &bytes);
    let sha = sha256_file(&path);
    drop(state);

    // Next opening: the copy is present but neither record nor index row is.
    let reopened = env.open(FixedEngine::new("SCAN FOR MENU"));
    reopened.vault_use_existing(&env.root).expect("vault opens");
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(read_file(&path), bytes, "no file is lost or changed");
    let files: Vec<PathBuf> = sorted_tree(&env.root.join("QR Codes"))
        .into_iter()
        .filter(|p| p.is_file())
        .collect();
    assert_eq!(files.len(), 1, "the copy is not doubled");
    let record = read_record(&env.root, &sha)
        .expect("record readable")
        .expect("record repaired");
    assert_eq!(record.last_known_rel_path, rel);
    assert_eq!(record.kind, QrKind::Payment);
    let listed = reopened.qr_list().expect("qr list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].sha256, sha);
    assert!(reopened.list_inbox().expect("inbox").is_empty());

    // A second opening still finds exactly one copy and one row.
    drop(reopened);
    let again = env.open(FixedEngine::new("SCAN FOR MENU"));
    again.vault_use_existing(&env.root).expect("vault reopens");
    assert!(again.wait_until_ocr_idle(WAIT_TIMEOUT));
    let files: Vec<PathBuf> = sorted_tree(&env.root.join("QR Codes"))
        .into_iter()
        .filter(|p| p.is_file())
        .collect();
    assert_eq!(files.len(), 1);
    assert_eq!(again.qr_list().expect("qr list").len(), 1);
}

#[test]
fn crash_after_qr_record_before_index_is_repaired_on_next_open() {
    let env = Env::new("qr-folder-crash-record");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let bytes = png_bytes(&square_qr_image(&payload, 5));
    let rel = "QR Codes/Wi-Fi/Sample-Home_QR.png";
    let path = env.path(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("wifi folder");
    }
    write_source(&path, &bytes);
    let sha = sha256_file(&path);
    let mut record = understand(&payload).record(&sha, rel);
    record.contains_sign_in_code = Some(false);
    ligpit_lib::qr::write_record(&env.root, &record).expect("seed record");
    let record_bytes = read_file(&record_path(&env.root, &sha));
    drop(state);

    // Next opening: picture and record exist, but the index has no row yet.
    let reopened = env.open(FixedEngine::new("SCAN FOR MENU"));
    reopened.vault_use_existing(&env.root).expect("vault opens");
    assert!(reopened.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(read_file(&path), bytes);
    assert_eq!(read_file(&record_path(&env.root, &sha)), record_bytes);
    let files: Vec<PathBuf> = sorted_tree(&env.root.join("QR Codes"))
        .into_iter()
        .filter(|p| p.is_file())
        .collect();
    assert_eq!(files.len(), 1, "the copy is not doubled");
    let listed = reopened.qr_list().expect("qr list");
    assert_eq!(listed, vec![record]);
    assert!(reopened.list_inbox().expect("inbox").is_empty());
}

// ---------------------------------------------------------------------------
// Part A: pictures that really are mainly a code
// ---------------------------------------------------------------------------

fn draw_card_text_line(page: &mut RgbImage, x: u32, y: u32, width: u32, height: u32, ink: Rgb<u8>) {
    for py in y..y + height {
        for px in x..x + width {
            if px < page.width() && py < page.height() {
                page.put_pixel(px, py, ink);
            }
        }
    }
}

fn camera_photo_of_printed_code() -> RgbImage {
    let width = 1200u32;
    let height = 800u32;
    let mut page = RgbImage::from_fn(width, height, |x, y| {
        let grain = ((x.wrapping_mul(37) ^ y.wrapping_mul(91)) & 0xff) as u8;
        let grain = grain / 5;
        let stripe = ((x / 23 + y / 61) % 3) as u8 * 4;
        Rgb([
            142u8.saturating_add(grain).saturating_add(stripe),
            108u8.saturating_add(grain / 2),
            72u8.saturating_add(grain / 3),
        ])
    });
    let card_left = 290u32;
    let card_top = 110u32;
    let card_right = 910u32;
    let card_bottom = 690u32;
    for y in card_top..card_bottom {
        for x in card_left..card_right {
            // Slight shadow on the left and top of the card, then white paper.
            let in_shadow = y < card_top + 16 || x < card_left + 16;
            let value = if x >= card_left + 12 && y >= card_top + 12 {
                246
            } else if in_shadow {
                178
            } else {
                246
            };
            page.put_pixel(x, y, Rgb([value, value, value]));
        }
    }
    let payload = "https://example.test/invented-printed-code";
    draw_qr(&mut page, payload, 7, 435, 260);
    draw_card_text_line(&mut page, 360, 180, 280, 18, Rgb([20, 20, 20]));
    draw_card_text_line(&mut page, 420, 590, 160, 12, Rgb([30, 30, 30]));
    page
}

fn branded_payment_card() -> RgbImage {
    let mut page = RgbImage::from_pixel(600, 1000, Rgb([15, 104, 118]));
    // Phone status bar.
    draw_card_text_line(&mut page, 24, 18, 60, 10, Rgb([230, 240, 240]));
    draw_card_text_line(&mut page, 470, 18, 20, 10, Rgb([230, 240, 240]));
    draw_card_text_line(&mut page, 500, 18, 20, 10, Rgb([230, 240, 240]));
    draw_card_text_line(&mut page, 530, 18, 46, 10, Rgb([230, 240, 240]));
    // White card body.
    for y in 150..900 {
        for x in 40..560 {
            page.put_pixel(x, y, Rgb([250, 250, 250]));
        }
    }
    // Coloured header band with invented logo and app name.
    for y in 150..230 {
        for x in 40..560 {
            page.put_pixel(x, y, Rgb([0, 82, 148]));
        }
    }
    for y in 172..208 {
        for x in 72..108 {
            page.put_pixel(x, y, Rgb([250, 220, 70]));
        }
    }
    draw_card_text_line(&mut page, 130, 178, 180, 22, Rgb([248, 248, 248]));
    // Name line and a few short labels.
    draw_card_text_line(&mut page, 90, 264, 260, 24, Rgb([30, 30, 30]));
    draw_card_text_line(&mut page, 90, 306, 130, 14, Rgb([100, 100, 100]));
    let payload = payment_payload("INVENTEDACCOUNT-9911", "Ate Joy");
    draw_qr(&mut page, &payload, 5, 115, 360);
    // Hidden account and scan-to-pay line.
    draw_card_text_line(&mut page, 130, 690, 240, 16, Rgb([40, 40, 40]));
    draw_card_text_line(&mut page, 150, 738, 200, 20, Rgb([0, 82, 148]));
    draw_card_text_line(&mut page, 125, 792, 250, 12, Rgb([110, 110, 110]));
    page
}

#[test]
fn camera_photo_of_printed_code_is_filed_under_qr_codes() {
    let env = Env::new("qr-real-camera-photo");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("invented-camera-photo.jpg");
    let bytes = jpeg_bytes(&camera_photo_of_printed_code(), 76);
    assert!(
        bytes.len() > 16 * 1024,
        "photo should be large enough to test dense gate"
    );
    write_source(&source, &bytes);
    let (_, rel, _, in_qr) = import_one(&state, &source);
    assert!(in_qr, "a printed code in a photo still goes to QR Codes");
    assert!(rel.starts_with("QR Codes/Link/"), "unexpected path {rel}");
}

#[test]
fn branded_payment_card_counts_as_mainly_a_code() {
    let env = Env::new("qr-real-branded-card");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    for (name, bytes) in [
        ("card.png", png_bytes(&branded_payment_card())),
        ("card.jpg", jpeg_bytes(&branded_payment_card(), 82)),
    ] {
        let source = env.src(name);
        write_source(&source, &bytes);
        let (_, rel, _, in_qr) = import_one(&state, &source);
        assert!(in_qr, "{name}: branded card is mainly a code");
        assert!(
            rel.starts_with("QR Codes/Payment/"),
            "{name}: unexpected path {rel}"
        );
    }
}

fn two_codes_page(first: &str, second: &str) -> RgbImage {
    let mut page = RgbImage::from_pixel(760, 440, Rgb([250, 250, 250]));
    draw_qr(&mut page, first, 4, 40, 70);
    draw_qr(&mut page, second, 4, 400, 70);
    page
}

#[test]
fn several_codes_of_different_kinds_get_the_other_kind() {
    let env = Env::new("qr-real-multi-kind");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("two-kinds.png");
    let payment = payment_payload("INVENTEDACCOUNT-7788", "Ate Joy");
    let wifi = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    write_source(&source, &png_bytes(&two_codes_page(&payment, &wifi)));
    let (_, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr, "two-code picture is still mainly codes");
    assert!(
        rel.starts_with("QR Codes/Unknown/"),
        "unexpected path {rel}"
    );
    let record = read_record(&env.root, &sha)
        .expect("record readable")
        .expect("record exists");
    assert_eq!(record.kind, QrKind::Other);
}

#[test]
fn several_codes_of_the_same_kind_keep_that_kind() {
    let env = Env::new("qr-real-multi-same-kind");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("two-wifi.png");
    let first = wifi_payload("First Home", "INVENTED-WIFI-PASSWORD-1111");
    let second = wifi_payload("Second Home", "INVENTED-WIFI-PASSWORD-2222");
    write_source(&source, &png_bytes(&two_codes_page(&first, &second)));
    let (_, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(rel.starts_with("QR Codes/Wi-Fi/"), "unexpected path {rel}");
    let record = read_record(&env.root, &sha)
        .expect("record readable")
        .expect("record exists");
    assert_eq!(record.kind, QrKind::Wifi);
}

// ---------------------------------------------------------------------------
// Part B: removal, Undo, messages and multi-code faults
// ---------------------------------------------------------------------------

#[test]
fn removal_succeeds_and_undo_restores_when_qr_record_cannot_be_taken() {
    let env = Env::new("qr-remove-record-fails");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("wifi.png");
    let bytes = png_bytes(&square_qr_image(
        &wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533"),
        5,
    ));
    write_source(&source, &bytes);
    let (id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    let record_file = record_path(&env.root, &sha);
    fs::remove_file(&record_file).expect("remove seeded record");
    fs::create_dir(&record_file).expect("record replaced by a folder");

    state
        .remove_file(id)
        .expect("removal succeeds even when its record cannot be taken");
    assert!(!env.path(&rel).exists(), "picture is gone from the Vault");
    assert!(record_file.is_dir(), "leftover record is left alone");
    assert_eq!(env.trash.items().len(), 1);
    assert!(state.qr_list().expect("qr list").is_empty());

    let restored = state
        .restore_removed(id)
        .expect("Undo still restores the picture");
    assert_eq!(restored.file.path, rel);
    assert_eq!(read_file(&env.path(&rel)), bytes);
    assert!(record_file.is_dir(), "leftover record stays untouched");
}

#[test]
fn removal_succeeds_when_money_record_cannot_be_taken_and_trash_location_is_unknown() {
    let env = Env::new("qr-remove-money-silent");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("ordinary.png");
    let bytes = png_bytes(&RgbImage::from_fn(24, 24, |x, y| {
        Rgb([(x * 5) as u8, (y * 7) as u8, 120])
    }));
    write_source(&source, &bytes);
    let (id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(!in_qr);
    let mut record = MoneyRecord::new(
        sha.clone(),
        rel.clone(),
        MoneyDocKind::Receipt,
        MoneySource::Typed,
    );
    record.total_minor = Some("4500".to_string());
    record.places = 2;
    record.currency = Some("PHP".to_string());
    record.money_direction = Some(MoneyDirection::Out);
    money::write(&env.root, &record).expect("seed money");
    let money_file = money::record_path(&env.root, &sha);
    fs::remove_file(&money_file).expect("remove seeded money record");
    fs::create_dir(&money_file).expect("money record replaced by a folder");
    env.trash.set_silent(true);

    state
        .remove_file(id)
        .expect("removal succeeds without claiming the file is unchanged");
    assert!(!env.path(&rel).exists());
    assert!(money_file.is_dir(), "leftover money record is harmless");
    assert!(state.list_inbox().expect("inbox").is_empty());
}

#[test]
fn undo_import_deletes_copy_itself_when_original_is_still_there() {
    let env = Env::new("qr-undo-original-present");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("ordinary.png");
    let bytes = png_bytes(&RgbImage::from_fn(24, 24, |x, y| {
        Rgb([(x * 5) as u8, (y * 7) as u8, 120])
    }));
    write_source(&source, &bytes);
    let (id, rel, _, _) = import_one(&state, &source);
    let copy = env.path(&rel);
    assert!(copy.is_file());

    let undo = state
        .undo_import(vec![id])
        .expect("Undo removes copy while original is still present");
    assert_eq!(undo.removed, vec![id]);
    assert!(undo.stayed.is_empty(), "{undo:?}");
    assert!(!copy.exists(), "copy itself is deleted");
    assert!(
        env.trash.items().is_empty(),
        "copy did not need the Trash when the original remained"
    );
    assert_eq!(read_file(&source), bytes, "original is untouched");
}

#[test]
fn undo_import_uses_trash_when_original_changed_and_never_deletes_last_copy() {
    let env = Env::new("qr-undo-original-changed");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("ordinary.png");
    let bytes = png_bytes(&RgbImage::from_fn(24, 24, |x, y| {
        Rgb([(x * 5) as u8, (y * 7) as u8, 120])
    }));
    write_source(&source, &bytes);
    let (id, rel, _, _) = import_one(&state, &source);
    let copy = env.path(&rel);
    let changed_original = b"invented different original bytes".to_vec();
    write_source(&source, &changed_original);

    let undo = state.undo_import(vec![id]).expect("Undo uses Trash");
    assert_eq!(undo.removed, vec![id]);
    assert!(undo.stayed.is_empty());
    assert!(!copy.exists(), "copy left the Vault");
    let trashed = env.trash.items();
    assert_eq!(trashed.len(), 1, "copy went to Trash instead of deletion");
    assert_eq!(read_file(&trashed[0]), bytes);
    assert_eq!(read_file(&source), changed_original, "original untouched");
}

#[test]
fn undo_import_keeps_copy_and_says_no_trash_when_original_is_gone() {
    let env = Env::new("qr-undo-no-trash");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("wifi.png");
    let bytes = png_bytes(&square_qr_image(
        &wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533"),
        5,
    ));
    write_source(&source, &bytes);
    let (id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    let copy = env.path(&rel);
    let record_file = record_path(&env.root, &sha);
    fs::remove_file(&source).expect("original is gone");
    env.trash.set_available(false);

    let undo = state
        .undo_import(vec![id])
        .expect("Undo reports that no Trash kept the copy");
    assert!(undo.removed.is_empty());
    assert_eq!(undo.stayed, vec![id]);
    let message = undo.message.expect("undo explains why copy stays");
    let bin = if cfg!(windows) {
        "Recycle Bin"
    } else {
        "Trash"
    };
    assert!(
        message.contains(bin) && message.contains("stays"),
        "message should say there is no {bin} and the copy stays: {message}"
    );
    assert!(copy.is_file(), "copy stays when no Trash can take it");
    assert_eq!(read_file(&copy), bytes);
    assert!(record_file.is_file(), "record stays with its picture");
    assert_eq!(state.qr_list().expect("qr list").len(), 1);
    assert!(
        fs::symlink_metadata(&source).is_err(),
        "original stays gone"
    );
}

#[test]
fn undo_import_message_separates_changed_copies_from_unthrown_copies() {
    let env = Env::new("qr-undo-mixed-reasons");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let mut sources = Vec::new();
    for (index, shade) in [20u8, 80u8, 140u8].into_iter().enumerate() {
        let source = env.src(&format!("ordinary-{index}.png"));
        write_source(
            &source,
            &png_bytes(&RgbImage::from_pixel(24, 24, Rgb([shade, 30, 200]))),
        );
        sources.push(source);
    }
    let results = state
        .import_paths(
            sources
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
        )
        .expect("drop three");
    let ids: Vec<i64> = results.iter().map(|r| r.id.expect("id")).collect();
    let changed_path = env.path(results[0].path.as_deref().expect("changed path"));
    let mut changed = read_file(&changed_path);
    changed.extend_from_slice(b"changed after drop\n");
    fs::write(&changed_path, &changed).expect("change one copy");
    for result in &results[1..] {
        fs::remove_file(env.path(result.path.as_deref().expect("missing path")))
            .expect("remove copy from Vault");
    }

    let undo = state.undo_import(ids.clone()).expect("undo mixed copies");
    assert!(undo.removed.is_empty());
    assert_eq!(undo.stayed, ids);
    let message = undo.message.expect("undo explains what stayed");
    assert!(
        message.contains("1 copy changed"),
        "message should count the one changed copy: {message}"
    );
    assert!(
        message.contains("2 copies couldn't be taken back"),
        "message should count two copies that could not be taken back: {message}"
    );
    assert!(
        !message.contains("3 copies changed"),
        "changed reason must not cover all three: {message}"
    );
}

#[test]
fn qr_picture_filed_as_a_receipt_restores_both_records_through_amount_currency_undo_and_removal() {
    let env = Env::new("qr-money-together");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("wifi.png");
    let bytes = png_bytes(&square_qr_image(
        &wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533"),
        5,
    ));
    write_source(&source, &bytes);
    let (id, qr_rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(state.wait_until_money_idle(WAIT_TIMEOUT));
    let qr_record_file = record_path(&env.root, &sha);
    let qr_before_filing = read_file(&qr_record_file);

    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-04-10".to_string()),
                store: Some("Corner Shop".to_string()),
                item: Some("Lamp".to_string()),
                total_minor: Some("125000".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file QR picture as a receipt");
    let filed_rel = filed.file.path.clone();
    assert!(filed_rel.starts_with("Receipts/2026/"));
    let qr_after_filing = read_record(&env.root, &sha)
        .expect("QR record readable")
        .expect("QR record exists");
    assert_eq!(
        qr_after_filing.last_known_rel_path, filed_rel,
        "the QR record must follow the picture into Receipts"
    );
    let money_after_filing = money::read(&env.root, &sha)
        .expect("money record readable")
        .expect("money record exists");
    assert_eq!(money_after_filing.last_known_rel_path, filed_rel);
    assert_eq!(money_after_filing.total_minor.as_deref(), Some("125000"));

    state
        .money_set(id, None, Some("PHP"), None)
        .expect("answer the currency question");
    let qr_record_after_currency = read_file(&qr_record_file);
    let money_after_currency = money::read(&env.root, &sha)
        .expect("money record readable")
        .expect("money record exists");
    assert_eq!(money_after_currency.currency.as_deref(), Some("PHP"));
    assert_eq!(money_after_currency.last_known_rel_path, filed_rel);
    assert_eq!(
        read_record(&env.root, &sha)
            .expect("QR record readable")
            .expect("QR record exists")
            .last_known_rel_path,
        filed_rel
    );

    state.money_undo(id).expect("undo the currency choice");
    let money_after_undo = money::read(&env.root, &sha)
        .expect("money record readable")
        .expect("money record exists");
    assert_eq!(money_after_undo.currency, None);
    assert_eq!(money_after_undo.total_minor.as_deref(), Some("125000"));
    assert_eq!(money_after_undo.last_known_rel_path, filed_rel);
    assert_eq!(
        read_file(&qr_record_file),
        qr_record_after_currency,
        "money Undo must leave the QR record exactly as it was"
    );

    // Moving and renaming the receipt takes the QR record along, and Undo
    // puts both records back exactly as they were.
    let money_before_move = read_file(&money::record_path(&env.root, &sha));
    let qr_before_move = read_file(&qr_record_file);
    let moved = state
        .move_file(id, "Bills", Some("2026-05-01"))
        .expect("move the QR receipt to Bills");
    assert!(
        moved.file.path.starts_with("Bills/2026/"),
        "{}",
        moved.file.path
    );
    assert_eq!(
        read_record(&env.root, &sha)
            .expect("QR record readable")
            .expect("QR record exists")
            .last_known_rel_path,
        moved.file.path,
        "the QR record must follow the moved picture"
    );
    assert_eq!(
        read_file(&money::record_path(&env.root, &sha)),
        money_before_move,
        "moving a receipt leaves its money record as it was"
    );
    let undone_move = state.undo_filing(id).expect("undo the move");
    assert_eq!(undone_move.file.path, filed_rel);
    assert_eq!(
        read_file(&qr_record_file),
        qr_before_move,
        "move Undo restores the QR record byte for byte"
    );
    assert_eq!(
        read_file(&money::record_path(&env.root, &sha)),
        money_before_move,
        "move Undo leaves the money record as it was"
    );
    let renamed = state
        .rename_file(id, "Lamp Receipt")
        .expect("rename the QR receipt");
    assert_ne!(renamed.file.path, filed_rel);
    assert_eq!(
        read_record(&env.root, &sha)
            .expect("QR record readable")
            .expect("QR record exists")
            .last_known_rel_path,
        renamed.file.path,
        "the QR record must follow the renamed picture"
    );
    assert_eq!(
        read_file(&money::record_path(&env.root, &sha)),
        money_before_move,
        "renaming a receipt leaves its money record as it was"
    );
    let undone_rename = state.undo_filing(id).expect("undo the rename");
    assert_eq!(undone_rename.file.path, filed_rel);
    assert_eq!(
        read_file(&qr_record_file),
        qr_before_move,
        "rename Undo restores the QR record byte for byte"
    );
    assert_eq!(
        read_file(&money::record_path(&env.root, &sha)),
        money_before_move,
        "rename Undo leaves the money record as it was"
    );

    let money_before_remove = read_file(&money::record_path(&env.root, &sha));
    let qr_before_remove = read_file(&qr_record_file);
    state.remove_file(id).expect("remove the QR receipt");
    assert!(!money::record_path(&env.root, &sha).exists());
    assert!(!qr_record_file.exists());
    let restored = state.restore_removed(id).expect("restore the QR receipt");
    assert_eq!(restored.file.path, filed_rel);
    assert_eq!(read_file(&env.path(&filed_rel)), bytes);
    assert_eq!(
        read_file(&money::record_path(&env.root, &sha)),
        money_before_remove,
        "removal Undo restores the money record byte for byte"
    );
    assert_eq!(
        read_file(&qr_record_file),
        qr_before_remove,
        "removal Undo restores the QR record byte for byte"
    );
    let restored_money = money::read(&env.root, &sha)
        .expect("money record readable")
        .expect("money record exists");
    assert_eq!(restored_money.total_minor.as_deref(), Some("125000"));
    assert_eq!(restored_money.currency, None);
    assert_eq!(restored_money.last_known_rel_path, filed_rel);
    assert_eq!(qr_rel, "QR Codes/Wi-Fi/Sample-Home_QR.png");
    assert!(!qr_before_filing.is_empty());
    assert_ne!(
        read_record(&env.root, &sha)
            .expect("QR record readable")
            .expect("QR record exists")
            .last_known_rel_path,
        qr_rel
    );

    // A fresh QR picture filed and then undone returns both records to the
    // state before filing: the QR record bytes come back, and no money
    // record is left behind.
    let env2 = Env::new("qr-money-together-undo-filing");
    let state2 = env2.ready(FixedEngine::new("SCAN FOR MENU"));
    let source2 = env2.src("wifi2.png");
    write_source(&source2, &bytes);
    let (id2, qr_rel2, sha2, in_qr2) = import_one(&state2, &source2);
    assert!(in_qr2);
    assert!(state2.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(state2.wait_until_money_idle(WAIT_TIMEOUT));
    let qr_file2 = record_path(&env2.root, &sha2);
    let qr_bytes2 = read_file(&qr_file2);
    state2
        .file_file(
            id2,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-04-10".to_string()),
                store: Some("Corner Shop".to_string()),
                item: Some("Lamp".to_string()),
                total_minor: Some("125000".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file second QR picture");
    assert!(money::record_path(&env2.root, &sha2).is_file());
    let undone = state2.undo_filing(id2).expect("undo filing");
    assert_eq!(undone.file.path, qr_rel2);
    assert_eq!(read_file(&env2.path(&qr_rel2)), bytes);
    assert_eq!(
        read_file(&qr_file2),
        qr_bytes2,
        "filing Undo restores the QR record byte for byte"
    );
    assert!(
        !money::record_path(&env2.root, &sha2).exists(),
        "filing Undo removes the money record filing created"
    );
    assert!(state2
        .qr_list()
        .expect("qr list")
        .iter()
        .any(|record| record.sha256 == sha2 && record.last_known_rel_path == qr_rel2));
}

#[test]
fn restoring_a_removed_qr_picture_with_a_taken_name_updates_the_record_path_and_search() {
    let env = Env::new("qr-folder-remove-taken-record-path");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("wifi.png");
    let bytes = png_bytes(&square_qr_image(
        &wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-7741"),
        5,
    ));
    write_source(&source, &bytes);
    let (id, original_rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let labelled = state
        .qr_set_labels(&sha, QrKind::Wifi, Some("Sample Home"), None)
        .expect("save name");
    let original_path = labelled.last_known_rel_path.clone();
    assert_eq!(original_path, original_rel);
    state.remove_file(id).expect("remove QR picture");
    write_file(&env.path(&original_path), b"another paper now lives here");
    let restored = state.restore_removed(id).expect("restore with taken name");
    assert_eq!(restored.restored_name, "changed");
    assert_ne!(restored.file.path, original_path);
    let record = read_record(&env.root, &sha)
        .expect("record reads")
        .expect("record restored");
    assert_eq!(
        record.last_known_rel_path, restored.file.path,
        "the QR record must follow the restored picture name"
    );
    assert!(
        state
            .search("Sample Home")
            .expect("search")
            .results
            .iter()
            .any(|hit| hit.path == restored.file.path),
        "search finds the restored QR picture at its new path"
    );
}

#[test]
fn restoring_a_qr_copy_after_both_identical_copies_were_removed_keeps_its_record() {
    let env = Env::new("qr-folder-remove-both-restore-qr-first");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("wifi.png");
    let bytes = png_bytes(&square_qr_image(
        &wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533"),
        5,
    ));
    write_source(&source, &bytes);
    let (_, qr_rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let record_file = record_path(&env.root, &sha);
    let record_before = read_file(&record_file);

    let extra = env.root.join("Inbox").join("Extra copy.png");
    write_file(&extra, &bytes);
    state.rebuild_index().expect("rebuild with extra copy");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let rows = state.qr_list().expect("qr list before removal");
    assert!(rows.iter().any(|record| record.sha256 == sha));
    let qr_id = state
        .get_file(
            state
                .search("Sample Home")
                .expect("search")
                .results
                .into_iter()
                .find(|result| result.path == qr_rel)
                .expect("QR row")
                .id,
        )
        .expect("QR file")
        .id;
    let extra_id = state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|view| view.sha256 == sha)
        .expect("extra copy")
        .id;

    state.remove_file(qr_id).expect("remove QR copy");
    assert_eq!(read_file(&record_file), record_before);
    state.remove_file(extra_id).expect("remove last copy");
    assert!(!record_file.exists());

    state.restore_removed(qr_id).expect("restore QR copy first");
    assert_eq!(
        read_file(&record_file),
        record_before,
        "restoring the QR copy brings its saved record back even if the other copy was removed last"
    );
    assert!(
        state
            .qr_list()
            .expect("qr list after restore")
            .iter()
            .any(|record| record.sha256 == sha),
        "the restored QR picture is listed in QR Codes again"
    );
    assert!(env.path(&qr_rel).is_file());
    let _ = extra_id;
}

#[test]
fn switching_the_vault_forgets_an_older_qr_rename_undo() {
    let env = Env::new("qr-folder-switch-clears-undo");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("wifi.png");
    let bytes = png_bytes(&square_qr_image(
        &wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-7743"),
        5,
    ));
    write_source(&source, &bytes);
    let (id, old_rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let labelled = state
        .qr_set_labels(&sha, QrKind::Contact, Some("Lola Sample"), None)
        .expect("change QR name");
    assert_ne!(labelled.last_known_rel_path, old_rel);
    assert!(env.path(&labelled.last_known_rel_path).is_file());

    state
        .vault_choose(&env.root)
        .expect("choose the vault again");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let error = state
        .undo_filing(id)
        .expect_err("undo history must be gone after switching the vault");
    assert_eq!(error.code, "undoUnavailable");
    assert!(
        env.path(&labelled.last_known_rel_path).is_file(),
        "the renamed picture stays at its new path"
    );
    let record = read_record(&env.root, &sha)
        .expect("record reads")
        .expect("record remains");
    assert_eq!(record.kind, QrKind::Contact);
    assert_eq!(record.last_known_rel_path, labelled.last_known_rel_path);
}

#[cfg(unix)]
#[test]
fn a_read_only_qr_record_folder_leaves_a_removed_picture_in_the_trash_until_it_can_be_restored() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new("qr-folder-restore-record-readonly");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("wifi.png");
    let bytes = png_bytes(&square_qr_image(
        &wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-7744"),
        5,
    ));
    write_source(&source, &bytes);
    let (id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let record_file = record_path(&env.root, &sha);
    let record_before = read_file(&record_file);
    state.remove_file(id).expect("remove QR picture");
    assert!(!record_file.exists());
    assert!(env.trash.items().iter().any(|path| path.is_file()));

    let record_dir = ligpit_lib::qr::qr_dir(&env.root);
    fs::set_permissions(&record_dir, fs::Permissions::from_mode(0o555))
        .expect("make QR record folder read-only");
    let first = state.restore_removed(id);
    fs::set_permissions(&record_dir, fs::Permissions::from_mode(0o755))
        .expect("make QR record folder writable again");
    assert!(
        first.is_err(),
        "restore must fail while the QR record folder refuses writes"
    );
    assert_eq!(
        state.get_file(id).expect_err("still removed").code,
        "notFound",
        "a failed restore must not leave a half-restored row"
    );
    assert!(
        !env.path(&rel).exists(),
        "the picture stays in the Trash until it can be restored completely"
    );
    assert!(env.trash.items().iter().any(|path| path.is_file()));

    let restored = state
        .restore_removed(id)
        .expect("restore works after the folder is writable again");
    assert_eq!(restored.file.path, rel);
    assert_eq!(read_file(&env.path(&rel)), bytes);
    assert_eq!(read_file(&record_file), record_before);
    assert!(state
        .qr_list()
        .expect("qr list")
        .iter()
        .any(|record| record.sha256 == sha));
    assert!(env.trash.items().is_empty());
}

#[test]
fn a_payment_account_read_by_ocr_is_not_saved_anywhere() {
    let env = Env::new("qr-folder-payment-ocr-secret");
    let account = "INVENTEDACCOUNT-OCR-7745";
    let width = 307u32;
    let text = format!("Scan to pay\nAccount {account}\nThank you");
    let engine = WidthEngine::new(&[(width, text.as_str())]);
    let state = env.ready(engine);
    let source = env.src("pay.png");
    write_source(
        &source,
        &png_bytes(&qr_on_page(
            &payment_payload(account, "Ate Joy"),
            width,
            360,
            4,
        )),
    );
    let (id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert_eq!(rel, "QR Codes/Payment/Ate-Joy_QR.png");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    assert_tree_has_no_bytes(&env.root, account);
    assert_tree_has_no_bytes(&env.app_data, account);
    let opened = state.qr_open(&sha).expect("open code");
    let open_json = serde_json::to_string(&opened).expect("opened JSON");
    assert!(!open_json.contains(account), "qr open leaked the account");
    let view = state.get_file(id).expect("row");
    assert_eq!(view.sha256, sha);
}

struct SecondReadGateEngine {
    text: String,
    state: std::sync::Mutex<(usize, bool, bool)>,
    changed: std::sync::Condvar,
}

impl SecondReadGateEngine {
    fn new(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: text.to_string(),
            state: std::sync::Mutex::new((0, false, false)),
            changed: std::sync::Condvar::new(),
        })
    }

    fn arm_block(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.1 = true;
        self.changed.notify_all();
    }

    fn wait_blocked(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        while !state.2 {
            let now = std::time::Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = self
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|p| p.into_inner());
            state = next;
        }
        true
    }

    fn release(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.1 = false;
        self.changed.notify_all();
    }
}

impl OcrEngine for SecondReadGateEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.0 += 1;
        if state.0 > 1 {
            state.2 = true;
            self.changed.notify_all();
            while state.1 {
                state = self.changed.wait(state).unwrap_or_else(|p| p.into_inner());
            }
            state.2 = false;
        }
        let text = self.text.clone();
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

#[test]
fn trash_and_restore_while_reading_keeps_amount_reminder_and_qr_record() {
    let env = Env::new("qr-folder-remove-restore-reading");
    let engine = SecondReadGateEngine::new("SCAN FOR MENU");
    let state = env.ready(Arc::clone(&engine) as _);
    let source = env.src("wifi.png");
    let bytes = png_bytes(&square_qr_image(
        &wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-7746"),
        5,
    ));
    write_source(&source, &bytes);
    let (id, _rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let labelled = state
        .qr_set_labels(&sha, QrKind::Wifi, Some("Sample Home"), None)
        .expect("save QR name");
    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-04-10".to_string()),
                store: Some("Corner Shop".to_string()),
                item: Some("Lamp".to_string()),
                total_minor: Some("125000".to_string()),
                currency: Some("PHP".to_string()),
                money_direction: Some("out".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file QR receipt");
    let due = (chrono::Local::now().date_naive() + chrono::Days::new(4))
        .format("%Y-%m-%d")
        .to_string();
    state
        .set_reminder(sha.clone(), &due, Some("Keep this reminder"))
        .expect("set reminder");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(state.wait_until_money_idle(WAIT_TIMEOUT));
    let filed_path = filed.file.path.clone();
    let qr_record = read_record(&env.root, &sha)
        .expect("record reads")
        .expect("record exists");
    assert_eq!(qr_record.last_known_rel_path, filed_path);

    engine.arm_block();
    state.read_again(id).expect("start reading again");
    assert!(
        engine.wait_blocked(WAIT_TIMEOUT),
        "the second reading should be blocked"
    );
    state.remove_file(id).expect("remove while reading");
    let restored = state.restore_removed(id).expect("restore while reading");
    assert_eq!(restored.file.path, filed_path);
    engine.release();
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(state.wait_until_money_idle(WAIT_TIMEOUT));

    let view = state.get_file(id).expect("restored row");
    assert_eq!(view.store.as_deref(), Some("Corner Shop"));
    assert_eq!(view.item.as_deref(), Some("Lamp"));
    assert_eq!(view.due_date.as_deref(), Some(due.as_str()));
    assert_eq!(view.reminder_note.as_deref(), Some("Keep this reminder"));
    let money_record = ligpit_lib::money::read(&env.root, &sha)
        .expect("money reads")
        .expect("money kept");
    assert_eq!(money_record.total_minor.as_deref(), Some("125000"));
    assert_eq!(money_record.currency.as_deref(), Some("PHP"));
    assert_eq!(money_record.last_known_rel_path, filed_path);
    let qr_after = read_record(&env.root, &sha)
        .expect("record reads")
        .expect("record kept");
    assert_eq!(qr_after.last_known_rel_path, filed_path);
    let today = chrono::Local::now()
        .date_naive()
        .format("%Y-%m-%d")
        .to_string();
    assert!(state
        .coming_up(&today)
        .expect("coming up")
        .iter()
        .any(|row| row.sha256 == sha));
    let _ = labelled;
}

#[test]
fn restoring_a_trashed_qr_copy_keeps_a_newer_shared_record_from_a_new_copy() {
    let env = Env::new("qr-folder-restore-keeps-newer-record");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src("wifi.png");
    let bytes = png_bytes(&square_qr_image(
        &wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-7747"),
        5,
    ));
    write_source(&source, &bytes);
    let (id, old_rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    state
        .qr_set_labels(&sha, QrKind::Contact, Some("First Label"), None)
        .expect("first label");
    state.remove_file(id).expect("remove first copy");
    assert!(!record_path(&env.root, &sha).exists());

    let second_source = env.src("wifi-second.png");
    write_source(&second_source, &bytes);
    let (second_id, _second_rel, second_sha, second_in_qr) = import_one(&state, &second_source);
    assert!(second_in_qr);
    assert_eq!(second_sha, sha);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let second_record = state
        .qr_set_labels(&sha, QrKind::Contact, Some("Second Label"), None)
        .expect("new copy gets a new label");
    assert_eq!(second_record.person_label.as_deref(), Some("Second Label"));
    let second_path = state.get_file(second_id).expect("second row").path;

    let restored = state.restore_removed(id).expect("restore first copy");
    assert_ne!(restored.file.path, second_path);
    let kept = read_record(&env.root, &sha)
        .expect("record reads")
        .expect("record kept");
    assert_eq!(
        kept.person_label.as_deref(),
        Some("Second Label"),
        "restoring the old copy must not overwrite the shared record changed since"
    );
    assert_eq!(kept.last_known_rel_path, second_path);
    assert_eq!(read_file(&env.path(&restored.file.path)), bytes);
    assert_eq!(read_file(&env.path(&second_path)), bytes);
    assert!(state
        .search("Second Label")
        .expect("search")
        .results
        .iter()
        .any(|hit| hit.path == second_path || hit.path == restored.file.path));
    let _ = old_rel;
}

fn normalized_for_secret(value: &str) -> String {
    value
        .chars()
        .filter(|ch| {
            !ch.is_whitespace()
                && !matches!(
                    *ch,
                    '-' | '\u{2010}'
                        | '\u{2011}'
                        | '\u{2012}'
                        | '\u{2013}'
                        | '\u{2014}'
                        | '\u{2015}'
                        | '\u{2212}'
                )
        })
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

fn assert_tree_has_no_secret_form(root: &Path, secret: &str) {
    let needle = normalized_for_secret(secret);
    assert!(!needle.is_empty());
    for path in sorted_tree(root) {
        if path.is_dir() {
            continue;
        }
        let bytes = read_file(&path);
        let text = String::from_utf8_lossy(&bytes);
        let compact = normalized_for_secret(&text);
        assert!(
            !compact.contains(&needle),
            "invented secret {secret:?} leaked in a grouped or changed form into {}",
            path.display()
        );
    }
}

#[test]
fn payment_receipt_keeps_ordinary_words_and_same_suggestion_as_plain_receipt() {
    let env = Env::new("qr-folder-payment-keeps-words");
    let account = "INVENTEDACCOUNT-OCR-4488";
    let width = 600u32;
    let plain_width = 599u32;
    let text = format!(
        "CORNER SHOP\nDate 2026-08-08\nRice 1250.00\nTotal 11250.00\nDiscount 1 250.00\nMAIN STREET\ncoffee and bread\nBranch 1234\nAccount {account}\nThank you"
    );
    let plain_text = "CORNER SHOP\nDate 2026-08-08\nRice 1250.00\nTotal 11250.00\nDiscount 1 250.00\nMAIN STREET\ncoffee and bread\nBranch 1234\nThank you";
    let engine = WidthEngine::new(&[(width, text.as_str()), (plain_width, plain_text)]);
    let state = env.ready(engine);
    let payload = payment_payload_with_nested_fields(
        "com.example.pay",
        &[
            ("01", "2026"),
            ("02", "1250"),
            ("03", "MAIN"),
            ("04", "coffee and bread"),
            ("05", "1234"),
            ("06", account),
        ],
        "Corner Shop",
    );
    let coded_source = env.src("invented-coded-receipt.png");
    write_source(&coded_source, &png_bytes(&receipt_with_small_qr(&payload)));
    let plain_source = env.src("invented-plain-receipt.png");
    let plain_image = RgbImage::from_pixel(plain_width, 900, Rgb([250, 250, 250]));
    write_source(&plain_source, &png_bytes(&plain_image));

    let coded = state
        .import_paths(vec![coded_source.to_string_lossy().into_owned()])
        .expect("coded receipt imports");
    let plain = state
        .import_paths(vec![plain_source.to_string_lossy().into_owned()])
        .expect("plain receipt imports");
    assert_eq!(coded.len(), 1);
    assert_eq!(plain.len(), 1);
    assert!(
        !coded[0].in_qr_codes,
        "a receipt with a small code stays ordinary"
    );
    let coded_id = coded[0].id.expect("coded id");
    let plain_id = plain[0].id.expect("plain id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    let coded_text = state
        .get_preview_text(coded_id)
        .expect("coded preview")
        .text;
    for kept in [
        "CORNER SHOP",
        "2026-08-08",
        "Rice 1250.00",
        "Total 11250.00",
        "Discount 1 250.00",
        "MAIN STREET",
        "coffee and bread",
        "Branch 1234",
        "Thank you",
    ] {
        assert!(
            coded_text.contains(kept),
            "ordinary receipt words {kept:?} were lost from {coded_text:?}"
        );
    }
    assert!(
        !normalized_for_secret(&coded_text).contains(&normalized_for_secret(account)),
        "account was left in read text: {coded_text:?}"
    );
    assert_tree_has_no_secret_form(&env.root, account);
    assert_tree_has_no_secret_form(&env.app_data, account);
    assert!(state
        .search(account)
        .expect("search account")
        .results
        .is_empty());
    assert!(state
        .search("4488")
        .expect("search tail")
        .results
        .is_empty());

    let coded_view = state.suggest_file(coded_id).expect("coded suggestion");
    let plain_view = state.suggest_file(plain_id).expect("plain suggestion");
    assert_eq!(coded_view.filename, plain_view.filename);
    assert_eq!(coded_view.base_filename, plain_view.base_filename);
    assert_eq!(coded_view.date, plain_view.date);
    assert_eq!(coded_view.store, plain_view.store);
    assert_eq!(coded_view.shelf, plain_view.shelf);
    assert_eq!(coded_view.money, plain_view.money);
    assert_eq!(coded_view.date, "2026-08-08");
    assert!(coded_view
        .store
        .as_deref()
        .unwrap_or("")
        .to_lowercase()
        .contains("corner"));
    assert!(coded_view.money.is_some(), "the receipt keeps its total");
}

#[test]
fn payment_account_is_hidden_in_spaced_hyphenated_split_and_mixed_case_forms() {
    let cases: &[(&str, &str, &str)] = &[
        ("spaced", "09175550123", "Account 0917 555 0123"),
        ("hyphenated", "09175550123", "Account 0917-555-0123"),
        ("two-line", "09175550123", "Account 0917 555\n0123"),
        (
            "other-case",
            "INVENTEDACCOUNT-Case-7745",
            "Account inventedaccount-case-7745",
        ),
        (
            "email-case",
            "Sample.Person@Example.Test",
            "Mail sample.person@example.test",
        ),
    ];
    for (name, account, printed) in cases {
        let env = Env::new(&format!("qr-folder-payment-form-{name}"));
        let width = 600u32;
        let text = format!(
            "CORNER SHOP\nDate 2026-08-08\nTotal 11250.00\nMAIN STREET\ncoffee and bread\n{printed}\nThank you"
        );
        let engine = WidthEngine::new(&[(width, text.as_str())]);
        let state = env.ready(engine);
        let payload = payment_payload_with_nested_fields(
            "com.example.pay",
            &[("01", account)],
            "Corner Shop",
        );
        let source = env.src("invented-account-form.png");
        write_source(&source, &png_bytes(&receipt_with_small_qr(&payload)));
        let result = state
            .import_paths(vec![source.to_string_lossy().into_owned()])
            .expect("receipt imports");
        assert_eq!(result.len(), 1);
        assert!(!result[0].in_qr_codes);
        let id = result[0].id.expect("receipt id");
        assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
        let preview = state.get_preview_text(id).expect("preview").text;
        assert!(
            !normalized_for_secret(&preview).contains(&normalized_for_secret(account)),
            "{name}: account form was left in read text: {preview:?}"
        );
        for kept in [
            "CORNER SHOP",
            "2026-08-08",
            "Total 11250.00",
            "MAIN STREET",
            "coffee and bread",
            "Thank you",
        ] {
            assert!(
                preview.contains(kept),
                "{name}: ordinary words {kept:?} were lost from {preview:?}"
            );
        }
        assert_tree_has_no_secret_form(&env.root, account);
        assert_tree_has_no_secret_form(&env.app_data, account);
        let search_term = if account.contains('@') {
            "sample.person"
        } else if account.chars().all(|ch| ch.is_ascii_digit()) {
            "09175550123"
        } else {
            "inventedaccount-case-7745"
        };
        assert!(
            state
                .search(search_term)
                .expect("search account")
                .results
                .is_empty(),
            "{name}: account form was found in the index"
        );
        assert!(
            !state
                .search("CORNER")
                .expect("search shop")
                .results
                .is_empty(),
            "{name}: surviving words are still indexed"
        );
    }
}

#[test]
fn payment_value_inside_a_longer_number_leaves_the_number_alone() {
    let env = Env::new("qr-folder-payment-longer-number");
    let width = 600u32;
    let text = "CORNER SHOP\nDate 2026-08-08\nToken 555 0123\nLong 55501234\nPre 15550123\nRice 1250.00\nTotal 11250.00\nDiscount 1 250.00\nMAIN STREET\ncoffee and bread\nThank you";
    let engine = WidthEngine::new(&[(width, text)]);
    let state = env.ready(engine);
    let payload = payment_payload_with_nested_fields(
        "com.example.pay",
        &[("01", "1250"), ("02", "5550123")],
        "Corner Shop",
    );
    let source = env.src("invented-longer-number.png");
    write_source(&source, &png_bytes(&receipt_with_small_qr(&payload)));
    let result = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("receipt imports");
    assert_eq!(result.len(), 1);
    let id = result[0].id.expect("receipt id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let preview = state.get_preview_text(id).expect("preview").text;
    for kept in [
        "Long 55501234",
        "Pre 15550123",
        "Rice 1250.00",
        "Total 11250.00",
        "Discount 1 250.00",
        "MAIN STREET",
        "coffee and bread",
    ] {
        assert!(
            preview.contains(kept),
            "part of a longer number or ordinary words were cut: {kept:?} missing from {preview:?}"
        );
    }
    assert!(
        !preview.contains("555 0123"),
        "the full account value was left in read text: {preview:?}"
    );
}

#[test]
fn wifi_short_or_ordinary_password_is_still_hidden_from_read_text() {
    for (name, password, text) in [
        ("short", "cat", "Guest network for the cat\nKeep this line"),
        ("ordinary", "MAIN", "MAIN STREET\nKeep this line"),
    ] {
        let env = Env::new(&format!("qr-folder-wifi-short-{name}"));
        let width = 600u32;
        let engine = WidthEngine::new(&[(width, text)]);
        let state = env.ready(engine);
        let source = env.src("invented-wifi-short.png");
        write_source(
            &source,
            &png_bytes(&receipt_with_small_qr(&wifi_payload(
                "Sample Home",
                password,
            ))),
        );
        let result = state
            .import_paths(vec![source.to_string_lossy().into_owned()])
            .expect("receipt imports");
        assert_eq!(result.len(), 1);
        let id = result[0].id.expect("receipt id");
        assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
        let preview = state.get_preview_text(id).expect("preview").text;
        assert!(
            !preview.contains(password),
            "{name}: short Wi-Fi password was left in read text: {preview:?}"
        );
        assert!(preview.contains("Keep this line"));
        let search_term = if password == "cat" { "cat" } else { "main" };
        assert!(
            state
                .search(search_term)
                .expect("search password")
                .results
                .is_empty(),
            "{name}: Wi-Fi password was indexed"
        );
        for path in sorted_tree(&env.root.join(".ligpit").join("ocr")) {
            if path.is_file() {
                let saved = String::from_utf8_lossy(&read_file(&path)).into_owned();
                assert!(
                    !saved.contains(password),
                    "{name}: Wi-Fi password was saved in {}",
                    path.display()
                );
            }
        }
    }
}

fn helper_row_counts(app_data: &Path, sha: &str) -> (i64, i64, i64) {
    let conn = rusqlite::Connection::open(db::index_path(app_data)).expect("open index");
    let count = |table: &str| -> i64 {
        conn.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE sha256 = ?1"),
            [sha],
            |row| row.get(0),
        )
        .expect("count helper rows")
    };
    (
        count("record_stamps"),
        count("ocr_code_marks"),
        count("qr_record_stamps"),
    )
}

fn labelled_wifi_picture(env: &Env, state: &AppState, label: &str) -> (i64, String, String) {
    let source = env.src("forget-helper.png");
    let bytes = png_bytes(&square_qr_image(
        &wifi_payload(label, "INVENTED-FORGOT-PASSWORD-4422"),
        5,
    ));
    write_source(&source, &bytes);
    let (id, rel, sha, in_qr) = import_one(state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let labelled = state
        .qr_set_labels(&sha, QrKind::Wifi, Some(label), None)
        .expect("save label");
    assert_eq!(labelled.person_label.as_deref(), Some(label));
    (id, rel, sha)
}

#[test]
fn removed_qr_picture_forgets_helper_rows_and_undo_finds_its_label_again() {
    let env = Env::new("ligpit-q88-forget-remove");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let label = "Sample Home";
    let (id, rel, sha) = labelled_wifi_picture(&env, &state, label);
    drop(state);
    let state = env.open(FixedEngine::new("SCAN FOR MENU"));
    assert_eq!(state.vault_status().state, VaultState::Ready);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let before = helper_row_counts(&env.app_data, &sha);
    assert!(
        before.0 > 0 && before.1 > 0 && before.2 > 0,
        "all three helper rows should exist before removal: {before:?}"
    );

    state.remove_file(id).expect("remove QR picture");
    assert_eq!(
        helper_row_counts(&env.app_data, &sha),
        (0, 0, 0),
        "removing the picture must forget its stamps, code mark and QR label"
    );
    assert!(
        state
            .search(label)
            .expect("search after remove")
            .results
            .is_empty(),
        "the removed picture's label must not remain searchable"
    );

    let restored = state.restore_removed(id).expect("restore QR picture");
    assert_eq!(restored.file.path, rel);
    assert!(
        state
            .search(label)
            .expect("search after undo")
            .results
            .iter()
            .any(|hit| hit.id == id && hit.path == rel),
        "Undo restores the picture and its label is searchable again"
    );
}

#[test]
fn qr_removed_by_hand_forgets_helper_rows_on_a_complete_scan() {
    let env = Env::new("ligpit-q88-forget-by-hand");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let label = "Sample Home";
    let (_id, rel, sha) = labelled_wifi_picture(&env, &state, label);
    drop(state);
    let state = env.open(FixedEngine::new("SCAN FOR MENU"));
    assert_eq!(state.vault_status().state, VaultState::Ready);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let before = helper_row_counts(&env.app_data, &sha);
    assert!(
        before.0 > 0 && before.1 > 0 && before.2 > 0,
        "all three helper rows should exist before the hand delete: {before:?}"
    );
    drop(state);

    fs::remove_file(env.path(&rel)).expect("delete picture outside Ligpit");
    let state = env.open(FixedEngine::new("SCAN FOR MENU"));
    assert_eq!(state.vault_status().state, VaultState::Ready);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        helper_row_counts(&env.app_data, &sha),
        (0, 0, 0),
        "a complete scan must forget helper rows of a picture removed by hand"
    );
    assert!(state
        .search(label)
        .expect("search after hand delete")
        .results
        .is_empty());
}

#[test]
fn partial_scan_removes_no_helper_rows_for_a_gone_qr_picture() {
    let env = Env::new("ligpit-q88-forget-partial");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let label = "Sample Home";
    let (_id, rel, sha) = labelled_wifi_picture(&env, &state, label);
    drop(state);
    let state = env.open(FixedEngine::new("SCAN FOR MENU"));
    assert_eq!(state.vault_status().state, VaultState::Ready);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let before = helper_row_counts(&env.app_data, &sha);
    assert!(
        before.0 > 0 && before.1 > 0 && before.2 > 0,
        "all three helper rows should exist before the partial scan: {before:?}"
    );
    drop(state);

    fs::remove_file(env.path(&rel)).expect("delete picture outside Ligpit");
    let blocked = env.root.join("Inbox").join("blocked-for-partial-scan");
    fs::create_dir_all(&blocked).expect("blocked folder");
    write_file(&blocked.join("inside.png"), b"invented bytes");
    let db = db::Db::open(&env.app_data).expect("open index");
    #[cfg(debug_assertions)]
    vault::testing::fail_read_dir_for(&blocked, std::io::ErrorKind::NotFound);
    let report = vault::reconcile_index(&env.root, &db).expect("partial reconcile");
    #[cfg(debug_assertions)]
    vault::testing::clear();
    assert!(!report.complete, "the scan must be partial");
    assert_eq!(
        helper_row_counts(&env.app_data, &sha),
        before,
        "an incomplete scan must not remove any helper rows"
    );
    drop(db);

    let state = env.open(FixedEngine::new("SCAN FOR MENU"));
    assert_eq!(state.vault_status().state, VaultState::Ready);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        helper_row_counts(&env.app_data, &sha),
        (0, 0, 0),
        "the next complete scan removes the helper rows"
    );
}

#[test]
fn qr_not_code_forgets_the_label_stamp_and_undo_restores_search() {
    let env = Env::new("ligpit-q88-forget-not-code");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let label = "Sample Home";
    let (id, rel, sha) = labelled_wifi_picture(&env, &state, label);
    drop(state);
    let state = env.open(FixedEngine::new("SCAN FOR MENU"));
    assert_eq!(state.vault_status().state, VaultState::Ready);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        helper_row_counts(&env.app_data, &sha).2 > 0,
        "QR label stamp exists before not-code"
    );
    let _inbox = state.qr_not_code(id).expect("mark as not a code");
    assert_eq!(
        helper_row_counts(&env.app_data, &sha).2,
        0,
        "when the QR record is removed its label stamp must be forgotten"
    );
    state.undo_filing(id).expect("undo QR not-code");
    assert!(
        state
            .search(label)
            .expect("search after undo")
            .results
            .iter()
            .any(|hit| hit.path == rel),
        "Undo brings the record and its label search back"
    );
}

#[test]
fn files_for_qr_prefix_returns_every_spelling_is_qr_rel_path_accepts() {
    let temp = temp_dir("ligpit-q88-qr-prefix-spellings");
    let app_data = temp.path().join("app-data");
    let db = db::Db::open(&app_data).expect("open db");
    let spellings = [
        "QR Codes/Other/upper.png",
        "qr codes/Other/lower.png",
        "Qr CoDeS/Other/mixed.png",
        "QR Codes /Other/trailing-space.png",
        "QR Codes./Other/trailing-dot.png",
        "QR CODES../Other/trailing-dots.png",
    ];
    for (index, rel) in spellings.iter().enumerate() {
        let row = db::FileRow {
            id: 0,
            vault_rel_path: (*rel).to_string(),
            sha256: format!("{:064x}", index + 1),
            bytes: 1,
            mtime_ms: 1,
            ext: "png".to_string(),
            shelf: None,
            year: None,
            date_text: None,
            store_text: None,
            item_text: None,
            due_date: None,
            reminder_note: None,
            state: None,
            snoozed_until: None,
            ocr_state: "done".to_string(),
            ocr_engine: None,
            rotated_deg: 0,
            filed_at_us: None,
        };
        db.insert_file_row(&row).expect("insert file row");
    }
    let rows = db.files_for_qr_prefix().expect("qr prefix rows");
    let returned: std::collections::HashSet<&str> =
        rows.iter().map(|row| row.vault_rel_path.as_str()).collect();
    for rel in spellings {
        assert!(
            returned.contains(rel),
            "a spelling is_qr_rel_path accepts was not returned: {rel}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_qr_record_changed_during_repair_does_not_get_a_mismatched_stamp() {
    let env = Env::new("ligpit-q88-qr-stamp-race");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let label = "Sample Home";
    let (_id, _rel, sha) = labelled_wifi_picture(&env, &state, label);
    drop(state);
    // A complete scan first writes the old stamp for the old label.
    let db = db::Db::open(&env.app_data).expect("index opens");
    let first = vault::reconcile_index(&env.root, &db).expect("first scan");
    assert!(first.complete);
    drop(db);
    let stamp_before: (i64, i64, String) = {
        let conn = rusqlite::Connection::open(db::index_path(&env.app_data)).expect("index read");
        conn.query_row(
            "SELECT mtime_ns, size, search_text FROM qr_record_stamps WHERE sha256 = ?1",
            [&sha],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("old stamp row")
    };
    assert!(stamp_before.2.contains(label));

    let mut record = read_record(&env.root, &sha)
        .expect("record reads")
        .expect("record exists");
    record.person_label = Some("Sample Reading Label".to_string());
    ligpit_lib::qr::write_record(&env.root, &record).expect("rewrite record before scan");

    let pause = vault::testing::pause_next_qr_record_read(&sha);
    let root = env.root.clone();
    let app_data = env.app_data.clone();
    let scan = std::thread::spawn(move || {
        let db = db::Db::open(&app_data).expect("scan db opens");
        let report = vault::reconcile_index(&root, &db).expect("scan with pause");
        assert!(report.complete);
        db
    });
    assert!(
        pause.wait_started(WAIT_TIMEOUT),
        "repair should read the changed QR record and pause before its stamp"
    );
    let mut replaced = record;
    replaced.person_label = Some("Sample Replaced Label After Read".to_string());
    ligpit_lib::qr::write_record(&env.root, &replaced).expect("replace record while paused");
    pause.release();
    let db = scan.join().expect("scan thread joins");
    let after: Option<(i64, i64, String)> = {
        let conn = rusqlite::Connection::open(db::index_path(&env.app_data)).expect("index read");
        conn.query_row(
            "SELECT mtime_ns, size, search_text FROM qr_record_stamps WHERE sha256 = ?1",
            [&sha],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .expect("stamp row")
    };
    if let Some((mtime, size, text)) = &after {
        assert!(
            !text.contains("Sample Reading Label"),
            "old words must not be tied to a stamp for the replaced record: {after:?}"
        );
        let _ = (mtime, size);
    }
    let second = vault::reconcile_index(&env.root, &db).expect("second complete scan");
    assert!(second.complete);
    drop(db);
    let stamp_after: (i64, i64, String) = {
        let conn = rusqlite::Connection::open(db::index_path(&env.app_data)).expect("index read");
        conn.query_row(
            "SELECT mtime_ns, size, search_text FROM qr_record_stamps WHERE sha256 = ?1",
            [&sha],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("final stamp row")
    };
    assert!(
        stamp_after.2.contains("Sample Replaced Label After Read"),
        "a later complete scan reads the replaced record and stores its own words"
    );
}

// ---------------------------------------------------------------------------
// Doubt keeps the QR record when moving a code picture back to Inbox.
// ---------------------------------------------------------------------------

fn setup_qr_not_code_doubt(env: &Env, seed: u32) -> (Arc<AppState>, i64, String, String, Vec<u8>) {
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src(&format!("doubt-code-{seed}.png"));
    let payload = wifi_payload("Sample Home", &format!("INVENTED-WIFI-PASSWORD-{seed}"));
    let bytes = png_bytes(&square_qr_image(&payload, 5));
    write_source(&source, &bytes);
    let (id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let record_before = read_file(&record_path(&env.root, &sha));
    (state, id, rel, sha, record_before)
}

fn add_qr_not_code_copy(
    env: &Env,
    state: Arc<AppState>,
    name: &str,
    bytes: &[u8],
) -> (Arc<AppState>, PathBuf) {
    let path = env.root.join("Inbox").join(name);
    write_file(&path, bytes);
    drop(state);
    let state = env.open(FixedEngine::new("SCAN FOR MENU"));
    assert_eq!(state.vault_status().state, VaultState::Ready);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    (state, path)
}

fn assert_qr_not_code_result(
    env: &Env,
    state: &AppState,
    id: i64,
    rel: &str,
    sha: &str,
    record_before: &[u8],
    kept: bool,
) {
    state.qr_not_code(id).expect("mark as not a code");
    let record_file = record_path(&env.root, sha);
    if kept {
        assert_eq!(
            read_file(&record_file),
            record_before,
            "the doubt keeps the QR record"
        );
    } else {
        assert!(
            !record_file.exists(),
            "the proved copy check removes the QR record"
        );
    }
    assert!(state
        .get_file(id)
        .expect("moved row")
        .path
        .starts_with("Inbox/"));
    state
        .undo_filing(id)
        .expect("Undo returns the code picture");
    assert_eq!(state.get_file(id).expect("restored row").path, rel);
    assert_eq!(
        read_file(&record_file),
        record_before,
        "Undo restores the record bytes"
    );
    assert!(
        state
            .qr_list()
            .expect("qr list")
            .iter()
            .any(|record| record.sha256 == sha),
        "the restored QR picture has its record again"
    );
}

#[test]
fn qr_not_code_keeps_record_when_copy_is_unreadable() {
    let env = Env::new("qr-not-code-doubt-unreadable");
    let (state, id, rel, sha, record_before) = setup_qr_not_code_doubt(&env, 5101);
    let bytes = read_file(&env.path(&rel));
    let (state, _twin) = add_qr_not_code_copy(&env, state, "unreadable.png", &bytes);
    let twin = env.root.join("Inbox/unreadable.png");
    let guard = common::hold_unreadable(&twin);
    if fs::read(&twin).is_ok() {
        eprintln!("skipping unreadable assertion under a privileged user");
        return;
    }
    assert_qr_not_code_result(&env, &state, id, &rel, &sha, &record_before, true);
    drop(guard);
}

#[test]
fn qr_not_code_removes_record_when_copy_content_changed_but_index_row_is_old() {
    let env = Env::new("qr-not-code-doubt-changed");
    let (state, id, rel, sha, record_before) = setup_qr_not_code_doubt(&env, 5102);
    let bytes = read_file(&env.path(&rel));
    let (state, twin) = add_qr_not_code_copy(&env, state, "changed.png", &bytes);
    let _changed = common::rewrite_same_size_and_time(&twin, &bytes);
    assert_qr_not_code_result(&env, &state, id, &rel, &sha, &record_before, false);
}

#[test]
fn qr_not_code_removes_record_when_copy_is_really_gone() {
    let env = Env::new("qr-not-code-doubt-gone");
    let (state, id, rel, sha, record_before) = setup_qr_not_code_doubt(&env, 5103);
    let bytes = read_file(&env.path(&rel));
    let (state, twin) = add_qr_not_code_copy(&env, state, "gone.png", &bytes);
    fs::remove_file(&twin).expect("copy really gone");
    assert_qr_not_code_result(&env, &state, id, &rel, &sha, &record_before, false);
}

#[test]
fn qr_not_code_keeps_record_with_one_unreadable_and_one_proved_copy() {
    let env = Env::new("qr-not-code-doubt-mixed");
    let (state, id, rel, sha, record_before) = setup_qr_not_code_doubt(&env, 5104);
    let bytes = read_file(&env.path(&rel));
    let (state, _twin1) = add_qr_not_code_copy(&env, state, "mixed-unreadable.png", &bytes);
    let (state, _twin2) = add_qr_not_code_copy(&env, state, "mixed-proved.png", &bytes);
    let twin = env.root.join("Inbox/mixed-unreadable.png");
    let guard = common::hold_unreadable(&twin);
    if fs::read(&twin).is_ok() {
        eprintln!("skipping unreadable assertion under a privileged user");
        return;
    }
    assert_qr_not_code_result(&env, &state, id, &rel, &sha, &record_before, true);
    drop(guard);
}

// ---------------------------------------------------------------------------
// Doubt keeps the QR record and saved reading when Undo removes an import.
// ---------------------------------------------------------------------------

fn setup_undo_import_doubt(
    env: &Env,
    seed: u32,
) -> (Arc<AppState>, i64, String, String, Vec<u8>, Vec<u8>) {
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let source = env.src(&format!("undo-doubt-{seed}.png"));
    let payload = wifi_payload("Sample Home", &format!("INVENTED-WIFI-PASSWORD-{seed}"));
    let bytes = png_bytes(&square_qr_image(&payload, 5));
    write_source(&source, &bytes);
    let (id, rel, sha, in_qr) = import_one(&state, &source);
    assert!(in_qr);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let qr_path = record_path(&env.root, &sha);
    let ocr_path = ligpit_lib::metadata::ocr_path(&env.root, &sha);
    assert!(qr_path.is_file(), "QR record exists after import");
    assert!(ocr_path.is_file(), "saved reading exists after import");
    (
        state,
        id,
        rel,
        sha,
        read_file(&qr_path),
        read_file(&ocr_path),
    )
}

fn add_undo_import_copy(env: &Env, target_sha: &str, bytes: &[u8], name: &str) -> PathBuf {
    use std::time::UNIX_EPOCH;
    let rel = format!("Inbox/{name}");
    let path = env.root.join(&rel);
    write_file(&path, bytes);
    let mtime_ms = fs::metadata(&path)
        .expect("copy metadata")
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0);
    let target = {
        let db = db::Db::open(&env.app_data).expect("open index for copy");
        let target = db
            .files()
            .expect("index rows")
            .into_iter()
            .find(|row| row.sha256 == target_sha)
            .expect("target row");
        drop(db);
        target
    };
    let mut copy = target;
    copy.id = 0;
    copy.vault_rel_path = rel;
    copy.bytes = bytes.len() as i64;
    copy.mtime_ms = mtime_ms;
    let db = db::Db::open(&env.app_data).expect("open index to add copy");
    db.insert_file_row(&copy).expect("insert indexed copy");
    drop(db);
    path
}

#[allow(clippy::too_many_arguments)]
fn assert_undo_import_result(
    env: &Env,
    state: &AppState,
    id: i64,
    rel: &str,
    sha: &str,
    qr_before: &[u8],
    ocr_before: &[u8],
    kept: bool,
) {
    let result = state.undo_import(vec![id]).expect("undo import");
    assert!(result.stayed.is_empty(), "unexpected stayed: {result:?}");
    assert_eq!(result.removed, vec![id]);
    assert!(!env.path(rel).exists(), "the imported copy leaves");
    let qr_file = record_path(&env.root, sha);
    let ocr_file = ligpit_lib::metadata::ocr_path(&env.root, sha);
    if kept {
        assert_eq!(read_file(&qr_file), qr_before, "QR record stays");
        assert_eq!(read_file(&ocr_file), ocr_before, "saved reading stays");
    } else {
        assert!(!qr_file.exists(), "QR record is removed");
        assert!(!ocr_file.exists(), "saved reading is removed");
    }
}

#[test]
fn undo_import_keeps_qr_record_and_reading_when_copy_is_unreadable() {
    let env = Env::new("qr-undo-doubt-unreadable");
    let (state, id, rel, sha, qr_before, ocr_before) = setup_undo_import_doubt(&env, 5201);
    let bytes = read_file(&env.path(&rel));
    let twin = add_undo_import_copy(&env, &sha, &bytes, "undo-unreadable.png");
    let guard = common::hold_unreadable(&twin);
    if fs::read(&twin).is_ok() {
        eprintln!("skipping unreadable assertion under a privileged user");
        return;
    }
    assert_undo_import_result(&env, &state, id, &rel, &sha, &qr_before, &ocr_before, true);
    drop(guard);
}

#[test]
fn undo_import_removes_records_when_copy_content_changed_but_index_row_is_old() {
    let env = Env::new("qr-undo-doubt-changed");
    let (state, id, rel, sha, qr_before, ocr_before) = setup_undo_import_doubt(&env, 5202);
    let bytes = read_file(&env.path(&rel));
    let twin = add_undo_import_copy(&env, &sha, &bytes, "undo-changed.png");
    let _changed = common::rewrite_same_size_and_time(&twin, &bytes);
    assert_undo_import_result(&env, &state, id, &rel, &sha, &qr_before, &ocr_before, false);
}

#[test]
fn undo_import_removes_records_when_copy_is_really_gone() {
    let env = Env::new("qr-undo-doubt-gone");
    let (state, id, rel, sha, qr_before, ocr_before) = setup_undo_import_doubt(&env, 5203);
    let bytes = read_file(&env.path(&rel));
    let twin = add_undo_import_copy(&env, &sha, &bytes, "undo-gone.png");
    fs::remove_file(&twin).expect("copy really gone");
    assert_undo_import_result(&env, &state, id, &rel, &sha, &qr_before, &ocr_before, false);
}

#[test]
fn undo_import_keeps_records_with_one_unreadable_and_one_proved_copy() {
    let env = Env::new("qr-undo-doubt-mixed");
    let (state, id, rel, sha, qr_before, ocr_before) = setup_undo_import_doubt(&env, 5204);
    let bytes = read_file(&env.path(&rel));
    let twin1 = add_undo_import_copy(&env, &sha, &bytes, "undo-mixed-unreadable.png");
    let _twin2 = add_undo_import_copy(&env, &sha, &bytes, "undo-mixed-proved.png");
    let guard = common::hold_unreadable(&twin1);
    if fs::read(&twin1).is_ok() {
        eprintln!("skipping unreadable assertion under a privileged user");
        return;
    }
    assert_undo_import_result(&env, &state, id, &rel, &sha, &qr_before, &ocr_before, true);
    drop(guard);
}

#[test]
fn qr_not_code_wrong_doubt_record_is_hidden_until_the_picture_returns() {
    let env = Env::new("qr-not-code-doubt-harmless");
    let (state, id, rel, sha, record_before) = setup_qr_not_code_doubt(&env, 5105);
    let bytes = read_file(&env.path(&rel));
    let twin = env.root.join("Inbox/not-indexed-unreadable.png");
    write_file(&twin, &bytes);
    let guard = common::hold_unreadable(&twin);
    if fs::read(&twin).is_ok() {
        eprintln!("skipping unreadable assertion under a privileged user");
        return;
    }
    state.qr_not_code(id).expect("not code while doubt");
    drop(guard);
    let _changed = common::rewrite_same_size_and_time(&twin, &bytes);

    assert_eq!(read_file(&record_path(&env.root, &sha)), record_before);
    assert!(
        state.qr_list().expect("qr list").is_empty(),
        "the kept record is not listed while its picture is in Inbox"
    );
    assert!(state
        .get_file(id)
        .expect("moved row")
        .path
        .starts_with("Inbox/"));

    state.undo_filing(id).expect("Undo brings the picture back");
    assert_eq!(state.get_file(id).expect("restored row").path, rel);
    let listed = state.qr_list().expect("qr list after return");
    assert!(
        listed.iter().any(|record| record.sha256 == sha),
        "the kept record is found again when the picture returns"
    );
}

#[test]
fn undo_import_wrong_doubt_leftovers_are_harmless_and_found_on_reimport() {
    let env = Env::new("qr-undo-doubt-harmless");
    let source = env.src("undo-doubt-5205.png");
    let (state, id, rel, sha, qr_before, ocr_before) = setup_undo_import_doubt(&env, 5205);
    let bytes = read_file(&env.path(&rel));
    let twin = env.root.join("Inbox/undo-not-indexed-unreadable.png");
    write_file(&twin, &bytes);
    let guard = common::hold_unreadable(&twin);
    if fs::read(&twin).is_ok() {
        eprintln!("skipping unreadable assertion under a privileged user");
        return;
    }
    let undo = state.undo_import(vec![id]).expect("undo while doubt");
    assert_eq!(undo.removed, vec![id]);
    drop(guard);
    let _changed = common::rewrite_same_size_and_time(&twin, &bytes);

    assert_eq!(read_file(&record_path(&env.root, &sha)), qr_before);
    assert_eq!(
        read_file(&ligpit_lib::metadata::ocr_path(&env.root, &sha)),
        ocr_before
    );
    assert!(state.qr_list().expect("qr list").is_empty());
    let db = db::Db::open(&env.app_data).expect("open index");
    assert!(db.files_by_sha(&sha).expect("rows by sha").is_empty());
    drop(db);

    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("re-import the same paper");
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].status, ImportStatus::Imported);
    assert_eq!(imported[0].sha256.as_deref(), Some(sha.as_str()));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(state
        .qr_list()
        .expect("qr list after re-import")
        .iter()
        .any(|record| record.sha256 == sha));
    assert_eq!(read_file(&record_path(&env.root, &sha)), qr_before);
    assert_eq!(
        read_file(&ligpit_lib::metadata::ocr_path(&env.root, &sha)),
        ocr_before
    );
}

#[test]
fn undo_import_with_a_missing_shelf_folder_removes_saved_reading() {
    let env = Env::new("qr-undo-missing-shelf");
    let (state, id, rel, sha, qr_before, ocr_before) = setup_undo_import_doubt(&env, 5206);
    let empty_shelf = env.root.join("Medical");
    assert!(empty_shelf.is_dir());
    fs::remove_dir(&empty_shelf).expect("delete an empty shelf folder");
    assert!(!empty_shelf.exists());
    assert_undo_import_result(&env, &state, id, &rel, &sha, &qr_before, &ocr_before, false);
    assert!(!ligpit_lib::metadata::ocr_path(&env.root, &sha).exists());
}
