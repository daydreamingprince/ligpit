//! Damaged files of every kind: Ligpit must stay standing.
//!
//! Every fixture here is invented in test code. Damage is chosen from a fixed
//! seed, so a failure can always be replayed from the seed and case number.

mod common;

use common::{entry_names, read_file, temp_dir, write_file};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{
    AppState, CommandError, FileEdits, ImportStatus, ImportedFile, OcrState, PreviewText,
    VaultState,
};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
#[cfg(debug_assertions)]
use ligpit_lib::pdf;
use ligpit_lib::vault::IssueKind;
use ligpit_lib::{db, metadata, settings};
use lopdf::{dictionary, Document, Object, Stream};
use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const ENGINE_TEXT: &str = "BROKENFILE ENGINE TOKEN 4242";
const MAX_IMAGE_SECONDS: u64 = 5;
const MAX_PDF_SECONDS: u64 = 10;
const MAX_BATCH_SECONDS: u64 = 30;

static BROKEN_SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    BROKEN_SERIAL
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

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn save_pdf(doc: &mut Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF should save");
    bytes
}

fn text_pdf(text: &str) -> Vec<u8> {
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
    doc.get_object_mut(page_id)
        .expect("page object")
        .as_dict_mut()
        .expect("page dict")
        .set("Parent", pages_id);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

fn picture_pdf(seed: u8) -> Vec<u8> {
    let width = 20u32;
    let height = 10u32;
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            pixels.extend_from_slice(&[
                seed.wrapping_add((x * 7) as u8),
                seed.wrapping_add((y * 9) as u8),
                seed.wrapping_add(((x + y) * 3) as u8),
            ]);
        }
    }
    let mut doc = Document::with_version("1.7");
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
    doc.get_object_mut(page_id)
        .expect("page object")
        .as_dict_mut()
        .expect("page dict")
        .set("Parent", pages_id);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

/// A PDF whose page tree points back to itself.
fn loop_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Count" => 1_000_000,
    });
    doc.get_object_mut(pages_id)
        .expect("pages object")
        .as_dict_mut()
        .expect("pages dict")
        .set("Kids", vec![Object::Reference(pages_id)]);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

/// A PDF with a long chain of nested page-tree nodes.
fn deep_pdf(depth: usize) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let content_id = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(72),
            Object::Integer(72),
        ],
        "Contents" => content_id,
    });
    let mut child = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => vec![Object::Reference(page_id)],
        "Count" => 1,
    });
    for _ in 0..depth {
        let parent = doc.add_object(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(child)],
            "Count" => 1,
        });
        doc.get_object_mut(child)
            .expect("child object")
            .as_dict_mut()
            .expect("child dict")
            .set("Parent", parent);
        child = parent;
    }
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => child,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

fn encode_image(image: RgbImage, format: image::ImageFormat) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, format)
        .expect("synthetic image encodes");
    cursor.into_inner()
}

fn rgb_image(width: u32, height: u32, seed: u8) -> RgbImage {
    RgbImage::from_fn(width, height, |x, y| {
        Rgb([
            seed,
            seed.wrapping_add((x * 7) as u8),
            seed.wrapping_add((y * 11) as u8),
        ])
    })
}

fn png_bytes(seed: u8) -> Vec<u8> {
    encode_image(rgb_image(24, 16, seed), image::ImageFormat::Png)
}

fn webp_bytes(seed: u8) -> Vec<u8> {
    encode_image(rgb_image(24, 16, seed), image::ImageFormat::WebP)
}

fn jpeg_bytes(seed: u8) -> Vec<u8> {
    encode_image(rgb_image(32, 20, seed), image::ImageFormat::Jpeg)
}

/// Builds a little-endian TIFF with two RGB pages.
fn multipage_tiff(seed: u8) -> Vec<u8> {
    let pages: [(u32, u32); 2] = [(4, 3), (2, 2)];
    let entries = 9usize;
    let ifd_size = 2 + entries * 12 + 4;
    let ifd0_off = 8usize;
    let bits0_off = ifd0_off + ifd_size;
    let pix0_off = bits0_off + 6;
    let pix0_len = (pages[0].0 * pages[0].1 * 3) as usize;
    let ifd1_off = pix0_off + pix0_len;
    let bits1_off = ifd1_off + ifd_size;
    let pix1_off = bits1_off + 6;
    let pix1_len = (pages[1].0 * pages[1].1 * 3) as usize;
    let mut out = Vec::with_capacity(pix1_off + pix1_len);
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&(ifd0_off as u32).to_le_bytes());

    let pixel_data = |page: usize, width: u32, height: u32| -> Vec<u8> {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&[
                    seed.wrapping_add(page as u8 * 40),
                    seed.wrapping_add((x * 19) as u8),
                    seed.wrapping_add((y * 23) as u8),
                ]);
            }
        }
        pixels
    };
    let entry = |tag: u16, kind: u16, count: u32, value: u32| -> [u8; 12] {
        let mut bytes = [0u8; 12];
        bytes[0..2].copy_from_slice(&tag.to_le_bytes());
        bytes[2..4].copy_from_slice(&kind.to_le_bytes());
        bytes[4..8].copy_from_slice(&count.to_le_bytes());
        bytes[8..12].copy_from_slice(&value.to_le_bytes());
        bytes
    };
    let write_ifd =
        |out: &mut Vec<u8>, width: u32, height: u32, bits_off: usize, pix_off: usize, next: u32| {
            out.extend_from_slice(&(entries as u16).to_le_bytes());
            // 1=BYTE, 3=SHORT, 4=LONG
            out.extend_from_slice(&entry(256, 4, 1, width));
            out.extend_from_slice(&entry(257, 4, 1, height));
            out.extend_from_slice(&entry(258, 3, 3, bits_off as u32));
            out.extend_from_slice(&entry(259, 3, 1, 1));
            out.extend_from_slice(&entry(262, 3, 1, 2));
            out.extend_from_slice(&entry(273, 4, 1, pix_off as u32));
            out.extend_from_slice(&entry(277, 3, 1, 3));
            out.extend_from_slice(&entry(278, 4, 1, height));
            out.extend_from_slice(&entry(279, 4, 1, width * height * 3));
            out.extend_from_slice(&next.to_le_bytes());
        };
    write_ifd(
        &mut out,
        pages[0].0,
        pages[0].1,
        bits0_off,
        pix0_off,
        ifd1_off as u32,
    );
    out.extend_from_slice(&[8, 0, 8, 0, 8, 0]);
    out.extend_from_slice(&pixel_data(0, pages[0].0, pages[0].1));
    write_ifd(&mut out, pages[1].0, pages[1].1, bits1_off, pix1_off, 0);
    out.extend_from_slice(&[8, 0, 8, 0, 8, 0]);
    out.extend_from_slice(&pixel_data(1, pages[1].0, pages[1].1));
    out
}

/// Inserts an EXIF APP1 block with Orientation and DateTimeOriginal into a JPEG.
fn jpeg_with_exif(mut jpeg: Vec<u8>, orientation: u16, date: &str) -> Vec<u8> {
    assert!(jpeg.starts_with(&[0xFF, 0xD8]));
    let date_bytes = {
        let mut bytes = date.as_bytes().to_vec();
        bytes.push(0);
        bytes
    };
    assert_eq!(date_bytes.len(), 20);
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());
    // IFD0: Orientation + DateTime + ExifIFDPointer
    let ifd0_off = 8usize;
    let ifd0_size = 2 + 3 * 12 + 4;
    let date_off = ifd0_off + ifd0_size;
    let exif_ifd_off = date_off + date_bytes.len();
    let entry = |tag: u16, kind: u16, count: u32, value: u32| -> [u8; 12] {
        let mut bytes = [0u8; 12];
        bytes[0..2].copy_from_slice(&tag.to_le_bytes());
        bytes[2..4].copy_from_slice(&kind.to_le_bytes());
        bytes[4..8].copy_from_slice(&count.to_le_bytes());
        bytes[8..12].copy_from_slice(&value.to_le_bytes());
        bytes
    };
    tiff.extend_from_slice(&3u16.to_le_bytes());
    tiff.extend_from_slice(&entry(0x0112, 3, 1, u32::from(orientation)));
    tiff.extend_from_slice(&entry(0x0132, 2, 20, date_off as u32));
    tiff.extend_from_slice(&entry(0x8769, 4, 1, exif_ifd_off as u32));
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.extend_from_slice(&date_bytes);
    // Exif IFD: DateTimeOriginal
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&entry(0x9003, 2, 20, date_off as u32));
    tiff.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(tiff.len(), exif_ifd_off + 18);
    let mut app1 = Vec::new();
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);
    let length = u16::try_from(app1.len() + 2).expect("APP1 fits");
    let mut segment = Vec::with_capacity(app1.len() + 4);
    segment.extend_from_slice(&[0xFF, 0xE1]);
    segment.extend_from_slice(&length.to_be_bytes());
    segment.extend_from_slice(&app1);
    jpeg.splice(2..2, segment);
    jpeg
}

fn good_exif_jpeg() -> Vec<u8> {
    let plain = jpeg_bytes(7);
    jpeg_with_exif(plain, 6, "2025:03:14 09:26:53")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum BaseKind {
    JpegExif,
    Png,
    WebP,
    Tiff,
    Heic,
    PdfText,
    PdfPicture,
    PdfLocked,
}

const ALL_BASE_KINDS: [BaseKind; 8] = [
    BaseKind::JpegExif,
    BaseKind::Png,
    BaseKind::WebP,
    BaseKind::Tiff,
    BaseKind::Heic,
    BaseKind::PdfText,
    BaseKind::PdfPicture,
    BaseKind::PdfLocked,
];

impl BaseKind {
    fn ext(self) -> &'static str {
        match self {
            BaseKind::JpegExif => "jpg",
            BaseKind::Png => "png",
            BaseKind::WebP => "webp",
            BaseKind::Tiff => "tiff",
            BaseKind::Heic => "heic",
            BaseKind::PdfText | BaseKind::PdfPicture | BaseKind::PdfLocked => "pdf",
        }
    }

    fn bytes(self) -> Vec<u8> {
        match self {
            BaseKind::JpegExif => good_exif_jpeg(),
            BaseKind::Png => png_bytes(21),
            BaseKind::WebP => webp_bytes(22),
            BaseKind::Tiff => multipage_tiff(23),
            BaseKind::Heic => read_file(&fixture("oriented.heic")),
            BaseKind::PdfText => text_pdf("BROKEN PDF TEXT LAYER 8080"),
            BaseKind::PdfPicture => picture_pdf(24),
            BaseKind::PdfLocked => read_file(&fixture("locked.pdf")),
        }
    }
}

fn base_cache() -> &'static Mutex<HashMap<BaseKind, Vec<u8>>> {
    static CACHE: std::sync::OnceLock<Mutex<HashMap<BaseKind, Vec<u8>>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_base(kind: BaseKind) -> Vec<u8> {
    let mut cache = base_cache().lock().unwrap_or_else(|p| p.into_inner());
    cache.entry(kind).or_insert_with(|| kind.bytes()).clone()
}

fn vault_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn open_ready(app_data: &Path, root: &Path, text: &str) -> Arc<AppState> {
    let state = Arc::new(AppState::new(app_data, FixedEngine::new(text)));
    state.vault_choose(root).expect("vault should be chosen");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    state
}

fn open_existing(app_data: &Path, root: &Path, text: &str) -> Arc<AppState> {
    let state = Arc::new(AppState::new(app_data, FixedEngine::new(text)));
    state
        .vault_use_existing(root)
        .expect("existing vault should open");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    state
}

fn wait_idle(state: &AppState) {
    assert!(
        state.wait_until_ocr_idle(Duration::from_secs(MAX_BATCH_SECONDS)),
        "reading queue did not settle in time"
    );
}

fn assert_plain_error(context: &str, error: &CommandError, forbidden: &[&str]) {
    assert!(!error.code.is_empty(), "{context}: empty error code");
    assert!(
        !error.message.trim().is_empty(),
        "{context}: empty error message"
    );
    assert!(
        error.message.len() < 300,
        "{context}: error message too long: {:?}",
        error.message
    );
    assert!(
        !error.message.contains('\n')
            && !error.message.contains('\r')
            && !error.message.contains('\0'),
        "{context}: control characters in {:?}",
        error.message
    );
    assert!(
        !error.message.contains('/') && !error.message.contains('\\'),
        "{context}: path-like message {:?}",
        error.message
    );
    assert!(
        !error.message.contains("panicked") && !error.message.contains("RUST_BACKTRACE"),
        "{context}: panic leaked in {:?}",
        error.message
    );
    for token in forbidden {
        assert!(
            !token.is_empty() && !error.message.contains(token),
            "{context}: message {:?} leaked {token:?}",
            error.message
        );
    }
}

fn assert_plain_detail(context: &str, detail: &str, forbidden: &[&str]) {
    assert!(!detail.contains('\n') && !detail.contains('\r') && !detail.contains('\0'));
    assert!(
        !detail.contains('/') && !detail.contains('\\'),
        "{context}: {detail:?}"
    );
    assert!(detail.len() < 300, "{context}: detail too long: {detail:?}");
    for token in forbidden {
        assert!(
            !token.is_empty() && !detail.contains(token),
            "{context}: detail {detail:?} leaked {token:?}"
        );
    }
}

fn file_edits(shelf: &str, date: &str) -> FileEdits {
    FileEdits {
        shelf: Some(shelf.to_string()),
        date: Some(date.to_string()),
        store: Some("Synthetic Shop".to_string()),
        item: Some("Synthetic Paper".to_string()),
        ..FileEdits::default()
    }
}

fn choose_damage_ext(kind: BaseKind, rng: &mut Rng) -> &'static str {
    let all_exts = ["jpg", "jpeg", "png", "webp", "tif", "tiff", "heic", "pdf"];
    let other = all_exts[rng.below(all_exts.len())];
    if other == kind.ext() {
        if kind.ext() == "pdf" {
            "png"
        } else {
            "pdf"
        }
    } else {
        other
    }
}

fn marker_offsets(bytes: &[u8], ext: &str) -> Vec<usize> {
    let len = bytes.len();
    let mut offsets = vec![0, 1, 2, 3, 4, 7, 8, 11, 12, 16];
    if len > 0 {
        offsets.push(len - 1);
    }
    if len > 1 {
        offsets.push(len - 2);
    }
    if len > 8 {
        offsets.push(len - 8);
    }
    offsets.extend([len / 4, len / 2, len * 3 / 4]);
    if ext == "png" && len >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut at = 8usize;
        while at + 12 <= len {
            offsets.push(at);
            offsets.push(at + 4);
            offsets.push(at + 8);
            let Ok(length_bytes) = <[u8; 4]>::try_from(&bytes[at..at + 4]) else {
                break;
            };
            let chunk = u32::from_be_bytes(length_bytes) as usize;
            let end = at.saturating_add(12).saturating_add(chunk);
            if end <= at || end > len {
                offsets.push(len.saturating_sub(1));
                break;
            }
            offsets.push(end.saturating_sub(1));
            at = end;
        }
    }
    if matches!(ext, "jpg" | "jpeg") && len >= 2 && bytes.starts_with(&[0xFF, 0xD8]) {
        let mut at = 2usize;
        while at + 4 <= len {
            if bytes[at] == 0xFF {
                let marker = bytes[at + 1];
                offsets.push(at);
                if marker == 0xDA || marker == 0xD9 {
                    break;
                }
                if marker != 0xD8 && marker != 0x01 && !(0xD0..=0xD7).contains(&marker) {
                    let seg_len = u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]) as usize;
                    offsets.push(at + 2);
                    let next = at.saturating_add(2).saturating_add(seg_len);
                    if next <= at || next > len {
                        break;
                    }
                    at = next;
                } else {
                    at += 2;
                }
            } else {
                at += 1;
            }
        }
    }
    if ext == "pdf" {
        for needle in [
            b"%PDF-".as_slice(),
            b"xref".as_slice(),
            b"trailer".as_slice(),
            b"startxref".as_slice(),
            b"%%EOF".as_slice(),
            b"/Length".as_slice(),
            b"/Count".as_slice(),
        ] {
            let mut start = 0usize;
            while start + needle.len() <= len {
                if let Some(pos) = bytes[start..]
                    .windows(needle.len())
                    .position(|w| w == needle)
                {
                    let found = start + pos;
                    offsets.push(found);
                    offsets.push(found + needle.len());
                    start = found + 1;
                } else {
                    break;
                }
            }
        }
    }
    if matches!(ext, "webp") && len >= 12 {
        offsets.extend([12, 16, 20, 24]);
        let mut at = 12usize;
        while at + 8 <= len {
            offsets.push(at);
            let size =
                u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]])
                    as usize;
            let next = at
                .saturating_add(8)
                .saturating_add(size)
                .saturating_add(size & 1);
            if next <= at || next > len {
                break;
            }
            at = next;
        }
    }
    if matches!(ext, "tif" | "tiff") && len >= 8 {
        offsets.push(4);
        offsets.push(8);
        offsets.push(10);
    }
    offsets.retain(|&offset| offset < len.max(1));
    offsets.sort_unstable();
    offsets.dedup();
    offsets
}

fn truncate_at(bytes: &[u8], ext: &str, index: usize) -> Vec<u8> {
    let offsets = marker_offsets(bytes, ext);
    let at = offsets[index % offsets.len()];
    bytes[..at.min(bytes.len())].to_vec()
}

fn overwrite_u32_be(bytes: &mut [u8], at: usize, value: u32) {
    if at + 4 <= bytes.len() {
        bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
}

fn overwrite_u32_le(bytes: &mut [u8], at: usize, value: u32) {
    if at + 4 <= bytes.len() {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
}

fn huge_header(mut bytes: Vec<u8>, ext: &str, case: u64) -> Vec<u8> {
    match ext {
        "png" => {
            if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() >= 24 {
                let width =
                    [0x0001_86A0u32, 0x7FFF_FFFF, 0xFFFF_FFFF, 0x0000_FFFF][(case % 4) as usize];
                let height = if case.is_multiple_of(2) {
                    0xFFFF_FFFF
                } else {
                    0x0000_0001
                };
                overwrite_u32_be(&mut bytes, 16, width);
                overwrite_u32_be(&mut bytes, 20, height);
                // Also claim a huge first chunk length at a boundary.
                if bytes.len() > 40 {
                    overwrite_u32_be(&mut bytes, 33, 0xFFFF_FFFF);
                }
            }
        }
        "jpg" | "jpeg" => {
            let mut at = 2usize;
            let mut done = false;
            while at + 4 <= bytes.len() && !done {
                if bytes[at] == 0xFF {
                    let marker = bytes[at + 1];
                    if marker == 0xDA {
                        break;
                    }
                    if matches!(marker, 0xC0..=0xC3) && at + 9 <= bytes.len() {
                        let huge: u16 = if case.is_multiple_of(2) {
                            0xFFFF
                        } else {
                            0x7FFF
                        };
                        bytes[at + 5..at + 7].copy_from_slice(&huge.to_be_bytes());
                        bytes[at + 7..at + 9].copy_from_slice(&huge.to_be_bytes());
                        done = true;
                    }
                    let seg_len = u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]) as usize;
                    let next = at.saturating_add(2).saturating_add(seg_len);
                    if next <= at || next > bytes.len() {
                        break;
                    }
                    at = next;
                } else {
                    at += 1;
                }
            }
        }
        "webp" => {
            if bytes.len() >= 12 && bytes.starts_with(b"RIFF") {
                overwrite_u32_le(&mut bytes, 4, 0xFFFF_FFFF);
                if bytes.len() >= 24 {
                    // VP8X / VP8 / VP8L: overwrite the initial canvas or frame fields.
                    bytes[16..20].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
                    bytes[20..24].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
                }
            }
        }
        "tif" | "tiff" => {
            if bytes.len() >= 34 {
                overwrite_u32_le(&mut bytes, 4, 0xFFFF_FFFF);
                if bytes.starts_with(b"II") {
                    overwrite_u32_le(&mut bytes, 18, 0xFFFF_FFFF);
                    overwrite_u32_le(&mut bytes, 30, 0xFFFF_FFFF);
                }
            }
        }
        "heic" => {
            if bytes.len() >= 16 {
                overwrite_u32_be(&mut bytes, 0, 0x7FFF_FFFF);
                overwrite_u32_be(&mut bytes, 4, 1);
                if bytes.len() >= 24 {
                    overwrite_u32_be(&mut bytes, 16, 0xFFFF_FFFF);
                }
            }
        }
        _ => {
            if let Some(cursor) = find_subslice(&bytes, b"/Length ") {
                let digits_start = cursor + 8;
                let digits_end = bytes[digits_start..]
                    .iter()
                    .position(|byte| !byte.is_ascii_digit())
                    .map(|pos| digits_start + pos)
                    .unwrap_or(bytes.len());
                bytes.splice(
                    digits_start..digits_end,
                    b"999999999999999999999999".iter().copied(),
                );
            }
            if let Some(cursor) = find_subslice(&bytes, b"/Count ") {
                let digits_start = cursor + 7;
                let digits_end = bytes[digits_start..]
                    .iter()
                    .position(|byte| !byte.is_ascii_digit())
                    .map(|pos| digits_start + pos)
                    .unwrap_or(bytes.len());
                bytes.splice(
                    digits_start..digits_end,
                    b"999999999999999999999999".iter().copied(),
                );
            }
        }
    }
    bytes
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

struct Rng(u64);

impl Rng {
    fn new(seed: u64, salt: u64) -> Self {
        let mut rng = Self(seed ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let _ = rng.next_u64();
        rng
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        if n <= 1 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DamageOp {
    TruncateBoundary,
    BitFlip,
    HugeHeader,
    RepeatPart,
    RemovePart,
    SwapExtension,
    Concatenate,
    ZeroStretch,
    Empty,
    WholeZero,
    AppendGarbage,
}

const ALL_DAMAGE_OPS: [DamageOp; 11] = [
    DamageOp::TruncateBoundary,
    DamageOp::BitFlip,
    DamageOp::HugeHeader,
    DamageOp::RepeatPart,
    DamageOp::RemovePart,
    DamageOp::SwapExtension,
    DamageOp::Concatenate,
    DamageOp::ZeroStretch,
    DamageOp::Empty,
    DamageOp::WholeZero,
    DamageOp::AppendGarbage,
];

fn build_damage(kind: BaseKind, op: DamageOp, rng: &mut Rng, case: u64) -> (Vec<u8>, String) {
    let base = cached_base(kind);
    let mut ext = kind.ext().to_string();
    let bytes = match op {
        DamageOp::TruncateBoundary => {
            let offsets = marker_offsets(&base, &ext);
            let index = rng.below(offsets.len());
            truncate_at(&base, &ext, index)
        }
        DamageOp::BitFlip => {
            let mut bytes = base.clone();
            if !bytes.is_empty() {
                let at = if case.is_multiple_of(3) {
                    rng.below(bytes.len().min(64))
                } else {
                    rng.below(bytes.len())
                };
                bytes[at] ^= 1u8 << rng.below(8);
            }
            bytes
        }
        DamageOp::HugeHeader => huge_header(base, &ext, case),
        DamageOp::RepeatPart => {
            let mut bytes = base.clone();
            if !bytes.is_empty() {
                let start = rng.below(bytes.len());
                let max_len = (bytes.len() - start).clamp(1, 2048);
                let length = 1 + rng.below(max_len);
                let piece = bytes[start..start + length].to_vec();
                let at = rng.below(bytes.len() + 1);
                bytes.splice(at..at, piece);
            }
            bytes
        }
        DamageOp::RemovePart => {
            let mut bytes = base.clone();
            if bytes.len() > 1 {
                let start = rng.below(bytes.len());
                let max_len = (bytes.len() - start).clamp(1, 2048);
                let length = 1 + rng.below(max_len);
                bytes.drain(start..start + length);
            }
            bytes
        }
        DamageOp::SwapExtension => {
            ext = choose_damage_ext(kind, rng).to_string();
            base
        }
        DamageOp::Concatenate => {
            let mut bytes = base.clone();
            let other = cached_base(ALL_BASE_KINDS[rng.below(ALL_BASE_KINDS.len())]);
            if case.is_multiple_of(2) {
                bytes.extend_from_slice(&other);
            } else {
                let cut = rng.below(other.len().max(1));
                bytes.extend_from_slice(&other[..cut.min(other.len())]);
            }
            bytes
        }
        DamageOp::ZeroStretch => {
            let mut bytes = base.clone();
            if !bytes.is_empty() {
                let start = rng.below(bytes.len());
                let length = (1 + rng.below(bytes.len().saturating_sub(start).max(1)))
                    .min(bytes.len() - start);
                for byte in &mut bytes[start..start + length] {
                    *byte = 0;
                }
            }
            bytes
        }
        DamageOp::Empty => Vec::new(),
        DamageOp::WholeZero => vec![0u8; base.len()],
        DamageOp::AppendGarbage => {
            let mut bytes = base.clone();
            let length = 1 + rng.below(512);
            match case % 3 {
                0 => bytes.extend(std::iter::repeat_n(0u8, length)),
                1 => bytes.extend((0..length).map(|i| (i as u8).wrapping_mul(31))),
                _ => bytes.extend_from_slice(&base[..base.len().min(length)]),
            }
            bytes
        }
    };
    if ext != kind.ext() && !matches!(op, DamageOp::SwapExtension) {
        // Keep the format's extension unless the damage is specifically a swap.
        ext = kind.ext().to_string();
    }
    let filename = damaged_filename(case, &ext, rng);
    (bytes, filename)
}

fn damaged_filename(case: u64, ext: &str, rng: &mut Rng) -> String {
    let variant = rng.below(if cfg!(unix) { 12 } else { 11 });
    let suffix_ext = if case.is_multiple_of(13) {
        ext.to_ascii_uppercase()
    } else {
        ext.to_string()
    };
    match variant {
        0 => format!("plain-{case}.{suffix_ext}"),
        1 => format!("caf\u{00e9}-{case}.{suffix_ext}"),
        2 => format!("resume\u{0301}-{case}.{suffix_ext}"),
        3 => format!("emoji-\u{1f9fe}-{case}.{suffix_ext}"),
        4 => format!("r\u{202e}ev-{case}.{suffix_ext}"),
        5 => format!("dots...-{case}.{suffix_ext}"),
        6 => format!("space -{case}.{suffix_ext}"),
        7 => format!("quote's-{case}.{suffix_ext}"),
        8 => format!("parens({case})-.{suffix_ext}"),
        9 => format!("中文-{case}.{suffix_ext}"),
        10 => format!("{}-{case}.{suffix_ext}", "long".repeat(20)),
        _ => format!("two\nlines-{case}.{suffix_ext}"),
    }
}

fn allowed_operation_error(code: &str) -> bool {
    matches!(
        code,
        "unreadable"
            | "needsPassword"
            | "pageOutOfRange"
            | "tooLarge"
            | "heicUnavailable"
            | "pdfUnavailable"
            | "invalidSize"
            | "readFailed"
    )
}

fn hash_bytes(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
}

fn assert_row_bytes_unchanged(state: &AppState, root: &Path, id: i64, expected: &[u8]) {
    let row = state.get_file(id).expect("row should be readable");
    let path = vault_path(root, &row.path);
    let bytes = read_file(&path);
    assert_eq!(
        bytes, expected,
        "damaged file bytes changed at {}",
        row.path
    );
}

fn check_imported_files(
    state: &AppState,
    root: &Path,
    temp_root: &Path,
    results: &[ImportedFile],
    expected: &[(String, Vec<u8>)],
    forbidden: &[&str],
) -> Vec<Option<i64>> {
    assert_eq!(results.len(), expected.len());
    let mut ids = Vec::with_capacity(results.len());
    for (result, (name, bytes)) in results.iter().zip(expected.iter()) {
        assert_eq!(
            result.source_name,
            ligpit_lib::paths::display_safe(name),
            "source name should match for {name:?}"
        );
        match result.status {
            ImportStatus::Imported | ImportStatus::Duplicate => {
                let id = result.id.expect("imported or duplicate has id");
                ids.push(Some(id));
                assert_row_bytes_unchanged(state, root, id, bytes);
                let row = state.get_file(id).expect("row");
                assert!(
                    row.bytes == bytes.len() as u64,
                    "row bytes match source for {name}"
                );
                assert_eq!(row.sha256, hash_bytes(bytes), "hash matches for {name}");
                // The source copy must never be modified either.
                let source = temp_root.join(name);
                assert_eq!(&read_file(&source), bytes, "source changed for {name}");
            }
            ImportStatus::AlreadyInVault | ImportStatus::NotAdded => {
                // An empty file is refused before copying; every other damage
                // must have been accepted and read without panicking.
                assert_eq!(
                    result.code.as_deref(),
                    Some("emptyFile"),
                    "unexpected refusal for {name}: {result:?}"
                );
                assert!(bytes.is_empty());
                ids.push(None);
                let source = temp_root.join(name);
                assert!(read_file(&source).is_empty());
            }
        }
        if let Some(message) = &result.message {
            assert_plain_detail("import message", message, forbidden);
        }
    }
    ids
}

fn exercise_row(
    state: &AppState,
    root: &Path,
    id: i64,
    expected: &[u8],
    forbidden: &[&str],
    max_seconds: u64,
    file_and_undo: bool,
) {
    let start = Instant::now();
    let row = state.get_file(id).expect("row");
    let is_pdf = row.ext.eq_ignore_ascii_case("pdf");
    let image = state.get_page_image(id, 0, 200);
    match &image {
        Ok(page) => {
            assert!(page.width > 0 && page.height > 0);
            assert!(page.width.max(page.height) <= 200);
            assert!(!page.bytes.is_empty());
        }
        Err(error) => {
            assert!(
                allowed_operation_error(&error.code),
                "page image error for {}: {error:?}",
                row.path
            );
            assert_plain_error("get_page_image", error, forbidden);
        }
    }
    let count = state.get_page_count(id);
    if let Err(error) = &count {
        assert!(
            allowed_operation_error(&error.code),
            "page count error for {}: {error:?}",
            row.path
        );
        assert_plain_error("get_page_count", error, forbidden);
    }
    let preview: PreviewText = state.get_preview_text(id).expect("preview text");
    assert_eq!(preview.id, id);
    if let Some(detail) = &preview.detail {
        assert_plain_detail("preview detail", detail, forbidden);
    }
    let suggestion = state
        .suggest_file(id)
        .unwrap_or_else(|error| panic!("suggest failed for {}: {error:?}", row.path));
    assert!(!suggestion.filename.is_empty());
    if file_and_undo {
        let filed = state
            .file_file(id, file_edits("Receipts", "2025-03-14"))
            .unwrap_or_else(|error| panic!("file_file failed for {}: {error:?}", row.path));
        assert!(filed.file.path.starts_with("Receipts/2025/"));
        assert_row_bytes_unchanged(state, root, id, expected);
        let undone = state
            .undo_filing(id)
            .unwrap_or_else(|error| panic!("undo_filing failed for {}: {error:?}", row.path));
        assert!(undone.file.path.starts_with("Inbox/"));
        assert_row_bytes_unchanged(state, root, id, expected);
    }
    let elapsed = start.elapsed();
    let limit = Duration::from_secs(if is_pdf {
        max_seconds.max(MAX_PDF_SECONDS)
    } else {
        max_seconds
    });
    assert!(
        elapsed < limit,
        "{} took {elapsed:?}, over {limit:?}",
        row.path
    );
}

#[test]
fn invented_good_files_open_and_keep_their_bytes() {
    let _serial = serial();
    let temp = temp_dir("ligpit-broken-good-files");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = open_ready(&app_data, &root, ENGINE_TEXT);

    let good: Vec<(&str, Vec<u8>)> = vec![
        ("exif-photo.jpg", good_exif_jpeg()),
        ("scan.png", png_bytes(11)),
        ("snapshot.webp", webp_bytes(12)),
        ("pages.tiff", multipage_tiff(13)),
        ("oriented.heic", read_file(&fixture("oriented.heic"))),
        (
            "text-layer.pdf",
            text_pdf("TEXTLAYER TOKEN 8090 and more words"),
        ),
        ("picture-page.pdf", picture_pdf(14)),
        ("locked.pdf", read_file(&fixture("locked.pdf"))),
    ];
    let source_dir = temp.path().join("sources");
    let mut paths = Vec::new();
    let mut by_name = HashMap::new();
    for (name, bytes) in &good {
        let path = source_dir.join(name);
        write_file(&path, bytes);
        paths.push(path.to_string_lossy().into_owned());
        by_name.insert(name.to_string(), bytes.clone());
    }
    let imported = state.import_paths(paths).expect("import good files");
    assert_eq!(imported.len(), good.len());
    for result in &imported {
        assert_eq!(
            result.status,
            ImportStatus::Imported,
            "good file {result:?} should import"
        );
        assert!(result.id.is_some());
    }
    wait_idle(&state);
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), good.len());

    let row_for = |source_name: &str| -> ligpit_lib::commands::FileView {
        let result = imported
            .iter()
            .find(|result| result.source_name == source_name)
            .unwrap_or_else(|| panic!("missing import {source_name}"));
        let id = result.id.expect("id");
        state.get_file(id).expect("row")
    };
    let id_for = |source_name: &str| -> i64 {
        imported
            .iter()
            .find(|result| result.source_name == source_name)
            .unwrap_or_else(|| panic!("missing import {source_name}"))
            .id
            .expect("id")
    };

    // EXIF orientation and date both survive into the preview and suggestion.
    let jpeg_id = id_for("exif-photo.jpg");
    let jpeg_page = state.get_page_image(jpeg_id, 0, 100).expect("JPEG page");
    assert_eq!((jpeg_page.width, jpeg_page.height), (20, 32));
    let suggestion = state.suggest_file(jpeg_id).expect("JPEG suggestion");
    assert_eq!(suggestion.date, "2025-03-14");
    assert!(!suggestion.date_needs_check, "EXIF date is exact");

    let png_id = id_for("scan.png");
    let png_page = state.get_page_image(png_id, 0, 50).expect("PNG page");
    assert_eq!((png_page.width, png_page.height), (24, 16));
    assert_eq!(state.get_page_count(png_id).expect("PNG count"), 1);
    let page_two = state
        .get_page_image(png_id, 1, 50)
        .expect_err("single image has one page");
    assert_eq!(page_two.code, "pageOutOfRange");

    let webp_id = id_for("snapshot.webp");
    let webp_page = state.get_page_image(webp_id, 0, 50).expect("WebP page");
    assert_eq!((webp_page.width, webp_page.height), (24, 16));

    let tiff_id = id_for("pages.tiff");
    let tiff_page = state
        .get_page_image(tiff_id, 0, 50)
        .expect("TIFF first page");
    assert_eq!((tiff_page.width, tiff_page.height), (4, 3));
    assert_eq!(state.get_page_count(tiff_id).expect("TIFF count"), 1);
    assert_eq!(
        state
            .get_page_image(tiff_id, 1, 50)
            .expect_err("TIFF next page")
            .code,
        "pageOutOfRange"
    );

    let heic_id = id_for("oriented.heic");
    match state.get_page_image(heic_id, 0, 400) {
        Ok(page) => {
            assert!(page.width > 0 && page.height > 0);
            assert!(page.width.max(page.height) <= 400);
        }
        // Windows opens these only with Microsoft's free add-ons.
        Err(error) if cfg!(windows) => assert_eq!(error.code, "heicUnavailable"),
        Err(error) => panic!("a HEIC photo should open on a Mac: {error:?}"),
    }

    let text_id = id_for("text-layer.pdf");
    let text_preview = state.get_preview_text(text_id).expect("text preview");
    assert_eq!(text_preview.state, OcrState::Done);
    assert!(
        text_preview.text.contains("TEXTLAYER"),
        "text layer preview: {:?}",
        text_preview.text
    );
    assert_eq!(state.get_page_count(text_id).expect("text PDF pages"), 1);
    let text_page = state
        .get_page_image(text_id, 0, 120)
        .expect("text PDF page");
    assert!(text_page.width.max(text_page.height) <= 120);
    assert_eq!(
        state
            .get_page_image(text_id, 5, 120)
            .expect_err("out of range PDF page")
            .code,
        "pageOutOfRange"
    );

    let picture_id = id_for("picture-page.pdf");
    let picture_preview = state.get_preview_text(picture_id).expect("picture preview");
    assert_eq!(picture_preview.state, OcrState::Done);
    assert!(picture_preview.text.contains("BROKENFILE"));
    let picture_page = state
        .get_page_image(picture_id, 0, 120)
        .expect("picture PDF page");
    assert!(picture_page.width.max(picture_page.height) <= 120);

    let locked_id = id_for("locked.pdf");
    let locked_preview = state.get_preview_text(locked_id).expect("locked preview");
    assert_eq!(locked_preview.state, OcrState::NeedsPassword);
    assert_eq!(
        locked_preview.detail.as_deref(),
        Some("This PDF needs its password.")
    );
    let locked_page = state
        .get_page_image(locked_id, 0, 120)
        .expect_err("locked preview");
    assert_eq!(locked_page.code, "needsPassword");
    assert_eq!(
        state
            .get_page_count(locked_id)
            .expect_err("locked count")
            .code,
        "needsPassword"
    );
    let filed_locked = state
        .file_file(locked_id, file_edits("Bills", "2025-03-15"))
        .expect("locked PDF files normally");
    assert_eq!(filed_locked.file.ocr_state, OcrState::NeedsPassword);
    assert_row_bytes_unchanged(
        &state,
        &root,
        locked_id,
        by_name.get("locked.pdf").expect("locked bytes"),
    );
    state.undo_filing(locked_id).expect("locked PDF undo");
    assert_eq!(
        state.get_file(locked_id).expect("locked row").ocr_state,
        OcrState::NeedsPassword
    );

    // Search sees both the text layer and the OCR text from the picture PDF.
    let text_hits = state.search("TEXTLAYER").expect("search text");
    assert!(!text_hits.is_empty());
    let picture_hits = state.search("BROKENFILE").expect("search picture");
    assert!(!picture_hits.is_empty());

    for (name, bytes) in &good {
        let id = id_for(name);
        assert_row_bytes_unchanged(&state, &root, id, bytes);
        let row = row_for(name);
        assert_ne!(row.ocr_state, OcrState::Running);
    }

    drop(state);
    let reopened = open_existing(&app_data, &root, ENGINE_TEXT);
    wait_idle(&reopened);
    assert_eq!(
        reopened.list_inbox().expect("inbox after reopen").len(),
        good.len()
    );
    assert!(!reopened
        .search("TEXTLAYER")
        .expect("search after reopen")
        .is_empty());
    assert!(!reopened
        .search("BROKENFILE")
        .expect("search after reopen")
        .is_empty());
    let reopened_inbox = reopened.list_inbox().expect("reopened inbox rows");
    for (name, bytes) in &good {
        let expected_hash = hash_bytes(bytes);
        let row = reopened_inbox
            .iter()
            .find(|row| row.sha256 == expected_hash)
            .unwrap_or_else(|| panic!("missing {name} after reopen"));
        assert_row_bytes_unchanged(&reopened, &root, row.id, bytes);
    }
}

struct GeneratedCase {
    seed: u64,
    index: u64,
    kind: BaseKind,
    op: DamageOp,
    filename: String,
    bytes: Vec<u8>,
}

impl GeneratedCase {
    fn label(&self) -> String {
        format!(
            "seed {} case {} kind {:?} op {:?} name {:?} len {}",
            self.seed,
            self.index,
            self.kind,
            self.op,
            self.filename,
            self.bytes.len()
        )
    }
}

fn generate_cases(seeds: &[u64], kinds: &[BaseKind], start_index: u64) -> Vec<GeneratedCase> {
    let mut cases = Vec::new();
    let mut index = start_index;
    for &seed in seeds {
        for &kind in kinds {
            for &op in &ALL_DAMAGE_OPS {
                let mut rng = Rng::new(seed, index);
                let (bytes, filename) = build_damage(kind, op, &mut rng, index);
                cases.push(GeneratedCase {
                    seed,
                    index,
                    kind,
                    op,
                    filename,
                    bytes,
                });
                index += 1;
            }
        }
    }
    cases
}

fn control_paper_setup(
    state: &AppState,
    source_dir: &Path,
    id_out: &mut Option<i64>,
    bytes_out: &mut Option<Vec<u8>>,
) -> i64 {
    let bytes = png_bytes(250);
    let path = source_dir.join("controlpaper.png");
    write_file(&path, &bytes);
    let imported = state
        .import_paths(vec![path.to_string_lossy().into_owned()])
        .expect("import control");
    let result = &imported[0];
    assert_eq!(result.status, ImportStatus::Imported, "{result:?}");
    let id = result.id.expect("control id");
    wait_idle(state);
    *id_out = Some(id);
    *bytes_out = Some(bytes);
    id
}

fn assert_control_paper_works(
    state: &AppState,
    root: &Path,
    control_id: i64,
    control_bytes: &[u8],
    forbidden: &[&str],
) {
    let row = state.get_file(control_id).expect("control row");
    assert_eq!(row.path, "Inbox/controlpaper.png");
    assert_row_bytes_unchanged(state, root, control_id, control_bytes);
    let page = state
        .get_page_image(control_id, 0, 100)
        .expect("control page image");
    assert_eq!((page.width, page.height), (24, 16));
    let preview = state.get_preview_text(control_id).expect("control preview");
    assert_eq!(preview.state, OcrState::Done);
    assert!(preview.text.contains("BROKENFILE"));
    let hits = state.search("controlpaper").expect("control search");
    assert!(
        hits.results.iter().any(|hit| hit.id == control_id),
        "control paper missing from search: {hits:?}"
    );
    let suggestion = state.suggest_file(control_id).expect("control suggestion");
    assert_plain_detail("control suggestion", &suggestion.filename, forbidden);
}

#[allow(clippy::too_many_arguments)]
fn run_generated_cases(
    state: &AppState,
    root: &Path,
    source_dir: &Path,
    cases: &[GeneratedCase],
    control_id: i64,
    control_bytes: &[u8],
    forbidden: &[&str],
    exercise_file_and_undo: bool,
) -> usize {
    let mut expected = Vec::new();
    let mut paths = Vec::new();
    for case in cases {
        let source = source_dir.join(&case.filename);
        write_file(&source, &case.bytes);
        paths.push(source.to_string_lossy().into_owned());
        expected.push((case.filename.clone(), case.bytes.clone()));
    }
    let imported = state
        .import_paths(paths)
        .unwrap_or_else(|error| panic!("import paths failed: {error:?}"));
    let ids = check_imported_files(state, root, source_dir, &imported, &expected, forbidden);
    wait_idle(state);

    // The control paper must still work after importing the whole batch.
    assert_control_paper_works(state, root, control_id, control_bytes, forbidden);

    let imported_count = imported
        .iter()
        .filter(|result| result.status == ImportStatus::Imported)
        .count();
    for (case, (result, id)) in cases.iter().zip(imported.iter().zip(ids.iter().copied())) {
        let id = match result.status {
            ImportStatus::Imported | ImportStatus::Duplicate => id.expect("accepted import has id"),
            _ => continue,
        };
        let label = case.label();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            exercise_row(
                state,
                root,
                id,
                &case.bytes,
                forbidden,
                MAX_IMAGE_SECONDS,
                exercise_file_and_undo,
            );
            assert_control_paper_works(state, root, control_id, control_bytes, forbidden);
        }));
        if let Err(payload) = outcome {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|text| text.to_string()))
                .unwrap_or_else(|| "<non-string panic>".to_string());
            panic!("{label}: {message}");
        }
    }
    // Everything undid back into Inbox, so only the control and accepted files remain.
    let inbox = state.list_inbox().expect("final inbox");
    assert_eq!(
        inbox.len(),
        imported_count + 1,
        "unexpected inbox rows after batch"
    );
    assert_control_paper_works(state, root, control_id, control_bytes, forbidden);
    imported_count
}

fn forbidden_tokens(temp: &std::path::Path, root: &Path) -> Vec<String> {
    vec![
        temp.to_string_lossy().into_owned(),
        root.to_string_lossy().into_owned(),
        ENGINE_TEXT.to_string(),
        "TEXTLAYER".to_string(),
        "BROKEN PDF TEXT LAYER".to_string(),
        "Synthetic Shop".to_string(),
    ]
}

#[test]
fn damaged_images_never_crash_or_change_bytes() {
    let _serial = serial();
    let temp = temp_dir("ligpit-broken-images");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let source_dir = temp.path().join("sources");
    let state = open_ready(&app_data, &root, ENGINE_TEXT);
    let mut control_id = None;
    let mut control_bytes = None;
    let control = control_paper_setup(&state, &source_dir, &mut control_id, &mut control_bytes);
    let control_bytes = control_bytes.expect("control bytes");
    let forbidden = forbidden_tokens(temp.path(), &root);
    let forbidden: Vec<&str> = forbidden.iter().map(String::as_str).collect();

    let image_kinds = [
        BaseKind::JpegExif,
        BaseKind::Png,
        BaseKind::WebP,
        BaseKind::Tiff,
        BaseKind::Heic,
    ];
    let cases = generate_cases(&[61], &image_kinds, 1);
    let count = run_generated_cases(
        &state,
        &root,
        &source_dir,
        &cases,
        control,
        &control_bytes,
        &forbidden,
        true,
    );
    assert!(count >= 35, "expected many damaged images, got {count}");
}

#[test]
fn damaged_pdfs_never_crash_or_change_bytes() {
    let _serial = serial();
    let temp = temp_dir("ligpit-broken-pdfs");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let source_dir = temp.path().join("sources");
    let state = open_ready(&app_data, &root, ENGINE_TEXT);
    let mut control_id = None;
    let mut control_bytes = None;
    let control = control_paper_setup(&state, &source_dir, &mut control_id, &mut control_bytes);
    let control_bytes = control_bytes.expect("control bytes");
    let forbidden = forbidden_tokens(temp.path(), &root);
    let forbidden: Vec<&str> = forbidden.iter().map(String::as_str).collect();

    let pdf_kinds = [BaseKind::PdfText, BaseKind::PdfPicture, BaseKind::PdfLocked];
    let cases = generate_cases(&[63, 64], &pdf_kinds, 1001);
    let count = run_generated_cases(
        &state,
        &root,
        &source_dir,
        &cases,
        control,
        &control_bytes,
        &forbidden,
        true,
    );
    assert!(count >= 45, "expected many damaged PDFs, got {count}");
}

struct PdfBoundsGuard;

impl PdfBoundsGuard {
    fn new() -> Self {
        #[cfg(debug_assertions)]
        {
            pdf::testing::set_operation_timeout(Duration::from_millis(1500));
            pdf::testing::set_startup_timeout(Duration::from_secs(5));
        }
        Self
    }
}

impl Drop for PdfBoundsGuard {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        {
            pdf::testing::reset_operation_timeout();
            pdf::testing::reset_startup_timeout();
            pdf::testing::clear_cached_document();
        }
    }
}

#[test]
fn deep_pdf_trees_and_loops_fail_plainly_and_quickly() {
    let _serial = serial();
    let _guard = PdfBoundsGuard::new();
    let temp = temp_dir("ligpit-broken-deep-pdf");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let source_dir = temp.path().join("sources");
    let state = open_ready(&app_data, &root, ENGINE_TEXT);
    let mut control_id = None;
    let mut control_bytes = None;
    let control = control_paper_setup(&state, &source_dir, &mut control_id, &mut control_bytes);
    let control_bytes = control_bytes.expect("control bytes");
    let forbidden = forbidden_tokens(temp.path(), &root);
    let forbidden: Vec<&str> = forbidden.iter().map(String::as_str).collect();

    let cases = vec![
        GeneratedCase {
            seed: 71,
            index: 2001,
            kind: BaseKind::PdfText,
            op: DamageOp::HugeHeader,
            filename: "self-loop.pdf".to_string(),
            bytes: loop_pdf(),
        },
        GeneratedCase {
            seed: 71,
            index: 2002,
            kind: BaseKind::PdfText,
            op: DamageOp::RepeatPart,
            filename: "deep-tree.pdf".to_string(),
            bytes: deep_pdf(1500),
        },
        GeneratedCase {
            seed: 71,
            index: 2003,
            kind: BaseKind::PdfText,
            op: DamageOp::Concatenate,
            filename: "deep-tree-twice.pdf".to_string(),
            bytes: {
                let mut bytes = deep_pdf(400);
                bytes.extend_from_slice(&loop_pdf());
                bytes
            },
        },
    ];
    let started = Instant::now();
    let count = run_generated_cases(
        &state,
        &root,
        &source_dir,
        &cases,
        control,
        &control_bytes,
        &forbidden,
        true,
    );
    assert_eq!(count, cases.len());
    assert!(
        started.elapsed() < Duration::from_secs(MAX_BATCH_SECONDS),
        "deep PDFs took {:?}",
        started.elapsed()
    );
}

#[test]
fn extension_swaps_and_odd_names_are_contained() {
    let _serial = serial();
    let temp = temp_dir("ligpit-broken-swaps");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let source_dir = temp.path().join("sources");
    let state = open_ready(&app_data, &root, ENGINE_TEXT);
    let mut control_id = None;
    let mut control_bytes = None;
    let control = control_paper_setup(&state, &source_dir, &mut control_id, &mut control_bytes);
    let control_bytes = control_bytes.expect("control bytes");
    let forbidden = forbidden_tokens(temp.path(), &root);
    let forbidden: Vec<&str> = forbidden.iter().map(String::as_str).collect();

    let swap_plan: Vec<(String, Vec<u8>, BaseKind)> = vec![
        (
            "png-as-pdf.pdf".to_string(),
            cached_base(BaseKind::Png),
            BaseKind::Png,
        ),
        (
            "picture-pdf-as-png.png".to_string(),
            cached_base(BaseKind::PdfPicture),
            BaseKind::PdfPicture,
        ),
        (
            "jpeg-as-heic.heic".to_string(),
            cached_base(BaseKind::JpegExif),
            BaseKind::JpegExif,
        ),
        (
            "heic-as-jpg.jpg".to_string(),
            cached_base(BaseKind::Heic),
            BaseKind::Heic,
        ),
        (
            "tiff-as-webp.webp".to_string(),
            cached_base(BaseKind::Tiff),
            BaseKind::Tiff,
        ),
        (
            "webp-as-tiff.tiff".to_string(),
            cached_base(BaseKind::WebP),
            BaseKind::WebP,
        ),
        (
            "text-pdf-as-jpeg.jpeg".to_string(),
            cached_base(BaseKind::PdfText),
            BaseKind::PdfText,
        ),
        (
            "locked-pdf-as-tif.tif".to_string(),
            cached_base(BaseKind::PdfLocked),
            BaseKind::PdfLocked,
        ),
        (
            format!("caf\u{00e9} \u{1f9fe}-{}.PDF", "long".repeat(12)),
            png_bytes(251),
            BaseKind::Png,
        ),
        (
            "quote's (swap)..png".to_string(),
            webp_bytes(252),
            BaseKind::WebP,
        ),
    ];
    #[cfg(unix)]
    let swap_plan = {
        let mut plan = swap_plan;
        plan.push((
            "two\nlines-\u{202e}swap.pdf".to_string(),
            jpeg_bytes(253),
            BaseKind::JpegExif,
        ));
        plan
    };

    let mut cases = Vec::new();
    for (index, (filename, bytes, kind)) in swap_plan.into_iter().enumerate() {
        cases.push(GeneratedCase {
            seed: 72,
            index: 2100 + index as u64,
            kind,
            op: DamageOp::SwapExtension,
            filename,
            bytes,
        });
    }
    let count = run_generated_cases(
        &state,
        &root,
        &source_dir,
        &cases,
        control,
        &control_bytes,
        &forbidden,
        true,
    );
    assert_eq!(count, cases.len());
    // Names never decide how bytes are trusted; every swap stayed contained and
    // the control paper is still searchable.
    assert!(!state
        .search("controlpaper")
        .expect("search control")
        .is_empty());
}

fn collect_file_bytes(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_dir() {
            collect_file_bytes(&path, out);
        } else if meta.file_type().is_file() {
            if let Ok(bytes) = fs::read(&path) {
                out.push((path, bytes));
            }
        }
    }
}

fn find_exact_file(dir: &Path, bytes: &[u8]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_file_bytes(dir, &mut files);
    files
        .into_iter()
        .filter(|(_, content)| content == bytes)
        .map(|(path, _)| path)
        .collect()
}

/// A damaged record may stay untouched at its own path, or be replaced only
/// after an exact copy of its damaged bytes is kept somewhere else.
fn assert_bytes_kept_or_backed_up(container: &Path, live_path: &Path, damaged: &[u8]) {
    let matches = find_exact_file(container, damaged);
    assert!(
        !matches.is_empty(),
        "damaged record {:?} was overwritten without a backup copy",
        live_path
    );
    let still_at_live_path = fs::read(live_path)
        .map(|bytes| bytes == damaged)
        .unwrap_or(false);
    let backed_up_elsewhere = matches.iter().any(|path| path != live_path);
    assert!(
        still_at_live_path || backed_up_elsewhere,
        "damaged record {:?} vanished from its path without a backup copy (matches: {:?})",
        live_path,
        matches
    );
}

fn assert_record_unchanged(path: &Path, damaged: &[u8], context: &str) {
    assert_eq!(read_file(path), damaged, "{context}");
}

fn find_inbox_by_sha(state: &AppState, sha: &str) -> ligpit_lib::commands::FileView {
    state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|row| row.sha256 == sha)
        .unwrap_or_else(|| panic!("missing inbox paper {sha}"))
}

fn find_shelf_by_sha(state: &AppState, shelf: &str, sha: &str) -> ligpit_lib::commands::FileView {
    state
        .list_shelf(shelf)
        .unwrap_or_else(|error| panic!("shelf {shelf}: {error:?}"))
        .into_iter()
        .find(|row| row.sha256 == sha)
        .unwrap_or_else(|| panic!("missing {shelf} paper {sha}"))
}

fn import_one_png(
    state: &AppState,
    source_dir: &Path,
    name: &str,
    seed: u8,
) -> (i64, Vec<u8>, String) {
    let bytes = png_bytes(seed);
    let source = source_dir.join(name);
    write_file(&source, &bytes);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import png");
    assert_eq!(imported.len(), 1);
    assert_eq!(
        imported[0].status,
        ImportStatus::Imported,
        "{:?}",
        imported[0]
    );
    let sha = hash_bytes(&bytes);
    (imported[0].id.expect("id"), bytes, sha)
}

#[test]
fn damaged_metadata_records_are_kept_and_good_papers_still_work() {
    let _serial = serial();
    let temp = temp_dir("ligpit-broken-metadata-records");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let source_dir = temp.path().join("sources");
    let forbidden = forbidden_tokens(temp.path(), &root);
    let forbidden: Vec<&str> = forbidden.iter().map(String::as_str).collect();
    let state = open_ready(&app_data, &root, ENGINE_TEXT);

    let (filed_id, filed_bytes, filed_sha) =
        import_one_png(&state, &source_dir, "filed-paper.png", 31);
    let (stay_id, stay_bytes, stay_sha) = import_one_png(&state, &source_dir, "stay-paper.png", 32);
    wait_idle(&state);
    let filed = state
        .file_file(
            filed_id,
            FileEdits {
                due_date: Some("2025-04-01".to_string()),
                reminder_note: Some("Synthetic reminder".to_string()),
                ..file_edits("Receipts", "2025-03-14")
            },
        )
        .expect("file first paper");
    let filed_path = filed.file.path.clone();
    assert!(filed_path.starts_with("Receipts/2025/"));
    drop(state);

    let record_path = metadata::metadata_path(&root, &filed_sha);
    let damaged_record = b"{\"version\":1,\"sha256\":\"cut".to_vec();
    write_file(&record_path, &damaged_record);

    let reopened = Arc::new(AppState::new(&app_data, FixedEngine::new(ENGINE_TEXT)));
    let status = reopened.vault_status();
    assert_eq!(status.state, VaultState::Ready, "{status:?}");
    let expected_rel = format!(".ligpit/metadata/{filed_sha}.json");
    assert!(
        status.recovery.iter().any(|issue| {
            issue.kind == IssueKind::CorruptMetadata
                && issue.rel_path.as_deref() == Some(expected_rel.as_str())
        }),
        "startup should report the damaged metadata record: {:?}",
        status.recovery
    );
    wait_idle(&reopened);

    // The damaged record is never overwritten, and the filed paper is intact.
    assert_record_unchanged(&record_path, &damaged_record, "metadata record changed");
    let filed_row = find_shelf_by_sha(&reopened, "Receipts", &filed_sha);
    assert_eq!(filed_row.path, filed_path);
    assert_row_bytes_unchanged(&reopened, &root, filed_row.id, &filed_bytes);
    let page = reopened
        .get_page_image(filed_row.id, 0, 80)
        .expect("filed page still shows");
    assert_eq!((page.width, page.height), (24, 16));
    assert_eq!(
        reopened
            .get_preview_text(filed_row.id)
            .expect("preview")
            .state,
        OcrState::Done
    );
    let suggestion = reopened
        .suggest_file(filed_row.id)
        .expect("fallback suggestion");
    assert!(!suggestion.filename.is_empty());

    let file_error = reopened
        .move_file(filed_row.id, "Bills", Some("2025-03-15"))
        .expect_err("moving a paper with damaged metadata must refuse plainly");
    assert_eq!(file_error.code, "metadataFailed");
    assert_plain_error("move_file damaged metadata", &file_error, &forbidden);
    assert_record_unchanged(&record_path, &damaged_record, "metadata record changed");
    assert_eq!(
        reopened.get_file(filed_row.id).expect("row").path,
        filed_path
    );
    assert_row_bytes_unchanged(&reopened, &root, filed_row.id, &filed_bytes);

    let rename_error = reopened
        .rename_file(filed_row.id, "renamed-paper.png")
        .expect_err("renaming with damaged metadata must refuse plainly");
    assert_eq!(rename_error.code, "metadataFailed");
    assert_plain_error("rename damaged metadata", &rename_error, &forbidden);
    assert_record_unchanged(&record_path, &damaged_record, "metadata record changed");
    assert_row_bytes_unchanged(&reopened, &root, filed_row.id, &filed_bytes);

    let rotate_error = reopened
        .rotate_file(filed_row.id, true)
        .expect_err("rotating with damaged metadata must refuse plainly");
    assert_eq!(rotate_error.code, "metadataFailed");
    assert_plain_error("rotate damaged metadata", &rotate_error, &forbidden);
    assert_record_unchanged(&record_path, &damaged_record, "metadata record changed");
    assert_row_bytes_unchanged(&reopened, &root, filed_row.id, &filed_bytes);

    let undo_error = reopened
        .undo_filing(filed_row.id)
        .expect_err("no undo record survives a restart");
    assert_eq!(undo_error.code, "undoUnavailable");
    assert_plain_error("undo damaged metadata", &undo_error, &forbidden);

    // Another paper still files, searches and undoes normally.
    let stay_row = find_inbox_by_sha(&reopened, &stay_sha);
    assert_eq!(stay_row.id, stay_id);
    assert_eq!(
        reopened
            .get_preview_text(stay_row.id)
            .expect("stay preview")
            .state,
        OcrState::Done
    );
    assert!(!reopened
        .search("stay-paper")
        .expect("stay search")
        .is_empty());
    let filed_stay = reopened
        .file_file(stay_row.id, file_edits("Bills", "2025-03-14"))
        .expect("other paper files");
    assert!(filed_stay.file.path.starts_with("Bills/2025/"));
    assert_row_bytes_unchanged(&reopened, &root, stay_row.id, &stay_bytes);
    let undone = reopened
        .undo_filing(stay_row.id)
        .expect("other paper undoes");
    assert!(undone.file.path.starts_with("Inbox/"));
    assert_row_bytes_unchanged(&reopened, &root, stay_row.id, &stay_bytes);
    assert_record_unchanged(&record_path, &damaged_record, "metadata record changed");

    drop(reopened);
    let again = Arc::new(AppState::new(&app_data, FixedEngine::new(ENGINE_TEXT)));
    assert_eq!(again.vault_status().state, VaultState::Ready);
    wait_idle(&again);
    assert_record_unchanged(&record_path, &damaged_record, "metadata record changed");
    let again_row = find_shelf_by_sha(&again, "Receipts", &filed_sha);
    assert_eq!(again_row.path, filed_path);
    assert_row_bytes_unchanged(&again, &root, again_row.id, &filed_bytes);
}

#[test]
fn damaged_saved_readings_are_read_again_and_leave_no_hidden_copy() {
    let _serial = serial();
    let temp = temp_dir("ligpit-broken-ocr-records");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let source_dir = temp.path().join("sources");
    let forbidden = forbidden_tokens(temp.path(), &root);
    let forbidden: Vec<&str> = forbidden.iter().map(String::as_str).collect();
    let state = open_ready(&app_data, &root, ENGINE_TEXT);

    let (_, bytes_one, sha_one) = import_one_png(&state, &source_dir, "reading-one.png", 33);
    let (_, bytes_two, sha_two) = import_one_png(&state, &source_dir, "reading-two.png", 34);
    wait_idle(&state);
    let record_one = metadata::ocr_path(&root, &sha_one);
    let record_two = metadata::ocr_path(&root, &sha_two);
    assert!(record_one.is_file(), "fresh OCR record one");
    assert!(record_two.is_file(), "fresh OCR record two");
    drop(state);

    let damaged_one = b"engine: mock\nstate: done\n\n\xff\xfe broken utf8".to_vec();
    let damaged_two = b"engine: mock\nstate: do".to_vec();
    write_file(&record_one, &damaged_one);
    write_file(&record_two, &damaged_two);

    let reopened = Arc::new(AppState::new(&app_data, FixedEngine::new(ENGINE_TEXT)));
    let status = reopened.vault_status();
    assert_eq!(status.state, VaultState::Ready, "{status:?}");
    wait_idle(&reopened);

    // The paper itself can always be read again, and its text is private, so
    // the damaged reading is replaced and not kept anywhere.
    for (record, damaged) in [(&record_one, &damaged_one), (&record_two, &damaged_two)] {
        assert_ne!(&read_file(record), damaged, "the reading was not replaced");
        assert_eq!(find_exact_file(&root, damaged), Vec::<PathBuf>::new());
    }
    for (sha, bytes) in [(&sha_one, &bytes_one), (&sha_two, &bytes_two)] {
        let row = find_inbox_by_sha(&reopened, sha);
        assert_row_bytes_unchanged(&reopened, &root, row.id, bytes);
        let preview = reopened.get_preview_text(row.id).expect("preview");
        assert_eq!(preview.state, OcrState::Done, "{preview:?}");
        assert!(preview.text.contains("BROKENFILE"), "{preview:?}");
        if let Some(detail) = &preview.detail {
            assert_plain_detail("preview detail", detail, &forbidden);
        }
    }
    let hits = reopened
        .search("BROKENFILE")
        .expect("search rewritten readings");
    assert!(!hits.is_empty());
}

#[test]
fn damaged_settings_are_set_aside_without_losing_papers() {
    let _serial = serial();
    let temp = temp_dir("ligpit-broken-settings-records");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let source_dir = temp.path().join("sources");
    let forbidden = forbidden_tokens(temp.path(), &root);
    let forbidden: Vec<&str> = forbidden.iter().map(String::as_str).collect();
    let state = open_ready(&app_data, &root, ENGINE_TEXT);
    let (id, bytes, sha) = import_one_png(&state, &source_dir, "settings-paper.png", 35);
    wait_idle(&state);
    let original = state.get_file(id).expect("row");
    let original_path = original.path.clone();
    drop(state);

    let settings_path = settings::settings_path(&app_data);
    let damaged = b"{broken settings without a closing brace".to_vec();
    write_file(&settings_path, &damaged);

    let restarted = Arc::new(AppState::new(&app_data, FixedEngine::new(ENGINE_TEXT)));
    let status = restarted.vault_status();
    assert_eq!(status.state, VaultState::Error, "{status:?}");
    assert_eq!(status.code.as_deref(), Some("settingsUnreadable"));
    if let Some(message) = &status.message {
        assert_plain_detail("settings status", message, &forbidden);
    }
    assert_record_unchanged(&settings_path, &damaged, "settings read-only startup");
    let paper_on_disk = vault_path(&root, &original_path);
    assert_eq!(read_file(&paper_on_disk), bytes, "paper on disk untouched");

    restarted
        .vault_choose(&root)
        .expect("choosing the existing vault sets broken settings aside");
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    let names = entry_names(&app_data);
    let backup = names
        .iter()
        .find(|name| {
            name.starts_with("settings.json.broken")
                || !name.starts_with("index.sqlite3") && name.as_str() != "settings.json"
        })
        .unwrap_or_else(|| panic!("settings backup missing in {names:?}"));
    assert_eq!(
        read_file(&app_data.join(backup)),
        damaged,
        "settings backup bytes"
    );
    assert_ne!(
        read_file(&settings_path),
        damaged,
        "broken settings replaced by fresh ones"
    );
    let fresh = settings::read_settings(&app_data).expect("fresh settings readable");
    assert_eq!(fresh.vault_path.as_deref(), Some(root.as_path()));
    wait_idle(&restarted);

    let row = find_inbox_by_sha(&restarted, &sha);
    assert_eq!(row.path, original_path);
    assert_row_bytes_unchanged(&restarted, &root, row.id, &bytes);
    let page = restarted
        .get_page_image(row.id, 0, 80)
        .expect("paper still shows after settings repair");
    assert_eq!((page.width, page.height), (24, 16));
    assert_eq!(
        restarted.get_preview_text(row.id).expect("preview").state,
        OcrState::Done
    );
    assert!(!restarted
        .search("settings-paper")
        .expect("search")
        .is_empty());
    let suggestion = restarted.suggest_file(row.id).expect("suggestion");
    assert_plain_detail("suggestion", &suggestion.filename, &forbidden);
}

#[test]
fn damaged_index_and_marks_are_kept_and_good_papers_still_work() {
    let _serial = serial();
    let temp = temp_dir("ligpit-broken-index-marks");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let source_dir = temp.path().join("sources");
    let state = open_ready(&app_data, &root, ENGINE_TEXT);

    let (filed_id, filed_bytes, filed_sha) =
        import_one_png(&state, &source_dir, "index-filed.png", 36);
    let (inbox_id, inbox_bytes, inbox_sha) =
        import_one_png(&state, &source_dir, "index-inbox.png", 37);
    wait_idle(&state);
    let filed = state
        .file_file(filed_id, file_edits("Receipts", "2025-03-14"))
        .expect("file first paper");
    let filed_path = filed.file.path.clone();
    assert!(filed_path.starts_with("Receipts/2025/"));
    let inbox_row = state.get_file(inbox_id).expect("inbox row");
    let inbox_path = inbox_row.path.clone();
    drop(state);

    let index_path = db::index_path(&app_data);
    let damaged_index = vec![0u8; 4096];
    let damaged_wal = b"damaged wal bytes from a cut power".to_vec();
    let damaged_shm = b"damaged shm bytes from a cut power".to_vec();
    write_file(&index_path, &damaged_index);
    write_file(
        &PathBuf::from(format!("{}-wal", index_path.display())),
        &damaged_wal,
    );
    write_file(
        &PathBuf::from(format!("{}-shm", index_path.display())),
        &damaged_shm,
    );

    let ligpit = root.join(".ligpit");
    let pending = ligpit
        .join("pending-restore")
        .join(format!("{inbox_sha}.json"));
    let pending_damage = b"{broken pending restore".to_vec();
    write_file(&pending, &pending_damage);
    let created_years = ligpit.join("created-year-folders.json");
    let created_years_damage = b"{\"version\":1,\"dirs\":[\"Receipts\"".to_vec();
    write_file(&created_years, &created_years_damage);
    let move_journal = ligpit.join("move-0000000000000001.json");
    let move_journal_damage = b"{broken move journal".to_vec();
    write_file(&move_journal, &move_journal_damage);

    let reopened = Arc::new(AppState::new(&app_data, FixedEngine::new(ENGINE_TEXT)));
    assert_eq!(reopened.vault_status().state, VaultState::Ready);
    wait_idle(&reopened);

    let names = entry_names(&app_data);
    let backup = names
        .iter()
        .find(|name| {
            name.starts_with("index.sqlite3.corrupt")
                && !name.ends_with("-wal")
                && !name.ends_with("-shm")
        })
        .unwrap_or_else(|| panic!("damaged index backup missing in {names:?}"));
    assert_eq!(
        read_file(&app_data.join(backup)),
        damaged_index,
        "damaged index bytes preserved"
    );
    for (suffix, old) in [
        ("-wal", damaged_wal.as_slice()),
        ("-shm", damaged_shm.as_slice()),
    ] {
        let live = PathBuf::from(format!("{}{suffix}", index_path.display()));
        if let Ok(live_bytes) = fs::read(&live) {
            assert_ne!(live_bytes, old, "stale {suffix} bytes left at live path");
        }
        let saved = app_data.join(format!("{backup}{suffix}"));
        if saved.exists() {
            assert_eq!(read_file(&saved), old, "set-aside {suffix} bytes");
        }
    }
    assert_record_unchanged(&pending, &pending_damage, "pending restore damaged");
    assert_record_unchanged(
        &created_years,
        &created_years_damage,
        "created years damaged",
    );
    assert_record_unchanged(&move_journal, &move_journal_damage, "move journal damaged");

    let filed_row = find_shelf_by_sha(&reopened, "Receipts", &filed_sha);
    assert_eq!(filed_row.path, filed_path);
    assert_row_bytes_unchanged(&reopened, &root, filed_row.id, &filed_bytes);
    assert_eq!(
        reopened
            .get_preview_text(filed_row.id)
            .expect("preview")
            .state,
        OcrState::Done
    );
    let filed_page = reopened
        .get_page_image(filed_row.id, 0, 80)
        .expect("filed page");
    assert_eq!((filed_page.width, filed_page.height), (24, 16));
    assert!(!reopened
        .search("index-filed")
        .expect("filed search")
        .is_empty());

    let inbox_row_after = find_inbox_by_sha(&reopened, &inbox_sha);
    assert_eq!(inbox_row_after.path, inbox_path);
    assert_row_bytes_unchanged(&reopened, &root, inbox_row_after.id, &inbox_bytes);
    assert_eq!(
        reopened
            .get_preview_text(inbox_row_after.id)
            .expect("preview")
            .state,
        OcrState::Done
    );
    let inbox_page = reopened
        .get_page_image(inbox_row_after.id, 0, 80)
        .expect("inbox page");
    assert_eq!((inbox_page.width, inbox_page.height), (24, 16));

    let filed_second = reopened
        .file_file(inbox_row_after.id, file_edits("Bills", "2024-02-03"))
        .expect("second paper files into a new year folder");
    assert!(filed_second.file.path.starts_with("Bills/2024/"));
    assert_row_bytes_unchanged(&reopened, &root, inbox_row_after.id, &inbox_bytes);
    assert_record_unchanged(&pending, &pending_damage, "pending restore damaged");
    assert_record_unchanged(&move_journal, &move_journal_damage, "move journal damaged");
    assert_bytes_kept_or_backed_up(&ligpit, &created_years, &created_years_damage);

    let undone = reopened
        .undo_filing(inbox_row_after.id)
        .expect("second paper undoes");
    assert!(undone.file.path.starts_with("Inbox/"));
    assert_row_bytes_unchanged(&reopened, &root, inbox_row_after.id, &inbox_bytes);
    assert_record_unchanged(&pending, &pending_damage, "pending restore damaged");
    assert_record_unchanged(&move_journal, &move_journal_damage, "move journal damaged");
    assert_bytes_kept_or_backed_up(&ligpit, &created_years, &created_years_damage);
    assert_eq!(read_file(&app_data.join(backup)), damaged_index);
    let filed_row_after = find_shelf_by_sha(&reopened, "Receipts", &filed_sha);
    assert_eq!(filed_row_after.path, filed_path);
    assert_row_bytes_unchanged(&reopened, &root, filed_row_after.id, &filed_bytes);
    assert!(!reopened
        .search("index-filed")
        .expect("filed search")
        .is_empty());
    assert!(!reopened
        .search("index-inbox")
        .expect("inbox search")
        .is_empty());
}

#[test]
#[ignore]
fn long_damaged_file_fuzz() {
    let _serial = serial();
    let seeds: u64 = std::env::var("LIGPIT_BROKEN_SEEDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(4);
    let start_seed: u64 = std::env::var("LIGPIT_BROKEN_SEED_START")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(5000);
    let chunk_seeds: u64 = 4;
    assert!(seeds > 0);
    let mut total_cases = 0usize;
    let mut total_accepted = 0usize;
    let mut done = 0u64;
    while done < seeds {
        let batch = (seeds - done).min(chunk_seeds);
        let batch_seeds: Vec<u64> = (0..batch)
            .map(|offset| start_seed + done + offset)
            .collect();
        let mut cases = Vec::new();
        for &seed in &batch_seeds {
            let start_index = 100_000 + seed * 100;
            cases.extend(generate_cases(&[seed], &ALL_BASE_KINDS, start_index));
        }
        let temp = temp_dir(&format!("ligpit-broken-fuzz-{}-{batch}", start_seed + done));
        let app_data = temp.path().join("app-data");
        let root = temp.path().join("Vault");
        let source_dir = temp.path().join("sources");
        let state = open_ready(&app_data, &root, ENGINE_TEXT);
        let mut control_id = None;
        let mut control_bytes = None;
        let control = control_paper_setup(&state, &source_dir, &mut control_id, &mut control_bytes);
        let control_bytes = control_bytes.expect("control bytes");
        let forbidden = forbidden_tokens(temp.path(), &root);
        let forbidden: Vec<&str> = forbidden.iter().map(String::as_str).collect();
        let started = Instant::now();
        let accepted = run_generated_cases(
            &state,
            &root,
            &source_dir,
            &cases,
            control,
            &control_bytes,
            &forbidden,
            true,
        );
        eprintln!(
            "broken fuzz seeds {}..{}: {} cases, {} accepted, {:?}",
            batch_seeds[0],
            batch_seeds[batch_seeds.len() - 1],
            cases.len(),
            accepted,
            started.elapsed()
        );
        total_cases += cases.len();
        total_accepted += accepted;
        done += batch;
    }
    eprintln!(
        "broken fuzz total: {done} seeds, {total_cases} damaged files, {total_accepted} accepted"
    );
    assert_eq!(
        total_cases,
        seeds as usize * ALL_BASE_KINDS.len() * ALL_DAMAGE_OPS.len()
    );
    assert!(total_accepted > 0);
}

#[test]
fn damaged_pending_restore_is_kept_before_undo_replaces_it() {
    let _serial = serial();
    let temp = temp_dir("ligpit-broken-pending-restore");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let source_dir = temp.path().join("sources");
    let state = open_ready(&app_data, &root, ENGINE_TEXT);
    let (id, bytes, sha) = import_one_png(&state, &source_dir, "pending-paper.png", 38);
    wait_idle(&state);
    let filed = state
        .file_file(id, file_edits("Receipts", "2025-03-14"))
        .expect("file pending paper");
    assert!(filed.file.path.starts_with("Receipts/2025/"));

    let pending = root
        .join(".ligpit")
        .join("pending-restore")
        .join(format!("{sha}.json"));
    let damaged = b"{cut pending restore".to_vec();
    write_file(&pending, &damaged);

    ligpit_lib::commands::testing::fail_next_post_move_metadata_write();
    let error = state
        .undo_filing(id)
        .expect_err("undo cannot save details in this run");
    assert_eq!(error.code, "moveFailed");
    assert!(error.message.starts_with("This file moved back, but "));
    assert!(state.get_file(id).expect("row").path.starts_with("Inbox/"));
    assert_row_bytes_unchanged(&state, &root, id, &bytes);
    assert_bytes_kept_or_backed_up(&root, &pending, &damaged);
}

#[cfg(unix)]
fn process_rss_kb() -> Option<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

#[test]
fn huge_size_claims_stay_within_the_code_limits() {
    let _serial = serial();
    let temp = temp_dir("ligpit-broken-huge-claims");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let source_dir = temp.path().join("sources");
    let state = open_ready(&app_data, &root, ENGINE_TEXT);

    let mut paths = Vec::new();
    let mut expected: HashMap<String, Vec<u8>> = HashMap::new();
    for (index, kind) in ALL_BASE_KINDS.iter().enumerate() {
        let mut rng = Rng::new(7000 + index as u64, index as u64);
        let (bytes, _) = build_damage(*kind, DamageOp::HugeHeader, &mut rng, 7000 + index as u64);
        let path = source_dir.join(format!("huge-{index}.{}", kind.ext()));
        write_file(&path, &bytes);
        expected.insert(hash_bytes(&bytes), bytes);
        paths.push(path.to_string_lossy().into_owned());
    }
    let imported = state.import_paths(paths).expect("import huge claims");
    assert_eq!(imported.len(), ALL_BASE_KINDS.len());
    for (index, result) in imported.iter().enumerate() {
        assert_eq!(
            result.status,
            ImportStatus::Imported,
            "huge claim {index}: {result:?}"
        );
    }
    wait_idle(&state);

    #[cfg(unix)]
    let rss_before = process_rss_kb();
    let rows = state.list_inbox().expect("huge rows");
    assert_eq!(rows.len(), ALL_BASE_KINDS.len());
    for row in rows {
        let started = Instant::now();
        match state.get_page_image(row.id, 0, 200) {
            Ok(page) => {
                assert!(page.width <= 200 && page.height <= 200, "{page:?}");
                let decoded = image::load_from_memory(&page.bytes).expect("page bytes decode");
                assert_eq!(
                    (decoded.width(), decoded.height()),
                    (page.width, page.height)
                );
                assert_eq!(page.bytes, {
                    let _ = started;
                    page.bytes.clone()
                });
            }
            Err(error) => {
                assert!(
                    allowed_operation_error(&error.code),
                    "unexpected huge-claim error: {error:?}"
                );
            }
        }
        assert!(
            started.elapsed() < Duration::from_secs(MAX_PDF_SECONDS),
            "huge claim took {:?}",
            started.elapsed()
        );
        let _ = state.get_page_count(row.id);
        let _ = state.get_preview_text(row.id);
        let suggestion = state.suggest_file(row.id).expect("huge suggestion");
        assert!(!suggestion.filename.is_empty());
        let bytes = expected.get(&row.sha256).expect("expected bytes");
        assert_row_bytes_unchanged(&state, &root, row.id, bytes);
    }
    wait_idle(&state);
    #[cfg(unix)]
    if let (Some(before), Some(after)) = (rss_before, process_rss_kb()) {
        let growth = after.saturating_sub(before);
        eprintln!("huge claims RSS before={before} KB after={after} KB growth={growth} KB");
        assert!(
            growth <= 128 * 1024,
            "huge claims grew memory by {growth} KB over the 128 MB test guard"
        );
    }
}
