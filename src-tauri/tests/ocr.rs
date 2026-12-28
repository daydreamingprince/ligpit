//! Synthetic tests for image decoding and OS text reading.

mod common;

#[cfg(target_os = "macos")]
use chrono::NaiveDate;
use common::{cpu_duration_once, min_cpu_span, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::clock::{Clock, FakeClock};
use ligpit_lib::db::Db;
use ligpit_lib::decode::{self, DecodeError};
use ligpit_lib::metadata;
#[cfg(debug_assertions)]
use ligpit_lib::ocr::queue::testing as queue_testing;
use ligpit_lib::ocr::queue::{OcrFileState, OcrQueue, MAX_OCR_WORKERS};
use ligpit_lib::ocr::{self, EngineFailure, OcrEngine, OcrError, OcrLine, OcrOutcome, OcrOutput};
#[cfg(target_os = "macos")]
use ligpit_lib::paths::ShelfKind;
#[cfg(target_os = "macos")]
use ligpit_lib::rules::{suggest, DateOrder, SuggestInput};
use ligpit_lib::search;
use ligpit_lib::vault;
use lopdf::{dictionary, Document, Object, Stream};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn warm_helper_executable() {
    static WARM: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    WARM.get_or_init(|| {
        let status = std::process::Command::new(env!("CARGO_BIN_EXE_ligpit"))
            .arg("--ligpit-ocr-helper")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("warm helper executable");
        assert!(status.success(), "helper exited with {status:?}");
    });
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn wait_for_helper_pid(engine: &ligpit_lib::ocr::vision::VisionEngine) -> u32 {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if let Some(pid) = engine.testing_helper_pid() {
            return pid;
        }
        assert!(Instant::now() < deadline, "helper should start");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn wait_for_idle_checks(engine: &ligpit_lib::ocr::vision::VisionEngine, at_least: usize) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while engine.testing_idle_checks() < at_least {
        assert!(Instant::now() < deadline, "idle monitor should check again");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn wait_for_idle_wakes(engine: &ligpit_lib::ocr::vision::VisionEngine, at_least: usize) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while engine.testing_idle_wakes() < at_least {
        assert!(Instant::now() < deadline, "idle monitor should wake");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn vision_engine_for_tests(
    fake_mode: Option<&str>,
    first_answer: Duration,
    page: Duration,
) -> ligpit_lib::ocr::vision::VisionEngine {
    warm_helper_executable();
    ligpit_lib::ocr::vision::VisionEngine::with_test_helper(
        env!("CARGO_BIN_EXE_ligpit"),
        fake_mode,
        first_answer,
        page,
    )
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn real_vision_engine() -> ligpit_lib::ocr::vision::VisionEngine {
    static ENGINE: std::sync::OnceLock<ligpit_lib::ocr::vision::VisionEngine> =
        std::sync::OnceLock::new();
    ENGINE
        .get_or_init(|| {
            // A functional test engine: the long page timeout only guards
            // against a stuck helper, not against a slow machine.
            vision_engine_for_tests(None, Duration::from_secs(300), Duration::from_secs(300))
        })
        .clone()
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn process_alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn wait_until_gone(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !process_alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    !process_alive(pid)
}

fn temp_dir(prefix: &str) -> TempDir {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .expect("temp dir should be created")
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent directory should be created");
    }
    fs::write(path, bytes).expect("file should be written");
}

fn synthetic_engine<'a>(
    engine_id: &'static str,
    text: &'static str,
    calls: &'a AtomicUsize,
) -> TextEngine<'a> {
    TextEngine {
        engine_id,
        text,
        calls,
    }
}

struct TextEngine<'a> {
    engine_id: &'static str,
    text: &'static str,
    calls: &'a AtomicUsize,
}

impl OcrEngine for TextEngine<'_> {
    fn ocr_image(&self, _image: &DynamicImage) -> ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(OcrOutput {
            text: self.text.to_string(),
            lines: vec![OcrLine {
                text: self.text.to_string(),
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: self.engine_id.to_string(),
            duration_ms: 1,
        })
    }
}

struct UnavailableEngine;

impl OcrEngine for UnavailableEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ocr::Result<OcrOutput> {
        Err(OcrError::Unavailable)
    }
}

struct RecordingEngine {
    engine_id: &'static str,
    text: &'static str,
    calls: AtomicUsize,
    dimensions: Mutex<Vec<(u32, u32)>>,
}

impl OcrEngine for RecordingEngine {
    fn ocr_image(&self, image: &DynamicImage) -> ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.dimensions
            .lock()
            .expect("dimension lock")
            .push((image.width(), image.height()));
        Ok(OcrOutput {
            text: self.text.to_string(),
            lines: vec![OcrLine {
                text: self.text.to_string(),
                bbox: None,
                confidence: None,
            }],
            engine: self.engine_id.to_string(),
            duration_ms: 1,
        })
    }
}

fn save_pdf(doc: &mut Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF should save");
    bytes
}

fn set_parent(doc: &mut Document, page_id: lopdf::ObjectId, pages_id: lopdf::ObjectId) {
    doc.get_object_mut(page_id)
        .expect("page object")
        .as_dict_mut()
        .expect("page dict")
        .set("Parent", pages_id);
}

fn text_only_pdf(text: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let escaped = text
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)");
    let content = format!("BT /F1 18 Tf 72 720 Td ({escaped}) Tj ET");
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(612),
            Object::Integer(792),
        ],
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        },
        "Contents" => content_id,
    });
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => vec![Object::Reference(page_id)],
        "Count" => 1,
    });
    set_parent(&mut doc, page_id, pages_id);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

fn mixed_pdf_with_big_second_page() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 18 Tf 72 720 Td (Alpha text page 9901) Tj ET".to_vec(),
    ));
    let text_page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(612),
            Object::Integer(792),
        ],
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        },
        "Contents" => content_id,
    });

    let width = 8u32;
    let height = 8u32;
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for index in 0..(width * height) {
        if index % 2 == 0 {
            pixels.extend_from_slice(&[240, 240, 240]);
        } else {
            pixels.extend_from_slice(&[20, 20, 20]);
        }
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
    let image_content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"q 72 0 0 72 0 0 cm /Im0 Do Q".to_vec(),
    ));
    let scanned_page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(100_000),
            Object::Integer(100_000),
        ],
        "Resources" => dictionary! {
            "XObject" => dictionary! { "Im0" => image_id },
        },
        "Contents" => image_content_id,
    });

    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => vec![
            Object::Reference(text_page_id),
            Object::Reference(scanned_page_id),
        ],
        "Count" => 2,
    });
    set_parent(&mut doc, text_page_id, pages_id);
    set_parent(&mut doc, scanned_page_id, pages_id);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

fn scanned_72pt_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let width = 4u32;
    let height = 4u32;
    let pixels = vec![200u8; (width * height * 3) as usize];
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
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"q 72 0 0 72 0 0 cm /Im0 Do Q".to_vec(),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(72),
            Object::Integer(72),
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
    set_parent(&mut doc, page_id, pages_id);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

#[test]
fn jpeg_exif_orientation_is_applied_exactly_once() {
    let image = decode::decode_image(&fixture("oriented.jpg")).expect("oriented JPEG decodes");
    assert_eq!((image.width(), image.height()), (40, 80));
    let rgba = image.to_rgba8();
    let top_left = rgba.get_pixel(10, 10).0;
    assert!(
        top_left[2] > 150 && top_left[0] < 100,
        "bottom-left blue quadrant should rotate to the top-left: {top_left:?}"
    );
    let top_right = rgba.get_pixel(30, 10).0;
    assert!(
        top_right[0] > 150 && top_right[1] < 100,
        "top-left red quadrant should rotate to the top-right: {top_right:?}"
    );
    let bottom_left = rgba.get_pixel(10, 70).0;
    assert!(
        bottom_left[0] > 150 && bottom_left[1] > 150 && bottom_left[2] < 100,
        "bottom-right yellow quadrant should rotate to the bottom-left: {bottom_left:?}"
    );
    let bottom_right = rgba.get_pixel(30, 70).0;
    assert!(
        bottom_right[1] > 150 && bottom_right[0] < 100 && bottom_right[2] < 100,
        "top-right green quadrant should rotate to the bottom-right: {bottom_right:?}"
    );
}

#[test]
fn heic_fixture_decodes_or_reports_plain_unavailable_on_windows() {
    let receipt = decode::decode_image(&fixture("receipt.heic"));
    match receipt {
        Ok(image) => assert_eq!((image.width(), image.height()), (360, 280)),
        Err(DecodeError::HeicUnavailable) => {
            #[cfg(not(windows))]
            panic!("HEIC should decode on this platform, got HeicUnavailable");
        }
        Err(other) => panic!("HEIC decode failed unexpectedly: {other}"),
    }

    match decode::decode_image(&fixture("oriented.heic")) {
        Ok(image) => {
            assert_eq!((image.width(), image.height()), (40, 80));
            let rgba = image.to_rgba8();
            let top_left = rgba.get_pixel(10, 10).0;
            assert!(
                top_left[2] > 150 && top_left[0] < 100,
                "HEIC orientation should rotate blue to the top-left: {top_left:?}"
            );
            let top_right = rgba.get_pixel(30, 10).0;
            assert!(
                top_right[0] > 150 && top_right[1] < 100,
                "HEIC orientation should rotate red to the top-right: {top_right:?}"
            );
            let bottom_left = rgba.get_pixel(10, 70).0;
            assert!(
                bottom_left[0] > 150 && bottom_left[1] > 150 && bottom_left[2] < 100,
                "HEIC orientation should rotate yellow to the bottom-left: {bottom_left:?}"
            );
            let bottom_right = rgba.get_pixel(30, 70).0;
            assert!(
                bottom_right[1] > 150 && bottom_right[0] < 100 && bottom_right[2] < 100,
                "HEIC orientation should rotate green to the bottom-right: {bottom_right:?}"
            );
        }
        Err(DecodeError::HeicUnavailable) => {
            #[cfg(not(windows))]
            panic!("oriented HEIC should decode on macOS");
        }
        Err(other) => panic!("oriented HEIC decode failed unexpectedly: {other}"),
    }
}

#[test]
fn format_is_detected_from_content_not_extension() {
    let temp = temp_dir("ligpit-decode-sniff");
    let jpeg_bytes = fs::read(fixture("oriented.jpg")).expect("jpeg fixture");
    let jpeg_named_png = temp.path().join("photo.png");
    write_file(&jpeg_named_png, &jpeg_bytes);
    let image = decode::decode_image(&jpeg_named_png).expect("JPEG named .png decodes");
    assert_eq!((image.width(), image.height()), (40, 80));

    let png_bytes = fs::read(fixture("receipt.png")).expect("png fixture");
    let png_named_dat = temp.path().join("scan.bin");
    write_file(&png_named_dat, &png_bytes);
    let image = decode::decode_image(&png_named_dat).expect("PNG named .bin decodes");
    assert_eq!((image.width(), image.height()), (900, 700));
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = 0xffff_ffffu32;
    for byte in kind.iter().chain(data.iter()) {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
    out
}

fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&png_chunk(b"IDAT", &[]));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

#[test]
fn untrusted_images_return_normal_errors() {
    let temp = temp_dir("ligpit-decode-errors");

    let truncated = temp.path().join("truncated.png");
    let mut bytes = fs::read(fixture("receipt.png")).expect("png fixture");
    bytes.truncate(bytes.len() / 2);
    write_file(&truncated, &bytes);
    assert!(
        decode::decode_image(&truncated).is_err(),
        "truncated PNG must return an error"
    );

    let garbage = temp.path().join("misnamed.jpg");
    write_file(&garbage, b"this is plain text, not an image");
    assert!(matches!(
        decode::decode_image(&garbage),
        Err(DecodeError::UnsupportedFormat)
    ));

    let empty = temp.path().join("empty.png");
    write_file(&empty, b"");
    assert!(decode::decode_image(&empty).is_err());

    let zero = temp.path().join("zero.png");
    write_file(&zero, &png_header(0, 0));
    assert!(decode::decode_image(&zero).is_err());

    let huge = temp.path().join("huge.png");
    write_file(&huge, &png_header(100_000, 100_000));
    let huge_error = decode::decode_image(&huge).expect_err("huge PNG must be rejected");
    assert!(
        matches!(huge_error, DecodeError::TooManyPixels),
        "unexpected huge error: {huge_error:?}"
    );

    let huge_edge = temp.path().join("huge-edge.png");
    write_file(&huge_edge, &png_header(25_000, 10));
    let edge_error = decode::decode_image(&huge_edge).expect_err("huge edge PNG must be rejected");
    assert!(
        matches!(edge_error, DecodeError::TooManyPixels),
        "unexpected huge-edge error: {edge_error:?}"
    );
}

#[test]
fn tiny_file_claiming_an_absurd_picture_is_refused_with_a_plain_reason() {
    let temp = temp_dir("ligpit-decode-absurd");
    let huge = temp.path().join("tiny-claims-huge.png");
    write_file(&huge, &png_header(60_000, 60_000));
    let error = decode::decode_image(&huge).expect_err("huge picture must be refused");
    assert!(matches!(error, DecodeError::TooManyPixels));
    assert_eq!(error.to_string(), "this image has too many pixels");
    let reading = ocr::ocr_file_with_engine(&huge, &ocr::UnavailableEngine)
        .expect_err("text reading must refuse the huge picture");
    assert!(matches!(
        reading,
        OcrError::Decode(DecodeError::TooManyPixels)
    ));
    assert_eq!(reading.to_string(), "this image has too many pixels");
}

#[test]
fn locked_pdf_needs_password_without_calling_any_engine() {
    let calls = AtomicUsize::new(0);
    let engine = synthetic_engine("mock", "Should not be read 1234", &calls);
    let outcome = ocr::ocr_file_with_engine(&fixture("locked.pdf"), &engine).expect("locked PDF");
    assert_eq!(outcome, OcrOutcome::NeedsPassword);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        ocr::ocr_file(&fixture("locked.pdf")).expect("default engine locked PDF"),
        OcrOutcome::NeedsPassword
    );
}

#[test]
fn pdf_text_layer_is_used_without_ocr_and_pages_are_combined() {
    let temp = temp_dir("ligpit-ocr-text-pdf");
    let path = temp.path().join("synthetic.bin");
    write_file(&path, &text_only_pdf("Invoice 4242 thanks"));
    let calls = AtomicUsize::new(0);
    let engine = synthetic_engine("mock", "should not run", &calls);
    let outcome = ocr::ocr_file_with_engine(&path, &engine).expect("text PDF");
    let OcrOutcome::Done(output) = outcome else {
        panic!("expected done");
    };
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(output.engine, "pdf_text");
    assert!(output.text.contains("Invoice 4242 thanks"));
    assert!(!output.lines.is_empty());
}

#[test]
fn mixed_pdf_reads_only_the_scanned_page_at_250_dpi() {
    let temp = temp_dir("ligpit-ocr-mixed-pdf");
    let path = temp.path().join("mixed.pdf");
    write_file(&path, &mixed_pdf_with_big_second_page());
    let engine = RecordingEngine {
        engine_id: "mock",
        text: "Scanned page 7788",
        calls: AtomicUsize::new(0),
        dimensions: Mutex::new(Vec::new()),
    };
    let outcome = ocr::ocr_file_with_engine(&path, &engine).expect("mixed PDF");
    let OcrOutcome::Done(output) = outcome else {
        panic!("expected done");
    };
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    assert_eq!(output.engine, "pdf_text+mock");
    assert!(output.text.contains("Alpha text page 9901"));
    assert!(output.text.contains("Scanned page 7788"));
    let dimensions = engine.dimensions.lock().expect("dimensions");
    assert_eq!(dimensions.len(), 1);
    let (width, height) = dimensions[0];
    assert!(width <= ligpit_lib::pdf::MAX_RENDER_EDGE_PX);
    assert!(height <= ligpit_lib::pdf::MAX_RENDER_EDGE_PX);
    assert!(u64::from(width) * u64::from(height) <= ligpit_lib::pdf::MAX_RENDER_PIXELS);
    assert!(width > 1000 && height > 1000, "requested 250 DPI was used");
}

#[test]
fn scanned_pdf_renders_at_250_dpi() {
    let temp = temp_dir("ligpit-ocr-250dpi");
    let path = temp.path().join("scanned.pdf");
    write_file(&path, &scanned_72pt_pdf());
    let engine = RecordingEngine {
        engine_id: "mock",
        text: "Scanned receipt 6060",
        calls: AtomicUsize::new(0),
        dimensions: Mutex::new(Vec::new()),
    };
    let outcome = ocr::ocr_file_with_engine(&path, &engine).expect("scanned PDF");
    assert!(matches!(outcome, OcrOutcome::Done(_)));
    let dims = engine.dimensions.lock().expect("dimensions");
    assert_eq!(dims.as_slice(), &[(250, 250)]);
}

#[test]
fn short_result_is_no_text_and_corrupt_files_are_normal_errors() {
    let temp = temp_dir("ligpit-ocr-errors");
    let short = temp.path().join("short.png");
    fs::copy(fixture("receipt.png"), &short).expect("copy fixture");
    let calls = AtomicUsize::new(0);
    let engine = synthetic_engine("mock", "hi 12", &calls);
    assert_eq!(
        ocr::ocr_file_with_engine(&short, &engine).expect("short OCR"),
        OcrOutcome::NoText
    );

    let corrupt_pdf = temp.path().join("corrupt.pdf");
    write_file(&corrupt_pdf, b"%PDF-1.7 not really a pdf");
    assert!(ocr::ocr_file_with_engine(&corrupt_pdf, &engine).is_err());

    let corrupt_image = temp.path().join("corrupt.jpg");
    let mut bytes = fs::read(fixture("receipt.png")).expect("png fixture");
    bytes.truncate(bytes.len() / 3);
    write_file(&corrupt_image, &bytes);
    assert!(ocr::ocr_file_with_engine(&corrupt_image, &engine).is_err());
}

#[test]
fn mock_engines_cover_vision_windows_and_unavailable_branches() {
    let temp = temp_dir("ligpit-ocr-mock-branches");
    let image = temp.path().join("receipt.png");
    fs::copy(fixture("receipt.png"), &image).expect("copy fixture");

    for (id, text) in [
        ("vision", "Vision branch 1234"),
        ("windows", "Windows branch 5678"),
    ] {
        let calls = AtomicUsize::new(0);
        let engine = synthetic_engine(id, text, &calls);
        let outcome = ocr::ocr_file_with_engine(&image, &engine).expect("mock engine");
        let OcrOutcome::Done(output) = outcome else {
            panic!("expected done for {id}");
        };
        assert_eq!(output.engine, id);
        assert!(output.text.contains(text));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    let outcome = ocr::ocr_file_with_engine(&image, &UnavailableEngine);
    assert!(matches!(outcome, Err(OcrError::Unavailable)));
    assert_eq!(
        OcrError::Unavailable.to_string(),
        "text reading is not available"
    );
}

struct GateState {
    released: bool,
    waiting: usize,
}

struct Gate {
    state: Mutex<GateState>,
    changed: Condvar,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(GateState {
                released: false,
                waiting: 0,
            }),
            changed: Condvar::new(),
        })
    }

    fn wait(&self) {
        let mut state = self.state.lock().expect("gate lock");
        state.waiting += 1;
        self.changed.notify_all();
        while !state.released {
            state = self.changed.wait(state).expect("gate wait");
        }
        state.waiting -= 1;
    }

    fn release(&self) {
        let mut state = self.state.lock().expect("gate lock");
        state.released = true;
        self.changed.notify_all();
    }

    fn waiters(&self) -> usize {
        self.state.lock().expect("gate lock").waiting
    }

    fn wait_for_waiters(&self, count: usize) -> bool {
        let deadline = Instant::now() + WAIT_TIMEOUT;
        let mut state = self.state.lock().expect("gate lock");
        loop {
            if state.waiting >= count {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, _) = self
                .changed
                .wait_timeout(state, remaining)
                .expect("gate wait");
            state = next;
        }
    }

    fn wait_for_extra_waiters(&self, expected: usize, grace: Duration) -> Option<usize> {
        let deadline = Instant::now() + grace;
        let mut state = self.state.lock().expect("gate lock");
        loop {
            if state.waiting > expected {
                return Some(state.waiting);
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, _) = self
                .changed
                .wait_timeout(state, remaining)
                .expect("gate wait");
            state = next;
        }
    }
}

struct OverlapState {
    waiting: usize,
    met: bool,
    failure: Option<String>,
}

struct Overlap {
    state: Mutex<OverlapState>,
    changed: Condvar,
}

impl Overlap {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(OverlapState {
                waiting: 0,
                met: false,
                failure: None,
            }),
            changed: Condvar::new(),
        })
    }

    fn wait_for_peer(&self) -> Result<(), String> {
        let deadline = Instant::now() + WAIT_TIMEOUT;
        let mut state = self.state.lock().expect("overlap lock");
        if let Some(failure) = &state.failure {
            return Err(failure.clone());
        }
        if state.met {
            return Ok(());
        }
        state.waiting += 1;
        if state.waiting >= 2 {
            state.met = true;
            state.waiting = 0;
            self.changed.notify_all();
            return Ok(());
        }
        loop {
            if state.met {
                state.waiting = state.waiting.saturating_sub(1);
                return Ok(());
            }
            if let Some(failure) = state.failure.clone() {
                state.waiting = state.waiting.saturating_sub(1);
                return Err(failure);
            }
            let now = Instant::now();
            if now >= deadline {
                let failure = format!("two OCR jobs did not overlap within {WAIT_TIMEOUT:?}");
                state.failure = Some(failure.clone());
                state.waiting = state.waiting.saturating_sub(1);
                self.changed.notify_all();
                return Err(failure);
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, _) = self
                .changed
                .wait_timeout(state, remaining)
                .expect("overlap wait");
            state = next;
        }
    }

    fn wait_until_met(&self) -> Result<(), String> {
        let deadline = Instant::now() + WAIT_TIMEOUT;
        let mut state = self.state.lock().expect("overlap lock");
        loop {
            if state.met {
                return Ok(());
            }
            if let Some(failure) = &state.failure {
                return Err(failure.clone());
            }
            let now = Instant::now();
            if now >= deadline {
                let failure = format!("two OCR jobs did not overlap within {WAIT_TIMEOUT:?}");
                if state.failure.is_none() {
                    state.failure = Some(failure.clone());
                    self.changed.notify_all();
                }
                return Err(failure);
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, _) = self
                .changed
                .wait_timeout(state, remaining)
                .expect("overlap wait");
            state = next;
        }
    }
}

#[derive(Default)]
struct EngineOptions {
    gate: Option<Arc<Gate>>,
    overlap: Option<Arc<Overlap>>,
    texts: Vec<String>,
    panic_first: bool,
    fail_first: bool,
    temporary_failures: usize,
    vision_failure_code: Option<isize>,
    unavailable: bool,
}

struct CountingEngine {
    id: &'static str,
    default_text: String,
    texts: Mutex<VecDeque<String>>,
    calls: AtomicUsize,
    active: AtomicUsize,
    max_active: AtomicUsize,
    gate: Option<Arc<Gate>>,
    overlap: Option<Arc<Overlap>>,
    panic_first: AtomicBool,
    fail_first: AtomicBool,
    temporary_failures: AtomicUsize,
    vision_failure_code: Option<isize>,
    unavailable: bool,
}

fn mock_engine(
    id: &'static str,
    default_text: &str,
    options: EngineOptions,
) -> Arc<CountingEngine> {
    Arc::new(CountingEngine {
        id,
        default_text: default_text.to_string(),
        texts: Mutex::new(options.texts.into_iter().collect()),
        calls: AtomicUsize::new(0),
        active: AtomicUsize::new(0),
        max_active: AtomicUsize::new(0),
        gate: options.gate,
        overlap: options.overlap,
        panic_first: AtomicBool::new(options.panic_first),
        fail_first: AtomicBool::new(options.fail_first),
        temporary_failures: AtomicUsize::new(options.temporary_failures),
        vision_failure_code: options.vision_failure_code,
        unavailable: options.unavailable,
    })
}

impl OcrEngine for CountingEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);
        if let Some(gate) = &self.gate {
            gate.wait();
        }
        if let Some(overlap) = &self.overlap {
            if overlap.wait_for_peer().is_err() {
                self.active.fetch_sub(1, Ordering::SeqCst);
                return Err(OcrError::Engine);
            }
        }
        self.active.fetch_sub(1, Ordering::SeqCst);
        if self.panic_first.swap(false, Ordering::SeqCst) {
            panic!("synthetic OCR engine panic");
        }
        if self.fail_first.swap(false, Ordering::SeqCst) || self.unavailable {
            if self.unavailable {
                return Err(OcrError::Unavailable);
            }
            return Err(OcrError::Engine);
        }
        let remaining = self.temporary_failures.load(Ordering::SeqCst);
        if remaining > 0 {
            if remaining != usize::MAX {
                self.temporary_failures.fetch_sub(1, Ordering::SeqCst);
            }
            return Err(OcrError::EngineFailure(EngineFailure::new(
                "com.apple.Vision",
                9,
            )));
        }
        if let Some(code) = self.vision_failure_code {
            return Err(OcrError::EngineFailure(EngineFailure::new(
                "com.apple.Vision",
                code,
            )));
        }
        let text = self
            .texts
            .lock()
            .expect("texts lock")
            .pop_front()
            .unwrap_or_else(|| self.default_text.clone());
        Ok(OcrOutput {
            text: text.clone(),
            lines: vec![OcrLine {
                text,
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: self.id.to_string(),
            duration_ms: 1,
        })
    }
}

struct QueueFixture {
    _temp: TempDir,
    vault: PathBuf,
    db: Arc<Db>,
}

fn queue_fixture(prefix: &str) -> QueueFixture {
    let temp = temp_dir(prefix);
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    vault::create_vault(&vault).expect("vault");
    let db = Arc::new(Db::open(&app_data).expect("db"));
    QueueFixture {
        _temp: temp,
        vault,
        db,
    }
}

fn synthetic_png(seed: u8) -> Vec<u8> {
    let image = image::RgbImage::from_fn(24, 24, |x, y| {
        image::Rgb([seed, (x * 7) as u8, (y * 5) as u8])
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("synthetic PNG encodes");
    cursor.into_inner()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn inbox_path(fixture: &QueueFixture, name: &str) -> PathBuf {
    fixture.vault.join("Inbox").join(name)
}

fn write_inbox(fixture: &QueueFixture, name: &str, bytes: &[u8]) -> PathBuf {
    let path = inbox_path(fixture, name);
    write_file(&path, bytes);
    path
}

fn rebuild(fixture: &QueueFixture) {
    vault::rebuild_index(&fixture.vault, &fixture.db).expect("rebuild");
}

fn row(fixture: &QueueFixture, rel: &str) -> ligpit_lib::db::FileRow {
    fixture
        .db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .unwrap_or_else(|| panic!("missing row {rel}"))
}

fn enqueue_while_held(queue: &Arc<OcrQueue>, paths: Vec<PathBuf>, gate: &Gate, waiters: usize) {
    let (sender, receiver) = mpsc::channel();
    let enqueue_queue = Arc::clone(queue);
    let handle = std::thread::spawn(move || {
        enqueue_queue.enqueue(paths);
        let _ = sender.send(());
    });
    if let Err(error) = receiver.recv_timeout(WAIT_TIMEOUT) {
        gate.release();
        let _ = handle.join();
        panic!("enqueue must return while the engine is held: {error:?}");
    }
    let held = gate.wait_for_waiters(waiters);
    if !held {
        let found = gate.waiters();
        gate.release();
        let _ = handle.join();
        panic!(
            "expected {waiters} OCR workers held by the gate, found {found} within {WAIT_TIMEOUT:?}"
        );
    }
    handle.join().expect("enqueue thread should finish");
}

fn measure_enqueue(
    vault: &Path,
    db: &Arc<Db>,
    engine: &Arc<CountingEngine>,
    paths: &[PathBuf],
) -> Duration {
    let queue = OcrQueue::with_engine(vault, Arc::clone(db), trait_engine(engine)).expect("queue");
    let target = min_cpu_span();
    let mut total = Duration::ZERO;
    let mut count = 0u32;
    loop {
        let batch = paths.to_vec();
        let ((), elapsed) = cpu_duration_once("enqueue batch", || queue.enqueue(batch));
        total += elapsed;
        count += 1;
        assert!(queue.wait_until_idle(WAIT_TIMEOUT));
        if count >= 3 && total >= target {
            break;
        }
    }
    queue.shutdown();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    total / count
}

fn trait_engine(engine: &Arc<CountingEngine>) -> Arc<dyn OcrEngine + Send + Sync> {
    engine.clone()
}

fn measure_enqueue_with_old_checks(
    vault: &Path,
    db: &Arc<Db>,
    engine: &Arc<CountingEngine>,
    old_paths: &[PathBuf],
    paths: &[PathBuf],
) -> Duration {
    let queue = OcrQueue::with_engine(vault, Arc::clone(db), trait_engine(engine)).expect("queue");
    queue_testing::hold_workers(&queue, true);
    queue_testing::enqueue_old_checks(&queue, old_paths.to_vec());
    let target = min_cpu_span();
    let mut total = Duration::ZERO;
    let mut count = 0u32;
    loop {
        let batch = paths.to_vec();
        let ((), elapsed) = cpu_duration_once("enqueue after old checks", || queue.enqueue(batch));
        total += elapsed;
        count += 1;
        queue_testing::clear_waiting_reads(&queue);
        if count >= 3 && total >= target {
            break;
        }
    }
    queue.shutdown();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    total / count
}

fn measure_repeated_enqueue(
    vault: &Path,
    db: &Arc<Db>,
    engine: &Arc<CountingEngine>,
    paths: &[PathBuf],
) -> Duration {
    let queue = OcrQueue::with_engine(vault, Arc::clone(db), trait_engine(engine)).expect("queue");
    queue_testing::hold_workers(&queue, true);
    queue.enqueue(paths.to_vec());
    let target = min_cpu_span();
    let mut total = Duration::ZERO;
    let mut count = 0u32;
    loop {
        let batch = paths.to_vec();
        let ((), elapsed) =
            cpu_duration_once("repeated enqueue while waiting", || queue.enqueue(batch));
        total += elapsed;
        count += 1;
        if count >= 3 && total >= target {
            break;
        }
    }
    queue.shutdown();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    total / count
}

#[test]
fn enqueue_fifty_images_returns_quickly_and_uses_at_most_two_workers() {
    let fixture = queue_fixture("ligpit-queue-50");
    let gate = Gate::new();
    let overlap = Overlap::new();
    let engine = mock_engine(
        "mock",
        "Synthetic receipt 1234",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            overlap: Some(Arc::clone(&overlap)),
            ..EngineOptions::default()
        },
    );
    let queue = Arc::new(
        OcrQueue::with_engine(
            &fixture.vault,
            Arc::clone(&fixture.db),
            trait_engine(&engine),
        )
        .expect("queue"),
    );
    let receiver = queue.subscribe();

    let mut paths = Vec::new();
    for index in 0..50u8 {
        let name = format!("item-{index:02}.png");
        paths.push(write_inbox(&fixture, &name, &synthetic_png(index)));
    }
    rebuild(&fixture);

    enqueue_while_held(&queue, paths, &gate, 2);
    let extra = gate.wait_for_extra_waiters(2, Duration::from_millis(500));
    assert_eq!(
        extra, None,
        "a third OCR worker reached the gate while two were held"
    );
    assert_eq!(MAX_OCR_WORKERS, 2, "the public worker limit must stay two");
    gate.release();
    overlap
        .wait_until_met()
        .expect("two OCR jobs must wait for each other at the same time");
    assert!(
        queue.wait_until_idle(WAIT_TIMEOUT),
        "queue should finish 50 small jobs"
    );
    assert_eq!(engine.calls.load(Ordering::SeqCst), 50);
    assert_eq!(
        engine.max_active.load(Ordering::SeqCst),
        2,
        "two workers must overlap and a third must never start"
    );
    let snapshot = queue.progress();
    assert_eq!(snapshot.total, 50);
    assert_eq!(snapshot.completed, 50);
    assert_eq!(snapshot.failed, 0);
    assert_eq!(snapshot.running, 0);
    let rows = fixture.db.files().expect("files");
    assert_eq!(rows.len(), 50);
    assert!(rows.iter().all(|row| row.ocr_state == "done"));

    let events: Vec<_> = receiver.try_iter().collect();
    let running: Vec<_> = events
        .iter()
        .filter(|event| event.state == OcrFileState::Running)
        .collect();
    let done: Vec<_> = events
        .iter()
        .filter(|event| event.state == OcrFileState::Done)
        .collect();
    assert_eq!(running.len(), 50);
    assert_eq!(done.len(), 50);
    assert!(events.iter().all(|event| event.overall_total == 50));
    assert_eq!(done.last().map(|event| event.overall_done), Some(50));
}

#[test]
fn done_writes_readable_ocr_text_and_updates_row_and_search_together() {
    let fixture = queue_fixture("ligpit-queue-done");
    let bytes = synthetic_png(7);
    let path = write_inbox(&fixture, "receipt.png", &bytes);
    let hash = sha256_hex(&bytes);
    let rel = "Inbox/receipt.png";
    let engine = mock_engine(
        "mock",
        "Unique receipt token 5555",
        EngineOptions::default(),
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    let receiver = queue.subscribe();
    rebuild(&fixture);
    queue.enqueue(vec![path.clone()]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));

    assert_eq!(fs::read(&path).expect("original"), bytes);
    let row = row(&fixture, rel);
    assert_eq!(row.ocr_state, "done");
    assert_eq!(row.ocr_engine.as_deref(), Some("mock"));
    let record = metadata::read_ocr_record(&fixture.vault, &hash)
        .expect("read record")
        .expect("record exists");
    assert_eq!(record.state, "done");
    assert_eq!(record.engine.as_deref(), Some("mock"));
    assert!(record.text.contains("Unique receipt token 5555"));
    assert!(metadata::ocr_path(&fixture.vault, &hash).is_file());
    let hits = search::search(&fixture.db, "Unique").expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].file_id, row.id);
    assert_eq!(hits[0].sha256, hash);
    let states: Vec<_> = receiver.try_iter().map(|event| event.state).collect();
    assert!(states.contains(&OcrFileState::Queued));
    assert!(states.contains(&OcrFileState::Running));
    assert_eq!(states.last(), Some(&OcrFileState::Done));
}

#[test]
fn restart_resumes_queued_and_requeues_crashed_running_rows() {
    let fixture = queue_fixture("ligpit-queue-restart");
    let first = synthetic_png(11);
    let second = synthetic_png(12);
    write_inbox(&fixture, "first.png", &first);
    write_inbox(&fixture, "second.png", &second);
    rebuild(&fixture);
    let first_rel = "Inbox/first.png";
    let first_hash = sha256_hex(&first);
    assert!(fixture
        .db
        .mark_ocr_running(&first_hash, first_rel)
        .expect("mark running"));
    assert_eq!(row(&fixture, first_rel).ocr_state, "running");

    let engine = mock_engine("mock", "Resumed token 2026", EngineOptions::default());
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 2);
    let rows = fixture.db.files().expect("files");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.ocr_state == "done"));
    assert!(rows.iter().all(|row| row.ocr_state != "running"));
    assert_eq!(
        search::search(&fixture.db, "Resumed")
            .expect("search")
            .len(),
        2
    );
}

#[test]
fn rebuild_during_read_still_lands_on_the_right_new_row() {
    let fixture = queue_fixture("ligpit-queue-rebuild-race");
    let bytes = synthetic_png(21);
    let path = write_inbox(&fixture, "race.png", &bytes);
    let rel = "Inbox/race.png";
    let gate = Gate::new();
    let engine = mock_engine(
        "mock",
        "Fresh reading 8080",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    rebuild(&fixture);
    let old_id = row(&fixture, rel).id;
    queue.enqueue(vec![path.clone()]);
    assert!(
        gate.wait_for_waiters(1),
        "the OCR job should reach the engine"
    );
    // Add a row that sorts before race.png so the rebuild assigns race.png a
    // different row id, as a real index rebuild may.
    write_inbox(&fixture, "aaa-filler.png", &synthetic_png(22));
    rebuild(&fixture);
    let new_id = row(&fixture, rel).id;
    assert_ne!(old_id, new_id, "the rebuild changes the row id");
    gate.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));

    let final_row = row(&fixture, rel);
    assert_eq!(final_row.id, new_id);
    assert_eq!(final_row.ocr_state, "done");
    let hits = search::search(&fixture.db, "Fresh").expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].file_id, new_id);
    assert_eq!(hits[0].sha256, sha256_hex(&bytes));
    assert_eq!(fs::read(&path).expect("original"), bytes);
}

#[test]
fn progress_for_one_paper_is_found_however_its_accents_are_written() {
    let fixture = queue_fixture("ligpit-queue-accents");
    let split = "Cafe\u{0301}.png";
    let joined = "Caf\u{00e9}.png";
    let path = write_inbox(&fixture, split, &synthetic_png(41));
    let gate = Gate::new();
    let engine = mock_engine(
        "mock",
        "ACCENTS 4141",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    rebuild(&fixture);
    queue.enqueue(vec![path]);
    assert!(
        gate.wait_for_waiters(1),
        "the paper should be with the engine"
    );
    for name in [split, joined] {
        let progress = queue
            .progress_for(&format!("Inbox/{name}"))
            .expect("the paper being read is found");
        assert_eq!(progress.state, OcrFileState::Running);
    }
    assert!(queue.progress_for("Inbox/Cafe.png").is_none());
    gate.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
}

#[test]
fn a_paper_removed_while_it_is_read_is_not_read_again() {
    let fixture = queue_fixture("ligpit-queue-removed");
    let path = write_inbox(&fixture, "gone.png", &synthetic_png(77));
    let gate = Gate::new();
    let engine = mock_engine(
        "mock",
        "REMOVED 7777",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    rebuild(&fixture);
    queue.enqueue(vec![path.clone()]);
    assert!(gate.wait_for_waiters(1), "the paper should be being read");
    queue.enqueue(vec![path.clone()]);
    queue.cancel_path(&path);
    fs::remove_file(&path).expect("remove the paper");
    gate.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    assert!(queue.progress_for("Inbox/gone.png").is_none());
}

#[test]
fn file_edited_while_being_read_stays_queued_and_saves_the_old_hash_reading() {
    let fixture = queue_fixture("ligpit-queue-edit-race");
    let old_bytes = synthetic_png(31);
    let new_bytes = synthetic_png(32);
    let path = write_inbox(&fixture, "changed.png", &old_bytes);
    let old_hash = sha256_hex(&old_bytes);
    let new_hash = sha256_hex(&new_bytes);
    let rel = "Inbox/changed.png";
    let gate = Gate::new();
    let engine = mock_engine(
        "mock",
        "OLDREADING 1111",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    rebuild(&fixture);
    queue.enqueue(vec![path.clone()]);
    assert!(
        gate.wait_for_waiters(1),
        "the OCR job should reach the engine"
    );
    write_file(&path, &new_bytes);
    rebuild(&fixture);
    gate.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));

    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    let final_row = row(&fixture, rel);
    assert_eq!(final_row.sha256, new_hash);
    assert_eq!(final_row.ocr_state, "queued");
    assert!(
        search::search(&fixture.db, "OLDREADING")
            .expect("search")
            .is_empty(),
        "the edited file must not receive the old reading"
    );
    let old_record = metadata::read_ocr_record(&fixture.vault, &old_hash)
        .expect("read")
        .expect("old hash record");
    assert_eq!(old_record.state, "done");
    assert!(old_record.text.contains("OLDREADING"));
    assert!(
        metadata::read_ocr_record(&fixture.vault, &new_hash)
            .expect("read")
            .is_none(),
        "new content has no reading yet"
    );
    assert!(fixture
        .db
        .files()
        .expect("files")
        .iter()
        .all(|row| row.ocr_state != "running"));
}

#[test]
fn a_new_paper_under_a_name_still_being_read_is_read_too() {
    let fixture = queue_fixture("ligpit-queue-reused-name");
    let path = write_inbox(&fixture, "scan.png", &synthetic_png(232));
    let rel = "Inbox/scan.png";
    let gate = Gate::new();
    let engine = mock_engine(
        "mock",
        "SOMEWORDS 2323",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    rebuild(&fixture);
    queue.enqueue(vec![path.clone()]);
    assert!(gate.wait_for_waiters(1));
    let drawer = fixture.vault.join("Receipts").join("2026");
    fs::create_dir_all(&drawer).expect("year");
    fs::rename(&path, drawer.join("scan.png")).expect("file the first paper");
    write_file(&path, &synthetic_png(233));
    rebuild(&fixture);
    queue.enqueue(vec![path.clone()]);
    gate.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 2);
    assert_eq!(row(&fixture, rel).ocr_state, "done");
}

#[test]
fn a_file_that_cannot_be_opened_is_left_to_be_read_later() {
    let fixture = queue_fixture("ligpit-queue-open-trouble");
    let a = write_inbox(&fixture, "a.png", &synthetic_png(234));
    let b = write_inbox(&fixture, "b.png", &synthetic_png(235));
    let gone_bytes = synthetic_png(236);
    let gone = write_inbox(&fixture, "gone.png", &gone_bytes);
    let gate = Gate::new();
    let clock = FakeClock::new();
    let engine = mock_engine(
        "mock",
        "HELDWORDS 3434",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine_and_clock(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
        Arc::clone(&clock) as Arc<dyn Clock>,
    )
    .expect("queue");
    rebuild(&fixture);
    queue.enqueue(vec![a, b]);
    assert!(gate.wait_for_waiters(2));
    queue.enqueue(vec![gone.clone()]);
    fs::remove_file(&gone).expect("remove before its turn");
    gate.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(row(&fixture, "Inbox/gone.png").ocr_state, "queued");
    assert!(
        metadata::read_ocr_record(&fixture.vault, &sha256_hex(&gone_bytes))
            .expect("read")
            .is_none()
    );
    assert_eq!(queue.progress().failed, 0);
    let samples = clock.samples();
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        clock.samples() <= samples + 1,
        "an unopenable file kept the wake watcher busy: {} samples in 400 ms",
        clock.samples().saturating_sub(samples)
    );
}

#[test]
fn identical_files_share_one_reading() {
    let fixture = queue_fixture("ligpit-queue-identical");
    let bytes = synthetic_png(41);
    let first = write_inbox(&fixture, "copy-a.png", &bytes);
    let second = write_inbox(&fixture, "copy-b.png", &bytes);
    let hash = sha256_hex(&bytes);
    rebuild(&fixture);
    let gate = Gate::new();
    let engine = mock_engine(
        "mock",
        "SHAREDTOKEN 1212",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.enqueue(vec![first, second]);
    assert!(
        gate.wait_for_waiters(1),
        "one of the identical files should reach the engine"
    );
    gate.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    let rows = fixture.db.files().expect("files");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.sha256 == hash));
    assert!(rows.iter().all(|row| row.ocr_state == "done"));
    assert_eq!(
        search::search(&fixture.db, "SHAREDTOKEN")
            .expect("search")
            .len(),
        2
    );
    let ocr_entries = fs::read_dir(metadata::ocr_dir(&fixture.vault))
        .expect("ocr dir")
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".txt"))
        .count();
    assert_eq!(ocr_entries, 1);
}

#[cfg(debug_assertions)]
#[test]
fn cloud_placeholder_stays_queued_and_reports_waiting_without_looping() {
    let fixture = queue_fixture("ligpit-queue-cloud");
    let bytes = synthetic_png(51);
    let path = write_inbox(&fixture, "cloud.png", &bytes);
    let rel = "Inbox/cloud.png";
    rebuild(&fixture);
    queue_testing::mark_cloud_placeholder_for(&path);
    let engine = mock_engine("mock", "Should not run 1234", EngineOptions::default());
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.enqueue(vec![path.clone()]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(row(&fixture, rel).ocr_state, "queued");
    let snapshot = queue.progress();
    assert_eq!(snapshot.total, 1);
    assert_eq!(snapshot.completed, 0);
    assert_eq!(snapshot.running, 0);
    assert_eq!(snapshot.queued, 0);
    assert_eq!(snapshot.waiting, 1);
    assert_eq!(snapshot.failed, 0);
    assert_eq!(snapshot.files[0].state, OcrFileState::Waiting);
    assert!(snapshot.files[0]
        .detail
        .as_deref()
        .is_some_and(|detail| detail.contains("waiting")));

    queue_testing::clear_cloud_placeholder_for(&path);
    queue.enqueue(vec![path]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    assert_eq!(row(&fixture, rel).ocr_state, "done");
}

#[test]
fn locked_and_corrupt_files_are_calm_and_do_not_block_the_queue() {
    let fx = queue_fixture("ligpit-queue-bad-files");
    let good_bytes = synthetic_png(61);
    let good = write_inbox(&fx, "good.png", &good_bytes);
    let locked = write_inbox(
        &fx,
        "locked.pdf",
        &fs::read(fixture("locked.pdf")).expect("locked fixture"),
    );
    let corrupt_image = write_inbox(&fx, "corrupt.jpg", b"not really a jpeg");
    let corrupt_pdf = write_inbox(&fx, "corrupt.pdf", b"%PDF-1.7 not really a pdf");
    rebuild(&fx);
    let engine = mock_engine("mock", "GOODTOKEN 4242", EngineOptions::default());
    let queue =
        OcrQueue::with_engine(&fx.vault, Arc::clone(&fx.db), trait_engine(&engine)).expect("queue");
    queue.enqueue(vec![good, locked, corrupt_image, corrupt_pdf]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));

    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    assert_eq!(row(&fx, "Inbox/good.png").ocr_state, "done");
    let locked_row = row(&fx, "Inbox/locked.pdf");
    assert_eq!(locked_row.ocr_state, "needs_password");
    assert_eq!(locked_row.ocr_engine, None);
    let locked_hash = locked_row.sha256.clone();
    let locked_record = metadata::read_ocr_record(&fx.vault, &locked_hash)
        .expect("read")
        .expect("record");
    assert_eq!(locked_record.state, "needs_password");
    assert!(locked_record.text.is_empty());
    assert_eq!(row(&fx, "Inbox/corrupt.jpg").ocr_state, "failed");
    assert_eq!(row(&fx, "Inbox/corrupt.pdf").ocr_state, "failed");
    assert!(fx
        .db
        .files()
        .expect("files")
        .iter()
        .all(|row| row.ocr_state != "running"));
    assert_eq!(
        search::search(&fx.db, "GOODTOKEN").expect("search").len(),
        1
    );
    let snapshot = queue.progress();
    assert_eq!(snapshot.completed, 4);
    assert_eq!(snapshot.failed, 2);
}

#[test]
fn retry_failed_reprocesses_a_failed_file() {
    let fixture = queue_fixture("ligpit-queue-retry");
    let path = write_inbox(&fixture, "flaky.png", &synthetic_png(71));
    let rel = "Inbox/flaky.png";
    rebuild(&fixture);
    let engine = mock_engine(
        "mock",
        "RETRIEDTOKEN 7777",
        EngineOptions {
            fail_first: true,
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.enqueue(vec![path]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    assert_eq!(row(&fixture, rel).ocr_state, "failed");
    assert_eq!(queue.progress().failed, 1);

    assert_eq!(queue.retry_failed().expect("retry"), 1);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 2);
    assert_eq!(row(&fixture, rel).ocr_state, "done");
    assert_eq!(
        search::search(&fixture.db, "RETRIEDTOKEN")
            .expect("search")
            .len(),
        1
    );
    let record = metadata::read_ocr_record(&fixture.vault, &row(&fixture, rel).sha256)
        .expect("read")
        .expect("record");
    assert_eq!(record.state, "done");
    assert!(record.text.contains("RETRIEDTOKEN"));
}

#[test]
fn panic_inside_a_job_becomes_failed_and_the_queue_continues() {
    let fixture = queue_fixture("ligpit-queue-panic");
    let first = write_inbox(&fixture, "panic.png", &synthetic_png(81));
    let second = write_inbox(&fixture, "after.png", &synthetic_png(82));
    rebuild(&fixture);
    let engine = mock_engine(
        "mock",
        "AFTERPANIC 8080",
        EngineOptions {
            panic_first: true,
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.enqueue(vec![first, second]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 2);
    let rows = fixture.db.files().expect("files");
    let failed = rows.iter().filter(|row| row.ocr_state == "failed").count();
    let done = rows.iter().filter(|row| row.ocr_state == "done").count();
    assert_eq!(failed, 1);
    assert_eq!(done, 1);
    assert!(rows.iter().all(|row| row.ocr_state != "running"));
    assert_eq!(
        search::search(&fixture.db, "AFTERPANIC")
            .expect("search")
            .len(),
        1
    );
    assert_eq!(queue.progress().failed, 1);
    assert_eq!(queue.progress().completed, 2);
}

#[test]
fn shutdown_cancels_promptly_and_restart_resumes_the_queued_row() {
    let fixture = queue_fixture("ligpit-queue-cancel");
    let path = write_inbox(&fixture, "cancel.png", &synthetic_png(91));
    let rel = "Inbox/cancel.png";
    let gate = Gate::new();
    let engine = mock_engine(
        "mock",
        "SHOULDNOTLAND 9999",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = Arc::new(
        OcrQueue::with_engine(
            &fixture.vault,
            Arc::clone(&fixture.db),
            trait_engine(&engine),
        )
        .expect("queue"),
    );
    rebuild(&fixture);
    queue.enqueue(vec![path]);
    assert!(
        gate.wait_for_waiters(1),
        "the running OCR job should reach the engine"
    );
    assert_eq!(row(&fixture, rel).ocr_state, "running");

    let (sender, receiver) = mpsc::channel();
    let shutdown_queue = Arc::clone(&queue);
    let handle = std::thread::spawn(move || {
        shutdown_queue.shutdown();
        let _ = sender.send(());
    });
    if let Err(error) = receiver.recv_timeout(WAIT_TIMEOUT) {
        gate.release();
        let _ = handle.join();
        panic!("shutdown must not wait on a running job: {error:?}");
    }
    handle.join().expect("shutdown thread should finish");
    assert_eq!(gate.waiters(), 1, "the running job should still be held");
    assert_eq!(row(&fixture, rel).ocr_state, "queued");
    assert_eq!(queue.progress().running, 0);
    gate.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    drop(queue);

    let resume_engine = mock_engine("mock", "RESUMED 3131", EngineOptions::default());
    let resumed = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&resume_engine),
    )
    .expect("resumed queue");
    assert!(resumed.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(resume_engine.calls.load(Ordering::SeqCst), 1);
    assert_eq!(row(&fixture, rel).ocr_state, "done");
    assert_eq!(
        search::search(&fixture.db, "RESUMED")
            .expect("search")
            .len(),
        1
    );
    assert!(fixture
        .db
        .files()
        .expect("files")
        .iter()
        .all(|row| row.ocr_state != "running"));
}

#[test]
fn unavailable_engine_stays_queued_and_retries_at_next_start() {
    let fixture = queue_fixture("ligpit-queue-unavailable");
    let path = write_inbox(&fixture, "receipt.png", &synthetic_png(101));
    let rel = "Inbox/receipt.png";
    let hash = sha256_hex(&synthetic_png(101));
    let engine = mock_engine(
        "windows",
        "",
        EngineOptions {
            unavailable: true,
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    let receiver = queue.subscribe();
    rebuild(&fixture);
    queue.enqueue(vec![path.clone()]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let current_row = row(&fixture, rel);
    assert_eq!(current_row.ocr_state, "queued");
    assert_eq!(current_row.ocr_engine, None);
    assert!(
        metadata::read_ocr_record(&fixture.vault, &hash)
            .expect("read")
            .is_none(),
        "an unavailable reading must not be saved as finished"
    );
    let events: Vec<_> = receiver.try_iter().collect();
    let final_event = events.last().expect("final progress event");
    assert_eq!(final_event.state, OcrFileState::Waiting);
    assert_eq!(
        final_event.detail.as_deref(),
        Some("text reading is not available")
    );
    let snapshot = queue.progress();
    assert_eq!(snapshot.total, 1);
    assert_eq!(snapshot.completed, 0);
    assert_eq!(snapshot.running, 0);
    assert_eq!(snapshot.queued, 0);
    assert_eq!(snapshot.waiting, 1);
    assert_eq!(snapshot.failed, 0);
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    let extra_events: Vec<_> = receiver.try_iter().collect();
    assert!(
        extra_events.is_empty(),
        "unavailable must not loop: {extra_events:?}"
    );
    drop(queue);

    let later_engine = mock_engine("windows", "AVAILABLE LATER 4444", EngineOptions::default());
    let later = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&later_engine),
    )
    .expect("later queue");
    assert!(later.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(later_engine.calls.load(Ordering::SeqCst), 1);
    let later_row = row(&fixture, rel);
    assert_eq!(later_row.ocr_state, "done");
    assert!(!search::search(&fixture.db, "AVAILABLE")
        .expect("search")
        .is_empty());
}

#[test]
fn vision_error_codes_keep_domain_and_only_system_failures_are_temporary() {
    for code in [1, 3, 6, 9, 10, 11, 17, 20, 23] {
        let error = OcrError::EngineFailure(EngineFailure::new("com.apple.Vision", code));
        assert!(
            error.is_temporary(),
            "Vision code {code} should be temporary"
        );
        assert_eq!(error.to_string(), "text recognition failed");
        let OcrError::EngineFailure(failure) = &error else {
            unreachable!();
        };
        assert_eq!(failure.domain(), "com.apple.Vision");
        assert_eq!(failure.code(), code);
    }
    for code in [-1, 0, 2, 4, 5, 7, 8, 12, 13, 14, 15, 16, 18, 19, 21, 22, 24] {
        let error = OcrError::EngineFailure(EngineFailure::new("com.apple.Vision", code));
        assert!(
            !error.is_temporary(),
            "Vision code {code} should be permanent"
        );
    }
    let text_recognition =
        OcrError::EngineFailure(EngineFailure::new("TextRecognition.CRImageReaderError", 1));
    assert!(text_recognition.is_temporary());
    let helper = OcrError::EngineFailure(EngineFailure::new("ligpit.ocr-helper", 2));
    assert!(helper.is_temporary());
    let other = OcrError::EngineFailure(EngineFailure::new("OtherDomain", 9));
    assert!(!other.is_temporary());
    assert!(!OcrError::Engine.is_temporary());
}

#[test]
fn temporary_vision_failure_is_retried_once_and_then_succeeds() {
    let fixture = queue_fixture("ligpit-queue-temporary-recovered");
    let path = write_inbox(&fixture, "receipt.png", &synthetic_png(161));
    let rel = "Inbox/receipt.png";
    let engine = mock_engine(
        "mock",
        "RETRIED READING 1616",
        EngineOptions {
            temporary_failures: 1,
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    let receiver = queue.subscribe();
    rebuild(&fixture);
    queue.enqueue(vec![path]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));

    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        2,
        "a temporary failure must be retried exactly once"
    );
    let final_row = row(&fixture, rel);
    assert_eq!(final_row.ocr_state, "done");
    let record = metadata::read_ocr_record(&fixture.vault, &final_row.sha256)
        .expect("read")
        .expect("record");
    assert_eq!(record.state, "done");
    assert!(record.text.contains("RETRIED READING 1616"));
    let snapshot = queue.progress();
    assert_eq!(snapshot.completed, 1);
    assert_eq!(snapshot.failed, 0);
    let events: Vec<_> = receiver.try_iter().collect();
    assert_eq!(
        events.last().map(|event| event.state),
        Some(OcrFileState::Done)
    );
}

#[test]
fn temporary_vision_failure_twice_stays_queued_for_the_next_start_without_looping() {
    let fixture = queue_fixture("ligpit-queue-temporary-waiting");
    let bytes = synthetic_png(162);
    let path = write_inbox(&fixture, "receipt.png", &bytes);
    let rel = "Inbox/receipt.png";
    let hash = sha256_hex(&bytes);
    let engine = mock_engine(
        "mock",
        "SHOULD NOT LAND YET 1626",
        EngineOptions {
            temporary_failures: usize::MAX,
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    let receiver = queue.subscribe();
    rebuild(&fixture);
    queue.enqueue(vec![path]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));

    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        2,
        "a temporary failure gets one retry and must not loop"
    );
    let current_row = row(&fixture, rel);
    assert_eq!(current_row.ocr_state, "queued");
    assert_eq!(current_row.ocr_engine, None);
    assert!(
        metadata::read_ocr_record(&fixture.vault, &hash)
            .expect("read")
            .is_none(),
        "a temporary failure must not be stored as a finished reading"
    );
    let snapshot = queue.progress();
    assert_eq!(snapshot.total, 1);
    assert_eq!(snapshot.completed, 0);
    assert_eq!(snapshot.running, 0);
    assert_eq!(snapshot.queued, 0);
    assert_eq!(snapshot.waiting, 1);
    assert_eq!(snapshot.failed, 0);
    assert_eq!(snapshot.files[0].state, OcrFileState::Waiting);
    assert_eq!(
        snapshot.files[0].detail.as_deref(),
        Some("text recognition failed")
    );
    let events: Vec<_> = receiver.try_iter().collect();
    let final_event = events.last().expect("final event");
    assert_eq!(final_event.state, OcrFileState::Waiting);
    assert_eq!(
        final_event.detail.as_deref(),
        Some("text recognition failed")
    );
    let extra_events: Vec<_> = receiver.try_iter().collect();
    assert!(
        extra_events.is_empty(),
        "a temporary failure must not loop: {extra_events:?}"
    );
    drop(queue);

    let later_engine = mock_engine("mock", "TEMPORARY LATER 1627", EngineOptions::default());
    let later = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&later_engine),
    )
    .expect("later queue");
    assert!(later.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 2);
    assert_eq!(later_engine.calls.load(Ordering::SeqCst), 1);
    let later_row = row(&fixture, rel);
    assert_eq!(later_row.ocr_state, "done");
    let record = metadata::read_ocr_record(&fixture.vault, &later_row.sha256)
        .expect("read")
        .expect("record");
    assert_eq!(record.state, "done");
    assert!(record.text.contains("TEMPORARY LATER 1627"));
}

#[test]
fn idle_queue_wake_watcher_does_not_sample_the_clock() {
    let fixture = queue_fixture("ligpit-queue-idle-wake");
    let clock = FakeClock::new();
    let engine = mock_engine("mock", "unused", EngineOptions::default());
    let queue = OcrQueue::with_engine_and_clock(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
        Arc::clone(&clock) as Arc<dyn Clock>,
    )
    .expect("queue");
    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(
        clock.samples(),
        0,
        "the wake watcher must rest with nothing in the Waiting state"
    );
    drop(queue);
}

#[test]
fn waiting_queue_wake_watcher_checks_at_most_every_two_seconds() {
    let fixture = queue_fixture("ligpit-queue-waiting-wake");
    let path = write_inbox(&fixture, "receipt.png", &synthetic_png(165));
    let clock = FakeClock::new();
    let engine = mock_engine(
        "mock",
        "UNUSED 1651",
        EngineOptions {
            temporary_failures: usize::MAX,
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine_and_clock(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
        Arc::clone(&clock) as Arc<dyn Clock>,
    )
    .expect("queue");
    rebuild(&fixture);
    queue.enqueue(vec![path]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let samples = clock.samples();
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        clock.samples() <= samples + 1,
        "a waiting queue sampled the clock {} more times in 400 ms",
        clock.samples().saturating_sub(samples)
    );
    drop(queue);
}

#[test]
fn waiting_reading_is_tried_again_by_itself_after_sleep() {
    let fixture = queue_fixture("ligpit-queue-wake-retry");
    let path = write_inbox(&fixture, "receipt.png", &synthetic_png(164));
    let rel = "Inbox/receipt.png";
    let clock = FakeClock::new();
    let engine = mock_engine(
        "mock",
        "AFTER SLEEP 1641",
        EngineOptions {
            temporary_failures: 2,
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine_and_clock(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
        Arc::clone(&clock) as Arc<dyn Clock>,
    )
    .expect("queue");
    let receiver = queue.subscribe();
    rebuild(&fixture);
    queue.enqueue(vec![path]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(row(&fixture, rel).ocr_state, "queued");
    assert_eq!(engine.calls.load(Ordering::SeqCst), 2);
    std::thread::sleep(Duration::from_millis(250));
    clock.advance_asleep(Duration::from_secs(3600));
    let deadline = Instant::now() + Duration::from_secs(10);
    while row(&fixture, rel).ocr_state != "done" {
        assert!(
            Instant::now() < deadline,
            "a reading waiting on a cut-off read must be tried again after waking"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 3);
    let mut saw_waiting = false;
    let mut requeued_event = false;
    for event in receiver.try_iter() {
        if event.state == OcrFileState::Waiting {
            saw_waiting = true;
        } else if saw_waiting && event.state == OcrFileState::Queued {
            requeued_event = true;
        }
    }
    assert!(
        requeued_event,
        "waking a waiting reading must send its queued progress event"
    );
    assert!(search::search(&fixture.db, "AFTER")
        .expect("search")
        .iter()
        .any(|hit| hit.vault_rel_path == rel));
}

#[test]
fn a_new_batch_does_not_forget_a_waiting_paper() {
    let fixture = queue_fixture("ligpit-queue-keep-waiting");
    let a = write_inbox(&fixture, "a.png", &synthetic_png(237));
    let b = write_inbox(&fixture, "b.png", &synthetic_png(238));
    let clock = FakeClock::new();
    let engine = mock_engine(
        "mock",
        "LATERWORDS 5656",
        EngineOptions {
            temporary_failures: 2,
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine_and_clock(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
        Arc::clone(&clock) as Arc<dyn Clock>,
    )
    .expect("queue");
    rebuild(&fixture);
    queue.enqueue(vec![a]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    queue.enqueue(vec![b]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    std::thread::sleep(Duration::from_millis(250));
    clock.advance_asleep(Duration::from_secs(3600));
    let deadline = Instant::now() + Duration::from_secs(10);
    while row(&fixture, "Inbox/a.png").ocr_state != "done" {
        assert!(
            Instant::now() < deadline,
            "the waiting paper must be tried after waking"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn permanent_vision_failure_is_not_retried_and_ends_failed() {
    let fixture = queue_fixture("ligpit-queue-vision-invalid-image");
    let path = write_inbox(&fixture, "receipt.png", &synthetic_png(163));
    let rel = "Inbox/receipt.png";
    let engine = mock_engine(
        "mock",
        "SHOULD NOT LAND 1636",
        EngineOptions {
            vision_failure_code: Some(13),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    let receiver = queue.subscribe();
    rebuild(&fixture);
    queue.enqueue(vec![path]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));

    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        1,
        "a permanent Vision failure must not be retried"
    );
    let final_row = row(&fixture, rel);
    assert_eq!(final_row.ocr_state, "failed");
    let snapshot = queue.progress();
    assert_eq!(snapshot.failed, 1);
    assert_eq!(snapshot.waiting, 0);
    let events: Vec<_> = receiver.try_iter().collect();
    assert_eq!(
        events.last().map(|event| event.state),
        Some(OcrFileState::Failed)
    );
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn fake_helper_answers_and_is_reused() {
    let engine = vision_engine_for_tests(
        Some("answer"),
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    let image = decode::decode_bytes(&synthetic_png(201)).expect("synthetic image");
    let first = engine.ocr_image(&image).expect("fake helper answer");
    assert_eq!(first.engine, "vision");
    assert!(first.text.contains("Fake helper reading 2468"));
    let pid = engine.testing_helper_pid().expect("helper pid");
    let second = engine.ocr_image(&image).expect("reused fake helper");
    assert!(second.text.contains("Fake helper reading 2468"));
    assert_eq!(
        engine.testing_helper_pid(),
        Some(pid),
        "one helper should be kept alive and reused"
    );
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn fake_helper_empty_once_reads_words_on_second_try() {
    let engine = vision_engine_for_tests(
        Some("empty-once"),
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    let image = decode::decode_bytes(&synthetic_png(227)).expect("synthetic image");
    let output = engine.ocr_image(&image).expect("fake helper retry answer");
    assert!(
        output.text.contains("Fake helper reading 2468"),
        "{output:?}"
    );
    assert_eq!(engine.testing_recognize_calls(), 2);
    assert_eq!(engine.testing_helper_starts(), 1);
    let pids = engine.testing_helper_pids();
    assert_eq!(pids.len(), 1, "the second try must reuse the same helper");
    assert_eq!(engine.testing_helper_pid(), Some(pids[0]));
    assert!(engine.testing_helper_is_warm());
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn fake_helper_empty_twice_reads_words_from_a_fresh_helper() {
    let engine = vision_engine_for_tests(
        Some("empty-twice"),
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    let image = decode::decode_bytes(&synthetic_png(228)).expect("synthetic image");
    let output = engine.ocr_image(&image).expect("fresh helper answer");
    assert!(
        output.text.contains("Fake helper reading 2468"),
        "{output:?}"
    );
    assert_eq!(engine.testing_recognize_calls(), 3);
    assert_eq!(engine.testing_helper_starts(), 2);
    let pids = engine.testing_helper_pids();
    assert_eq!(pids.len(), 2);
    assert_ne!(pids[0], pids[1], "the third try must use a fresh helper");
    assert!(
        wait_until_gone(pids[0], WAIT_TIMEOUT),
        "the first helper should be reaped before the fresh helper answers"
    );
    assert_eq!(engine.testing_helper_pid(), Some(pids[1]));
    assert!(engine.testing_helper_is_warm());
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn fake_helper_empty_always_saves_no_text_after_three_reads_and_is_not_read_again() {
    let fixture = queue_fixture("ligpit-queue-empty-always");
    let bytes = synthetic_png(229);
    let path = write_inbox(&fixture, "blank.png", &bytes);
    let rel = "Inbox/blank.png";
    let hash = sha256_hex(&bytes);
    rebuild(&fixture);
    let engine = Arc::new(vision_engine_for_tests(
        Some("empty-always"),
        Duration::from_secs(5),
        Duration::from_secs(5),
    ));
    let queue_engine: Arc<dyn OcrEngine + Send + Sync> = engine.clone();
    let queue = OcrQueue::with_engine(&fixture.vault, Arc::clone(&fixture.db), queue_engine)
        .expect("queue");
    queue.enqueue(vec![path]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.testing_recognize_calls(), 3);
    assert_eq!(engine.testing_helper_starts(), 2);
    let saved_row = row(&fixture, rel);
    assert_eq!(saved_row.ocr_state, "no_text");
    assert_eq!(saved_row.ocr_engine, None);
    let saved = metadata::read_ocr_record(&fixture.vault, &hash)
        .expect("record read")
        .expect("record");
    assert_eq!(saved.state, "no_text");
    assert_eq!(saved.text, "");
    let record_path = fixture
        .vault
        .join(".ligpit/ocr")
        .join(format!("{hash}.txt"));
    let raw =
        String::from_utf8(fs::read(&record_path).expect("record bytes")).expect("record utf8");
    assert!(raw.contains("state: no_text\n"), "{raw}");
    let before = fs::read(&record_path).expect("record bytes before restart");
    drop(queue);

    let report = vault::reconcile_index(&fixture.vault, &fixture.db).expect("reconcile");
    assert_eq!(report.requeued_ocr, 0);
    assert_eq!(row(&fixture, rel).ocr_state, "no_text");
    let restarted = mock_engine("mock", "SHOULD NOT READ 0000", EngineOptions::default());
    let next = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&restarted),
    )
    .expect("next queue");
    assert_eq!(next.resume_queued().expect("resume"), 0);
    assert!(next.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(restarted.calls.load(Ordering::SeqCst), 0);
    assert_eq!(row(&fixture, rel).ocr_state, "no_text");
    assert_eq!(engine.testing_recognize_calls(), 3);
    assert_eq!(
        fs::read(&record_path).expect("record bytes after restart"),
        before,
        "a finished no_text reading must not be rewritten at restart"
    );
    drop(next);
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn fake_helper_temporary_error_is_reaped_and_retry_uses_new_helper_then_next_file_reads() {
    let engine = vision_engine_for_tests(
        Some("temp-error-once"),
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    let first_bytes = synthetic_png(209);
    let second_bytes = synthetic_png(210);
    let engine_ref = &engine;
    let (sender, receiver) = mpsc::channel();
    let outcome = std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let _ = sender.send(ocr::ocr_bytes(&first_bytes, engine_ref));
        });
        let mut first_pid = 0u32;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Some(pid) = engine.testing_helper_pid() {
                first_pid = pid;
                break;
            }
            if handle.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_ne!(first_pid, 0, "first helper should start");
        let outcome = receiver
            .recv_timeout(Duration::from_secs(15))
            .expect("retry after temporary helper error");
        handle.join().expect("reader thread");
        let second_pid = engine.testing_helper_pid().expect("second helper pid");
        assert_ne!(
            second_pid, first_pid,
            "a temporary helper failure must end the helper before retry"
        );
        assert!(
            wait_until_gone(first_pid, Duration::from_secs(5)),
            "temporary failure helper {first_pid} must be reaped"
        );
        outcome
    });
    let OcrOutcome::Done(output) = outcome.expect("retry after temporary helper error") else {
        panic!("expected a reading after temporary helper error retry");
    };
    assert!(output.text.contains("Fake helper reading 2468"));
    assert!(engine.testing_helper_is_warm());
    let healthy_pid = engine.testing_helper_pid().expect("healthy helper pid");

    let next = ocr::ocr_bytes(&second_bytes, &engine).expect("next file reading");
    let OcrOutcome::Done(output) = next else {
        panic!("expected the next file to be read");
    };
    assert!(output.text.contains("Fake helper reading 2468"));
    assert_eq!(
        engine.testing_helper_pid(),
        Some(healthy_pid),
        "the next file should reuse the healthy replacement helper"
    );
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn fake_helper_temporary_error_always_ends_helper() {
    let engine = vision_engine_for_tests(
        Some("temp-error"),
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    let image = decode::decode_bytes(&synthetic_png(211)).expect("synthetic image");
    for _ in 0..2 {
        let error = engine
            .ocr_image(&image)
            .expect_err("temporary helper failure");
        let OcrError::EngineFailure(failure) = &error else {
            panic!("expected an engine failure");
        };
        assert_eq!(failure.domain(), "TextRecognition.CRImageReaderError");
        assert_eq!(failure.code(), 1);
        assert!(error.is_temporary());
        assert!(
            engine.testing_helper_pid().is_none(),
            "temporary helper failure must end and reap the helper"
        );
        assert!(!engine.testing_helper_is_warm());
    }
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn fake_helper_permanent_error_keeps_warm_helper() {
    let engine = vision_engine_for_tests(
        Some("permanent-error"),
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    let image = decode::decode_bytes(&synthetic_png(212)).expect("synthetic image");
    let error = engine
        .ocr_image(&image)
        .expect_err("permanent helper failure");
    assert!(!error.is_temporary());
    let pid = engine
        .testing_helper_pid()
        .expect("permanent failure keeps helper");
    assert!(engine.testing_helper_is_warm());
    let error = engine
        .ocr_image(&image)
        .expect_err("permanent helper failure again");
    assert!(!error.is_temporary());
    assert_eq!(
        engine.testing_helper_pid(),
        Some(pid),
        "permanent failure should reuse the warm helper"
    );
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn idle_helper_is_ended_and_starts_again_for_the_next_page() {
    warm_helper_executable();
    let idle = Duration::from_secs(60);
    let engine = ligpit_lib::ocr::vision::VisionEngine::with_test_helper_and_idle(
        env!("CARGO_BIN_EXE_ligpit"),
        Some("answer"),
        Duration::from_secs(5),
        Duration::from_secs(5),
        idle,
    );
    let image = decode::decode_bytes(&synthetic_png(215)).expect("synthetic image");
    let first = engine.ocr_image(&image).expect("first fake helper answer");
    assert!(first.text.contains("Fake helper reading 2468"));
    let first_pid = engine.testing_helper_pid().expect("helper pid");

    let checks = engine.testing_idle_checks();
    engine.testing_advance_idle_clock(Duration::from_secs(50));
    wait_for_idle_checks(&engine, checks + 1);
    assert_eq!(engine.testing_helper_pid(), Some(first_pid));
    assert!(engine.testing_helper_is_warm());

    engine.testing_advance_idle_clock(Duration::from_secs(11));
    wait_for_idle_checks(&engine, checks + 2);
    assert!(engine.testing_helper_pid().is_none());
    assert!(!engine.testing_helper_is_warm());
    assert!(
        wait_until_gone(first_pid, WAIT_TIMEOUT),
        "idle helper {first_pid} should exit after its idle wait"
    );

    let second = engine.ocr_image(&image).expect("next page answer");
    assert!(second.text.contains("Fake helper reading 2468"));
    let second_pid = engine.testing_helper_pid().expect("replacement helper pid");
    assert_ne!(
        second_pid, first_pid,
        "the next page should use a new helper"
    );
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn idle_wait_does_not_end_a_helper_during_a_page_in_progress() {
    warm_helper_executable();
    let temp = temp_dir("ligpit-idle-page");
    let gate = temp.path().join("reply-now");
    let mode = format!("wait-file:{}", gate.display());
    let idle = Duration::from_secs(60);
    let engine = ligpit_lib::ocr::vision::VisionEngine::with_test_helper_and_idle(
        env!("CARGO_BIN_EXE_ligpit"),
        Some(&mode),
        Duration::from_secs(5),
        Duration::from_secs(5),
        idle,
    );
    let image = decode::decode_bytes(&synthetic_png(216)).expect("synthetic image");
    let engine_ref = &engine;
    let (sender, receiver) = mpsc::channel();
    let outcome = std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let _ = sender.send(engine_ref.ocr_image(&image));
        });
        let pid = wait_for_helper_pid(&engine);
        let wakes = engine.testing_idle_wakes();
        for _ in 0..3 {
            engine.testing_advance_idle_clock(idle);
        }
        wait_for_idle_wakes(&engine, wakes + 1);
        assert_eq!(
            engine.testing_helper_pid(),
            Some(pid),
            "a page in progress must not end its helper"
        );
        assert!(process_alive(pid));
        write_file(&gate, b"answer now");
        let outcome = receiver
            .recv_timeout(WAIT_TIMEOUT)
            .expect("held page should finish");
        handle.join().expect("reader thread");
        assert_eq!(
            engine.testing_helper_pid(),
            Some(pid),
            "the helper that answered the held page should stay"
        );
        assert!(engine.testing_helper_is_warm());
        assert!(process_alive(pid));
        outcome
    });
    let outcome = outcome.expect("held page answer");
    assert!(outcome.text.contains("Fake helper reading 2468"));

    let checks = engine.testing_idle_checks();
    engine.testing_advance_idle_clock(idle);
    wait_for_idle_checks(&engine, checks + 1);
    assert!(engine.testing_helper_pid().is_none());
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn new_page_during_idle_wait_restarts_the_clock() {
    warm_helper_executable();
    let idle = Duration::from_secs(60);
    let engine = ligpit_lib::ocr::vision::VisionEngine::with_test_helper_and_idle(
        env!("CARGO_BIN_EXE_ligpit"),
        Some("answer"),
        Duration::from_secs(5),
        Duration::from_secs(5),
        idle,
    );
    let image = decode::decode_bytes(&synthetic_png(217)).expect("synthetic image");
    engine.ocr_image(&image).expect("first page answer");
    let pid = engine.testing_helper_pid().expect("helper pid");

    let checks = engine.testing_idle_checks();
    engine.testing_advance_idle_clock(Duration::from_secs(50));
    wait_for_idle_checks(&engine, checks + 1);
    assert_eq!(engine.testing_helper_pid(), Some(pid));

    engine.ocr_image(&image).expect("second page answer");
    assert_eq!(engine.testing_helper_pid(), Some(pid));

    let checks = engine.testing_idle_checks();
    engine.testing_advance_idle_clock(Duration::from_secs(20));
    wait_for_idle_checks(&engine, checks + 1);
    assert_eq!(
        engine.testing_helper_pid(),
        Some(pid),
        "the second page restarted the idle wait"
    );
    assert!(engine.testing_helper_is_warm());

    engine.testing_advance_idle_clock(Duration::from_secs(45));
    wait_for_idle_checks(&engine, checks + 2);
    assert!(engine.testing_helper_pid().is_none());
    assert!(wait_until_gone(pid, WAIT_TIMEOUT));
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn idle_monitor_does_not_wake_without_a_helper() {
    warm_helper_executable();
    let engine = ligpit_lib::ocr::vision::VisionEngine::with_test_helper_and_idle(
        env!("CARGO_BIN_EXE_ligpit"),
        Some("answer"),
        Duration::from_secs(5),
        Duration::from_secs(5),
        Duration::from_millis(10),
    );
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while engine.testing_idle_checks() == 0 {
        assert!(Instant::now() < deadline, "idle monitor should start");
        std::thread::sleep(Duration::from_millis(2));
    }
    let checks = engine.testing_idle_checks();
    let wakes = engine.testing_idle_wakes();
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(engine.testing_idle_checks(), checks);
    assert_eq!(engine.testing_idle_wakes(), wakes);
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn stopped_helper_keeps_its_limit_across_pretend_sleep() {
    warm_helper_executable();
    let clock = FakeClock::new();
    let engine = ligpit_lib::ocr::vision::VisionEngine::with_test_helper_and_idle_clock(
        env!("CARGO_BIN_EXE_ligpit"),
        Some("hang"),
        Duration::from_millis(150),
        Duration::from_millis(150),
        Duration::from_secs(60),
        Arc::clone(&clock) as Arc<dyn Clock>,
    );
    let image = decode::decode_bytes(&synthetic_png(217)).expect("synthetic image");
    let engine_ref = &engine;
    let (sender, receiver) = mpsc::channel();
    let mut pid = 0u32;
    let deadline = Instant::now() + Duration::from_secs(5);
    std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let _ = sender.send(engine_ref.ocr_image(&image));
        });
        while pid == 0 {
            pid = engine.testing_helper_pid().unwrap_or(0);
            assert!(Instant::now() < deadline, "helper should start");
            std::thread::sleep(Duration::from_millis(2));
        }
        let stopped = std::process::Command::new("/bin/kill")
            .args(["-STOP", &pid.to_string()])
            .status()
            .expect("stop helper");
        assert!(stopped.success());
        clock.advance_asleep(Duration::from_secs(3600));
        std::thread::sleep(Duration::from_millis(250));
        assert!(
            matches!(receiver.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "sleep time must not time out a stopped helper"
        );
        let resumed = std::process::Command::new("/bin/kill")
            .args(["-CONT", &pid.to_string()])
            .status()
            .expect("resume helper");
        assert!(resumed.success());
        clock.advance_awake(Duration::from_millis(151));
        let outcome = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("awake limit should time out the stopped helper");
        assert!(outcome.is_err());
        handle.join().expect("reader thread");
    });
    assert!(wait_until_gone(pid, Duration::from_secs(5)));
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn fake_helper_hang_is_killed_reaped_and_retried_once() {
    let engine = vision_engine_for_tests(
        Some("hang-once"),
        Duration::from_secs(2),
        Duration::from_secs(2),
    );
    let bytes = synthetic_png(202);
    let engine_ref = &engine;
    let (sender, receiver) = mpsc::channel();
    let outcome = std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let _ = sender.send(ocr::ocr_bytes(&bytes, engine_ref));
        });
        let mut first_pid = 0u32;
        let deadline = Instant::now() + WAIT_TIMEOUT;
        while Instant::now() < deadline {
            if let Some(pid) = engine.testing_helper_pid() {
                first_pid = pid;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_ne!(first_pid, 0, "first helper should start");
        let outcome = receiver
            .recv_timeout(WAIT_TIMEOUT)
            .expect("retry should recover after one timeout");
        handle.join().expect("reader thread");
        let second_pid = engine.testing_helper_pid().expect("second helper pid");
        assert_ne!(second_pid, first_pid, "timeout must start a new helper");
        assert!(
            wait_until_gone(first_pid, WAIT_TIMEOUT),
            "timed out helper {first_pid} must be reaped, not left as a zombie"
        );
        outcome
    });
    let OcrOutcome::Done(output) = outcome.expect("retry after timeout") else {
        panic!("expected a reading after retry");
    };
    assert!(output.text.contains("Fake helper reading 2468"));
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn fake_helper_first_answer_timeout_doubles_then_resets_after_good_answer() {
    let base = Duration::from_millis(400);
    let engine = vision_engine_for_tests(Some("timeout-check"), base, Duration::from_millis(400));
    let bytes = synthetic_png(213);
    let outcome = ocr::ocr_bytes(&bytes, &engine).expect("doubled timeout lets slow helper answer");
    assert!(matches!(outcome, OcrOutcome::Done(_)));
    assert!(engine.testing_helper_is_warm());
    assert_eq!(
        engine.testing_observed_timeouts(),
        vec![base, base * 2],
        "a cold timeout should double the next first-answer wait"
    );

    let pid = engine.testing_helper_pid().expect("helper pid");
    let status = std::process::Command::new("/bin/kill")
        .args(["-9", &pid.to_string()])
        .status()
        .expect("kill helper");
    assert!(status.success());
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        let state = std::process::Command::new("/bin/ps")
            .args(["-o", "state=", "-p", &pid.to_string()])
            .output()
            .expect("inspect helper state");
        let state = String::from_utf8_lossy(&state.stdout);
        let state = state.trim();
        if state.is_empty() || state.starts_with('Z') {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "killed helper {pid} did not exit (state {state})"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    let image = decode::decode_bytes(&synthetic_png(214)).expect("synthetic image");
    let error = engine
        .ocr_image(&image)
        .expect_err("base timeout should expire before the slow reply after a good answer");
    assert!(
        error.is_temporary(),
        "expected a temporary timeout: {error:?}"
    );
    assert!(!process_alive(pid), "the killed helper should be reaped");
    assert_eq!(
        engine.testing_observed_timeouts(),
        vec![base, base * 2, base],
        "a good answer should reset the first-answer wait to the base timeout"
    );
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn fake_helper_hang_twice_leaves_files_waiting_and_queue_continues() {
    let fixture = queue_fixture("ligpit-queue-helper-hang");
    let first = write_inbox(&fixture, "first.png", &synthetic_png(203));
    let second = write_inbox(&fixture, "second.png", &synthetic_png(204));
    let engine = vision_engine_for_tests(
        Some("hang"),
        Duration::from_millis(120),
        Duration::from_millis(120),
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        Arc::new(engine.clone()),
    )
    .expect("queue");
    let receiver = queue.subscribe();
    rebuild(&fixture);
    queue.enqueue(vec![first, second]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    for rel in ["Inbox/first.png", "Inbox/second.png"] {
        let current = row(&fixture, rel);
        assert_eq!(current.ocr_state, "queued");
        assert!(metadata::read_ocr_record(&fixture.vault, &current.sha256)
            .expect("read")
            .is_none());
    }
    let snapshot = queue.progress();
    assert_eq!(snapshot.total, 2);
    assert_eq!(snapshot.waiting, 2);
    assert_eq!(snapshot.failed, 0);
    assert_eq!(snapshot.completed, 0);
    assert!(snapshot
        .files
        .iter()
        .all(|file| file.state == OcrFileState::Waiting
            && file.detail.as_deref() == Some("text recognition failed")));
    let events: Vec<_> = receiver.try_iter().collect();
    assert_eq!(
        events.last().map(|event| event.state),
        Some(OcrFileState::Waiting)
    );
    let extra_events: Vec<_> = receiver.try_iter().collect();
    assert!(extra_events.is_empty(), "helper timeouts must not loop");
    drop(queue);

    let later_engine = vision_engine_for_tests(
        Some("answer"),
        Duration::from_secs(2),
        Duration::from_secs(2),
    );
    let later = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        Arc::new(later_engine),
    )
    .expect("later queue");
    assert!(later.wait_until_idle(WAIT_TIMEOUT));
    let rows = fixture.db.files().expect("files");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.ocr_state == "done"));
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn fake_helper_cut_and_bad_answers_are_temporary_and_reaped() {
    let engine = vision_engine_for_tests(
        Some("die-halfway-once"),
        Duration::from_secs(5),
        Duration::from_secs(5),
    );
    let outcome = ocr::ocr_bytes(&synthetic_png(205), &engine).expect("retry after cut answer");
    let OcrOutcome::Done(output) = outcome else {
        panic!("expected a reading after cut answer");
    };
    assert!(output.text.contains("Fake helper reading 2468"));

    for mode in ["nonsense", "huge-length", "die-halfway"] {
        let engine = vision_engine_for_tests(
            Some(mode),
            Duration::from_millis(500),
            Duration::from_millis(500),
        );
        let image = decode::decode_bytes(&synthetic_png(206)).expect("synthetic image");
        let error = engine.ocr_image(&image).expect_err("bad helper answer");
        let OcrError::EngineFailure(failure) = &error else {
            panic!("{mode}: expected an engine failure");
        };
        assert_eq!(failure.domain(), "ligpit.ocr-helper", "{mode}");
        assert!(error.is_temporary(), "{mode}: {error:?}");
        assert!(
            engine.testing_helper_pid().is_none(),
            "{mode}: bad helper must be ended"
        );
    }
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn fake_helper_killed_mid_read_restarts_and_retries_once() {
    let engine = vision_engine_for_tests(
        Some("hang-once"),
        Duration::from_secs(30),
        Duration::from_secs(30),
    );
    let bytes = synthetic_png(207);
    let engine_ref = &engine;
    let (sender, receiver) = mpsc::channel();
    let outcome = std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let _ = sender.send(ocr::ocr_bytes(&bytes, engine_ref));
        });
        let mut pid = 0u32;
        let deadline = Instant::now() + WAIT_TIMEOUT;
        while Instant::now() < deadline {
            if let Some(current) = engine.testing_helper_pid() {
                pid = current;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_ne!(pid, 0, "helper should start");
        let status = std::process::Command::new("/bin/kill")
            .args(["-9", &pid.to_string()])
            .status()
            .expect("kill helper");
        assert!(status.success());
        let outcome = receiver
            .recv_timeout(WAIT_TIMEOUT)
            .expect("killed helper path must not wait for the timeout");
        handle.join().expect("reader thread");
        outcome
    });
    let OcrOutcome::Done(output) = outcome.expect("retry after killed helper") else {
        panic!("expected a reading after killed helper");
    };
    assert!(output.text.contains("Fake helper reading 2468"));
}

#[cfg(debug_assertions)]
#[test]
fn fake_helper_timeout_does_not_make_shutdown_wait() {
    let fixture = queue_fixture("ligpit-queue-helper-shutdown");
    let path = write_inbox(&fixture, "hang.png", &synthetic_png(208));
    rebuild(&fixture);
    let gate = Gate::new();
    let engine = mock_engine(
        "mock",
        "unused",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.enqueue(vec![path]);
    assert!(
        gate.wait_for_waiters(1),
        "a worker should be held inside the reading"
    );
    let (sender, receiver) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        queue.shutdown();
        drop(queue);
        let _ = sender.send(());
    });
    if receiver.recv_timeout(WAIT_TIMEOUT).is_err() {
        gate.release();
        let _ = handle.join();
        panic!("shutdown or dropping the queue waited for the reading to finish");
    }
    assert_eq!(
        gate.waiters(),
        1,
        "the reading must still be blocked when shutdown and drop return"
    );
    handle.join().expect("shutdown thread");
    gate.release();
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn warmup_uses_the_vision_helper() {
    let temp = temp_dir("ligpit-helper-warmup");
    let app_data = temp.path().join("app-data");
    let engine = Arc::new(vision_engine_for_tests(
        Some("answer"),
        Duration::from_secs(2),
        Duration::from_secs(2),
    ));
    let dyn_engine: Arc<dyn OcrEngine + Send + Sync> = engine.clone();
    assert!(ligpit_lib::intake::start_first_photo_warmup(
        &app_data, dyn_engine, "1.2.3"
    ));
    let marker = app_data.join(ligpit_lib::intake::WARMUP_MARKER_FILE);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fs::read_to_string(&marker)
        .map(|text| text.trim() == "1.2.3")
        .unwrap_or(false)
    {
        assert!(Instant::now() < deadline, "warm-up should finish");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        engine.testing_helper_pid().is_some(),
        "warm-up should have started the helper"
    );
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn helper_exits_silently_when_stdin_closes() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ligpit"))
        .arg("--ligpit-ocr-helper")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run helper");
    assert!(
        output.status.success(),
        "helper exit status: {:?}",
        output.status
    );
    assert!(output.stdout.is_empty(), "helper wrote to stdout");
    assert!(output.stderr.is_empty(), "helper wrote to stderr");
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
#[ignore]
#[allow(clippy::zombie_processes)]
fn killed_parent_middle() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut helper = Command::new(env!("CARGO_BIN_EXE_ligpit"))
        .args(["--ligpit-ocr-helper", "--ocr-helper-fake=hang"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn helper");
    let pid = helper.id();
    let mut stdin = helper.stdin.take().expect("helper stdin");
    let mut request = Vec::new();
    request.extend_from_slice(b"LGRQ");
    request.extend_from_slice(&2u32.to_le_bytes());
    request.extend_from_slice(&2u32.to_le_bytes());
    request.extend_from_slice(&16u32.to_le_bytes());
    request.extend_from_slice(&1u32.to_le_bytes());
    request.extend_from_slice(&[255u8; 16]);
    stdin.write_all(&request).expect("write helper request");
    stdin.flush().expect("flush helper request");
    std::thread::sleep(Duration::from_millis(100));
    println!("HELPER_PID {pid}");
    let _ = std::io::stdout().flush();
    let _stdin = stdin;
    let _helper = helper;
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn helper_exits_when_parent_is_force_killed() {
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().expect("test executable");
    let mut middle = Command::new(exe)
        .args([
            "--exact",
            "killed_parent_middle",
            "--ignored",
            "--nocapture",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn middle parent");
    let stdout = middle.stdout.take().expect("middle stdout");
    let mut reader = std::io::BufReader::new(stdout);
    let mut helper_pid = 0u32;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut line = String::new();
    while Instant::now() < deadline {
        line.clear();
        let read = reader.read_line(&mut line).expect("read middle stdout");
        if read == 0 {
            break;
        }
        if let Some(rest) = line.trim().strip_prefix("HELPER_PID ") {
            helper_pid = rest.parse().expect("helper pid number");
            break;
        }
    }
    assert_ne!(helper_pid, 0, "middle parent should report the helper pid");
    assert!(process_alive(helper_pid), "helper should be alive first");
    let status = Command::new("/bin/kill")
        .args(["-9", &middle.id().to_string()])
        .status()
        .expect("kill middle parent");
    assert!(status.success());
    let _ = middle.wait();
    assert!(
        wait_until_gone(helper_pid, Duration::from_secs(10)),
        "helper {helper_pid} outlived its killed parent"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn real_vision_reads_the_synthetic_receipt_in_natural_reading_order() {
    use ligpit_lib::ocr::vision::VisionEngine;
    if !VisionEngine::is_supported() {
        eprintln!("SKIP: Apple Vision text recognition is not available on this machine");
        return;
    }
    let image = decode::decode_image(&fixture("receipt.png")).expect("receipt decodes");
    let engine = real_vision_engine();
    let output = engine.ocr_image(&image).expect("real Vision reading");
    assert_eq!(output.engine, "vision");
    let lower_lines: Vec<String> = output
        .lines
        .iter()
        .map(|line| line.text.to_lowercase())
        .collect();
    let receipt_text = lower_lines.join("\n");
    for token in ["maple", "coffee", "4.50", "paper", "3.25", "total", "11.75"] {
        assert!(
            receipt_text.contains(token),
            "Vision text missing {token}: {receipt_text}"
        );
    }
    let coffee_line = lower_lines
        .iter()
        .position(|line| line.contains("coffee") && line.contains("4.50"))
        .expect("item and price must share a line");
    let paper_line = lower_lines
        .iter()
        .position(|line| line.contains("paper") && line.contains("3.25"))
        .expect("second item and price must share a line");
    let total_line = lower_lines
        .iter()
        .position(|line| line.contains("total") && line.contains("11.75"))
        .expect("total and amount must share a line");
    assert!(coffee_line < paper_line && paper_line < total_line);

    let outcome = ocr::ocr_file_with_engine(&fixture("receipt.png"), &engine).expect("receipt OCR");
    let OcrOutcome::Done(default_output) = outcome else {
        panic!("receipt should have text");
    };
    assert_eq!(default_output.engine, "vision");
}

#[cfg(target_os = "macos")]
fn rss_kb() -> Option<u64> {
    rss_kb_of(std::process::id())
}

#[cfg(target_os = "macos")]
fn rss_kb_of(pid: u32) -> Option<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

#[cfg(target_os = "macos")]
#[test]
fn vision_autorelease_pool_keeps_memory_bounded_over_100_readings() {
    use ligpit_lib::ocr::vision::VisionEngine;
    // Other tests in this binary run in the same process and can change its
    // memory while the readings happen. Measure in a fresh copy of this test
    // process so the app memory number belongs to these readings alone.
    if std::env::var_os("LIGPIT_VISION_MEMORY_CHILD").is_none() {
        let exe = std::env::current_exe().expect("test executable");
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "vision_autorelease_pool_keeps_memory_bounded_over_100_readings",
                "--nocapture",
            ])
            .env("LIGPIT_VISION_MEMORY_CHILD", "1")
            .status()
            .expect("run isolated memory test");
        assert!(
            status.success(),
            "isolated vision memory test failed: {status:?}"
        );
        return;
    }
    if !VisionEngine::is_supported() {
        eprintln!("SKIP: Apple Vision text recognition is not available on this machine");
        return;
    }
    let image = match decode::decode_image(&fixture("receipt.heic")) {
        Ok(image) => image,
        Err(_) => decode::decode_image(&fixture("receipt.png")).expect("receipt fixture decodes"),
    };
    let engine = real_vision_engine();
    for _ in 0..3 {
        engine.ocr_image(&image).expect("warm-up reading");
    }
    let helper_pid = engine.testing_helper_pid().expect("helper running");
    let helper_before = rss_kb_of(helper_pid).expect("ps reports helper memory");
    let parent_before = rss_kb().expect("ps reports parent memory");
    for _ in 0..100 {
        let output = engine.ocr_image(&image).expect("repeated reading");
        assert!(!output.lines.is_empty(), "receipt text should be read");
    }
    let helper_after_pid = engine.testing_helper_pid().expect("helper still running");
    let helper_after = rss_kb_of(helper_after_pid).expect("ps reports helper memory");
    let parent_after = rss_kb().expect("ps reports parent memory");
    eprintln!(
        "Vision helper memory before: {helper_before} KB, after: {helper_after} KB; app before: {parent_before} KB, after: {parent_after} KB"
    );
    assert!(
        helper_after <= helper_before + 64 * 1024,
        "helper memory grew too much over 100 readings: before {helper_before} KB, after {helper_after} KB"
    );
    assert!(
        parent_after <= parent_before + 64 * 1024,
        "app memory grew too much over 100 readings: before {parent_before} KB, after {parent_after} KB"
    );
}

fn mixed_small_pdf(first_page_text: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let escaped = first_page_text
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)");
    let content = format!("BT /F1 18 Tf 72 720 Td ({escaped}) Tj ET");
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let text_page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(612),
            Object::Integer(792),
        ],
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        },
        "Contents" => content_id,
    });
    let width = 4u32;
    let height = 4u32;
    let pixels = vec![180u8; (width * height * 3) as usize];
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
    let image_content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"q 72 0 0 72 0 0 cm /Im0 Do Q".to_vec(),
    ));
    let scanned_page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(72),
            Object::Integer(72),
        ],
        "Resources" => dictionary! {
            "XObject" => dictionary! { "Im0" => image_id },
        },
        "Contents" => image_content_id,
    });
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => vec![
            Object::Reference(text_page_id),
            Object::Reference(scanned_page_id),
        ],
        "Count" => 2,
    });
    set_parent(&mut doc, text_page_id, pages_id);
    set_parent(&mut doc, scanned_page_id, pages_id);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

fn image_with_text_pdf(image_rect: [i64; 4], lines: &[&str]) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let width = 4u32;
    let height = 4u32;
    let pixels = vec![120u8; (width * height * 3) as usize];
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
    let mut content = format!(
        "q {} 0 0 {} {} {} cm /Im0 Do Q\n",
        image_rect[2], image_rect[3], image_rect[0], image_rect[1]
    );
    let mut y = 80i64;
    for line in lines {
        let escaped = line
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        content.push_str(&format!("BT /F1 12 Tf 40 {y} Td ({escaped}) Tj ET\n"));
        y += 16;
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
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font_id },
            "XObject" => dictionary! { "Im0" => image_id },
        },
        "Contents" => content_id,
    });
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => vec![Object::Reference(page_id)],
        "Count" => 1,
    });
    set_parent(&mut doc, page_id, pages_id);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

#[cfg(target_os = "macos")]
fn suggestion_for(name: &str, text: &str) -> ligpit_lib::rules::Suggestion {
    suggest(SuggestInput {
        filename: name,
        text,
        today: NaiveDate::from_ymd_opt(2026, 12, 22).expect("today"),
        date_order: DateOrder::Mdy,
        exif_date: None,
        modified_date: None,
    })
}

#[test]
fn filing_while_reading_updates_the_new_row_by_content_hash() {
    let fixture = queue_fixture("ligpit-queue-filed-while-reading");
    let bytes = synthetic_png(111);
    let old_path = write_inbox(&fixture, "a.png", &bytes);
    let new_rel = "Receipts/2026/a.png";
    let new_path = fixture.vault.join(new_rel);
    let hash = sha256_hex(&bytes);
    let gate = Gate::new();
    let engine = mock_engine(
        "mock",
        "FILED READING 4321",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    rebuild(&fixture);
    queue.enqueue(vec![old_path.clone()]);
    assert!(
        gate.wait_for_waiters(1),
        "the OCR job should reach the engine"
    );
    fs::create_dir_all(new_path.parent().expect("parent")).expect("receipts year dir");
    fs::rename(&old_path, &new_path).expect("move file");
    rebuild(&fixture);
    assert_eq!(row(&fixture, new_rel).ocr_state, "queued");
    gate.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));

    let final_row = row(&fixture, new_rel);
    assert_eq!(final_row.sha256, hash);
    assert_eq!(final_row.ocr_state, "done");
    assert_eq!(final_row.ocr_engine.as_deref(), Some("mock"));
    assert!(fixture
        .db
        .files()
        .expect("files")
        .iter()
        .all(|row| row.vault_rel_path != "Inbox/a.png"));
    let record = metadata::read_ocr_record(&fixture.vault, &hash)
        .expect("read")
        .expect("record");
    assert_eq!(record.state, "done");
    assert!(record.text.contains("FILED READING"));
    let hits = search::search(&fixture.db, "FILED").expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].vault_rel_path, new_rel);
    assert_eq!(fs::read(&new_path).expect("original"), bytes);
}

#[test]
fn unreadable_copy_never_overwrites_a_done_record() {
    let fixture = queue_fixture("ligpit-queue-unreadable-copy");
    let bytes = synthetic_png(112);
    let first = write_inbox(&fixture, "first.png", &bytes);
    let second = write_inbox(&fixture, "second.png", &bytes);
    let hash = sha256_hex(&bytes);
    rebuild(&fixture);
    let engine = mock_engine("mock", "KEEP READING 9876", EngineOptions::default());
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.enqueue(vec![first]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(row(&fixture, "Inbox/first.png").ocr_state, "done");
    assert_eq!(row(&fixture, "Inbox/second.png").ocr_state, "done");
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);

    fs::remove_file(&second).expect("remove second copy");
    fs::create_dir(&second).expect("replace second copy with a directory");
    queue.enqueue(vec![second.clone()]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    let record = metadata::read_ocr_record(&fixture.vault, &hash)
        .expect("read")
        .expect("record");
    assert_eq!(record.state, "done");
    assert!(record.text.contains("KEEP READING"));
    assert_eq!(row(&fixture, "Inbox/first.png").ocr_state, "done");
    assert_eq!(row(&fixture, "Inbox/second.png").ocr_state, "done");
    assert_ne!(row(&fixture, "Inbox/second.png").ocr_state, "failed");
    assert_eq!(
        search::search(&fixture.db, "KEEP").expect("search").len(),
        2
    );
}

#[test]
fn composed_and_decomposed_paths_are_matched_and_read() {
    let fixture = queue_fixture("ligpit-queue-accents");
    let decomposed = "Resume\u{301}.png";
    let composed = "Caf\u{00e9}.png";
    let first = write_inbox(&fixture, decomposed, &synthetic_png(121));
    let second = write_inbox(&fixture, composed, &synthetic_png(122));
    rebuild(&fixture);
    let entry_names: Vec<String> = fs::read_dir(fixture.vault.join("Inbox"))
        .expect("inbox")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(entry_names.len(), 2);
    assert!(fixture
        .db
        .ocr_row_by_path("Inbox/Resum\u{00e9}.png")
        .expect("lookup")
        .is_some());
    assert!(fixture
        .db
        .ocr_row_by_path("Inbox/Cafe\u{301}.png")
        .expect("lookup")
        .is_some());
    let engine = mock_engine("mock", "ACCENT READING 5555", EngineOptions::default());
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.enqueue(vec![first, second]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let rows = fixture.db.files().expect("files");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.ocr_state == "done"));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 2);
}

fn rotated_reading_fixture(
    name: &str,
    file_name: &str,
    bytes: &[u8],
) -> (QueueFixture, PathBuf, String) {
    let fixture = queue_fixture(name);
    let rel = format!("Inbox/{file_name}");
    let path = write_inbox(&fixture, file_name, bytes);
    let hash = sha256_hex(bytes);
    let mut meta = metadata::Metadata::new(hash.clone(), rel.clone());
    meta.set_rotation_deg(90);
    metadata::write_metadata(&fixture.vault, &meta).expect("rotated metadata");
    rebuild(&fixture);
    assert_eq!(row(&fixture, &rel).rotated_deg, 90);
    (fixture, path, rel)
}

fn read_rotated_paper_twice(
    fixture: &QueueFixture,
    path: &Path,
    rel: &str,
    engine: &Arc<CountingEngine>,
    expected_state: &str,
    expected_calls: usize,
) {
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(engine),
    )
    .expect("queue");
    queue.enqueue(vec![path.to_path_buf()]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let first = row(fixture, rel);
    assert_eq!(first.ocr_state, expected_state);
    let record = metadata::read_ocr_record_with_rotation(&fixture.vault, &first.sha256)
        .expect("record")
        .expect("reading saved");
    assert_eq!(
        record.1,
        Some(90),
        "a reading of a turned page should remember its turn"
    );
    drop(queue);

    for restart in 0..2 {
        let report = vault::reconcile_index(&fixture.vault, &fixture.db).expect("reconcile");
        assert_eq!(
            report.requeued_ocr, 0,
            "{restart}: a finished reading must not be queued again after restart"
        );
        let later = OcrQueue::with_engine(
            &fixture.vault,
            Arc::clone(&fixture.db),
            trait_engine(engine),
        )
        .expect("later queue");
        assert!(later.wait_until_idle(WAIT_TIMEOUT));
        drop(later);
        assert_eq!(row(fixture, rel).ocr_state, expected_state);
    }
    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        expected_calls,
        "a turned page with a finished reading must not be read again on restart"
    );
}

#[test]
fn a_page_turn_while_reading_sends_the_reading_again() {
    let fixture = queue_fixture("ligpit-queue-turn-mid-read");
    let bytes = synthetic_png(226);
    let path = write_inbox(&fixture, "turning.png", &bytes);
    let rel = "Inbox/turning.png";
    let hash = sha256_hex(&bytes);
    rebuild(&fixture);
    let gate = Gate::new();
    let engine = mock_engine(
        "mock",
        "TURNEDMID 7777",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.enqueue(vec![path]);
    assert!(gate.wait_for_waiters(1));
    let mut meta = metadata::read_metadata(&fixture.vault, &hash)
        .expect("metadata read")
        .unwrap_or_else(|| metadata::Metadata::new(hash.clone(), rel));
    meta.set_rotation_deg(90);
    metadata::write_metadata(&fixture.vault, &meta).expect("turn saved");
    gate.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        2,
        "the turned page must be read again"
    );
    let (_, rotation) = metadata::read_ocr_record_with_rotation(&fixture.vault, &hash)
        .expect("record read")
        .expect("record");
    assert_eq!(
        rotation,
        Some(90),
        "the saved reading is for the turned page"
    );
    assert_eq!(row(&fixture, rel).ocr_state, "done");
}

#[test]
fn a_turned_scan_keeps_its_typed_stamp() {
    let bytes = image_with_text_pdf([0, 0, 612, 792], &["Invoice 4471 Total 82.50"]);
    let (fixture, path, rel) = rotated_reading_fixture("ligpit-turn-stamp", "stamp.pdf", &bytes);
    let engine = mock_engine("mock", "SCANNEDWORDS 9090", EngineOptions::default());
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.enqueue(vec![path]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let record = metadata::read_ocr_record(&fixture.vault, &row(&fixture, &rel).sha256)
        .expect("read")
        .expect("record");
    assert!(record.text.contains("SCANNEDWORDS"));
    assert!(record.text.contains("4471"));
}

#[test]
fn turned_paper_end_states_are_not_read_again_on_restart() {
    let locked_bytes = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("locked.pdf"),
    )
    .expect("locked fixture");
    let done_bytes = synthetic_png(221);
    let (fixture, path, rel) = rotated_reading_fixture("ligpit-turn-done", "done.png", &done_bytes);
    let engine = mock_engine("mock", "ROTATED DONE 8111", EngineOptions::default());
    read_rotated_paper_twice(&fixture, &path, &rel, &engine, "done", 1);

    let partial_bytes = synthetic_png(222);
    let (fixture, path, rel) =
        rotated_reading_fixture("ligpit-turn-partial", "partial.png", &partial_bytes);
    let mut long_text = String::from("ROTATED PARTIAL 8222\n");
    long_text.push_str(&"filler words on every line\n".repeat(350_000));
    assert!(long_text.len() > metadata::MAX_OCR_BYTES as usize);
    let engine = mock_engine("mock", &long_text, EngineOptions::default());
    read_rotated_paper_twice(&fixture, &path, &rel, &engine, "partial", 1);

    let no_text_bytes = synthetic_png(223);
    let (fixture, path, rel) =
        rotated_reading_fixture("ligpit-turn-no-text", "no-text.png", &no_text_bytes);
    let engine = mock_engine("mock", "tiny", EngineOptions::default());
    read_rotated_paper_twice(&fixture, &path, &rel, &engine, "no_text", 1);

    let failed_bytes = synthetic_png(224);
    let (fixture, path, rel) =
        rotated_reading_fixture("ligpit-turn-failed", "failed.png", &failed_bytes);
    let engine = mock_engine(
        "mock",
        "unused",
        EngineOptions {
            vision_failure_code: Some(13),
            ..EngineOptions::default()
        },
    );
    read_rotated_paper_twice(&fixture, &path, &rel, &engine, "failed", 1);

    let (fixture, path, rel) =
        rotated_reading_fixture("ligpit-turn-locked", "locked.pdf", &locked_bytes);
    let engine = mock_engine("mock", "unused", EngineOptions::default());
    read_rotated_paper_twice(&fixture, &path, &rel, &engine, "needs_password", 0);

    let huge_claim = png_header(60_000, 60_000);
    let (fixture, path, rel) =
        rotated_reading_fixture("ligpit-turn-too-many", "huge.png", &huge_claim);
    let engine = mock_engine("mock", "unused", EngineOptions::default());
    read_rotated_paper_twice(&fixture, &path, &rel, &engine, "failed", 0);

    let panic_bytes = synthetic_png(225);
    let (fixture, path, rel) =
        rotated_reading_fixture("ligpit-turn-panic", "panic.png", &panic_bytes);
    let engine = mock_engine(
        "mock",
        "unused",
        EngineOptions {
            panic_first: true,
            ..EngineOptions::default()
        },
    );
    read_rotated_paper_twice(&fixture, &path, &rel, &engine, "failed", 1);
}

#[test]
fn a_failed_reread_keeps_partial_text() {
    let fixture = queue_fixture("ligpit-queue-keep-partial");
    let bytes = synthetic_png(231);
    let path = write_inbox(&fixture, "long.png", &bytes);
    let hash = sha256_hex(&bytes);
    metadata::write_ocr_record_with_rotation(
        &fixture.vault,
        &hash,
        &metadata::OcrRecord {
            engine: Some("mock".to_string()),
            state: "partial".to_string(),
            text: "NINEPAGES 9999".to_string(),
        },
        None,
    )
    .expect("record");
    rebuild(&fixture);
    let engine = mock_engine(
        "mock",
        "unused",
        EngineOptions {
            vision_failure_code: Some(13),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.reread_path(&path);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let record = metadata::read_ocr_record(&fixture.vault, &hash)
        .expect("read")
        .expect("record");
    assert_eq!(record.state, "partial");
    assert!(record.text.contains("NINEPAGES"));
    assert_eq!(
        search::search(&fixture.db, "NINEPAGES")
            .expect("search")
            .len(),
        1
    );
}

#[test]
fn a_partial_reread_does_not_replace_a_full_reading() {
    let fixture = queue_fixture("ligpit-queue-keep-done");
    let bytes = mixed_small_pdf("Typed first page 1234");
    let path = write_inbox(&fixture, "two.pdf", &bytes);
    let hash = sha256_hex(&bytes);
    rebuild(&fixture);
    let good = mock_engine("mock", "SCANNEDSECOND 5678", EngineOptions::default());
    let queue = OcrQueue::with_engine(&fixture.vault, Arc::clone(&fixture.db), trait_engine(&good))
        .expect("queue");
    queue.enqueue(vec![path.clone()]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    drop(queue);
    let bad = mock_engine(
        "mock",
        "unused",
        EngineOptions {
            vision_failure_code: Some(13),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(&fixture.vault, Arc::clone(&fixture.db), trait_engine(&bad))
        .expect("queue");
    queue.reread_path(&path);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let record = metadata::read_ocr_record(&fixture.vault, &hash)
        .expect("read")
        .expect("record");
    assert_eq!(record.state, "done");
    assert!(record.text.contains("SCANNEDSECOND"));
}

#[test]
fn oversized_reading_is_saved_as_partial_and_not_read_again() {
    let fixture = queue_fixture("ligpit-queue-oversized-reading");
    let path = write_inbox(&fixture, "long.png", &synthetic_png(211));
    let rel = "Inbox/long.png";
    rebuild(&fixture);
    let mut long_text = String::from("OVERSIZEDTOKEN 4242\n");
    long_text.push_str(&"filler words on every line\n".repeat(350_000));
    assert!(long_text.len() > 8 * 1024 * 1024);
    let engine = mock_engine("mock", &long_text, EngineOptions::default());
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.enqueue(vec![path.clone()]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let oversized_row = row(&fixture, rel);
    assert_eq!(oversized_row.ocr_state, "partial");
    let record = metadata::read_ocr_record(&fixture.vault, &oversized_row.sha256)
        .expect("read")
        .expect("partial record");
    assert_eq!(record.state, "partial");
    assert!(record.text.starts_with("OVERSIZEDTOKEN 4242"));
    assert!(
        record.text.len() <= metadata::MAX_OCR_BYTES as usize,
        "saved text should fit the record limit: {}",
        record.text.len()
    );
    assert_eq!(
        search::search(&fixture.db, "OVERSIZEDTOKEN")
            .expect("search")
            .len(),
        1
    );
    rebuild(&fixture);
    assert_eq!(
        row(&fixture, rel).ocr_state,
        "partial",
        "a saved partial reading should not be queued again at the next start"
    );
    drop(queue);
}

#[test]
fn partial_pdf_keeps_read_pages_and_can_retry() {
    let fixture = queue_fixture("ligpit-queue-partial-pdf");
    let path = write_inbox(
        &fixture,
        "statement.pdf",
        &mixed_small_pdf("Alpha text page 9901"),
    );
    let rel = "Inbox/statement.pdf";
    rebuild(&fixture);
    let engine = mock_engine(
        "mock",
        "fallback",
        EngineOptions {
            fail_first: true,
            texts: vec!["Scanned page 7788".to_string()],
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    let receiver = queue.subscribe();
    queue.enqueue(vec![path.clone()]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let partial_row = row(&fixture, rel);
    assert_eq!(partial_row.ocr_state, "partial");
    let record = metadata::read_ocr_record(&fixture.vault, &partial_row.sha256)
        .expect("read")
        .expect("partial record");
    assert_eq!(record.state, "partial");
    assert!(record.text.contains("Alpha text page 9901"));
    assert_eq!(
        search::search(&fixture.db, "Alpha").expect("search").len(),
        1
    );
    let events: Vec<_> = receiver.try_iter().collect();
    assert_eq!(
        events.last().map(|event| event.state),
        Some(OcrFileState::Partial)
    );

    assert!(queue.retry_path(&path).expect("retry"));
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let done_row = row(&fixture, rel);
    assert_eq!(done_row.ocr_state, "done");
    let final_record = metadata::read_ocr_record(&fixture.vault, &done_row.sha256)
        .expect("read")
        .expect("done record");
    assert_eq!(final_record.state, "done");
    assert!(final_record.text.contains("Alpha text page 9901"));
    assert!(final_record.text.contains("Scanned page 7788"));
    assert_eq!(
        search::search(&fixture.db, "Scanned")
            .expect("search")
            .len(),
        1
    );
}

#[test]
fn footer_pdf_reads_the_picture_without_duplicating_short_text() {
    let fixture = queue_fixture("ligpit-queue-footer-pdf");
    let footer_pdf = image_with_text_pdf([56, 140, 500, 600], &["Scanned with ExampleScanner"]);
    let path = write_inbox(&fixture, "bill.pdf", &footer_pdf);
    let rel = "Inbox/bill.pdf";
    rebuild(&fixture);
    let engine = mock_engine(
        "mock",
        "NORTHLIGHT ELECTRIC\nScanned with ExampleScanner\nTotal amount due 2345.67",
        EngineOptions::default(),
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.enqueue(vec![path.clone()]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    let footer_row = row(&fixture, rel);
    assert_eq!(footer_row.ocr_state, "done");
    let record = metadata::read_ocr_record(&fixture.vault, &footer_row.sha256)
        .expect("read")
        .expect("record");
    assert!(record.text.contains("NORTHLIGHT"));
    assert_eq!(
        record.text.to_lowercase().matches("examplescanner").count(),
        1,
        "footer text must not be duplicated: {}",
        record.text
    );

    let fixture2 = queue_fixture("ligpit-queue-logo-pdf");
    let long_text = "Invoice number 4242 for services rendered in December\n\
        Account summary and itemised charges follow on this page\n\
        Subtotal 100.00 tax 12.00 total 112.00 thank you for your business";
    let logo_pdf = image_with_text_pdf([48, 710, 60, 40], &[long_text]);
    let logo_path = write_inbox(&fixture2, "invoice.pdf", &logo_pdf);
    rebuild(&fixture2);
    let logo_engine = mock_engine("mock", "SHOULD NOT RUN 1111", EngineOptions::default());
    let logo_queue = OcrQueue::with_engine(
        &fixture2.vault,
        Arc::clone(&fixture2.db),
        trait_engine(&logo_engine),
    )
    .expect("logo queue");
    logo_queue.enqueue(vec![logo_path]);
    assert!(logo_queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(logo_engine.calls.load(Ordering::SeqCst), 0);
    let logo_row = row(&fixture2, "Inbox/invoice.pdf");
    assert_eq!(logo_row.ocr_state, "done");
    let logo_record = metadata::read_ocr_record(&fixture2.vault, &logo_row.sha256)
        .expect("read")
        .expect("record");
    assert!(logo_record.text.contains("Invoice number 4242"));
}

#[test]
fn enqueue_ten_thousand_paths_is_fast_and_emits_a_batch_event() {
    let growth = queue_fixture("ligpit-queue-perf-growth");
    let growth_engine = mock_engine("mock", "unused", EngineOptions::default());
    let small_paths: Vec<PathBuf> = (0..2_500)
        .map(|index| growth.vault.join(format!("Inbox/small-{index}.png")))
        .collect();
    let large_paths: Vec<PathBuf> = (0..10_000)
        .map(|index| growth.vault.join(format!("Inbox/large-{index}.png")))
        .collect();
    let small = measure_enqueue(&growth.vault, &growth.db, &growth_engine, &small_paths);
    let large = measure_enqueue(&growth.vault, &growth.db, &growth_engine, &large_paths);
    let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-9);
    eprintln!("enqueue growth: 2500 paths {small:?} cpu, 10000 paths {large:?} cpu ({ratio:.2}x)");
    assert!(
        ratio < 8.0,
        "enqueue time must grow linearly: 2500 paths took {small:?}, 10000 paths took {large:?} ({ratio:.1}x)"
    );

    let fixture = queue_fixture("ligpit-queue-perf");
    let held = write_inbox(&fixture, "held.png", &synthetic_png(200));
    rebuild(&fixture);
    let gate = Gate::new();
    let engine = mock_engine(
        "mock",
        "unused",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = Arc::new(
        OcrQueue::with_engine(
            &fixture.vault,
            Arc::clone(&fixture.db),
            trait_engine(&engine),
        )
        .expect("queue"),
    );
    let receiver = queue.subscribe();
    let mut paths = vec![held];
    paths.extend((1..10_000).map(|index| fixture.vault.join(format!("Inbox/missing-{index}.png"))));
    enqueue_while_held(&queue, paths, &gate, 1);
    let queued_events = receiver
        .try_iter()
        .filter(|event| event.state == OcrFileState::Queued)
        .count();
    assert!(
        queued_events <= 1,
        "expected one batch queued event, got {queued_events}"
    );
    assert_eq!(queue.progress().total, 10_000);
    queue.shutdown();
    gate.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
}

#[test]
fn enqueue_behind_old_code_checks_grows_linearly() {
    let fixture = queue_fixture("ligpit-queue-perf-old-waiting");
    let engine = mock_engine("mock", "unused", EngineOptions::default());
    let small_old: Vec<PathBuf> = (0..2_500)
        .map(|index| fixture.vault.join(format!("Inbox/old-small-{index}.png")))
        .collect();
    let large_old: Vec<PathBuf> = (0..10_000)
        .map(|index| fixture.vault.join(format!("Inbox/old-large-{index}.png")))
        .collect();
    let small_paths: Vec<PathBuf> = (0..2_500)
        .map(|index| fixture.vault.join(format!("Inbox/new-small-{index}.png")))
        .collect();
    let large_paths: Vec<PathBuf> = (0..10_000)
        .map(|index| fixture.vault.join(format!("Inbox/new-large-{index}.png")))
        .collect();
    let small = measure_enqueue_with_old_checks(
        &fixture.vault,
        &fixture.db,
        &engine,
        &small_old,
        &small_paths,
    );
    let large = measure_enqueue_with_old_checks(
        &fixture.vault,
        &fixture.db,
        &engine,
        &large_old,
        &large_paths,
    );
    let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-9);
    eprintln!(
        "enqueue after old checks growth: 2500 paths {small:?} cpu, 10000 paths {large:?} cpu ({ratio:.2}x)"
    );
    assert!(
        ratio < 8.0,
        "enqueue behind old checks must grow linearly: 2500 paths took {small:?}, 10000 paths took {large:?} ({ratio:.1}x)"
    );
}

#[test]
fn repeating_enqueue_while_paths_wait_grows_linearly() {
    let fixture = queue_fixture("ligpit-queue-perf-repeat");
    let engine = mock_engine("mock", "unused", EngineOptions::default());
    let small_paths: Vec<PathBuf> = (0..2_500)
        .map(|index| {
            fixture
                .vault
                .join(format!("Inbox/repeat-small-{index}.png"))
        })
        .collect();
    let large_paths: Vec<PathBuf> = (0..10_000)
        .map(|index| {
            fixture
                .vault
                .join(format!("Inbox/repeat-large-{index}.png"))
        })
        .collect();
    let small = measure_repeated_enqueue(&fixture.vault, &fixture.db, &engine, &small_paths);
    let large = measure_repeated_enqueue(&fixture.vault, &fixture.db, &engine, &large_paths);
    let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-9);
    eprintln!(
        "repeated enqueue growth: 2500 paths {small:?} cpu, 10000 paths {large:?} cpu ({ratio:.2}x)"
    );
    assert!(
        ratio < 8.0,
        "repeated enqueue while waiting must grow linearly: 2500 paths took {small:?}, 10000 paths took {large:?} ({ratio:.1}x)"
    );
}

#[test]
fn a_new_batch_after_idle_replaces_finished_entries() {
    let fixture = queue_fixture("ligpit-queue-batches");
    let first = write_inbox(&fixture, "first.png", &synthetic_png(131));
    let second = write_inbox(&fixture, "second.png", &synthetic_png(132));
    let engine = mock_engine("mock", "BATCH TOKEN 1212", EngineOptions::default());
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    rebuild(&fixture);
    queue.enqueue(vec![first]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let first_batch = queue.progress();
    assert_eq!(first_batch.total, 1);
    assert_eq!(first_batch.completed, 1);
    queue.enqueue(vec![second.clone()]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let second_batch = queue.progress();
    assert_eq!(second_batch.total, 1);
    assert_eq!(second_batch.completed, 1);
    assert_eq!(second_batch.files.len(), 1);
    assert_eq!(second_batch.files[0].path, second);
}

#[cfg(debug_assertions)]
#[test]
fn resume_queued_picks_up_saved_text_without_reading_the_file() {
    let fixture = queue_fixture("ligpit-queue-resume-saved");
    let bytes = synthetic_png(141);
    let path = write_inbox(&fixture, "saved.png", &bytes);
    let rel = "Inbox/saved.png";
    let hash = sha256_hex(&bytes);
    let engine = mock_engine("mock", "SHOULD NOT READ 0000", EngineOptions::default());
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    rebuild(&fixture);
    assert_eq!(row(&fixture, rel).ocr_state, "queued");
    metadata::write_ocr_text_with_engine(&fixture.vault, &hash, "vision", "SAVEDTEXT 2468")
        .expect("save OCR text");
    queue_testing::mark_cloud_placeholder_for(&path);
    assert_eq!(queue.resume_queued().expect("resume"), 1);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    queue_testing::clear_cloud_placeholder_for(&path);
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    let row = row(&fixture, rel);
    assert_eq!(row.ocr_state, "done");
    assert_eq!(
        search::search(&fixture.db, "SAVEDTEXT")
            .expect("search")
            .len(),
        1
    );
}

struct ReceiptRow {
    label: &'static str,
    keys: &'static [&'static str],
    price: f32,
    price_label: &'static str,
}

const RECEIPT_ROWS: [ReceiptRow; 6] = [
    ReceiptRow {
        label: "Rice 5kg",
        keys: &["rice"],
        price: 289.00,
        price_label: "289.00",
    },
    ReceiptRow {
        label: "Eggs 12s",
        keys: &["egg"],
        price: 118.50,
        price_label: "118.50",
    },
    ReceiptRow {
        label: "Cooking oil 1L",
        keys: &["cook", "oil"],
        price: 95.00,
        price_label: "95.00",
    },
    ReceiptRow {
        label: "Brown sugar 1kg",
        keys: &["brown"],
        price: 88.00,
        price_label: "88.00",
    },
    ReceiptRow {
        label: "TOTAL DUE",
        keys: &["total"],
        price: 590.50,
        price_label: "590.50",
    },
    ReceiptRow {
        label: "GCASH",
        keys: &["gcash"],
        price: 590.50,
        price_label: "590.50",
    },
];

fn line_amounts(line: &str) -> Vec<f32> {
    let chars: Vec<char> = line.chars().collect();
    let mut amounts = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        if !chars[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len()
            && (chars[index].is_ascii_digit() || chars[index] == '.' || chars[index] == ',')
        {
            index += 1;
        }
        let token: String = chars[start..index].iter().collect();
        let parts: Vec<&str> = token.split(['.', ',']).collect();
        if parts.len() >= 2
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
        {
            let cleaned = if !token.contains('.') && token.matches(',').count() == 1 {
                token.replace(',', ".")
            } else {
                token.replace(',', "")
            };
            if let Ok(amount) = cleaned.parse::<f32>() {
                amounts.push(amount);
            }
        }
    }
    amounts
}

fn line_has_row_item(line_lower: &str, row: &ReceiptRow, strict: bool) -> bool {
    if strict {
        line_lower.contains(&row.label.to_lowercase())
    } else {
        row.keys.iter().all(|key| line_lower.contains(key))
    }
}

fn line_has_row_price(line: &str, row: &ReceiptRow) -> bool {
    line_amounts(line)
        .iter()
        .any(|amount| (amount - row.price).abs() < 0.005)
}

fn check_no_wrong_item_price_pairs(name: &str, lower_lines: &[String]) {
    for line in lower_lines {
        assert!(
            line_amounts(line).len() <= 1,
            "{name}: one line holds the prices of two rows: {line:?}; lines={lower_lines:?}"
        );
        let amounts = line_amounts(line);
        for row in &RECEIPT_ROWS {
            if line_has_row_item(line, row, false) {
                for amount in &amounts {
                    assert!(
                        (amount - row.price).abs() < 0.005,
                        "{name}: item {} (expected {}) shares a line with another row price {amount}: {line:?}; lines={lower_lines:?}",
                        row.label,
                        row.price_label
                    );
                }
            }
        }
    }
}

fn paired_row_labels(lower_lines: &[String]) -> Vec<&'static str> {
    RECEIPT_ROWS
        .iter()
        .filter(|row| {
            lower_lines
                .iter()
                .any(|line| line_has_row_item(line, row, false) && line_has_row_price(line, row))
        })
        .map(|row| row.label)
        .collect()
}

fn parse_vision_box_dump(
    contents: &str,
) -> Vec<(String, Vec<ligpit_lib::ocr::group::TextObservation>)> {
    use ligpit_lib::ocr::group::{OcrPoint, TextObservation};

    let mut fixtures: Vec<(String, Vec<TextObservation>)> = Vec::new();
    let mut current_name: Option<String> = None;
    let mut current_observations: Vec<TextObservation> = Vec::new();
    for line in contents.lines() {
        if let Some(header_start) = line.find("BOX == ") {
            let rest = &line[header_start + "BOX == ".len()..];
            if let Some(name) = current_name.take() {
                fixtures.push((name, std::mem::take(&mut current_observations)));
            }
            current_name = Some(rest.split_whitespace().next().unwrap_or("").to_string());
        } else if let Some(rest) = line.strip_prefix("BOX ") {
            let mut rest = rest;
            let mut corners = Vec::new();
            for _ in 0..4 {
                let after_open = rest.strip_prefix('(').expect("corner open");
                let end = after_open.find(')').expect("corner close");
                let coords = &after_open[..end];
                let (x, y) = coords.split_once(',').expect("corner comma");
                corners.push(OcrPoint {
                    x: x.trim().parse().expect("corner x"),
                    y: y.trim().parse().expect("corner y"),
                });
                rest = &after_open[end + 1..];
                rest = rest.strip_prefix(' ').unwrap_or(rest);
            }
            let quote_start = rest.find('"').expect("text quote");
            let after_quote = &rest[quote_start + 1..];
            let quote_end = after_quote.find('"').expect("text end quote");
            let text = after_quote[..quote_end].to_string();
            current_observations.push(TextObservation {
                text,
                confidence: None,
                corners: [corners[0], corners[1], corners[2], corners[3]],
            });
        }
    }
    if let Some(name) = current_name.take() {
        fixtures.push((name, current_observations));
    }
    fixtures
}

#[test]
fn recorded_vision_boxes_group_consistently_on_both_macos_versions() {
    use ligpit_lib::ocr::group::group_observations;

    let all_labels: Vec<&str> = RECEIPT_ROWS.iter().map(|row| row.label).collect();
    for (version, file) in [
        ("macos26", "vision-boxes-macos26.txt"),
        ("macos27", "vision-boxes-macos27.txt"),
    ] {
        let contents = fs::read_to_string(fixture(file)).expect("box dump fixture");
        let fixtures = parse_vision_box_dump(&contents);
        let names: Vec<&str> = fixtures.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "receipt-flat.png",
                "receipt-tilt3.png",
                "receipt-tilt6.png",
                "receipt-tight.png",
                "receipt-tight-tilt3.png",
            ],
            "{version}"
        );
        for (name, observations) in fixtures {
            let lines = group_observations(observations.clone());
            let original_texts: Vec<String> = lines.iter().map(|line| line.text.clone()).collect();
            let lower_lines: Vec<String> = original_texts
                .iter()
                .map(|line| line.to_lowercase())
                .collect();
            let label = format!("{version} {name}");
            check_no_wrong_item_price_pairs(&label, &lower_lines);
            let paired = paired_row_labels(&lower_lines);
            let expected: Vec<&str> = if version == "macos26" && name == "receipt-tight.png" {
                vec!["Rice 5kg", "Brown sugar 1kg", "TOTAL DUE", "GCASH"]
            } else {
                all_labels.clone()
            };
            assert_eq!(paired, expected, "{label}: lines={lower_lines:?}");

            let mut reversed = observations.clone();
            reversed.reverse();
            let reversed_texts: Vec<String> = group_observations(reversed)
                .into_iter()
                .map(|line| line.text)
                .collect();
            assert_eq!(
                original_texts, reversed_texts,
                "{label}: grouping must not depend on piece order"
            );
            let mut rotated = observations;
            let shift = if rotated.is_empty() {
                0
            } else {
                3 % rotated.len()
            };
            rotated.rotate_left(shift);
            let rotated_texts: Vec<String> = group_observations(rotated)
                .into_iter()
                .map(|line| line.text)
                .collect();
            assert_eq!(
                original_texts, rotated_texts,
                "{label}: grouping must not depend on piece order"
            );
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn real_vision_receipts_keep_pairs_and_suggest_correctly() {
    use ligpit_lib::ocr::vision::VisionEngine;
    if !VisionEngine::is_supported() {
        eprintln!("SKIP: Apple Vision text recognition is not available on this machine");
        return;
    }
    let fixtures = [
        "receipt-flat.png",
        "receipt-tilt3.png",
        "receipt-tilt6.png",
        "receipt-tight.png",
        "receipt-tight-tilt3.png",
    ];
    let engine = real_vision_engine();
    for name in fixtures {
        let outcome = ocr::ocr_file_with_engine(&fixture(name), &engine).expect("receipt OCR");
        let OcrOutcome::Done(output) = outcome else {
            panic!("expected done for {name}");
        };
        let lower_lines: Vec<String> = output
            .lines
            .iter()
            .map(|line| line.text.to_lowercase())
            .collect();
        check_no_wrong_item_price_pairs(name, &lower_lines);
        let require_all = matches!(
            name,
            "receipt-flat.png" | "receipt-tilt3.png" | "receipt-tilt6.png"
        );
        for row in &RECEIPT_ROWS {
            let strict = name == "receipt-flat.png";
            let paired = lower_lines
                .iter()
                .any(|line| line_has_row_item(line, row, strict) && line_has_row_price(line, row));
            if require_all {
                assert!(
                    paired,
                    "{name}: {} and {} must share a line; lines={lower_lines:?}",
                    row.label, row.price_label
                );
            } else if !paired {
                eprintln!(
                    "{name}: unpaired row {} / {}; lines={lower_lines:?}",
                    row.label, row.price_label
                );
            }
        }
        let suggestion = suggestion_for(name, &output.text);
        assert_eq!(
            suggestion.date,
            NaiveDate::from_ymd_opt(2026, 12, 19).expect("date"),
            "{name}: text={:?}",
            output.text
        );
        assert_eq!(suggestion.shelf, Some(ShelfKind::Receipts), "{name}");
        assert_eq!(
            suggestion.store.as_deref(),
            Some("Sunrise Supermarket"),
            "{name}: text={:?}",
            output.text
        );
        assert_eq!(
            suggestion.filename, "2026-12-19_Sunrise-Supermarket_receipt.png",
            "{name}"
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn real_vision_amounts_have_no_trailing_junk() {
    use ligpit_lib::ocr::vision::VisionEngine;
    if !VisionEngine::is_supported() {
        eprintln!("SKIP: Apple Vision text recognition is not available on this machine");
        return;
    }
    let engine = real_vision_engine();
    for name in [
        "receipt-flat.png",
        "receipt-tilt3.png",
        "receipt-tilt6.png",
        "receipt-tight.png",
        "receipt-tight-tilt3.png",
    ] {
        let outcome = ocr::ocr_file_with_engine(&fixture(name), &engine).expect("receipt OCR");
        let OcrOutcome::Done(output) = outcome else {
            panic!("expected done for {name}");
        };
        for junk in ['Ś', 'î', 'Ř', 'ę', 'ł', 'š', '₴'] {
            assert!(
                !output.text.contains(junk),
                "{name}: stray character {junk} left in text: {:?}",
                output.text
            );
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn footer_pdf_with_real_vision_reads_picture_and_keeps_footer_once() {
    use ligpit_lib::ocr::vision::VisionEngine;
    if !VisionEngine::is_supported() {
        eprintln!("SKIP: Apple Vision text recognition is not available on this machine");
        return;
    }
    let engine = real_vision_engine();
    let outcome = ocr::ocr_file_with_engine(&fixture("footer.pdf"), &engine).expect("footer PDF");
    let OcrOutcome::Done(output) = outcome else {
        panic!("expected done for footer PDF");
    };
    let lower = output.text.to_lowercase();
    assert!(lower.contains("northlight"), "text={:?}", output.text);
    assert!(
        lower.contains("2,345") || lower.contains("2345"),
        "text={:?}",
        output.text
    );
    assert!(lower.contains("examplescanner"), "text={:?}", output.text);
    assert_eq!(
        lower.matches("examplescanner").count(),
        1,
        "footer duplicated: {:?}",
        output.text
    );
}

#[cfg(target_os = "macos")]
#[test]
fn big_heic_is_shrunk_before_reading() {
    let temp = temp_dir("ligpit-big-heic");
    let source = fixture("receipt.png");
    let big_png = temp.path().join("big.png");
    let big_heic = temp.path().join("big.heic");
    let upscale = std::process::Command::new("sips")
        .args(["-z", "6000", "8000"])
        .arg(&source)
        .arg("--out")
        .arg(&big_png)
        .output();
    let Ok(upscale) = upscale else {
        eprintln!("SKIP: sips is not available to create the 48-megapixel HEIC");
        return;
    };
    assert!(upscale.status.success());
    let convert = std::process::Command::new("sips")
        .args(["-s", "format", "heic"])
        .arg(&big_png)
        .arg("--out")
        .arg(&big_heic)
        .output()
        .expect("sips convert");
    assert!(convert.status.success());

    let decoded = decode::decode_image(&big_heic).expect("big HEIC decodes");
    assert!(
        decoded.width().max(decoded.height()) <= 4000,
        "decoded size must be capped, got {}x{}",
        decoded.width(),
        decoded.height()
    );
    let engine = RecordingEngine {
        engine_id: "mock",
        text: "Big photo 9999",
        calls: AtomicUsize::new(0),
        dimensions: Mutex::new(Vec::new()),
    };
    let outcome = ocr::ocr_file_with_engine(&big_heic, &engine).expect("big HEIC OCR");
    assert!(matches!(outcome, OcrOutcome::Done(_)));
    let dims = engine.dimensions.lock().expect("dimensions");
    assert_eq!(dims.len(), 1);
    assert!(dims[0].0.max(dims[0].1) <= 4000, "engine got {:?}", dims[0]);
    eprintln!("big HEIC 8000x6000 decoded to {:?}", dims[0]);
}

#[cfg(debug_assertions)]
#[test]
fn sha_locks_are_bounded_to_fixed_stripes() {
    let fixture = queue_fixture("ligpit-queue-sha-locks");
    let mut paths = Vec::new();
    for index in 0..70u8 {
        let name = format!("item-{index:02}.png");
        paths.push(write_inbox(&fixture, &name, &synthetic_png(index)));
    }
    rebuild(&fixture);
    let engine = mock_engine("mock", "STRIPE TOKEN 1111", EngineOptions::default());
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    queue.enqueue(paths);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 70);
    assert!(
        queue_testing::sha_lock_count(&queue) <= 64,
        "sha lock table must not grow per file"
    );
}

#[derive(Default)]
struct HeicUnavailableEngine {
    calls: AtomicUsize,
}

impl OcrEngine for HeicUnavailableEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(OcrError::Decode(DecodeError::HeicUnavailable))
    }
}

struct HeicOnceThenTextEngine {
    calls: AtomicUsize,
}

impl OcrEngine for HeicOnceThenTextEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ocr::Result<OcrOutput> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call == 0 {
            Err(OcrError::Decode(DecodeError::HeicUnavailable))
        } else {
            Ok(OcrOutput {
                text: "HEIC LATER 1234".to_string(),
                lines: vec![OcrLine {
                    text: "HEIC LATER 1234".to_string(),
                    bbox: None,
                    confidence: Some(0.9),
                }],
                engine: "mock".to_string(),
                duration_ms: 1,
            })
        }
    }
}

#[test]
fn unavailable_decoding_stays_queued_then_reads_later() {
    let fx = queue_fixture("ligpit-queue-heic-unavailable");
    let engine = Arc::new(HeicOnceThenTextEngine {
        calls: AtomicUsize::new(0),
    });
    let engine_dyn: Arc<dyn OcrEngine + Send + Sync> = engine.clone();
    let queue =
        OcrQueue::with_engine(&fx.vault, Arc::clone(&fx.db), engine_dyn.clone()).expect("queue");
    let receiver = queue.subscribe();
    let path = write_inbox(&fx, "photo.png", &synthetic_png(151));
    let rel = "Inbox/photo.png";
    rebuild(&fx);
    queue.enqueue(vec![path]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let current_row = row(&fx, rel);
    assert_eq!(current_row.ocr_state, "queued");
    assert_eq!(current_row.ocr_engine, None);
    assert!(
        metadata::read_ocr_record(&fx.vault, &current_row.sha256)
            .expect("read")
            .is_none(),
        "HEIC unavailability must not be stored as a finished reading"
    );
    let snapshot = queue.progress();
    assert_eq!(snapshot.waiting, 1);
    assert_eq!(snapshot.failed, 0);
    assert_eq!(snapshot.files[0].state, OcrFileState::Waiting);
    let events: Vec<_> = receiver.try_iter().collect();
    let final_event = events.last().expect("final event");
    assert!(
        final_event
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("HEIC")),
        "detail was {:?}",
        final_event.detail
    );
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    drop(queue);

    let later = OcrQueue::with_engine(&fx.vault, Arc::clone(&fx.db), engine_dyn).expect("later");
    assert!(later.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 2);
    let later_row = row(&fx, rel);
    assert_eq!(later_row.ocr_state, "done");
    assert_eq!(later_row.ocr_engine.as_deref(), Some("mock"));
    assert_eq!(search::search(&fx.db, "HEIC").expect("search").len(), 1);
    let record = metadata::read_ocr_record(&fx.vault, &later_row.sha256)
        .expect("read")
        .expect("record");
    assert_eq!(record.state, "done");
    assert!(record.text.contains("HEIC LATER 1234"));
}

#[test]
fn real_heic_file_waits_for_support_and_reads_when_available() {
    let decodes = match decode::decode_image(&fixture("receipt.heic")) {
        Ok(_) => true,
        Err(DecodeError::HeicUnavailable) => false,
        Err(other) => panic!("unexpected HEIC decode error: {other}"),
    };
    let fx = queue_fixture("ligpit-queue-heic-real");
    let first_engine = Arc::new(HeicUnavailableEngine::default());
    let first_dyn: Arc<dyn OcrEngine + Send + Sync> = first_engine.clone();
    let queue = OcrQueue::with_engine(&fx.vault, Arc::clone(&fx.db), first_dyn).expect("queue");
    let receiver = queue.subscribe();
    let path = write_inbox(
        &fx,
        "photo.heic",
        &fs::read(fixture("receipt.heic")).expect("heic fixture"),
    );
    let rel = "Inbox/photo.heic";
    rebuild(&fx);
    queue.enqueue(vec![path]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    let current_row = row(&fx, rel);
    assert_eq!(current_row.ocr_state, "queued");
    assert_eq!(current_row.ocr_engine, None);
    assert!(
        metadata::read_ocr_record(&fx.vault, &current_row.sha256)
            .expect("read")
            .is_none(),
        "HEIC unavailability must not be stored as a finished reading"
    );
    let snapshot = queue.progress();
    assert_eq!(snapshot.waiting, 1);
    assert_eq!(snapshot.failed, 0);
    assert_eq!(snapshot.files[0].state, OcrFileState::Waiting);
    let events: Vec<_> = receiver.try_iter().collect();
    let final_event = events.last().expect("final event");
    assert!(
        final_event
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("HEIC")),
        "detail was {:?}",
        final_event.detail
    );
    if decodes {
        assert_eq!(first_engine.calls.load(Ordering::SeqCst), 1);
    } else {
        assert_eq!(first_engine.calls.load(Ordering::SeqCst), 0);
    }
    drop(queue);

    let later_engine = mock_engine("windows", "HEIC LATER 1234", EngineOptions::default());
    let later = OcrQueue::with_engine(&fx.vault, Arc::clone(&fx.db), trait_engine(&later_engine))
        .expect("later queue");
    assert!(later.wait_until_idle(WAIT_TIMEOUT));
    if decodes {
        assert_eq!(later_engine.calls.load(Ordering::SeqCst), 1);
        let later_row = row(&fx, rel);
        assert_eq!(later_row.ocr_state, "done");
        let record = metadata::read_ocr_record(&fx.vault, &later_row.sha256)
            .expect("read")
            .expect("record");
        assert_eq!(record.state, "done");
        assert!(record.text.contains("HEIC LATER 1234"));
        assert_eq!(search::search(&fx.db, "HEIC").expect("search").len(), 1);
    } else {
        assert_eq!(later_engine.calls.load(Ordering::SeqCst), 0);
        let later_row = row(&fx, rel);
        assert_eq!(later_row.ocr_state, "queued");
        assert!(
            metadata::read_ocr_record(&fx.vault, &later_row.sha256)
                .expect("read")
                .is_none(),
            "HEIC unavailability must not be stored as a finished reading"
        );
        let later_snapshot = later.progress();
        assert_eq!(later_snapshot.waiting, 1);
        assert_eq!(later_snapshot.failed, 0);
        assert_eq!(later_snapshot.files[0].state, OcrFileState::Waiting);
        assert!(
            later_snapshot.files[0]
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("HEIC")),
            "detail was {:?}",
            later_snapshot.files[0].detail
        );
    }
}

#[test]
fn truncated_heic_is_never_reported_as_decodable() {
    let temp = temp_dir("ligpit-truncated-heic");
    let mut bytes = fs::read(fixture("receipt.heic")).expect("heic fixture");
    bytes.truncate(128);
    let path = temp.path().join("truncated.heic");
    write_file(&path, &bytes);
    match decode::decode_image(&path) {
        Err(DecodeError::InvalidImage) => {}
        #[cfg(windows)]
        Err(DecodeError::HeicUnavailable) => {}
        other => panic!("truncated HEIC should be an error, got {other:?}"),
    }
}

#[test]
fn reread_path_during_a_running_reading_runs_the_reader_once_more() {
    let fixture = queue_fixture("ligpit-queue-reread-running");
    let path = write_inbox(&fixture, "paper.png", &synthetic_png(241));
    let gate = Gate::new();
    let engine = mock_engine(
        "mock",
        "FRESH READING 2424",
        EngineOptions {
            gate: Some(Arc::clone(&gate)),
            ..EngineOptions::default()
        },
    );
    let queue = OcrQueue::with_engine(
        &fixture.vault,
        Arc::clone(&fixture.db),
        trait_engine(&engine),
    )
    .expect("queue");
    rebuild(&fixture);
    queue.enqueue(vec![path.clone()]);
    assert!(
        gate.wait_for_waiters(1),
        "the first reading should reach the engine"
    );
    queue.reread_path(&path);
    gate.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        2,
        "Read again asks for one fresh reading after the running one"
    );
}
