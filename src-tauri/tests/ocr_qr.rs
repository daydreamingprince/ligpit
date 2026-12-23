//! Reading integration tests for QR codes: secrets printed beside sign-in and
//! Wi-Fi codes never reach saved text, the index, file names or command
//! replies. Every code, picture and secret below is invented in test code.

mod common;

use common::{read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, OcrProgressPayload, OcrState};
use ligpit_lib::metadata::{self, OcrRecord};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::vault;
use lopdf::{dictionary, Document, Object, Stream};
use qrcode::{types::Color, EcLevel, QrCode};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------
// Invented pictures and PDF pages
// ---------------------------------------------------------------------------

fn qr_page(text: &str, module: u32, width: u32, height: u32, invert: bool) -> RgbImage {
    let code =
        QrCode::with_error_correction_level(text.as_bytes(), EcLevel::Q).expect("QR encodes");
    let modules = code.width() as u32;
    let colors = code.to_colors();
    let quiet = 4u32;
    let dark = if invert {
        Rgb([250, 250, 250])
    } else {
        Rgb([10, 10, 10])
    };
    let light = if invert {
        Rgb([5, 5, 5])
    } else {
        Rgb([250, 250, 250])
    };
    let mut page = RgbImage::from_pixel(width, height, Rgb([250, 250, 250]));
    let total = modules + quiet * 2;
    let size = total * module;
    let left = if width > size { (width - size) / 2 } else { 0 };
    let top = if height > size {
        (height - size) / 2
    } else {
        0
    };
    for my in 0..total {
        for mx in 0..total {
            let color =
                if mx < quiet || my < quiet || mx >= modules + quiet || my >= modules + quiet {
                    light
                } else {
                    let x = (mx - quiet) as usize;
                    let y = (my - quiet) as usize;
                    if colors[y * code.width() + x] == Color::Dark {
                        dark
                    } else {
                        light
                    }
                };
            for dy in 0..module {
                for dx in 0..module {
                    let px = left + mx * module + dx;
                    let py = top + my * module + dy;
                    if px < width && py < height {
                        page.put_pixel(px, py, color);
                    }
                }
            }
        }
    }
    page
}

fn square_qr_page(text: &str, module: u32) -> RgbImage {
    let code =
        QrCode::with_error_correction_level(text.as_bytes(), EcLevel::Q).expect("QR encodes");
    let side = (code.width() as u32 + 8) * module;
    qr_page(text, module, side, side, false)
}

fn wide_qr_page(text: &str, module: u32) -> RgbImage {
    let code =
        QrCode::with_error_correction_level(text.as_bytes(), EcLevel::Q).expect("QR encodes");
    let side = (code.width() as u32 + 8) * module;
    qr_page(text, module, side + 180, side.max(480), false)
}

fn png_bytes(image: &RgbImage) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image.clone())
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("PNG encodes");
    cursor.into_inner()
}

fn half_covered(image: &RgbImage) -> RgbImage {
    let mut out = image.clone();
    for y in out.height() / 2..out.height() {
        for x in 0..out.width() {
            out.put_pixel(x, y, Rgb([250, 250, 250]));
        }
    }
    out
}

fn image_only_pdf(image: &RgbImage) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let width = image.width();
    let height = image.height();
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for pixel in image.pixels() {
        pixels.extend_from_slice(&pixel.0);
    }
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
    let content = format!("q {width} 0 0 {height} 0 0 cm /Im0 Do Q");
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(width as i64),
            Object::Integer(height as i64),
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
        .expect("page dictionary")
        .set("Parent", pages_id);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF saves");
    bytes
}

// ---------------------------------------------------------------------------
// Engines
// ---------------------------------------------------------------------------

struct TextEngine {
    text: String,
    calls: AtomicUsize,
}

impl TextEngine {
    fn new(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: text.to_string(),
            calls: AtomicUsize::new(0),
        })
    }
}

impl OcrEngine for TextEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(OcrOutput {
            text: self.text.clone(),
            lines: Vec::new(),
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

struct ProofEngine {
    sign_in_text: String,
    wifi_text: String,
    calls: AtomicUsize,
}

impl ProofEngine {
    fn new(sign_in_text: &str, wifi_text: &str) -> Arc<Self> {
        Arc::new(Self {
            sign_in_text: sign_in_text.to_string(),
            wifi_text: wifi_text.to_string(),
            calls: AtomicUsize::new(0),
        })
    }
}

impl OcrEngine for ProofEngine {
    fn ocr_image(&self, image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let text = if image.width() == image.height() {
            &self.sign_in_text
        } else {
            &self.wifi_text
        };
        Ok(OcrOutput {
            text: text.clone(),
            lines: Vec::new(),
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

fn parse_replies(lines: &[String], label: &str, secret: &str) {
    let compact_secret = compact(secret);
    for reply in lines {
        assert!(
            !reply.contains(secret),
            "secret leaked into {label} reply: {reply}"
        );
        assert!(
            !reply
                .to_ascii_lowercase()
                .contains(&secret.to_ascii_lowercase()),
            "secret leaked in another case into {label} reply: {reply}"
        );
        assert!(
            !compact(reply).contains(&compact_secret),
            "secret leaked in a split form into {label} reply: {reply}"
        );
    }
}

fn compact(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_whitespace())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

fn assert_bytes_do_not_contain(path: &Path, secret: &str, scanned: &mut usize) {
    let bytes = read_file(path);
    *scanned += 1;
    let needle = secret.as_bytes();
    let found = bytes.windows(needle.len()).any(|window| window == needle);
    assert!(!found, "secret bytes found in {}", path.display());
    let compact_secret = compact(secret);
    if compact_secret.len() >= 8 {
        let target: Vec<u8> = compact_secret
            .bytes()
            .map(|b| b.to_ascii_lowercase())
            .collect();
        let squeezed: Vec<u8> = bytes
            .iter()
            .filter(|byte| !byte.is_ascii_whitespace())
            .map(|byte| byte.to_ascii_lowercase())
            .collect();
        assert!(
            !squeezed
                .windows(target.len())
                .any(|window| window == target),
            "split secret bytes found in {}",
            path.display()
        );
    }
}

fn assert_names_do_not_contain(root: &Path, secret: &str, scanned: &mut usize) {
    let compact_secret = compact(secret);
    for path in files_under(root) {
        let relative = path.strip_prefix(root).unwrap_or(&path);
        let name = relative.to_string_lossy();
        *scanned += 1;
        assert!(
            !name
                .to_ascii_lowercase()
                .contains(&secret.to_ascii_lowercase()),
            "secret in file name {name}"
        );
        assert!(
            !compact(&name).contains(&compact_secret),
            "split secret in file name {name}"
        );
    }
}

// ---------------------------------------------------------------------------
// Reading tests
// ---------------------------------------------------------------------------

#[test]
fn sign_in_code_saves_done_with_empty_text_and_never_prints_its_secret() {
    let temp = temp_dir("ligpit-qr-signin");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let secret = "INVENTEDOTPSECRET7391";
    let payload = format!("otpauth://totp/Sample:demo?secret={secret}&issuer=Sample");
    let picture = square_qr_page(&payload, 6);
    let engine = TextEngine::new(&format!(
        "Account setup\nSetup key {secret}\nPrinted beside the code"
    ));
    let replies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_replies = Arc::clone(&replies);
    let state = AppState::new_with_sink(
        &app_data,
        engine.clone(),
        Arc::new(move |payload: OcrProgressPayload| {
            sink_replies
                .lock()
                .expect("replies lock")
                .push(serde_json::to_string(&payload).expect("progress JSON"));
        }),
    );
    state.vault_choose(&vault_root).expect("choose vault");
    let source = temp.path().join("setup.png");
    write_file(&source, &png_bytes(&picture));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, "");
    let file = state.get_file(id).expect("file");
    assert_eq!(file.ocr_state, OcrState::Done);
    let search = state.search(secret).expect("search secret");
    assert!(search.is_empty(), "secret search hits: {search:?}");
    let search = state.search("Account").expect("search text");
    assert!(search.is_empty(), "all text from sign-in page must be gone");
    let hash = file.sha256.clone();
    let record = metadata::read_ocr_record(&vault_root, &hash)
        .expect("record read")
        .expect("record");
    assert_eq!(record.state, "done");
    assert_eq!(record.text, "");
    let mut scanned = 0usize;
    assert_bytes_do_not_contain(
        &vault_root.join(".ligpit/ocr").join(format!("{hash}.txt")),
        secret,
        &mut scanned,
    );
    let bytes = read_file(&vault_root.join(".ligpit/ocr").join(format!("{hash}.txt")));
    assert!(
        String::from_utf8_lossy(&bytes).contains("state: done"),
        "record state should be saved as done: {}",
        String::from_utf8_lossy(&bytes)
    );
    let reply_lines = replies.lock().expect("replies lock").clone();
    parse_replies(&reply_lines, "progress event", secret);
    assert!(
        !reply_lines.is_empty(),
        "progress events should be captured"
    );
    assert!(!format!("{file:?}").contains(secret));
    assert!(!format!("{preview:?}").contains(secret));
    parse_replies(
        &[
            serde_json::to_string(&file).unwrap(),
            serde_json::to_string(&preview).unwrap(),
        ],
        "command",
        secret,
    );
}

#[test]
fn wifi_code_removes_password_variants_and_password_lines_before_saving() {
    let temp = temp_dir("ligpit-qr-wifi");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let secret = "Sample Pass 77";
    let other_password = "OtherPassword-8842";
    let payload = "WIFI:T:WPA;S:Sample Home;P:Sample Pass 77;;";
    let picture = square_qr_page(payload, 6);
    let engine = TextEngine::new(&format!(
        "Welcome to Sample Home\nNetwork: Sample Home\nJoin with sAmPlE pAsS 77 today\nUse sAmPl\nE pAsS77 now\nPassword: {other_password}\nWi-Fi password {other_password}\nAccount otpauth://totp/Sample:demo?secret=IGNORED123\nKeep this line"
    ));
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    let source = temp.path().join("wifi.png");
    write_file(&source, &png_bytes(&picture));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert!(!preview.text.contains(secret));
    assert!(!compact(&preview.text).contains(&compact(secret)));
    assert!(!preview.text.contains(other_password));
    assert!(!preview.text.to_ascii_lowercase().contains("password"));
    assert!(!preview.text.to_ascii_lowercase().contains("otpauth"));
    assert!(
        preview.text.contains("Welcome to Sample Home"),
        "{}",
        preview.text
    );
    assert!(
        preview.text.contains("Network: Sample Home"),
        "{}",
        preview.text
    );
    assert!(preview.text.contains("Keep this line"), "{}", preview.text);
    for query in [secret, "Sample Pass", other_password, "otpauth", "password"] {
        let hits = state.search(query).expect("search");
        assert!(hits.is_empty(), "query {query:?} found {hits:?}");
    }
    let hits = state.search("Welcome").expect("search welcome");
    assert_eq!(hits.len(), 1, "safe words remain searchable");
    let file = state.get_file(id).expect("file");
    let hash = file.sha256.clone();
    let record = metadata::read_ocr_record(&vault_root, &hash)
        .expect("record read")
        .expect("record");
    assert!(!compact(&record.text).contains(&compact(secret)));
    assert!(!record.text.contains(other_password));
    assert!(!record.text.to_ascii_lowercase().contains("password"));
    let mut scanned = 0usize;
    assert_bytes_do_not_contain(
        &vault_root.join(".ligpit/ocr").join(format!("{hash}.txt")),
        secret,
        &mut scanned,
    );
    assert!(!format!("{file:?}").contains(secret));
    assert!(!format!("{preview:?}").contains(secret));
    assert!(!serde_json::to_string(&preview).unwrap().contains(secret));
}

#[test]
fn otpauth_lines_are_dropped_even_when_no_code_is_detected() {
    let temp = temp_dir("ligpit-qr-otpauth");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let picture = RgbImage::from_pixel(320, 240, Rgb([245, 245, 240]));
    let engine = TextEngine::new(
        "Account otpauth://totp/Sample:demo?secret=LEAKOTP777\nOther line kept\nSecond safe line",
    );
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    let source = temp.path().join("plain.png");
    write_file(&source, &png_bytes(&picture));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert!(!preview.text.to_ascii_lowercase().contains("otpauth"));
    assert!(!preview.text.contains("LEAKOTP777"));
    assert!(preview.text.contains("Other line kept"), "{}", preview.text);
    assert!(
        preview.text.contains("Second safe line"),
        "{}",
        preview.text
    );
    assert!(state.search("LEAKOTP777").expect("search").is_empty());
    assert_eq!(state.search("Other").expect("search other").len(), 1);
}

#[test]
fn old_saved_reading_is_cleaned_when_reused_by_resume_queued() {
    let temp = temp_dir("ligpit-qr-old-reading");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let secret = "OldSavedWifiSecret-55";
    let payload = format!("WIFI:T:WPA;S:OldNet;P:{secret};;");
    let picture = square_qr_page(&payload, 6);
    let rel = "Inbox/old.png";
    let bytes = png_bytes(&picture);
    write_file(&vault_root.join(rel), &bytes);
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("rebuild");
    let hash = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row")
        .sha256;
    metadata::write_ocr_record(
        &vault_root,
        &hash,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: format!("Old reading kept {secret}\nPassword: {secret}\nSafe old line"),
        },
    )
    .expect("dirty old record writes");
    let queue = ligpit_lib::ocr::OcrQueue::with_engine(
        &vault_root,
        Arc::clone(&db),
        TextEngine::new("SHOULD NOT RUN 0000"),
    )
    .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "done");
    let record = metadata::read_ocr_record(&vault_root, &hash)
        .expect("record read")
        .expect("record");
    assert!(
        !compact(&record.text).contains(&compact(secret)),
        "{}",
        record.text
    );
    assert!(!record.text.to_ascii_lowercase().contains("password"));
    assert!(record.text.contains("Safe old line"), "{}", record.text);
    let hits = ligpit_lib::search::search(&db, secret).expect("search");
    assert!(hits.is_empty(), "old secret still searchable");
    drop(queue);
}

#[test]
fn pdf_page_with_sign_in_code_saves_done_with_empty_text() {
    let temp = temp_dir("ligpit-qr-pdf");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let secret = "PDFSIGNINSECRET6612";
    let payload = format!("otpauth://totp/Sample:pdf?secret={secret}&issuer=Sample");
    let picture = square_qr_page(&payload, 7);
    let pdf = image_only_pdf(&picture);
    let engine = TextEngine::new(&format!("Setup key {secret}\nSafe words on the page"));
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    let source = temp.path().join("setup.pdf");
    write_file(&source, &pdf);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, "");
    let file = state.get_file(id).expect("file");
    assert_eq!(file.ocr_state, OcrState::Done);
    assert!(state.search(secret).expect("search secret").is_empty());
    assert!(state.search("Safe words").expect("search words").is_empty());
}

#[test]
fn broken_code_keeps_printed_text_and_that_limitation_is_visible() {
    let temp = temp_dir("ligpit-qr-broken");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let sign_in_secret = "BROKENOTPSECRET441";
    let wifi_secret = "BrokenWifiPass-442";
    let sign_in = half_covered(&square_qr_page(
        &format!("otpauth://totp/Sample:broken?secret={sign_in_secret}&issuer=Sample"),
        6,
    ));
    let wifi = half_covered(&square_qr_page(
        &format!("WIFI:T:WPA;S:BrokenNet;P:{wifi_secret};;"),
        6,
    ));
    struct BrokenEngine {
        text: String,
        calls: AtomicUsize,
    }
    impl OcrEngine for BrokenEngine {
        fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(OcrOutput {
                text: self.text.clone(),
                lines: Vec::new(),
                engine: "mock".to_string(),
                duration_ms: 1,
            })
        }
    }
    let state = AppState::new(
        &app_data,
        Arc::new(BrokenEngine {
            calls: AtomicUsize::new(0),
            text: format!(
                "Setup key {sign_in_secret}\nWifi password: {wifi_secret}\nPrinted below a damaged code"
            ),
        }),
    );
    state.vault_choose(&vault_root).expect("choose vault");
    let sign_in_source = temp.path().join("broken-signin.png");
    let wifi_source = temp.path().join("broken-wifi.png");
    write_file(&sign_in_source, &png_bytes(&sign_in));
    write_file(&wifi_source, &png_bytes(&wifi));
    let imported = state
        .import_paths(vec![
            sign_in_source.to_string_lossy().into_owned(),
            wifi_source.to_string_lossy().into_owned(),
        ])
        .expect("import");
    for item in &imported {
        assert!(item.id.is_some());
    }
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let inbox = state.list_inbox().expect("inbox");
    let mut saw_sign_in = false;
    let mut saw_wifi = false;
    for file in inbox {
        let preview = state.get_preview_text(file.id).expect("preview");
        if preview.text.contains(sign_in_secret) {
            saw_sign_in = true;
            assert!(preview.text.contains("damaged code"));
        }
        if preview.text.contains(wifi_secret) {
            saw_wifi = true;
            assert!(preview.text.contains("damaged code"));
        }
    }
    assert!(saw_sign_in, "a broken sign-in code keeps printed text");
    assert!(saw_wifi, "a broken Wi-Fi code keeps printed text");
}

#[test]
fn turned_paper_with_code_saves_done_empty_again_after_rotation() {
    let temp = temp_dir("ligpit-qr-turn");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let secret = "TURNEDOTPSECRET553";
    let payload = format!("otpauth://totp/Sample:turn?secret={secret}&issuer=Sample");
    let picture = square_qr_page(&payload, 6);
    let engine = TextEngine::new(&format!("Setup key {secret}\nSafe printed words"));
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    let source = temp.path().join("turned.png");
    write_file(&source, &png_bytes(&picture));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(state.get_preview_text(id).expect("preview").text, "");
    let before_calls = engine.calls.load(Ordering::SeqCst);
    state.rotate_file(id, true).expect("rotate");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        engine.calls.load(Ordering::SeqCst) > before_calls,
        "turning a paper should read it again"
    );
    let preview = state.get_preview_text(id).expect("preview after turn");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, "");
    assert!(state.search(secret).expect("search secret").is_empty());
    let file = state.get_file(id).expect("file");
    let mut scanned = 0usize;
    assert_bytes_do_not_contain(
        &vault_root
            .join(".ligpit/ocr")
            .join(format!("{}.txt", file.sha256)),
        secret,
        &mut scanned,
    );
}

#[test]
fn proof_no_secret_reaches_vault_metadata_index_names_or_replies() {
    let temp = temp_dir("ligpit-qr-proof");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let sign_in_secret = "PROOFOTPSECRET9K2M";
    let wifi_secret = "ProofWifiPass7Q4";
    let sign_in_payload =
        format!("otpauth://totp/Sample:proof?secret={sign_in_secret}&issuer=Sample");
    let wifi_payload = "WIFI:T:WPA;S:ProofNet;P:ProofWifiPass7Q4;;".to_string();
    let sign_in_picture = square_qr_page(&sign_in_payload, 6);
    let wifi_picture = wide_qr_page(&wifi_payload, 6);
    let engine = ProofEngine::new(
        &format!("Setup key {sign_in_secret}\nWelcome safe words"),
        "Network ProofNet\nPassword: ProofWifiPass7Q4\nJoin with pRoOfWifIpAsS7q4 now\nConnect at home",
    );
    let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_events = Arc::clone(&events);
    let state = AppState::new_with_sink(
        &app_data,
        engine.clone(),
        Arc::new(move |payload: OcrProgressPayload| {
            sink_events
                .lock()
                .expect("events lock")
                .push(serde_json::to_string(&payload).expect("event JSON"));
        }),
    );
    state.vault_choose(&vault_root).expect("choose vault");
    let sign_in_source = temp.path().join("proof-signin.png");
    let wifi_source = temp.path().join("proof-wifi.png");
    write_file(&sign_in_source, &png_bytes(&sign_in_picture));
    write_file(&wifi_source, &png_bytes(&wifi_picture));
    let imported = state
        .import_paths(vec![
            sign_in_source.to_string_lossy().into_owned(),
            wifi_source.to_string_lossy().into_owned(),
        ])
        .expect("import");
    assert_eq!(imported.len(), 2);
    let sign_in_id = imported[0].id.expect("signin id");
    let wifi_id = imported[1].id.expect("wifi id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    let mut replies: Vec<String> = Vec::new();
    replies.push(format!("{imported:?}"));
    replies.push(serde_json::to_string(&imported).expect("imported JSON"));
    let mut push = |value: String| replies.push(value);
    let inbox = state.list_inbox().expect("inbox");
    push(format!("{inbox:?}"));
    push(serde_json::to_string(&inbox).expect("inbox JSON"));
    for id in [sign_in_id, wifi_id] {
        let file = state.get_file(id).expect("get file");
        push(format!("{file:?}"));
        push(serde_json::to_string(&file).expect("file JSON"));
        let preview = state.get_preview_text(id).expect("preview");
        push(format!("{preview:?}"));
        push(serde_json::to_string(&preview).expect("preview JSON"));
        let suggestion = state.suggest_file(id).expect("suggest");
        push(format!("{suggestion:?}"));
        push(serde_json::to_string(&suggestion).expect("suggestion JSON"));
    }
    let described = state
        .describe_files(&[sign_in_id, wifi_id])
        .expect("describe files");
    push(format!("{described:?}"));
    push(serde_json::to_string(&described).expect("described JSON"));
    for query in [
        sign_in_secret,
        wifi_secret,
        "ProofWifiPass",
        "pRoOfWifIpAsS",
        "Password",
        "Setup key",
        "Welcome",
        "Connect",
    ] {
        let hits = state.search(query).expect("search");
        push(format!("{hits:?}"));
        push(serde_json::to_string(&hits).expect("search JSON"));
    }

    let sign_in_preview = state.get_preview_text(sign_in_id).expect("sign-in preview");
    assert_eq!(sign_in_preview.state, OcrState::Done);
    assert_eq!(sign_in_preview.text, "");
    let wifi_preview = state.get_preview_text(wifi_id).expect("wifi preview");
    assert_eq!(wifi_preview.state, OcrState::Done);
    assert!(!compact(&wifi_preview.text).contains(&compact(wifi_secret)));
    assert!(!wifi_preview.text.to_ascii_lowercase().contains("password"));
    assert!(
        wifi_preview.text.contains("Connect at home"),
        "{}",
        wifi_preview.text
    );

    let edits = |filename: &str| FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-03-14".to_string()),
        filename: Some(filename.to_string()),
        ..FileEdits::default()
    };
    let filed_sign_in = state
        .file_file(sign_in_id, edits("setup.png"))
        .expect("file sign-in");
    push(format!("{filed_sign_in:?}"));
    push(serde_json::to_string(&filed_sign_in).expect("filed sign-in JSON"));
    let filed_wifi = state
        .file_file(wifi_id, edits("wifi.png"))
        .expect("file wifi");
    push(format!("{filed_wifi:?}"));
    push(serde_json::to_string(&filed_wifi).expect("filed wifi JSON"));
    let moved = state
        .move_file(wifi_id, "Bills", Some("2026-04-02"))
        .expect("move wifi");
    push(format!("{moved:?}"));
    push(serde_json::to_string(&moved).expect("moved JSON"));
    let renamed = state
        .rename_file(sign_in_id, "setup-renamed.png")
        .expect("rename sign-in");
    push(format!("{renamed:?}"));
    push(serde_json::to_string(&renamed).expect("renamed JSON"));

    for id in [sign_in_id, wifi_id] {
        state.read_again(id).expect("read again");
    }
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    for id in [sign_in_id, wifi_id] {
        let file = state.get_file(id).expect("after read again");
        push(format!("{file:?}"));
        push(serde_json::to_string(&file).expect("after read again JSON"));
        let preview = state
            .get_preview_text(id)
            .expect("after read again preview");
        push(serde_json::to_string(&preview).expect("after read again preview JSON"));
    }
    state.rotate_file(sign_in_id, true).expect("rotate sign-in");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let turned = state.get_file(sign_in_id).expect("turned file");
    push(format!("{turned:?}"));
    push(serde_json::to_string(&turned).expect("turned JSON"));
    let turned_preview = state.get_preview_text(sign_in_id).expect("turned preview");
    push(serde_json::to_string(&turned_preview).expect("turned preview JSON"));
    assert_eq!(turned_preview.text, "");

    let report = state.rebuild_index().expect("rebuild");
    push(format!("{report:?}"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    for id in [sign_in_id, wifi_id] {
        let file = state.get_file(id).expect("after rebuild");
        push(format!("{file:?}"));
        push(serde_json::to_string(&file).expect("after rebuild JSON"));
        let preview = state.get_preview_text(id).expect("after rebuild preview");
        push(format!("{preview:?}"));
        push(serde_json::to_string(&preview).expect("after rebuild preview JSON"));
    }
    let inbox_after = state.list_inbox().expect("inbox after");
    push(format!("{inbox_after:?}"));
    push(serde_json::to_string(&inbox_after).expect("inbox after JSON"));
    let receipt = state.list_shelf("Receipts").expect("receipts");
    let bills = state.list_shelf("Bills").expect("bills");
    push(format!("{receipt:?}{bills:?}"));
    push(serde_json::to_string(&receipt).expect("receipt JSON"));
    push(serde_json::to_string(&bills).expect("bills JSON"));

    let mut event_lines = events.lock().expect("events lock").clone();
    parse_replies(&replies, "command", sign_in_secret);
    parse_replies(&event_lines, "progress", sign_in_secret);
    parse_replies(&replies, "command", wifi_secret);
    parse_replies(&event_lines, "progress", wifi_secret);
    event_lines.extend(replies);

    let mut file_bytes_scanned = 0usize;
    for path in files_under(&vault_root.join(".ligpit")) {
        assert_bytes_do_not_contain(&path, sign_in_secret, &mut file_bytes_scanned);
        assert_bytes_do_not_contain(&path, wifi_secret, &mut file_bytes_scanned);
    }
    let app_files = files_under(&app_data);
    let wal_seen = app_files.iter().any(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with("-wal"))
    });
    println!("proof scanned {file_bytes_scanned} .ligpit files; index WAL present: {wal_seen}");
    for path in &app_files {
        assert_bytes_do_not_contain(path, sign_in_secret, &mut file_bytes_scanned);
        assert_bytes_do_not_contain(path, wifi_secret, &mut file_bytes_scanned);
    }
    let mut names_scanned = 0usize;
    assert_names_do_not_contain(&vault_root, sign_in_secret, &mut names_scanned);
    assert_names_do_not_contain(&vault_root, wifi_secret, &mut names_scanned);
    assert_names_do_not_contain(&app_data, sign_in_secret, &mut names_scanned);
    assert_names_do_not_contain(&app_data, wifi_secret, &mut names_scanned);
    assert!(names_scanned > 0);

    // Restarting and reading again keeps the cleaned readings.
    drop(state);
    let restarted = AppState::new(&app_data, engine.clone());
    restarted
        .vault_use_existing(&vault_root)
        .expect("reopen vault");
    assert!(restarted.wait_until_ocr_idle(WAIT_TIMEOUT));
    let receipts = restarted
        .list_shelf("Receipts")
        .expect("receipts after restart");
    for file in receipts {
        let preview = restarted
            .get_preview_text(file.id)
            .expect("preview after restart");
        assert!(!preview.text.contains(sign_in_secret));
        assert!(!preview.text.contains(wifi_secret));
    }
    drop(restarted);
    for path in files_under(&app_data) {
        assert_bytes_do_not_contain(&path, sign_in_secret, &mut file_bytes_scanned);
        assert_bytes_do_not_contain(&path, wifi_secret, &mut file_bytes_scanned);
    }
}
