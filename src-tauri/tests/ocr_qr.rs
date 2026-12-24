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

static ACTIVITY_SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    ACTIVITY_SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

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

fn image_only_pdf_pages(pages: usize, image: &RgbImage) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => Vec::<Object>::new(),
            "Count" => 0,
        }),
    );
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
    for _ in 0..pages {
        let content = format!("q {width} 0 0 {height} 0 0 cm /Im0 Do Q");
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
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
        let kids = doc
            .get_object_mut(pages_id)
            .and_then(|object| object.as_dict_mut())
            .expect("pages dict")
            .get_mut(b"Kids")
            .and_then(|object| object.as_array_mut())
            .expect("kids");
        kids.push(page_id.into());
    }
    let count = pages as i64;
    doc.get_object_mut(pages_id)
        .and_then(|object| object.as_dict_mut())
        .expect("pages dict")
        .set("Count", count);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF saves");
    bytes
}

fn escape_pdf_text(line: &str) -> String {
    line.replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

fn pdf_page_with_lines(
    lines: &[&str],
    extra_ops: &str,
    picture: Option<(&RgbImage, [i64; 4])>,
) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let mut resources = dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    };
    let mut content = String::new();
    if let Some((image, rect)) = picture {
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
        resources.set("XObject", dictionary! { "Im0" => image_id });
        content.push_str(&format!(
            "q {} 0 0 {} {} {} cm /Im0 Do Q\n",
            rect[2], rect[3], rect[0], rect[1]
        ));
    }
    content.push_str(extra_ops);
    for (index, line) in lines.iter().enumerate() {
        let y = 740 - index as i64 * 16;
        content.push_str(&format!(
            "BT /F1 12 Tf 40 {y} Td ({}) Tj ET\n",
            escape_pdf_text(line)
        ));
    }
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(612),
            Object::Integer(792),
        ],
        "Resources" => resources,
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

fn vector_qr_pdf(lines: &[&str], payload: &str) -> Vec<u8> {
    let code =
        QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::Q).expect("QR encodes");
    let modules = code.width() as i64;
    let colors = code.to_colors();
    let quiet = 4i64;
    let module = if modules <= 45 { 4i64 } else { 3i64 };
    let left = 60i64;
    let bottom = 360i64;
    let top = bottom + (modules + quiet * 2) * module;
    let mut ops = String::from("q\n0 0 0 rg\n");
    for row in 0..modules {
        for col in 0..modules {
            if colors[(row * modules + col) as usize] != Color::Dark {
                continue;
            }
            let x = left + (quiet + col) * module;
            let y = top - (quiet + row + 1) * module;
            ops.push_str(&format!("{x} {y} {module} {module} re f\n"));
        }
    }
    ops.push_str("Q\n");
    pdf_page_with_lines(lines, &ops, None)
}

fn plain_text_pdf(lines: &[&str]) -> Vec<u8> {
    pdf_page_with_lines(lines, "", None)
}

fn picture_text_pdf(lines: &[&str], picture: &RgbImage, rect: [i64; 4]) -> Vec<u8> {
    pdf_page_with_lines(lines, "", Some((picture, rect)))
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
    could_not_check_text: String,
    calls: AtomicUsize,
}

impl ProofEngine {
    fn new(sign_in_text: &str, wifi_text: &str, could_not_check_text: &str) -> Arc<Self> {
        Arc::new(Self {
            sign_in_text: sign_in_text.to_string(),
            wifi_text: wifi_text.to_string(),
            could_not_check_text: could_not_check_text.to_string(),
            calls: AtomicUsize::new(0),
        })
    }
}

impl OcrEngine for ProofEngine {
    fn ocr_image(&self, image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let text = if image.width() == 143 && image.height() == 97 {
            &self.could_not_check_text
        } else if image.width() == image.height() {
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

struct FaultGuard;

impl Drop for FaultGuard {
    fn drop(&mut self) {
        ligpit_lib::qr_detect::testing::clear();
    }
}

// ---------------------------------------------------------------------------
// Reading tests
// ---------------------------------------------------------------------------

#[test]
fn sign_in_code_saves_done_with_empty_text_and_never_prints_its_secret() {
    let _serial = serial();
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
    let _serial = serial();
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
    let _serial = serial();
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
    let _serial = serial();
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
    let _serial = serial();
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
    let _serial = serial();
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
    let _serial = serial();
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
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-proof");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let sign_in_secret = "PROOFOTPSECRET9K2M";
    let wifi_secret = "ProofWifiPass7Q4";
    let setup_secret = "PROOFSETUPKEY4157";
    let could_not_check_secret = "PROOFCOULDNOTCHECK8826";
    let sign_in_payload =
        format!("otpauth://totp/Sample:proof?secret={sign_in_secret}&issuer=Sample");
    let wifi_payload = "WIFI:T:WPA;S:ProofNet;P:ProofWifiPass7Q4;;".to_string();
    let setup_payload =
        format!("otpauth://totp/Sample:proof-setup?secret={setup_secret}&issuer=Sample");
    let sign_in_picture = square_qr_page(&sign_in_payload, 6);
    let wifi_picture = wide_qr_page(&wifi_payload, 6);
    let setup_key_line = format!("Setup key {setup_secret}");
    let setup_pdf = vector_qr_pdf(
        &[
            "Account setup",
            setup_key_line.as_str(),
            "Scan the square code below with your authenticator app. Keep this page private and store it in a safe place because anyone who scans or reads it can sign in to this account.",
        ],
        &setup_payload,
    );
    let could_not_check_picture = RgbImage::from_pixel(143, 97, Rgb([240, 240, 240]));
    let engine = ProofEngine::new(
        &format!("Setup key {sign_in_secret}\nWelcome safe words"),
        "Network ProofNet\nPassword: ProofWifiPass7Q4\nJoin with pRoOfWifIpAsS7q4 now\nConnect at home",
        &format!("Setup key {could_not_check_secret}\nWithheld safe words"),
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
    let setup_source = temp.path().join("proof-setup.pdf");
    let could_source = temp.path().join("proof-could-not-check.png");
    write_file(&sign_in_source, &png_bytes(&sign_in_picture));
    write_file(&wifi_source, &png_bytes(&wifi_picture));
    write_file(&setup_source, &setup_pdf);
    write_file(&could_source, &png_bytes(&could_not_check_picture));
    let _fault_guard = FaultGuard;
    ligpit_lib::qr_detect::testing::clear();
    ligpit_lib::qr_detect::testing::fail_size(143, 97, ligpit_lib::qr_detect::DetectError::TooSlow);
    ligpit_lib::qr_detect::testing::fail_size(72, 49, ligpit_lib::qr_detect::DetectError::TooSlow);
    let imported = state
        .import_paths(vec![
            sign_in_source.to_string_lossy().into_owned(),
            wifi_source.to_string_lossy().into_owned(),
            setup_source.to_string_lossy().into_owned(),
            could_source.to_string_lossy().into_owned(),
        ])
        .expect("import");
    assert_eq!(imported.len(), 4);
    let sign_in_id = imported[0].id.expect("signin id");
    let wifi_id = imported[1].id.expect("wifi id");
    let setup_id = imported[2].id.expect("setup id");
    let could_id = imported[3].id.expect("could-not-check id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let all_ids = [sign_in_id, wifi_id, setup_id, could_id];
    let all_secrets = [
        sign_in_secret,
        wifi_secret,
        setup_secret,
        could_not_check_secret,
    ];
    let setup_preview = state.get_preview_text(setup_id).expect("setup preview");
    assert_eq!(setup_preview.state, OcrState::Done);
    assert_eq!(setup_preview.text, "");
    let could_preview = state.get_preview_text(could_id).expect("could preview");
    assert_eq!(could_preview.state, OcrState::Done);
    assert_eq!(could_preview.text, "");

    let mut replies: Vec<String> = Vec::new();
    replies.push(format!("{imported:?}"));
    replies.push(serde_json::to_string(&imported).expect("imported JSON"));
    let mut push = |value: String| replies.push(value);
    let inbox = state.list_inbox().expect("inbox");
    push(format!("{inbox:?}"));
    push(serde_json::to_string(&inbox).expect("inbox JSON"));
    for id in all_ids {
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
    let described = state.describe_files(&all_ids).expect("describe files");
    push(format!("{described:?}"));
    push(serde_json::to_string(&described).expect("described JSON"));
    for query in [
        sign_in_secret,
        wifi_secret,
        setup_secret,
        could_not_check_secret,
        "ProofWifiPass",
        "pRoOfWifIpAsS",
        "Password",
        "Setup key",
        "Welcome",
        "Connect",
        "Withheld",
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
    let filed_setup = state
        .file_file(setup_id, edits("setup.pdf"))
        .expect("file setup");
    push(format!("{filed_setup:?}"));
    push(serde_json::to_string(&filed_setup).expect("filed setup JSON"));
    let filed_could = state
        .file_file(could_id, edits("could-not-check.png"))
        .expect("file could");
    push(format!("{filed_could:?}"));
    push(serde_json::to_string(&filed_could).expect("filed could JSON"));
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

    for id in all_ids {
        state.read_again(id).expect("read again");
    }
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    for id in all_ids {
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
    for id in all_ids {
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
    for secret in all_secrets {
        parse_replies(&replies, "command", secret);
        parse_replies(&event_lines, "progress", secret);
    }
    event_lines.extend(replies);

    let mut file_bytes_scanned = 0usize;
    for path in files_under(&vault_root.join(".ligpit")) {
        for secret in all_secrets {
            assert_bytes_do_not_contain(&path, secret, &mut file_bytes_scanned);
        }
    }
    let app_files = files_under(&app_data);
    let wal_seen = app_files.iter().any(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with("-wal"))
    });
    println!("proof scanned {file_bytes_scanned} .ligpit files; index WAL present: {wal_seen}");
    for path in &app_files {
        for secret in all_secrets {
            assert_bytes_do_not_contain(path, secret, &mut file_bytes_scanned);
        }
    }
    let mut names_scanned = 0usize;
    for secret in all_secrets {
        assert_names_do_not_contain(&vault_root, secret, &mut names_scanned);
        assert_names_do_not_contain(&app_data, secret, &mut names_scanned);
    }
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
        for secret in all_secrets {
            assert!(!preview.text.contains(secret));
        }
    }
    drop(restarted);
    for path in files_under(&app_data) {
        for secret in all_secrets {
            assert_bytes_do_not_contain(&path, secret, &mut file_bytes_scanned);
        }
    }
}

// ---------------------------------------------------------------------------
// Second-round checks: PDF pages with their own text, failed checks, one check
// per reading, and saved check marks
// ---------------------------------------------------------------------------

#[test]
fn setup_pdf_with_key_as_text_and_vector_code_hides_key() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-setup-pdf");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let secret = "SETUPVECTORKEY6619";
    let payload = format!("otpauth://totp/Sample:setup?secret={secret}&issuer=Sample");
    let key_line = format!("Setup key {secret}");
    let lines = [
        "Account setup",
        key_line.as_str(),
        "Scan the square code below with your authenticator app. Keep this page private and store it in a safe place because anyone who scans or reads it can sign in to this account.",
    ];
    let pdf = vector_qr_pdf(&lines, &payload);
    let engine = TextEngine::new("ENGINE SHOULD NOT RUN 0001");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    let source = temp.path().join("setup.pdf");
    write_file(&source, &pdf);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 1);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 1);
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, "");
    assert!(state.search(secret).expect("search secret").is_empty());
    assert!(state.search("Account").expect("search account").is_empty());
    let file = state.get_file(id).expect("file");
    let record_path = vault_root
        .join(".ligpit/ocr")
        .join(format!("{}.txt", file.sha256));
    let raw = String::from_utf8(read_file(&record_path)).expect("record utf8");
    assert!(raw.contains("code-check: 1\n"), "{raw}");
    assert!(!raw.contains(secret), "{raw}");
}

#[test]
fn wifi_card_pdf_with_picture_removes_password() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-wifi-pdf");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let secret = "WIFICARDPASS7712";
    let payload = format!("WIFI:T:WPA;S:CardNet;P:{secret};;");
    let picture = square_qr_page(&payload, 5);
    let password_line = format!("Wi-Fi password: {secret}");
    let lines = [
        "Wi-Fi card for CardNet",
        password_line.as_str(),
        "Keep this card somewhere safe and do not share it with anyone outside your home. Ask the household owner if you need help joining the network.",
    ];
    let pdf = picture_text_pdf(&lines, &picture, [60, 300, 220, 220]);
    let engine = TextEngine::new("ENGINE SHOULD NOT RUN 0002");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    let source = temp.path().join("wifi-card.pdf");
    write_file(&source, &pdf);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 1);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 1);
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert!(!preview.text.contains(secret), "{}", preview.text);
    assert!(!preview.text.to_ascii_lowercase().contains("password"));
    assert!(
        preview.text.contains("Wi-Fi card for CardNet"),
        "{}",
        preview.text
    );
    assert!(
        preview.text.contains("Keep this card somewhere safe"),
        "{}",
        preview.text
    );
    assert!(state.search(secret).expect("search secret").is_empty());
}

#[test]
fn ordinary_text_bill_pdf_is_not_drawn() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-bill-text");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let first = "Sample Hardware receipt number 8842 dated March 14 with a claw hammer, sandpaper, two paint brushes and a small bag of nails.";
    let second =
        "Total paid 42.10 thanks for shopping with us today and have a pleasant afternoon.";
    let pdf = plain_text_pdf(&[first, second]);
    let engine = TextEngine::new("ENGINE SHOULD NOT RUN 0003");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    let source = temp.path().join("bill.pdf");
    write_file(&source, &pdf);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 0);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 0);
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert!(
        preview.text.contains("Sample Hardware receipt"),
        "{}",
        preview.text
    );
    assert!(
        preview.text.contains("Total paid 42.10"),
        "{}",
        preview.text
    );
}

#[test]
fn ordinary_bill_with_logo_pdf_is_looked_at_once_without_engine() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-bill-logo");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let line = "Sample Hardware receipt number 8842 dated March 14 with a claw hammer, sandpaper, two paint brushes and a small bag of nails. Total paid 42.10 thanks for shopping with us today and have a pleasant afternoon.";
    let pdf = picture_text_pdf(
        &[line],
        &RgbImage::from_pixel(32, 24, Rgb([90, 120, 150])),
        [40, 80, 64, 48],
    );
    let engine = TextEngine::new("ENGINE SHOULD NOT RUN 0004");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    let source = temp.path().join("logo-bill.pdf");
    write_file(&source, &pdf);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 1);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 1);
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert!(
        preview.text.contains("Sample Hardware receipt"),
        "{}",
        preview.text
    );
    let file = state.get_file(id).expect("file");
    let raw = String::from_utf8(read_file(
        &vault_root
            .join(".ligpit/ocr")
            .join(format!("{}.txt", file.sha256)),
    ))
    .expect("record utf8");
    assert!(raw.contains("code-check: 1\n"), "{raw}");
}

#[test]
fn could_not_check_after_two_tries_drops_text_with_a_secret_sign_and_keeps_other_text() {
    let _serial = serial();
    ligpit_lib::ocr::queue::testing::reset_could_not_check_count();
    let sign_secret = "COULDNOTCHECKKEY8831";
    let no_sign_text = "Receipt total 12.00\nThank you";
    let faults = [("too-large", 0u8), ("too-slow", 1u8), ("crash", 2u8)];
    for (label, fault) in faults {
        let temp = temp_dir(&format!("ligpit-qr-could-not-check-{label}"));
        let app_data = temp.path().join("app-data");
        let vault_root = temp.path().join("Vault");
        let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
        ligpit_lib::qr_detect::testing::clear();
        match fault {
            0 => {
                ligpit_lib::qr_detect::testing::fail_size(
                    137,
                    89,
                    ligpit_lib::qr_detect::DetectError::TooLarge,
                );
                ligpit_lib::qr_detect::testing::fail_size(
                    69,
                    45,
                    ligpit_lib::qr_detect::DetectError::TooLarge,
                );
            }
            1 => {
                ligpit_lib::qr_detect::testing::fail_size(
                    137,
                    89,
                    ligpit_lib::qr_detect::DetectError::TooSlow,
                );
                ligpit_lib::qr_detect::testing::fail_size(
                    69,
                    45,
                    ligpit_lib::qr_detect::DetectError::TooSlow,
                );
            }
            _ => {
                ligpit_lib::qr_detect::testing::panic_size(137, 89);
                ligpit_lib::qr_detect::testing::panic_size(69, 45);
            }
        }
        let engine = TextEngine::new(&format!("Setup key {sign_secret}\nKeep this line"));
        let state = AppState::new(&app_data, engine.clone());
        state.vault_choose(&vault_root).expect("choose vault");
        let source = temp.path().join(format!("check-{label}.png"));
        write_file(&source, &png_bytes(&image));
        let imported = state
            .import_paths(vec![source.to_string_lossy().into_owned()])
            .expect("import");
        let id = imported[0].id.expect("id");
        assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
        assert_eq!(engine.calls.load(Ordering::SeqCst), 1, "{label}");
        let preview = state.get_preview_text(id).expect("preview");
        assert_eq!(preview.state, OcrState::Done, "{label}");
        assert_eq!(
            preview.text, "",
            "{label}: text with a secret sign is withheld"
        );
        assert!(
            state.search(sign_secret).expect("search").is_empty(),
            "{label}"
        );
        let file = state.get_file(id).expect("file");
        let raw = String::from_utf8(read_file(
            &vault_root
                .join(".ligpit/ocr")
                .join(format!("{}.txt", file.sha256)),
        ))
        .expect("record utf8");
        assert!(!raw.contains("code-check:"), "{label}: {raw}");
        assert!(!raw.contains(sign_secret), "{label}: {raw}");
        ligpit_lib::qr_detect::testing::clear();
    }

    assert_eq!(ligpit_lib::ocr::queue::testing::could_not_check_count(), 3);

    // A reading without a secret sign keeps its text after a failed check,
    // but still carries no checked mark.
    let temp = temp_dir("ligpit-qr-could-not-check-no-sign");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let image = RgbImage::from_pixel(139, 91, Rgb([240, 240, 240]));
    ligpit_lib::qr_detect::testing::fail_size(139, 91, ligpit_lib::qr_detect::DetectError::TooSlow);
    ligpit_lib::qr_detect::testing::fail_size(70, 46, ligpit_lib::qr_detect::DetectError::TooSlow);
    let engine = TextEngine::new(no_sign_text);
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    let source = temp.path().join("no-sign.png");
    write_file(&source, &png_bytes(&image));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert!(
        preview.text.contains("Receipt total 12.00"),
        "{}",
        preview.text
    );
    let file = state.get_file(id).expect("file");
    let raw = String::from_utf8(read_file(
        &vault_root
            .join(".ligpit/ocr")
            .join(format!("{}.txt", file.sha256)),
    ))
    .expect("record utf8");
    assert!(!raw.contains("code-check:"), "{raw}");
    ligpit_lib::qr_detect::testing::clear();
    assert_eq!(ligpit_lib::ocr::queue::testing::could_not_check_count(), 4);
}

#[test]
fn failed_first_check_retries_smaller_copy_and_still_finds_the_code() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-retry-smaller");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let secret = "RETRYFINDSECRET9942";
    let payload = format!("otpauth://totp/Sample:retry?secret={secret}&issuer=Sample");
    let picture = square_qr_page(&payload, 9);
    let (width, height) = (picture.width(), picture.height());
    ligpit_lib::qr_detect::testing::clear();
    ligpit_lib::qr_detect::testing::fail_size(
        width,
        height,
        ligpit_lib::qr_detect::DetectError::TooSlow,
    );
    let engine = TextEngine::new(&format!("Setup key {secret}\nKeep this line"));
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    let source = temp.path().join("retry.png");
    write_file(&source, &png_bytes(&picture));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, "");
    assert!(state.search(secret).expect("search").is_empty());
    let file = state.get_file(id).expect("file");
    let raw = String::from_utf8(read_file(
        &vault_root
            .join(".ligpit/ocr")
            .join(format!("{}.txt", file.sha256)),
    ))
    .expect("record utf8");
    assert!(raw.contains("code-check: 1\n"), "{raw}");
    ligpit_lib::qr_detect::testing::clear();
}

#[test]
fn ordinary_paper_is_checked_once_per_reading_and_reused_mark_skips_check_again() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-once");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let image = RgbImage::from_pixel(320, 240, Rgb([245, 245, 240]));
    let engine = TextEngine::new("Receipt SAFE 7788");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    let source = temp.path().join("plain.png");
    write_file(&source, &png_bytes(&image));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 1);
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 0);
    let file = state.get_file(id).expect("file");
    let rel = file.path.clone();
    drop(state);

    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    ligpit_lib::ocr::testing::reset_activity();
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, db, engine.clone()).expect("queue");
    queue.enqueue(vec![vault_root.join(&rel)]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        1,
        "saved reading is reused"
    );
    assert_eq!(
        ligpit_lib::ocr::testing::finder_runs(),
        0,
        "current mark is not checked again"
    );
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 0);
    drop(queue);
}

#[test]
fn ordinary_pdf_with_picture_is_drawn_and_checked_once_per_reading() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-once-pdf");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let line = "Sample Hardware receipt number 8842 dated March 14 with a claw hammer, sandpaper, two paint brushes and a small bag of nails. Total paid 42.10 thanks for shopping with us today and have a pleasant afternoon.";
    let pdf = picture_text_pdf(
        &[line],
        &RgbImage::from_pixel(32, 24, Rgb([90, 120, 150])),
        [40, 80, 64, 48],
    );
    let engine = TextEngine::new("ENGINE SHOULD NOT RUN 0005");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    let source = temp.path().join("bill.pdf");
    write_file(&source, &pdf);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 1);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 1);
    let preview = state.get_preview_text(id).expect("preview");
    assert!(
        preview.text.contains("Sample Hardware receipt"),
        "{}",
        preview.text
    );
}

#[test]
fn rebuild_hides_unmarked_saved_reading_until_queue_checks_it() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-rebuild-unmarked");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let secret = "UNMARKEDOLDSECRET552";
    let payload = format!("WIFI:T:WPA;S:OldNet;P:{secret};;");
    let picture = square_qr_page(&payload, 6);
    let rel = "Inbox/old-unmarked.png";
    let bytes = png_bytes(&picture);
    write_file(&vault_root.join(rel), &bytes);
    let sha = ligpit_lib::fsops::sha256_file(&vault_root.join(rel)).expect("hash");
    metadata::write_ocr_record(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: format!("Old reading kept {secret}\nPassword: {secret}\nSafe old line"),
        },
    )
    .expect("record");
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    let report = vault::rebuild_index(&vault_root, &db).expect("rebuild");
    assert!(report.requeued_ocr >= 1, "{report:?}");
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(
        row.ocr_state, "queued",
        "unmarked reading must wait for check"
    );
    assert!(
        ligpit_lib::search::search(&db, secret)
            .expect("search")
            .is_empty(),
        "unmarked text is not used before it is checked"
    );
    let engine = TextEngine::new("SHOULD NOT RUN 0006");
    ligpit_lib::ocr::testing::reset_activity();
    let queue = ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, db.clone(), engine.clone())
        .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert!(ligpit_lib::ocr::testing::finder_runs() >= 1);
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "done");
    let record = metadata::read_ocr_record_full(&vault_root, &sha)
        .expect("record read")
        .expect("record");
    let (_record, _rotation, code_check) = record;
    assert_eq!(code_check, Some(metadata::OCR_CODE_CHECK_VERSION));
    let saved = metadata::read_ocr_record(&vault_root, &sha)
        .expect("record read")
        .expect("record");
    assert!(
        !compact(&saved.text).contains(&compact(secret)),
        "{}",
        saved.text
    );
    assert!(saved.text.contains("Safe old line"), "{}", saved.text);
    assert!(ligpit_lib::search::search(&db, secret)
        .expect("search")
        .is_empty());
    drop(queue);
}

#[test]
fn queued_saved_reading_with_current_mark_is_reused_without_a_check() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-current-mark");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let picture = RgbImage::from_pixel(320, 240, Rgb([245, 245, 240]));
    let rel = "Inbox/marked.png";
    write_file(&vault_root.join(rel), &png_bytes(&picture));
    let sha = ligpit_lib::fsops::sha256_file(&vault_root.join(rel)).expect("hash");
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("rebuild");
    metadata::write_ocr_record_checked_with_rotation(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "SAVEDTEXT 2468".to_string(),
        },
        Some(0),
        Some(metadata::OCR_CODE_CHECK_VERSION),
    )
    .expect("record");
    let engine = TextEngine::new("SHOULD NOT RUN 0007");
    ligpit_lib::ocr::testing::reset_activity();
    let queue = ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, db.clone(), engine.clone())
        .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 0);
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 0);
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "done");
    assert_eq!(
        ligpit_lib::search::search(&db, "SAVEDTEXT")
            .expect("search")
            .len(),
        1
    );
    drop(queue);
}

#[test]
fn older_code_check_version_is_checked_again_and_upgraded() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-older-mark");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let picture = RgbImage::from_pixel(320, 240, Rgb([245, 245, 240]));
    let rel = "Inbox/older.png";
    write_file(&vault_root.join(rel), &png_bytes(&picture));
    let sha = ligpit_lib::fsops::sha256_file(&vault_root.join(rel)).expect("hash");
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("rebuild");
    metadata::write_ocr_record_checked_with_rotation(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "OLDER SAVED TEXT 1357".to_string(),
        },
        Some(0),
        Some(0),
    )
    .expect("old record");
    let engine = TextEngine::new("SHOULD NOT RUN 0008");
    ligpit_lib::ocr::testing::reset_activity();
    let queue = ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, db.clone(), engine.clone())
        .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 1);
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "done");
    let raw = String::from_utf8(read_file(
        &vault_root.join(".ligpit/ocr").join(format!("{sha}.txt")),
    ))
    .expect("record utf8");
    assert!(raw.contains("code-check: 1\n"), "{raw}");
    assert!(!raw.contains("code-check: 0"), "{raw}");
    assert_eq!(
        ligpit_lib::search::search(&db, "OLDER")
            .expect("search")
            .len(),
        1
    );
    drop(queue);
}

#[test]
fn code_check_mark_holds_only_the_version() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-mark-only-version");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let secret = "MARKONLYSECRET3311";
    let payload = format!("otpauth://totp/Sample:mark?secret={secret}&issuer=Sample");
    let picture = square_qr_page(&payload, 6);
    let engine = TextEngine::new(&format!("Setup key {secret}\nSafe words"));
    let state = AppState::new(&app_data, engine);
    state.vault_choose(&vault_root).expect("choose vault");
    let source = temp.path().join("mark.png");
    write_file(&source, &png_bytes(&picture));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let file = state.get_file(id).expect("file");
    let raw = String::from_utf8(read_file(
        &vault_root
            .join(".ligpit/ocr")
            .join(format!("{}.txt", file.sha256)),
    ))
    .expect("record utf8");
    let header_end = raw.find("\n\n").expect("header ends");
    let header_lines: Vec<&str> = raw[..header_end].lines().collect();
    assert_eq!(header_lines[0], "engine: mock");
    assert_eq!(header_lines[1], "state: done");
    assert_eq!(header_lines.len(), 3, "{header_lines:?}");
    assert_eq!(header_lines[2], "code-check: 1");
    assert!(!raw.contains(secret), "{raw}");
}

#[test]
fn shared_pdf_page_loop_keeps_no_code_output_byte_for_byte_identical() {
    let _serial = serial();
    let line = "Invoice 4242 thanks";
    let pdf = plain_text_pdf(&[line]);
    let engine = TextEngine::new("SHOULD NOT RUN 0009");
    let outcome = ligpit_lib::ocr::ocr_bytes(&pdf, engine.as_ref()).expect("text pdf");
    let ligpit_lib::ocr::OcrOutcome::Done(output) = outcome else {
        panic!("expected done");
    };
    assert_eq!(output.text, line);
    assert_eq!(output.engine, "pdf_text");
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);

    let temp = temp_dir("ligpit-qr-identical-output");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let scanned_engine = TextEngine::new("Exact scanned line 7788");
    let state = AppState::new(&app_data, scanned_engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    let source = temp.path().join("scan.pdf");
    let scanned_picture = RgbImage::from_pixel(220, 160, Rgb([250, 250, 248]));
    write_file(&source, &image_only_pdf(&scanned_picture));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, "Exact scanned line 7788");
    let file = state.get_file(id).expect("file");
    let record = metadata::read_ocr_record(&vault_root, &file.sha256)
        .expect("record")
        .expect("record exists");
    assert_eq!(record.engine.as_deref(), Some("mock"));
    assert_eq!(record.state, "done");
    assert_eq!(record.text, "Exact scanned line 7788");
}

#[test]
fn ordinary_papers_count_page_drawings_and_finder_runs_per_page() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-counts");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = TextEngine::new("Receipt total 7788\nThank you for shopping");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    ligpit_lib::ocr::queue::testing::reset_could_not_check_count();

    let clean_source = temp.path().join("ordinary-clean.png");
    let clean = RgbImage::from_pixel(320, 240, Rgb([245, 245, 242]));
    write_file(&clean_source, &png_bytes(&clean));
    let imported = state
        .import_paths(vec![clean_source.to_string_lossy().into_owned()])
        .expect("import clean photo");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 0);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 1);
    assert_eq!(
        ligpit_lib::ocr::queue::testing::could_not_check_count(),
        0,
        "an ordinary photo must be checked"
    );
    let id = imported[0].id.expect("clean id");
    let preview = state.get_preview_text(id).expect("clean preview");
    assert_eq!(preview.state, OcrState::Done);

    ligpit_lib::ocr::testing::reset_activity();
    let scanned = RgbImage::from_fn(220, 160, |x, y| {
        if y % 30 < 5 && x > 10 && x < 210 {
            Rgb([35, 35, 38])
        } else {
            Rgb([245, 244, 240])
        }
    });
    let pdf_source = temp.path().join("ordinary-scanned.pdf");
    write_file(&pdf_source, &image_only_pdf_pages(3, &scanned));
    let imported = state
        .import_paths(vec![pdf_source.to_string_lossy().into_owned()])
        .expect("import scanned PDF");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 4);
    assert_eq!(
        ligpit_lib::ocr::testing::page_drawings(),
        3,
        "one page drawing per scanned page"
    );
    assert_eq!(
        ligpit_lib::ocr::testing::finder_runs(),
        3,
        "one finder run per scanned page"
    );
    assert_eq!(ligpit_lib::ocr::queue::testing::could_not_check_count(), 0);
    let id = imported[0].id.expect("scanned id");
    let preview = state.get_preview_text(id).expect("scanned preview");
    assert_eq!(preview.state, OcrState::Done);
    assert!(preview.text.contains("Receipt total 7788"));
}
