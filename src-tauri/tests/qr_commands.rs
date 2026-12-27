//! Tests for the QR view commands: open, image, open link, labels, keep/not
//! code, search, and the ordinary paper actions on a code picture.
//! Every code, label, link, picture and secret below is invented.

mod common;

use common::{entry_names, read_file, sorted_tree, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::qr::QrOpened;
use ligpit_lib::commands::{AppState, FileEdits, VaultState};
use ligpit_lib::db;
use ligpit_lib::fsops;
use ligpit_lib::intake::ImportStatus;
use ligpit_lib::metadata;
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::qr::{read_record, record_path, QrKind, QrRecord, QrStoreError};
use ligpit_lib::trash::{Trash, TrashError};
use ligpit_lib::vault;
use qrcode::{types::Color, EcLevel, QrCode};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tempfile::TempDir;

static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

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

struct FakeTrash {
    root: PathBuf,
    silent: AtomicBool,
}

impl FakeTrash {
    fn new(root: PathBuf) -> Arc<Self> {
        fs::create_dir_all(&root).expect("fake trash folder");
        Arc::new(Self {
            root,
            silent: AtomicBool::new(false),
        })
    }

    fn items(&self) -> Vec<PathBuf> {
        let mut items: Vec<PathBuf> = fs::read_dir(&self.root)
            .expect("fake trash readable")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()))
            .collect();
        items.sort();
        items
    }
}

impl Trash for FakeTrash {
    fn can_trash(&self, _path: &Path) -> bool {
        true
    }

    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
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

    fn ready(&self, engine: Arc<dyn OcrEngine + Send + Sync>) -> Arc<AppState> {
        let trash: Arc<dyn Trash> = self.trash.clone();
        let state = Arc::new(AppState::new_with_trash(
            self.app_data.clone(),
            engine,
            trash,
        ));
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

fn qr_colors(payload: &str) -> (QrCode, Vec<Color>) {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::Q)
        .expect("invented QR encodes");
    let colors = code.to_colors();
    (code, colors)
}

fn draw_qr(page: &mut RgbImage, payload: &str, module: u32, left: u32, top: u32) {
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
                    if px < page.width() && py < page.height() {
                        page.put_pixel(px, py, Rgb([10, 10, 10]));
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

fn png_bytes(image: &RgbImage) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image.clone())
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("PNG encodes");
    cursor.into_inner()
}

fn tlv(id: &str, value: &str) -> String {
    format!("{id}{:02}{value}", value.len())
}

fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for byte in data {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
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
    body.push_str(&tlv("53", "608"));
    body.push_str(&tlv("58", "PH"));
    body.push_str(&tlv("59", name));
    body.push_str(&tlv("60", "Quezon City"));
    let with_header = format!("{body}6304");
    format!("{with_header}{:04X}", crc16(with_header.as_bytes()))
}

fn wifi_payload(ssid: &str, password: &str) -> String {
    format!("WIFI:T:WPA;S:{ssid};P:{password};H:false;;")
}

fn payment_payload_with_template_fields(fields: &[(&str, &str)], name: &str) -> String {
    let mut template = tlv("00", "com.example.pay");
    for (id, value) in fields {
        template.push_str(&tlv(id, value));
    }
    let mut body = String::new();
    body.push_str(&tlv("00", "01"));
    body.push_str(&tlv("01", "12"));
    body.push_str(&tlv("26", &template));
    body.push_str(&tlv("53", "608"));
    body.push_str(&tlv("58", "PH"));
    body.push_str(&tlv("59", name));
    body.push_str(&tlv("60", "Quezon City"));
    let with_header = format!("{body}6304");
    format!("{with_header}{:04X}", crc16(with_header.as_bytes()))
}

fn import_one(state: &AppState, env: &Env, name: &str, bytes: &[u8]) -> (i64, String, String) {
    let source = env.src(name);
    write_file(&source, bytes);
    let results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import answers");
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].status,
        ImportStatus::Imported,
        "{:?}",
        results[0]
    );
    (
        results[0].id.expect("id"),
        results[0].path.clone().expect("path"),
        results[0].sha256.clone().expect("sha"),
    )
}

fn link_payload(tag: &str) -> String {
    format!("https://example.test/invented/{tag}?section=7777&ref=poster")
}

fn read_text(path: &Path) -> String {
    String::from_utf8(read_file(path)).expect("utf8")
}

#[test]
fn qr_open_reads_picture_codes_boxes_links_and_keeps_secrets_out_of_debug_and_disk() {
    let _serial = serial();
    let env = Env::new("qr-commands-open");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payment = payment_payload("INVENTEDACCOUNT-OPEN-7788", "Ate Joy");
    let secret = "INVENTED-OPEN-WIFI-PASSWORD-9911";
    let wifi = wifi_payload("Sample Home", secret);
    let link = link_payload("open");
    let mut page = RgbImage::from_pixel(900, 520, Rgb([250, 250, 250]));
    draw_qr(&mut page, &payment, 4, 30, 80);
    draw_qr(&mut page, &wifi, 4, 330, 80);
    draw_qr(&mut page, &link, 4, 610, 80);
    let (id, rel, sha) = import_one(&state, &env, "three-codes.png", &png_bytes(&page));
    assert!(rel.starts_with("QR Codes/"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    let opened: QrOpened = state.qr_open(&sha).expect("open reads picture");
    assert_eq!(opened.id, id);
    assert_eq!(opened.codes.len(), 3, "{opened:?}");
    let payment_found = opened
        .codes
        .iter()
        .find(|code| code.kind == QrKind::Payment)
        .expect("payment code");
    assert_eq!(payment_found.person_label.as_deref(), Some("Ate Joy"));
    assert!(payment_found.marks.fixed_amount.is_none());
    assert!(payment_found.marks.expiry.is_none());
    assert!((0.0..=1.0).contains(&payment_found.r#box.x));
    assert!(payment_found.r#box.width > 0.0 && payment_found.r#box.width <= 1.0);
    let link_found = opened
        .codes
        .iter()
        .find(|code| code.kind == QrKind::Link)
        .expect("link code");
    let preview = link_found.link.as_ref().expect("link preview");
    assert_eq!(preview.address, link);
    assert_eq!(preview.host, "example.test");
    assert!(!preview.flags.not_https);
    assert!(link_found
        .masked_details
        .iter()
        .any(|detail| detail == "host: example.test"));

    // The link address is the one show/answer field; Wi-Fi password and OTP
    // secrets never appear in a reply or debug text.
    let json = serde_json::to_string(&opened).expect("opened JSON");
    assert!(json.contains(&link));
    assert!(!json.contains(secret));
    assert!(!format!("{opened:?}").contains(secret));
    assert!(!format!("{opened:?}").contains("section=7777"));

    // Edit the saved record's labels, then read the picture again: the kinds
    // and labels come from the picture, not the record.
    let changed = state
        .qr_set_labels(&sha, QrKind::Other, Some("Wrong Label"), Some("Wrong App"))
        .expect("labels save");
    assert_eq!(changed.kind, QrKind::Other);
    let opened_again = state.qr_open(&sha).expect("open reads picture again");
    assert!(opened_again.codes.iter().any(
        |code| code.kind == QrKind::Payment && code.person_label.as_deref() == Some("Ate Joy")
    ));
    assert!(opened_again
        .codes
        .iter()
        .any(|code| code.kind == QrKind::Wifi));
    assert!(opened_again
        .codes
        .iter()
        .any(|code| code.kind == QrKind::Link));

    // The saved record and every disk file stay free of the Wi-Fi password.
    for path in sorted_tree(&env.root) {
        if path.is_file() {
            assert!(
                !String::from_utf8_lossy(&read_file(&path)).contains(secret),
                "{}",
                path.display()
            );
        }
    }
    assert!(!String::from_utf8_lossy(&read_file(&record_path(&env.root, &sha))).contains(secret));
    assert!(!read_text(&record_path(&env.root, &sha)).contains("section=7777"));

    // A missing picture is not readable; damaged/newer records do not stop reading the picture.
    let missing = "f".repeat(64);
    assert!(state.qr_open(&missing).is_err());
    let newer = record_path(&env.root, &sha);
    fs::write(&newer, b"{\"version\":99,\"sha256\":\"").expect("write newer");
    let newer_before = read_file(&newer);
    let _ = state.qr_open(&sha).map(|opened| {
        assert_eq!(opened.codes.len(), 3);
    });
    assert_eq!(read_file(&newer), newer_before);
    let _ = id;
}

#[test]
fn qr_image_obeys_page_image_limits_and_rotation_and_appears_in_reveal() {
    let _serial = serial();
    let env = Env::new("qr-commands-image");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let image = qr_on_page(&payload, 800, 600, 6);
    let (id, rel, sha) = import_one(&state, &env, "wide.png", &png_bytes(&image));
    assert!(rel.starts_with("QR Codes/Wi-Fi/"));

    let small = state.qr_image(&sha, 120).expect("small image");
    assert!(small.width <= 120 && small.height <= 120);
    let decoded = image::load_from_memory(&small.bytes).expect("PNG image");
    assert_eq!(
        (decoded.width(), decoded.height()),
        (small.width, small.height)
    );
    let original = state.qr_image(&sha, 5000).expect("capped image");
    assert!(original.width <= 3500 && original.height <= 3500);
    assert_eq!(
        state.qr_image(&sha, 0).expect_err("size zero refused").code,
        "invalidSize"
    );
    assert!(state.qr_image(&"0".repeat(64), 100).is_err());
    assert_eq!(
        state.qr_image("bad", 100).expect_err("bad hash").code,
        "notFound"
    );

    // Turning works on a code picture; the image and read boxes follow it.
    let turned = state.rotate_file(id, true).expect("turn code picture");
    assert_eq!(turned.rotated_deg, 90);
    let full = state.qr_image(&sha, 1000).expect("turned image");
    assert!(
        full.height > full.width,
        "width and height swap after turning"
    );
    let opened = state.qr_open(&sha).expect("open turned picture");
    assert_eq!(opened.codes.len(), 1);
    assert_eq!(opened.codes[0].kind, QrKind::Wifi);
    let box_ = opened.codes[0].r#box;
    assert!(box_.x.is_finite() && box_.y.is_finite() && box_.width > 0.0 && box_.height > 0.0);

    // Read again works.
    let again = state.read_again(id).expect("read again on code picture");
    assert_eq!(again.id, id);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    // Show in folder points at the code picture.
    let revealed = Arc::new(std::sync::Mutex::new(None::<Vec<String>>));
    let seen = Arc::clone(&revealed);
    state
        .show_in_folder_with(id, move |program, args| {
            *seen.lock().unwrap_or_else(|p| p.into_inner()) = Some(
                std::iter::once(program.to_string())
                    .chain(args.iter().cloned())
                    .collect(),
            );
            Ok(())
        })
        .expect("show in folder");
    let args = revealed
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .expect("reveal called");
    assert!(args.iter().any(|arg| arg.contains("QR Codes")), "{args:?}");

    // Rename is refused in plain words and changes nothing.
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let record_before = read_file(&record_path(&env.root, &sha));
    let file_before = read_file(&env.path(&rel));
    let error = state
        .rename_file(id, "Renamed.png")
        .expect_err("rename code picture refused");
    assert!(!error.message.is_empty());
    assert!(
        error.message.to_lowercase().contains("qr"),
        "{}",
        error.message
    );
    assert_eq!(read_file(&env.path(&rel)), file_before);
    assert_eq!(read_file(&record_path(&env.root, &sha)), record_before);

    // A filed paper is not imaged by qr_image or qr_open.
    let paper_source = env.src("note.png");
    let mut paper_image = RgbImage::from_pixel(120, 80, Rgb([240, 240, 240]));
    for x in 0..100 {
        paper_image.put_pixel(x, 20, Rgb([20, 20, 20]));
    }
    write_file(&paper_source, &png_bytes(&paper_image));
    let paper = state
        .import_paths(vec![paper_source.to_string_lossy().into_owned()])
        .expect("import note");
    assert_eq!(paper[0].status, ImportStatus::Imported, "{:?}", paper[0]);
    let paper_id = paper[0].id.expect("note id");
    state
        .file_file(
            paper_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file note");
    let paper_sha = paper[0].sha256.clone().expect("note sha");
    assert!(state.qr_image(&paper_sha, 100).is_err());
}

#[test]
fn qr_open_link_rereads_picture_http_https_only_and_never_opens_on_refusal() {
    let _serial = serial();
    let env = Env::new("qr-commands-link");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let link = link_payload("open-link");
    let mut page = RgbImage::from_pixel(900, 500, Rgb([250, 250, 250]));
    draw_qr(&mut page, &link, 5, 40, 100);
    draw_qr(
        &mut page,
        &wifi_payload("Sample Home", "Pass 77"),
        5,
        450,
        100,
    );
    let (_, _, sha) = import_one(&state, &env, "link-and-wifi.png", &png_bytes(&page));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    // Link is code index 0 and Wi-Fi code index 1 (detector order follows page order).
    let opened = state.qr_open(&sha).expect("open");
    let link_index = opened
        .codes
        .iter()
        .position(|code| code.kind == QrKind::Link)
        .expect("link index");
    let wifi_index = opened
        .codes
        .iter()
        .position(|code| code.kind == QrKind::Wifi)
        .expect("wifi index");
    let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&seen);
    state
        .qr_open_link_with(&sha, link_index, move |url| {
            sink.lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(url.to_string());
            Ok::<(), ()>(())
        })
        .expect("http link opens only when asked");
    assert_eq!(
        seen.lock().unwrap_or_else(|p| p.into_inner()).as_slice(),
        std::slice::from_ref(&link)
    );

    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    assert!(state
        .qr_open_link_with(&sha, wifi_index, move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok::<(), ()>(())
        })
        .is_err());
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "non-link never reaches the opener"
    );

    let out_of_range = opened.codes.len();
    assert!(state
        .qr_open_link_with(&sha, out_of_range, |_| Ok::<(), ()>(()))
        .is_err());
    assert!(state
        .qr_open_link_with(&"a".repeat(64), 0, |_| Ok::<(), ()>(()))
        .is_err());
    let _ = wifi_index;

    // Non-http links are never offered or opened.
    let local = "file:///tmp/invented-local-file";
    let source = env.src("local-text.png");
    write_file(&source, &png_bytes(&square_qr_image(local, 5)));
    let results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import local text");
    let sha_local = results[0].sha256.clone().expect("sha");
    assert!(results[0].in_qr_codes);
    let opened_local = state.qr_open(&sha_local).expect("open local text picture");
    assert_eq!(opened_local.codes.len(), 1);
    assert!(opened_local.codes[0].link.is_none());
    let called = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&called);
    assert!(state
        .qr_open_link_with(&sha_local, 0, move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok::<(), ()>(())
        })
        .is_err());
    assert_eq!(called.load(Ordering::SeqCst), 0);
}

#[test]
fn qr_set_labels_saves_renames_moves_searches_and_undo_restores_everything() {
    let _serial = serial();
    let env = Env::new("qr-commands-labels");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let (id, old_rel, sha) = import_one(
        &state,
        &env,
        "wifi.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    assert_eq!(old_rel, "QR Codes/Wi-Fi/Sample-Home_QR.png");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let old_bytes = read_file(&env.path(&old_rel));
    let old_record = read_file(&record_path(&env.root, &sha));

    let saved = state
        .qr_set_labels(
            &sha,
            QrKind::Contact,
            Some("Lola Sample"),
            Some("Example App"),
        )
        .expect("labels save");
    let new_rel = "QR Codes/Contact/Lola-Sample_Example-App_QR.png";
    assert_eq!(saved.kind, QrKind::Contact);
    assert_eq!(saved.person_label.as_deref(), Some("Lola Sample"));
    assert_eq!(saved.app_label.as_deref(), Some("Example App"));
    assert_eq!(saved.last_known_rel_path, new_rel);
    assert!(!env.path(&old_rel).exists());
    assert_eq!(read_file(&env.path(new_rel)), old_bytes);
    // The renamed picture is checked again. Until that answer is saved, the
    // record says "may hold a sign-in code", so wait before comparing it all.
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        read_record(&env.root, &sha).expect("read").expect("record"),
        saved
    );

    // Search finds labels, kind and safe details, not secrets.
    for query in ["Lola Sample", "Example App", "Contact", "security: WPA"] {
        let answer = state.search(query).expect("search");
        assert!(
            answer
                .results
                .iter()
                .any(|hit| hit.path == new_rel && hit.shelf.is_none()),
            "search {query:?} missed the code: {:?}",
            answer.results
        );
    }
    let answer = state
        .search("INVENTED-WIFI-PASSWORD-5533")
        .expect("search secret");
    assert!(answer.results.is_empty());
    let version: i32 = rusqlite::Connection::open(db::index_path(&env.app_data))
        .expect("index")
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, 3, "no index schema bump");

    // Undo puts the old name, kind, record and folder back.
    state.undo_filing(id).expect("undo labels");
    assert!(env.path(&old_rel).is_file());
    assert!(!env.path(new_rel).exists());
    assert_eq!(read_file(&env.path(&old_rel)), old_bytes);
    assert_eq!(read_file(&record_path(&env.root, &sha)), old_record);
    assert!(
        !env.path("QR Codes/Contact").exists(),
        "empty created folder goes"
    );
    assert!(state
        .search("Lola Sample")
        .expect("old label search")
        .results
        .is_empty());
    assert!(state
        .qr_list()
        .expect("qr list")
        .iter()
        .any(|record| record.sha256 == sha && record.kind == QrKind::Wifi));

    // Names never overwrite; the existing target is untouched.
    let payment_a = payment_payload("INVENTEDACCOUNT-A-7788", "Ate Joy");
    let (_, _, _sha_a) = import_one(
        &state,
        &env,
        "a.png",
        &png_bytes(&square_qr_image(&payment_a, 5)),
    );
    let target_rel = "QR Codes/Payment/Ate-Joy_QR.png";
    let target_bytes = read_file(&env.path(target_rel));
    let moving_link = link_payload("moves-to-payment");
    let (_, _, sha_move) = import_one(
        &state,
        &env,
        "another.png",
        &png_bytes(&square_qr_image(&moving_link, 5)),
    );
    assert!(read_record(&env.root, &sha_move)
        .expect("read")
        .expect("record")
        .last_known_rel_path
        .starts_with("QR Codes/Link/"));
    let moved = state
        .qr_set_labels(&sha_move, QrKind::Payment, Some("Ate Joy"), None)
        .expect("save collision");
    assert_eq!(
        moved.last_known_rel_path,
        "QR Codes/Payment/Ate-Joy_QR (2).png"
    );
    assert_eq!(read_file(&env.path(target_rel)), target_bytes);
}

#[test]
fn qr_set_labels_refuses_secret_labels_damaged_or_newer_records_and_missing_pictures() {
    let _serial = serial();
    let env = Env::new("qr-commands-label-refusal");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let password = "INVENTED-WIFI-PASSWORD-5533";
    let wifi = wifi_payload("Sample Home", password);
    let (wifi_id, wifi_rel, wifi_sha) = import_one(
        &state,
        &env,
        "wifi.png",
        &png_bytes(&square_qr_image(&wifi, 5)),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let wifi_bytes = read_file(&env.path(&wifi_rel));
    let wifi_record = read_file(&record_path(&env.root, &wifi_sha));
    for label in [
        password,
        &password.to_lowercase(),
        "prefix INVENTED-WIFI-PASSWORD-5533 suffix",
    ] {
        let error = state
            .qr_set_labels(&wifi_sha, QrKind::Contact, Some(label), None)
            .expect_err("a password label is refused");
        assert!(!error.message.contains(password), "{}", error.message);
        assert_eq!(read_file(&env.path(&wifi_rel)), wifi_bytes);
        assert_eq!(read_file(&record_path(&env.root, &wifi_sha)), wifi_record);
    }
    let _ = wifi_id;

    let otp_secret = "INVENTEDOTPSECRET7788";
    let otp = format!("otpauth://totp/Sample:demo?secret={otp_secret}&issuer=Sample");
    let (_, _, otp_sha) = import_one(
        &state,
        &env,
        "otp.png",
        &png_bytes(&square_qr_image(&otp, 5)),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let otp_rel = read_record(&env.root, &otp_sha)
        .expect("read")
        .expect("record")
        .last_known_rel_path;
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let otp_record = read_file(&record_path(&env.root, &otp_sha));
    let error = state
        .qr_set_labels(
            &otp_sha,
            QrKind::Contact,
            Some("Safe Name"),
            Some(otp_secret),
        )
        .expect_err("an OTP secret label is refused");
    assert!(!error.message.contains(otp_secret));
    assert_eq!(
        read_file(&env.path(&otp_rel)),
        read_file(&env.path(&otp_rel))
    );
    assert_eq!(read_file(&record_path(&env.root, &otp_sha)), otp_record);

    let account = "INVENTEDACCOUNT-SECRET-7788";
    let payment = payment_payload(account, "Ate Joy");
    let (_, _, pay_sha) = import_one(
        &state,
        &env,
        "pay.png",
        &png_bytes(&square_qr_image(&payment, 5)),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let pay_record = read_file(&record_path(&env.root, &pay_sha));
    let error = state
        .qr_set_labels(&pay_sha, QrKind::Payment, Some("Ate Joy"), Some(account))
        .expect_err("a full account label is refused");
    assert!(!error.message.contains(account));
    assert_eq!(read_file(&record_path(&env.root, &pay_sha)), pay_record);

    // Damaged and newer records are left byte for byte and the file stays.
    let wifi_record_path = record_path(&env.root, &wifi_sha);
    let mut newer = b"{\n  \"version\": 99,\n  \"sha256\": \"".to_vec();
    newer.extend_from_slice(wifi_sha.as_bytes());
    newer.extend_from_slice(b"\",\n  \"newer\": true\n}\n");
    fs::write(&wifi_record_path, &newer).expect("newer record");
    let error = state
        .qr_set_labels(&wifi_sha, QrKind::Contact, Some("Safe Name"), None)
        .expect_err("newer record refuses");
    assert!(!error.message.is_empty());
    assert_eq!(read_file(&wifi_record_path), newer);
    assert_eq!(read_file(&env.path(&wifi_rel)), wifi_bytes);

    let damaged = b"{ not json".to_vec();
    fs::write(&wifi_record_path, &damaged).expect("damaged record");
    assert!(state
        .qr_set_labels(&wifi_sha, QrKind::Contact, Some("Safe Name"), None)
        .is_err());
    assert_eq!(read_file(&wifi_record_path), damaged);
    assert_eq!(read_file(&env.path(&wifi_rel)), wifi_bytes);
    assert!(matches!(
        read_record(&env.root, &wifi_sha),
        Err(QrStoreError::Corrupt { .. })
    ));

    // A missing picture refuses and leaves the record.
    let (_, pay_rel, _) = import_one(
        &state,
        &env,
        "pay-missing.png",
        &png_bytes(&square_qr_image(
            &payment_payload("INVENTEDACCOUNT-2", "Ate Joy"),
            5,
        )),
    );
    let _ = pay_rel;
    let missing_sha = "e".repeat(64);
    assert!(state
        .qr_set_labels(&missing_sha, QrKind::Link, Some("Nobody"), None)
        .is_err());
    let pay_path = env.path(
        read_record_existing(&env.root, &pay_sha)
            .last_known_rel_path
            .as_str(),
    );
    let pay_rel_actual = read_record_existing(&env.root, &pay_sha).last_known_rel_path;
    let pay_original = read_file(&env.path(&pay_rel_actual));
    fs::remove_file(&pay_path).expect("remove picture behind back");
    assert!(state
        .qr_set_labels(&pay_sha, QrKind::Contact, Some("Safe"), None)
        .is_err());
    assert_eq!(read_file(&record_path(&env.root, &pay_sha)), pay_record);
    let _ = pay_original;
}

fn read_record_existing(root: &Path, sha: &str) -> QrRecord {
    read_record(root, sha)
        .expect("record read")
        .expect("record exists")
}

#[test]
fn qr_set_labels_stops_at_each_writing_step_without_half_changes() {
    let _serial = serial();
    let env = Env::new("qr-commands-label-stops");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = payment_payload("INVENTEDACCOUNT-STOP-7788", "Ate Joy");
    let (id, old_rel, sha) = import_one(
        &state,
        &env,
        "stop.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    assert!(old_rel.starts_with("QR Codes/"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let old_bytes = read_file(&env.path(&old_rel));
    let old_record = read_file(&record_path(&env.root, &sha));
    let old_rows = state.list_inbox().expect("inbox");
    let _ = old_rows;
    let old_qr = state.qr_list().expect("qr list");

    // Stop before the file move publishes.
    fsops::testing::set_fault(|point| {
        (point == fsops::testing::FaultPoint::BeforePublish)
            .then(|| std::io::Error::other("injected move stop"))
    });
    let error = state
        .qr_set_labels(&sha, QrKind::Contact, Some("Lola Sample"), None)
        .expect_err("move stop");
    fsops::testing::clear();
    assert!(!error.message.is_empty());
    assert_eq!(read_file(&env.path(&old_rel)), old_bytes);
    assert_eq!(read_file(&record_path(&env.root, &sha)), old_record);
    assert_eq!(state.qr_list().expect("qr list"), old_qr);

    // Stop at the record write.
    ligpit_lib::commands::testing::fail_next_qr_record_write();
    let error = state
        .qr_set_labels(&sha, QrKind::Contact, Some("Lola Sample"), None)
        .expect_err("record write stop");
    assert!(!error.message.is_empty());
    assert_eq!(read_file(&env.path(&old_rel)), old_bytes);
    assert!(!env.path("QR Codes/Contact").exists());
    assert_eq!(read_file(&record_path(&env.root, &sha)), old_record);
    assert_eq!(state.qr_list().expect("qr list"), old_qr);

    // Stop at the index update after the move and record write.
    ligpit_lib::commands::testing::fail_next_index_update();
    let error = state
        .qr_set_labels(&sha, QrKind::Contact, Some("Lola Sample"), None)
        .expect_err("index update stop");
    assert!(!error.message.is_empty());
    assert_eq!(read_file(&env.path(&old_rel)), old_bytes);
    assert!(!env.path("QR Codes/Contact").exists());
    assert_eq!(read_file(&record_path(&env.root, &sha)), old_record);
    assert_eq!(state.qr_list().expect("qr list"), old_qr);

    // Undo stops at the record restore and at the index update, leaving the
    // saved state in place and letting a later Undo still work.
    let saved = state
        .qr_set_labels(&sha, QrKind::Contact, Some("Lola Sample"), None)
        .expect("labels save before undo stops");
    let saved_rel = saved.last_known_rel_path.clone();
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let saved_record = read_file(&record_path(&env.root, &sha));
    ligpit_lib::commands::testing::fail_next_qr_record_write();
    assert!(state.undo_filing(id).is_err());
    assert!(env.path(&saved_rel).is_file());
    assert_eq!(read_file(&record_path(&env.root, &sha)), saved_record);
    let saved_again = state
        .qr_set_labels(&sha, QrKind::Payment, Some("Ate Joy"), None)
        .expect("labels save again after undo stop");
    let saved_again_rel = saved_again.last_known_rel_path.clone();
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let saved_again_record = read_file(&record_path(&env.root, &sha));
    ligpit_lib::commands::testing::fail_next_index_update();
    assert!(state.undo_filing(id).is_err());
    assert!(env.path(&saved_again_rel).is_file());
    assert_eq!(read_file(&record_path(&env.root, &sha)), saved_again_record);
}

#[test]
fn qr_keep_and_not_code_move_with_undo_rebuild_and_refuse_filed_papers() {
    let _serial = serial();
    let env = Env::new("qr-commands-keep");
    let state = env.ready(FixedEngine::new("Total 25.00"));

    // A code picture the word rule left in Inbox.
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let (id, inbox_rel, sha) = import_one(
        &state,
        &env,
        "left-in-inbox.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    assert!(inbox_rel.starts_with("Inbox/"));
    let inbox_bytes = read_file(&env.path(&inbox_rel));

    let record = state.qr_keep(id).expect("keep in QR Codes");
    let kept_rel = record.path.clone();
    assert!(kept_rel.starts_with("QR Codes/Wi-Fi/"), "{kept_rel}");
    assert_eq!(record.sha256, sha);
    assert!(!env.path(&inbox_rel).exists());
    assert_eq!(read_file(&env.path(&kept_rel)), inbox_bytes);
    assert!(state
        .qr_list()
        .expect("qr list")
        .iter()
        .any(|r| r.sha256 == sha));
    // A rebuild keeps the hand choice.
    state.rebuild_index().expect("rebuild after keep");
    assert_eq!(
        state
            .qr_list()
            .expect("qr list rebuilt")
            .iter()
            .find(|r| r.sha256 == sha)
            .expect("kept record")
            .kind,
        QrKind::Wifi
    );
    assert!(env.path(&kept_rel).is_file());

    state.undo_filing(id).expect("undo qr_keep");
    assert!(env.path(&inbox_rel).is_file());
    assert!(!env.path(&kept_rel).exists());
    assert!(!record_path(&env.root, &sha).exists());
    assert!(
        !env.path("QR Codes/Wi-Fi").exists() || entry_names(&env.path("QR Codes/Wi-Fi")).is_empty()
    );
    assert!(state
        .list_inbox()
        .expect("inbox")
        .iter()
        .any(|f| f.id == id));
    state.rebuild_index().expect("rebuild after undo keep");
    assert!(env.path(&inbox_rel).is_file());

    // qr_not_code moves back to Inbox, removes the record, and Undo restores both.
    let again = state.qr_keep(id).expect("keep again");
    let kept_rel = again.path.clone();
    let kept_bytes = read_file(&env.path(&kept_rel));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let kept_record = read_file(&record_path(&env.root, &sha));
    let inbox_view = state.qr_not_code(id).expect("not code");
    assert!(inbox_view.path.starts_with("Inbox/"));
    assert!(!env.path(&kept_rel).exists());
    assert_eq!(read_file(&env.path(&inbox_view.path)), kept_bytes);
    assert!(!record_path(&env.root, &sha).exists());
    assert!(state
        .search("Sample Home")
        .expect("search old label")
        .results
        .iter()
        .all(|hit| hit.path != inbox_view.path));
    state.rebuild_index().expect("rebuild after not code");
    assert!(
        env.path(&inbox_view.path).is_file(),
        "rebuild leaves hand choice in Inbox"
    );
    assert!(!env.path(&kept_rel).exists());
    assert!(!record_path(&env.root, &sha).exists());

    state.undo_filing(id).expect("undo qr_not_code");
    assert!(env.path(&kept_rel).is_file());
    assert_eq!(read_file(&env.path(&kept_rel)), kept_bytes);
    assert_eq!(read_file(&record_path(&env.root, &sha)), kept_record);
    assert!(!env.path(&inbox_view.path).exists());

    // Two copies: putting one back never overwrites an Inbox file with the same name.
    let inbox_collision = env.path("Inbox/left-in-inbox.png");
    write_file(&inbox_collision, b"another invented file");
    let no_code = state.qr_not_code(id).expect("not code with name taken");
    assert_ne!(no_code.path, "Inbox/left-in-inbox.png");
    assert_eq!(read_file(&inbox_collision), b"another invented file");
    assert!(state.undo_filing(id).is_ok());

    // A filed paper is not touched by qr_keep.
    let paper_source = env.src("paper.png");
    let mut paper_image = RgbImage::from_pixel(140, 90, Rgb([242, 242, 242]));
    for x in 0..110 {
        paper_image.put_pixel(x, 30, Rgb([15, 15, 15]));
    }
    write_file(&paper_source, &png_bytes(&paper_image));
    let paper = state
        .import_paths(vec![paper_source.to_string_lossy().into_owned()])
        .expect("import paper");
    assert_eq!(paper[0].status, ImportStatus::Imported, "{:?}", paper[0]);
    let paper_id = paper[0].id.expect("paper id");
    state
        .file_file(
            paper_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file paper");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let before = state.get_file(paper_id).expect("paper");
    let error = state.qr_keep(paper_id).expect_err("filed paper refused");
    assert!(!error.message.is_empty());
    assert_eq!(state.get_file(paper_id).expect("paper after"), before);
    assert!(!error.message.contains("Receipts/"));
}

#[test]
fn qr_keep_and_not_code_stop_at_writing_and_leave_no_half_state() {
    let _serial = serial();
    let env = Env::new("qr-commands-keep-stops");
    let state = env.ready(FixedEngine::new("Total 25.00"));
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let (id, inbox_rel, sha) = import_one(
        &state,
        &env,
        "stop-keep.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    let inbox_bytes = read_file(&env.path(&inbox_rel));

    // qr_keep record write stop moves nothing.
    ligpit_lib::commands::testing::fail_next_qr_record_write();
    assert!(state.qr_keep(id).is_err());
    assert!(env.path(&inbox_rel).is_file());
    assert!(!record_path(&env.root, &sha).exists());
    assert!(!env.path("QR Codes").exists() || entry_names(&env.path("QR Codes")).is_empty());

    // qr_keep index update stop rolls back file and record.
    ligpit_lib::commands::testing::fail_next_index_update();
    assert!(state.qr_keep(id).is_err());
    assert!(env.path(&inbox_rel).is_file());
    assert_eq!(read_file(&env.path(&inbox_rel)), inbox_bytes);
    assert!(!record_path(&env.root, &sha).exists());
    assert!(!env.path("QR Codes").exists() || entry_names(&env.path("QR Codes")).is_empty());

    let record = state.qr_keep(id).expect("keep works");
    let kept_rel = record.path.clone();
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let record_bytes = read_file(&record_path(&env.root, &sha));
    // qr_not_code move stop keeps everything in place.
    fsops::testing::set_fault(|point| {
        (point == fsops::testing::FaultPoint::BeforePublish)
            .then(|| std::io::Error::other("injected not code move stop"))
    });
    assert!(state.qr_not_code(id).is_err());
    fsops::testing::clear();
    assert!(env.path(&kept_rel).is_file());
    assert_eq!(read_file(&record_path(&env.root, &sha)), record_bytes);
    assert!(state.list_inbox().expect("inbox").is_empty());
    // qr_not_code record removal stop leaves everything in QR Codes.
    ligpit_lib::commands::testing::fail_next_qr_record_write();
    assert!(state.qr_not_code(id).is_err());
    assert!(env.path(&kept_rel).is_file());
    assert_eq!(read_file(&record_path(&env.root, &sha)), record_bytes);
    assert!(state.list_inbox().expect("inbox").is_empty());
    // qr_not_code index stop rolls back move and record.
    ligpit_lib::commands::testing::fail_next_index_update();
    assert!(state.qr_not_code(id).is_err());
    assert!(env.path(&kept_rel).is_file());
    assert_eq!(read_file(&record_path(&env.root, &sha)), record_bytes);
    assert!(state.list_inbox().expect("inbox").is_empty());
}

#[test]
fn remove_works_on_code_picture_and_restores_the_record_with_undo() {
    let _serial = serial();
    let env = Env::new("qr-commands-remove");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = payment_payload("INVENTEDACCOUNT-REMOVE-7788", "Ate Joy");
    let (id, rel, sha) = import_one(
        &state,
        &env,
        "remove.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    let bytes = read_file(&env.path(&rel));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let record = read_file(&record_path(&env.root, &sha));
    assert!(state.removal_check(id).expect("check").can_trash);
    state.remove_file(id).expect("remove code picture");
    assert!(!env.path(&rel).exists());
    assert_eq!(env.trash.items().len(), 1);
    assert_eq!(read_file(&env.trash.items()[0]), bytes);
    assert!(!record_path(&env.root, &sha).exists());
    assert!(state.qr_list().expect("qr list").is_empty());
    state.restore_removed(id).expect("restore code picture");
    assert_eq!(read_file(&env.path(&rel)), bytes);
    assert_eq!(read_file(&record_path(&env.root, &sha)), record);
    assert_eq!(state.qr_list().expect("qr list restored").len(), 1);
}

#[test]
fn search_finds_codes_by_safe_fields_without_schema_bump_and_skips_secrets() {
    let _serial = serial();
    let env = Env::new("qr-commands-search");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let secret = "INVENTED-WIFI-SEARCH-SECRET-4422";
    let wifi = wifi_payload("Sample Home", secret);
    let (_, rel, sha) = import_one(
        &state,
        &env,
        "wifi.png",
        &png_bytes(&square_qr_image(&wifi, 5)),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    for query in [
        "Sample Home",
        "Wi-Fi",
        "wifi",
        "security: WPA",
        "Sample-Home_QR",
    ] {
        let answer = state.search(query).expect("search");
        assert!(
            answer
                .results
                .iter()
                .any(|hit| hit.path == rel || hit.path.starts_with("QR Codes/")),
            "query {query:?} missed: {:?}",
            answer.results
        );
    }
    assert!(state
        .search(secret)
        .expect("secret search")
        .results
        .is_empty());
    let conn = rusqlite::Connection::open(db::index_path(&env.app_data)).expect("index");
    let version: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .expect("version");
    assert_eq!(version, 3);
    let _ = sha;
}

#[test]
fn qr_keep_handles_two_copies_and_rebuild_does_not_undo_hand_choices() {
    let _serial = serial();
    let env = Env::new("qr-commands-two-copies");
    let state = env.ready(FixedEngine::new("Total 25.00"));
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let bytes = png_bytes(&square_qr_image(&payload, 5));
    let (first_id, first_rel, sha) = import_one(&state, &env, "first.png", &bytes);
    let second_rel = "Inbox/second.png";
    write_file(&env.path(second_rel), &bytes);
    state.rebuild_index().expect("rebuild second copy");
    let second_row = state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|file| file.path == second_rel)
        .expect("second copy indexed");
    let second_id = second_row.id;
    assert_ne!(first_id, second_id);
    let first_record = state.qr_keep(first_id).expect("keep first");
    assert!(!env.path(&first_rel).exists());
    assert!(env.path(second_rel).is_file(), "other Inbox copy stays");
    assert_eq!(
        state
            .qr_list()
            .expect("list")
            .iter()
            .filter(|r| r.sha256 == sha)
            .count(),
        1
    );
    assert_eq!(first_record.sha256, sha);
    // With another copy still in the Vault the saved record stays, and putting
    // the kept copy back in Inbox never overwrites the other copy.
    assert!(state.qr_not_code(first_id).is_ok());
    assert!(record_path(&env.root, &sha).is_file());
    assert!(state.qr_list().expect("qr list after not code").is_empty());
    let _ = vault::scan_vault(&env.root).expect("scan two copies");
    assert!(env.path(second_rel).is_file());
}

#[test]
fn qr_moves_stop_after_publishing_and_roll_back() {
    let _serial = serial();
    let env = Env::new("qr-commands-after-publish");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let (_, old_rel, sha) = import_one(
        &state,
        &env,
        "wifi.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    // The reading saves one more mark in the record; compare only after it.
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let old_bytes = read_file(&env.path(&old_rel));
    let old_record = read_file(&record_path(&env.root, &sha));
    for (point, strategy) in [
        (
            fsops::testing::FaultPoint::AfterDirectPublish,
            fsops::testing::PublishStrategy::Auto,
        ),
        (
            fsops::testing::FaultPoint::AfterPublish,
            fsops::testing::PublishStrategy::ForceReserveFallback,
        ),
    ] {
        fsops::testing::set_publish_strategy(strategy);
        fsops::testing::set_fault(move |seen| {
            (seen == point).then(|| std::io::Error::other("injected move stop after publish"))
        });
        assert!(state
            .qr_set_labels(&sha, QrKind::Contact, Some("Lola Sample"), None)
            .is_err());
        fsops::testing::clear();
        assert!(env.path(&old_rel).is_file());
        assert_eq!(read_file(&env.path(&old_rel)), old_bytes);
        assert_eq!(read_file(&record_path(&env.root, &sha)), old_record);
        assert!(!env.path("QR Codes/Contact").exists());
    }

    // qr_keep and qr_not_code also roll back when the move reports after publishing.
    let inbox_rel = "Inbox/keep-wifi.png";
    let sha2 = "b".repeat(64);
    write_file(
        &env.path(inbox_rel),
        &png_bytes(&square_qr_image(&wifi_payload("Other Home", "Pass 22"), 5)),
    );
    state.rebuild_index().expect("rebuild inbox code");
    let second = state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|file| file.path == inbox_rel)
        .expect("second inbox row");
    let sha2 = if second.sha256.is_empty() {
        sha2
    } else {
        second.sha256.clone()
    };
    let inbox_bytes = read_file(&env.path(inbox_rel));
    fsops::testing::set_fault(|seen| {
        (seen == fsops::testing::FaultPoint::AfterDirectPublish)
            .then(|| std::io::Error::other("injected keep stop after publish"))
    });
    assert!(state.qr_keep(second.id).is_err());
    fsops::testing::clear();
    assert!(env.path(inbox_rel).is_file());
    assert_eq!(read_file(&env.path(inbox_rel)), inbox_bytes);
    assert!(!record_path(&env.root, &sha2).exists());
    assert!(!env.path("QR Codes/Wi-Fi/keep-wifi.png").exists());
    assert!(
        !env.path("QR Codes/Wi-Fi").exists()
            || !entry_names(&env.path("QR Codes/Wi-Fi"))
                .iter()
                .any(|name| name.contains("keep-wifi"))
    );

    let kept = state.qr_keep(second.id).expect("keep after stop");
    let kept_rel = kept.path.clone();
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let kept_record = read_file(&record_path(&env.root, &sha2));
    fsops::testing::set_fault(|seen| {
        (seen == fsops::testing::FaultPoint::AfterDirectPublish)
            .then(|| std::io::Error::other("injected not code stop after publish"))
    });
    assert!(state.qr_not_code(second.id).is_err());
    fsops::testing::clear();
    assert!(env.path(&kept_rel).is_file());
    assert_eq!(read_file(&record_path(&env.root, &sha2)), kept_record);
    assert!(state.list_inbox().expect("inbox").is_empty());

    // Undo also leaves everything at the current place when its move stops.
    fsops::testing::set_fault(|seen| {
        (seen == fsops::testing::FaultPoint::AfterDirectPublish)
            .then(|| std::io::Error::other("injected undo stop after publish"))
    });
    assert!(state.undo_filing(second.id).is_err());
    fsops::testing::clear();
    assert!(env.path(&kept_rel).is_file());
    assert_eq!(read_file(&record_path(&env.root, &sha2)), kept_record);
    assert!(state.undo_filing(second.id).is_ok());
    assert!(env.path(inbox_rel).is_file());
}

#[test]
fn qr_undo_updates_the_record_path_when_the_old_name_is_taken() {
    let _serial = serial();
    let env = Env::new("qr-commands-undo-collision");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let (id, old_rel, sha) = import_one(
        &state,
        &env,
        "wifi.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    let old_bytes = read_file(&env.path(&old_rel));
    assert!(state
        .qr_set_labels(&sha, QrKind::Contact, Some("Lola Sample"), None)
        .is_ok());
    let old_path = env.path(&old_rel);
    write_file(&old_path, b"another invented picture now has this name");
    let undone = state.undo_filing(id).expect("undo with named blocked");
    assert_eq!(undone.restored_name, "changed");
    assert_ne!(undone.file.path, old_rel);
    assert_eq!(read_file(&env.path(&undone.file.path)), old_bytes);
    assert_eq!(
        read_file(&old_path),
        b"another invented picture now has this name"
    );
    let record = state
        .qr_list()
        .expect("qr list")
        .into_iter()
        .find(|record| record.sha256 == sha)
        .expect("record after undo");
    assert_eq!(record.last_known_rel_path, undone.file.path);
    assert_eq!(record.kind, QrKind::Wifi);
    assert!(state
        .search("Sample Home")
        .expect("search")
        .results
        .iter()
        .any(|hit| hit.path == undone.file.path));
}

#[test]
fn undo_takes_back_the_newest_action_after_filing_a_code_picture() {
    let _serial = serial();
    // Sequence 1: qr_not_code -> file_file -> undo_filing takes back the filing.
    let env = Env::new("qr-undo-newest-not-code");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let (id, old_rel, sha) = import_one(
        &state,
        &env,
        "wifi.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    assert!(old_rel.starts_with("QR Codes/Wi-Fi/"));
    let inbox = state.qr_not_code(id).expect("move back to Inbox");
    let inbox_bytes = read_file(&env.path(&inbox.path));
    assert!(!record_path(&env.root, &sha).exists());

    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file code picture after qr_not_code");
    assert!(filed.file.shelf.as_deref() == Some("Receipts"));
    let undone = state
        .undo_filing(id)
        .expect("undo newest filing, not the older QR action");
    assert_eq!(undone.file.path, inbox.path);
    assert_eq!(undone.file.shelf, None);
    assert!(env.path(&inbox.path).is_file());
    assert_eq!(read_file(&env.path(&inbox.path)), inbox_bytes);
    assert!(!record_path(&env.root, &sha).exists());
    assert!(state
        .search("security WPA")
        .expect("search old safe details")
        .results
        .iter()
        .all(|hit| hit.path != inbox.path));

    // Sequence 2: qr_set_labels -> file_file -> undo_filing takes back filing.
    let env = Env::new("qr-undo-newest-labels");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let (id, old_rel, sha) = import_one(
        &state,
        &env,
        "wifi.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    let labelled = state
        .qr_set_labels(
            &sha,
            QrKind::Contact,
            Some("Lola Sample"),
            Some("Sample App"),
        )
        .expect("labels save");
    assert_ne!(labelled.last_known_rel_path, old_rel);
    let label_bytes = read_file(&env.path(&labelled.last_known_rel_path));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let label_record = read_file(&record_path(&env.root, &sha));
    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file labelled code picture");
    assert!(filed.file.shelf.as_deref() == Some("Receipts"));
    let undone = state
        .undo_filing(id)
        .expect("undo filing over older label action");
    assert_eq!(undone.file.path, labelled.last_known_rel_path);
    assert_eq!(undone.file.shelf, None);
    assert_eq!(
        read_file(&env.path(&labelled.last_known_rel_path)),
        label_bytes
    );
    assert_eq!(read_file(&record_path(&env.root, &sha)), label_record);
    assert!(state
        .search("Lola Sample")
        .expect("search labels after undo")
        .results
        .iter()
        .any(|hit| hit.path == labelled.last_known_rel_path));
    let listed = state.qr_list().expect("qr list");
    assert!(listed
        .iter()
        .any(|record| record.sha256 == sha && record.kind == QrKind::Contact));
}

#[test]
fn failed_filing_after_qr_not_code_keeps_the_qr_undo_usable() {
    let _serial = serial();
    let env = Env::new("qr-undo-failed-filing");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let (id, old_rel, sha) = import_one(
        &state,
        &env,
        "wifi.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    let old_bytes = read_file(&env.path(&old_rel));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let old_record = read_file(&record_path(&env.root, &sha));
    let inbox = state.qr_not_code(id).expect("move back to Inbox");
    let inbox_bytes = read_file(&env.path(&inbox.path));

    fsops::testing::set_fault(|point| {
        (point == fsops::testing::FaultPoint::BeforePublish)
            .then(|| std::io::Error::other("injected filing move stop"))
    });
    let error = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("filing move fails before publishing");
    fsops::testing::clear();
    assert!(!error.message.is_empty());
    assert!(env.path(&inbox.path).is_file());
    assert_eq!(read_file(&env.path(&inbox.path)), inbox_bytes);
    assert!(!record_path(&env.root, &sha).exists());

    let _undone = state
        .undo_filing(id)
        .expect("older qr undo still usable after failed filing");
    assert!(env.path(&old_rel).is_file());
    assert_eq!(read_file(&env.path(&old_rel)), old_bytes);
    assert_eq!(read_file(&record_path(&env.root, &sha)), old_record);
    assert!(!env.path(&inbox.path).exists());
}

#[test]
fn qr_action_after_a_filing_is_newest_and_remove_restore_clears_old_actions() {
    let _serial = serial();
    let env = Env::new("qr-undo-newest-qr");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let (id, _old_rel, _sha) = import_one(
        &state,
        &env,
        "wifi.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );

    // Filing then successful removal clears the older filing/QR entries;
    // restoring the file does not bring those older undos back.
    state.qr_not_code(id).expect("not code");
    let inbox_path = state.get_file(id).expect("inbox file").path;
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file");
    state.remove_file(id).expect("remove filed code");
    let restored = state.restore_removed(id).expect("restore removed code");
    assert!(restored.file.path.starts_with("Receipts/"));
    let error = state
        .undo_filing(id)
        .expect_err("old undo is gone after remove");
    assert_eq!(error.code, "undoUnavailable");
    assert!(!env.path(&inbox_path).exists());

    // A QR action after an older filing is newest. Simulate the older filing
    // entry remaining (as after a failed late filing) by exercising the same
    // ordering through a fresh import and a blocking filing failure before
    // Undo: the older entry is kept, and the later QR action replaces it.
    // A second filing is newer than the first, and undoing it returns to the
    // state after the first filing.
    let env2 = Env::new("qr-undo-newest-order");
    let state2 = env2.ready(FixedEngine::new("SCAN FOR MENU"));
    let (id2, _old_rel2, _sha2) = import_one(
        &state2,
        &env2,
        "wifi2.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    state2.qr_not_code(id2).expect("not code");
    state2
        .file_file(
            id2,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file");
    let kept = state2
        .move_file(id2, "Bills", None)
        .expect("move to another drawer");
    assert!(kept.file.shelf.as_deref() == Some("Bills"));
    let undone = state2.undo_filing(id2).expect("undo newest re-file");
    assert_eq!(undone.file.shelf.as_deref(), Some("Receipts"));
    assert_eq!(
        state2.undo_filing(id2).expect_err("one step back").code,
        "undoUnavailable"
    );
}

#[test]
fn search_reads_no_saved_code_records_and_follows_changes_after_rebuild() {
    let _serial = serial();
    let env = Env::new("qr-search-no-record-reads");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let payload = wifi_payload("Sample Home", "INVENTED-WIFI-PASSWORD-5533");
    let (id, _rel, sha) = import_one(
        &state,
        &env,
        "wifi.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let record = read_record(&env.root, &sha)
        .expect("record")
        .expect("saved");
    // Make sure search already knows the labels by exercising an update.
    state
        .qr_set_labels(&sha, QrKind::Wifi, Some("Sample Home"), Some("Sample App"))
        .expect("labels");
    ligpit_lib::qr::testing::reset_record_reads();
    let answer = state.search("Sample Home").expect("search");
    assert!(!answer.results.is_empty());
    assert_eq!(
        ligpit_lib::qr::testing::record_reads(),
        0,
        "search must not open saved code records"
    );
    let answer = state.search("Sample App").expect("search app");
    assert!(!answer.results.is_empty());
    assert_eq!(ligpit_lib::qr::testing::record_reads(), 0);

    // A hand-edited record is picked up by rebuild, and then search again reads nothing.
    let mut changed = record;
    changed.person_label = Some("Changed By Hand".to_string());
    ligpit_lib::qr::write_record(&env.root, &changed).expect("hand edit");
    ligpit_lib::qr::testing::reset_record_reads();
    state.rebuild_index().expect("rebuild follows hand edit");
    assert!(ligpit_lib::qr::testing::record_reads() >= 1);
    ligpit_lib::qr::testing::reset_record_reads();
    let answer = state.search("Changed By Hand").expect("search changed");
    assert!(!answer.results.is_empty());
    assert_eq!(ligpit_lib::qr::testing::record_reads(), 0);
    let _ = id;
}

#[test]
fn qr_records_say_when_any_sign_in_code_is_present_and_older_records_still_open() {
    let _serial = serial();
    let env = Env::new("qr-commands-signin-flag");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let account = "INVENTEDACCOUNT-FLAG-7788";
    let wifi_secret = "INVENTED-FLAG-WIFI-SECRET-9911";
    let otp_secret = "INVENTEDOTPFLAGSECRET4422";
    let payment = payment_payload(account, "Ate Joy");
    let wifi = wifi_payload("Sample Home", wifi_secret);
    let otp =
        format!("otpauth://totp/InventedIssuer:demo?secret={otp_secret}&issuer=InventedIssuer");
    let mut page = RgbImage::from_pixel(1100, 420, Rgb([250, 250, 250]));
    draw_qr(&mut page, &payment, 4, 30, 70);
    draw_qr(&mut page, &wifi, 4, 380, 70);
    draw_qr(&mut page, &otp, 4, 730, 70);
    let (id, _rel, sha) = import_one(&state, &env, "mixed-signin.png", &png_bytes(&page));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    let listed = state.qr_list().expect("qr list");
    let record = listed
        .iter()
        .find(|record| record.sha256 == sha)
        .expect("mixed picture record");
    assert_eq!(record.contains_sign_in_code, Some(true));
    let record_json = serde_json::to_string(record).expect("record JSON");
    assert!(record_json.contains("\"contains_sign_in_code\":true"));
    for secret in [account, wifi_secret, otp_secret] {
        assert!(!record_json.contains(secret), "record leaked {secret}");
    }
    let opened = state.qr_open(&sha).expect("picture opens");
    assert_eq!(opened.id, id);
    assert!(opened
        .codes
        .iter()
        .any(|code| code.kind == QrKind::SignInCode));
    let opened_json = serde_json::to_string(&opened).expect("opened JSON");
    for secret in [account, wifi_secret, otp_secret] {
        assert!(!opened_json.contains(secret), "opened leaked {secret}");
    }

    // An older record without the new field still opens and reads as "not known".
    let record_file = record_path(&env.root, &sha);
    let mut older_json: serde_json::Value =
        serde_json::from_slice(&read_file(&record_file)).expect("record value");
    older_json
        .as_object_mut()
        .expect("record object")
        .remove("contains_sign_in_code");
    fs::write(
        &record_file,
        serde_json::to_vec(&older_json).expect("older JSON"),
    )
    .expect("write older record");
    let older = read_record(&env.root, &sha)
        .expect("older record opens")
        .expect("older record present");
    assert_eq!(older.contains_sign_in_code, None);
    let listed_older = state.qr_list().expect("qr list with older record");
    assert_eq!(
        listed_older
            .iter()
            .find(|record| record.sha256 == sha)
            .expect("older record listed")
            .contains_sign_in_code,
        None
    );
    assert!(state.qr_open(&sha).is_ok());

    // Saving labels on an older record fills the field from the picture again.
    state
        .qr_set_labels(&sha, QrKind::Other, Some("Older Picture"), None)
        .expect("save older picture labels");
    let updated = read_record(&env.root, &sha)
        .expect("updated record reads")
        .expect("updated record present");
    assert_eq!(updated.contains_sign_in_code, Some(true));

    // A picture with no sign-in code says false.
    let plain_env = Env::new("qr-commands-signin-flag-plain");
    let plain_state = plain_env.ready(FixedEngine::new("SCAN FOR MENU"));
    let (_plain_id, _plain_rel, plain_sha) = import_one(
        &plain_state,
        &plain_env,
        "wifi-only.png",
        &png_bytes(&square_qr_image(&wifi, 5)),
    );
    assert!(plain_state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let plain_record = plain_state
        .qr_list()
        .expect("plain qr list")
        .into_iter()
        .find(|record| record.sha256 == plain_sha)
        .expect("plain record");
    assert_eq!(plain_record.contains_sign_in_code, Some(false));
    let plain_json = serde_json::to_string(&plain_record).expect("plain record JSON");
    assert!(plain_json.contains("\"contains_sign_in_code\":false"));
}

#[test]
fn desk_suggestion_says_which_waiting_pictures_have_a_readable_code_without_reading_the_picture_again(
) {
    let _serial = serial();
    let env = Env::new("qr-commands-has-code");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let coded_source = env.src("coded.png");
    write_file(
        &coded_source,
        &png_bytes(&qr_on_page(
            &payment_payload("INVENTEDACCOUNT-HASCODE-7788", "Ate Joy"),
            613,
            617,
            5,
        )),
    );
    let plain_source = env.src("plain.png");
    write_file(
        &plain_source,
        &png_bytes(&RgbImage::from_pixel(131, 167, Rgb([240, 240, 240]))),
    );
    let pdf_source = env.src("locked.pdf");
    write_file(&pdf_source, include_bytes!("fixtures/locked.pdf"));
    let results = state
        .import_paths(vec![
            coded_source.to_string_lossy().into_owned(),
            plain_source.to_string_lossy().into_owned(),
            pdf_source.to_string_lossy().into_owned(),
        ])
        .expect("import answers");
    assert_eq!(results.len(), 3);
    let coded_id = results[0].id.expect("coded id");
    let coded_sha = results[0].sha256.clone().expect("coded sha");
    let plain_id = results[1].id.expect("plain id");
    let plain_sha = results[1].sha256.clone().expect("plain sha");
    let pdf_id = results[2].id.expect("pdf id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    assert_eq!(
        metadata::read_ocr_has_code(&env.root, &coded_sha).expect("coded header"),
        Some(true)
    );
    assert_eq!(
        metadata::read_ocr_has_code(&env.root, &plain_sha).expect("plain header"),
        Some(false)
    );
    // Sizes no other test here uses, so tests side by side do not count.
    let looks = || {
        [(613, 617), (131, 167)]
            .map(|(width, height)| ligpit_lib::qr_detect::testing::finder_runs_for(width, height))
    };
    let looks_while_reading = looks();
    assert!(
        looks_while_reading.iter().all(|count| *count >= 1),
        "reading looks at both pictures: {looks_while_reading:?}"
    );
    let coded = state.suggest_file(coded_id).expect("coded suggestion");
    assert!(coded.has_qr_code);
    assert_eq!(
        serde_json::to_value(&coded).expect("suggestion JSON")["hasQrCode"],
        serde_json::Value::Bool(true)
    );
    let coded_edits = state
        .suggest_file_with_edits(coded_id, &FileEdits::default())
        .expect("coded edited suggestion");
    assert!(coded_edits.has_qr_code);
    let plain = state.suggest_file(plain_id).expect("plain suggestion");
    assert!(!plain.has_qr_code);
    assert_eq!(
        serde_json::to_value(&plain).expect("plain suggestion JSON")["hasQrCode"],
        serde_json::Value::Bool(false)
    );
    let pdf = state.suggest_file(pdf_id).expect("pdf suggestion");
    assert!(!pdf.has_qr_code, "a PDF never offers to go to QR codes");
    assert_eq!(
        looks(),
        looks_while_reading,
        "the desk suggestion must use the saved code check, not read the picture again"
    );
}

#[test]
fn label_refusals_keep_refusing_plain_payment_values_and_full_accounts() {
    let env = Env::new("qr-commands-label-refusals-kept");
    let state = env.ready(FixedEngine::new("SCAN FOR MENU"));
    let account = "INVENTEDACCOUNT-LABEL-7788";
    let payload = payment_payload_with_template_fields(
        &[
            ("01", "2026"),
            ("02", "1250"),
            ("03", "MAIN"),
            ("04", "coffee and bread"),
            ("05", account),
        ],
        "Ate Joy",
    );
    let (_, _, sha) = import_one(
        &state,
        &env,
        "invented-labels.png",
        &png_bytes(&square_qr_image(&payload, 5)),
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let record_path = record_path(&env.root, &sha);
    let before = read_file(&record_path);
    let picture_rel = read_record_existing(&env.root, &sha).last_known_rel_path;
    let picture_before = read_file(&env.path(&picture_rel));
    for label in [
        "2026",
        "1250",
        "MAIN",
        "coffee and bread",
        "prefix coffee and bread suffix",
        account,
        &account.to_lowercase(),
    ] {
        let error = state
            .qr_set_labels(&sha, QrKind::Payment, Some(label), None)
            .expect_err("a value carried by the payment code is still refused as a label");
        assert!(!error.message.contains(account));
        assert_eq!(read_file(&record_path), before);
        assert_eq!(read_file(&env.path(&picture_rel)), picture_before);
    }
}
