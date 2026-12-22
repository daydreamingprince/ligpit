mod common;

use common::best_duration;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("src-tauri should have a parent")
        .to_path_buf()
}

fn script_path() -> PathBuf {
    repo_root().join("scripts").join("fetch-pdfium.mjs")
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn create_tgz(path: &Path, entries: &[(&str, &str)]) {
    let entries: Vec<_> = entries
        .iter()
        .map(|(name, data)| json!({ "name": name, "data": data }))
        .collect();
    let script = r#"
const fs = require('fs');
const zlib = require('zlib');
const out = process.argv[1];
const entries = JSON.parse(process.argv[2]);

function header(name, size) {
  const b = Buffer.alloc(512);
  b.write(name, 0, 100, 'utf8');
  b.write('0000644\0', 100, 8, 'ascii');
  b.write('0000000\0', 108, 8, 'ascii');
  b.write('0000000\0', 116, 8, 'ascii');
  b.write(size.toString(8).padStart(11, '0') + '\0', 124, 12, 'ascii');
  b.write('00000000000\0', 136, 12, 'ascii');
  b.fill(32, 148, 156);
  b[156] = 48;
  b.write('ustar\0', 257, 6, 'ascii');
  b.write('00', 263, 2, 'ascii');
  let sum = 0;
  for (const byte of b) sum += byte;
  b.write(sum.toString(8).padStart(6, '0') + '\0 ', 148, 8, 'ascii');
  return b;
}

const chunks = [];
for (const entry of entries) {
  const data = Buffer.from(entry.data, 'utf8');
  chunks.push(header(entry.name, data.length));
  chunks.push(data);
  const padding = (512 - (data.length % 512)) % 512;
  if (padding > 0) chunks.push(Buffer.alloc(padding));
}
chunks.push(Buffer.alloc(1024));
fs.writeFileSync(out, zlib.gzipSync(Buffer.concat(chunks)));
"#;
    let output = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(path)
        .arg(serde_json::Value::Array(entries).to_string())
        .output()
        .expect("node should run");
    assert!(
        output.status.success(),
        "failed to create test archive: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write_manifest(dir: &Path, targets: serde_json::Value) -> PathBuf {
    let manifest = dir.join("pdfium-checksums.json");
    fs::write(
        &manifest,
        json!({
            "release": "chromium/8218",
            "targets": targets,
        })
        .to_string(),
    )
    .expect("manifest should be written");
    manifest
}

fn run_fetch(args: &[&str]) -> Output {
    Command::new("node")
        .arg(script_path())
        .args(args)
        .output()
        .expect("fetch-pdfium.mjs should run")
}

fn target_entry(
    archive: &str,
    url: &str,
    sha256: &str,
    library: &str,
    output: &str,
) -> serde_json::Value {
    json!({
        "archive": archive,
        "url": url,
        "sha256": sha256,
        "library": library,
        "output": output,
    })
}

#[test]
fn checksum_mismatch_fails_before_extraction() {
    let temp = TempDir::new().expect("temp dir");
    let cache_dir = temp.path().join("cache");
    let out_dir = temp.path().join("out");
    fs::create_dir_all(&cache_dir).expect("cache dir");
    let archive = cache_dir.join("pdfium-mac-arm64.tgz");
    fs::write(&archive, b"corrupted archive").expect("cached archive");

    let manifest = write_manifest(
        temp.path(),
        json!({
            "aarch64-apple-darwin": target_entry(
                "pdfium-mac-arm64.tgz",
                "https://127.0.0.1:9/pdfium-mac-arm64.tgz",
                "0000000000000000000000000000000000000000000000000000000000000000",
                "lib/libpdfium.dylib",
                "libpdfium.dylib",
            ),
        }),
    );

    let output = run_fetch(&[
        "--target",
        "aarch64-apple-darwin",
        "--manifest",
        manifest.to_str().unwrap(),
        "--cache-dir",
        cache_dir.to_str().unwrap(),
        "--out-dir",
        out_dir.to_str().unwrap(),
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success(), "mismatch should fail the fetch");
    assert!(
        stderr.contains("checksum mismatch"),
        "expected clear checksum message, got: {stderr}"
    );
    assert!(
        !out_dir.join("libpdfium.dylib").exists(),
        "nothing should be extracted after a checksum mismatch"
    );
    assert_eq!(
        fs::read(&archive).expect("cached archive"),
        b"corrupted archive",
        "failed verification must leave the cached archive untouched"
    );
}

#[test]
fn archive_entries_with_traversal_or_absolute_paths_are_rejected() {
    for (name, entries, expected) in [
        (
            "parent traversal",
            vec![
                ("../escaped.txt", "escaped"),
                ("lib/libpdfium.dylib", "fake dylib"),
            ],
            "unsafe archive entry",
        ),
        (
            "absolute path",
            vec![
                ("/tmp/escaped.txt", "escaped"),
                ("lib/libpdfium.dylib", "fake dylib"),
            ],
            "unsafe archive entry",
        ),
    ] {
        let temp = TempDir::new().expect("temp dir");
        let cache_dir = temp.path().join("cache");
        let out_dir = temp.path().join("out");
        fs::create_dir_all(&cache_dir).expect("cache dir");
        let archive = cache_dir.join("pdfium-mac-arm64.tgz");
        create_tgz(&archive, &entries);
        let bytes = fs::read(&archive).expect("archive");
        let manifest = write_manifest(
            temp.path(),
            json!({
                "aarch64-apple-darwin": target_entry(
                    "pdfium-mac-arm64.tgz",
                    "https://127.0.0.1:9/pdfium-mac-arm64.tgz",
                    &sha256_hex(&bytes),
                    "lib/libpdfium.dylib",
                    "libpdfium.dylib",
                ),
            }),
        );
        let output = run_fetch(&[
            "--target",
            "aarch64-apple-darwin",
            "--manifest",
            manifest.to_str().unwrap(),
            "--cache-dir",
            cache_dir.to_str().unwrap(),
            "--out-dir",
            out_dir.to_str().unwrap(),
        ]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{name} should be rejected");
        assert!(
            stderr.contains(expected),
            "{name}: expected {expected}, got: {stderr}"
        );
        assert!(
            !out_dir.join("libpdfium.dylib").exists(),
            "{name} extracted a library"
        );
        assert!(
            !temp.path().join("escaped.txt").exists(),
            "{name} escaped the temp dir"
        );
        assert!(
            !Path::new("/tmp/escaped.txt").exists(),
            "{name} wrote an absolute path"
        );
    }
}

#[test]
fn verified_cache_allows_offline_build_and_uses_the_build_target_archive() {
    let temp = TempDir::new().expect("temp dir");
    let cache_dir = temp.path().join("cache");
    let out_dir = temp.path().join("out");
    fs::create_dir_all(&cache_dir).expect("cache dir");
    let archive = cache_dir.join("pdfium-win-x64.tgz");
    create_tgz(
        &archive,
        &[
            ("bin/pdfium.dll", "FAKE-WINDOWS-PDFIUM"),
            ("include/fpdfview.h", "header that must not be extracted"),
            ("LICENSE", "license that must not be extracted"),
        ],
    );
    let bytes = fs::read(&archive).expect("archive");
    let manifest = write_manifest(
        temp.path(),
        json!({
            "aarch64-apple-darwin": target_entry(
                "pdfium-mac-arm64.tgz",
                "https://127.0.0.1:9/missing-mac-archive.tgz",
                "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
                "lib/libpdfium.dylib",
                "libpdfium.dylib",
            ),
            "x86_64-pc-windows-msvc": target_entry(
                "pdfium-win-x64.tgz",
                "https://127.0.0.1:9/missing-windows-archive.tgz",
                &sha256_hex(&bytes),
                "bin/pdfium.dll",
                "pdfium.dll",
            ),
        }),
    );

    let output = run_fetch(&[
        "--target",
        "x86_64-pc-windows-msvc",
        "--manifest",
        manifest.to_str().unwrap(),
        "--cache-dir",
        cache_dir.to_str().unwrap(),
        "--out-dir",
        out_dir.to_str().unwrap(),
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "cached fetch should succeed: {stderr}"
    );
    assert_eq!(
        fs::read_to_string(out_dir.join("pdfium.dll")).expect("extracted dll"),
        "FAKE-WINDOWS-PDFIUM"
    );
    assert!(
        !out_dir.join("libpdfium.dylib").exists(),
        "host archive must not be used"
    );
    let extracted: Vec<_> = fs::read_dir(&out_dir)
        .expect("out dir")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(
        extracted.len(),
        1,
        "only the needed library should be extracted"
    );
}

#[test]
fn failed_download_gives_a_clear_message_and_leaves_no_cache() {
    let temp = TempDir::new().expect("temp dir");
    let cache_dir = temp.path().join("cache");
    let out_dir = temp.path().join("out");
    let manifest = write_manifest(
        temp.path(),
        json!({
            "aarch64-apple-darwin": target_entry(
                "pdfium-mac-arm64.tgz",
                "https://127.0.0.1:9/pdfium-mac-arm64.tgz",
                "2252fbdd084c6691da6b53629c2c512fcbe04cd20baae1eae3c4fb573e59f18f",
                "lib/libpdfium.dylib",
                "libpdfium.dylib",
            ),
        }),
    );

    let output = run_fetch(&[
        "--target",
        "aarch64-apple-darwin",
        "--manifest",
        manifest.to_str().unwrap(),
        "--cache-dir",
        cache_dir.to_str().unwrap(),
        "--out-dir",
        out_dir.to_str().unwrap(),
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "unreachable download should fail");
    assert!(
        stderr.contains("Failed to download PDFium archive"),
        "expected clear download failure, got: {stderr}"
    );
    assert!(
        stderr.contains("https://127.0.0.1:9/pdfium-mac-arm64.tgz"),
        "expected failing URL in message, got: {stderr}"
    );
    assert!(
        !cache_dir.join("pdfium-mac-arm64.tgz").exists(),
        "failed download must not leave a cached archive"
    );
    assert!(!out_dir.join("libpdfium.dylib").exists());
}

#[test]
fn production_manifest_pins_the_three_release_archives() {
    let raw = fs::read_to_string(repo_root().join("src-tauri").join("pdfium-checksums.json"))
        .expect("manifest should exist");
    let manifest: serde_json::Value = serde_json::from_str(&raw).expect("valid manifest");
    let expected = [
        (
            "aarch64-apple-darwin",
            "pdfium-mac-arm64.tgz",
            "2252fbdd084c6691da6b53629c2c512fcbe04cd20baae1eae3c4fb573e59f18f",
        ),
        (
            "x86_64-apple-darwin",
            "pdfium-mac-x64.tgz",
            "29112f4f2ea351b8285ca62dacbcbd825f184f914cbe8486b1de4a4c85013082",
        ),
        (
            "x86_64-pc-windows-msvc",
            "pdfium-win-x64.tgz",
            "b2618ee0062c49b784d42457f8ec9a7fa600f2068f3a3da29abed81966eae6ec",
        ),
    ];
    for (target, archive, sha) in expected {
        let entry = manifest
            .pointer(&format!("/targets/{target}"))
            .unwrap_or_else(|| panic!("missing manifest entry for {target}"));
        assert_eq!(entry["archive"], archive);
        assert_eq!(
            entry["url"],
            format!(
                "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium/8218/{archive}"
            )
        );
        assert_eq!(entry["sha256"], sha);
    }
}

use ligpit_lib::pdf::{self, PdfError};
#[cfg(debug_assertions)]
use ligpit_lib::pdf::{PdfDocumentInfo, PdfOpen};
#[cfg(debug_assertions)]
use lopdf::{dictionary, Document, Object, Stream};
#[cfg(debug_assertions)]
use std::sync::Arc;
#[cfg(debug_assertions)]
use std::time::Instant;

#[cfg(debug_assertions)]
fn save_pdf(doc: &mut Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF should save");
    bytes
}

#[cfg(debug_assertions)]
fn set_parent(doc: &mut Document, page_id: lopdf::ObjectId, pages_id: lopdf::ObjectId) {
    doc.get_object_mut(page_id)
        .expect("page object")
        .as_dict_mut()
        .expect("page dict")
        .set("Parent", pages_id);
}

#[cfg(debug_assertions)]
fn pdf_with_box(media_box: [i64; 4], rotation: Option<i64>, content: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
    let mut page = dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(media_box[0]),
            Object::Integer(media_box[1]),
            Object::Integer(media_box[2]),
            Object::Integer(media_box[3]),
        ],
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        },
        "Contents" => content_id,
    };
    if let Some(degrees) = rotation {
        page.set("Rotate", degrees);
    }
    let page_id = doc.add_object(page);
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

#[cfg(debug_assertions)]
fn text_pdf(pages: &[&str], rotation: Option<i64>) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let mut page_ids = Vec::new();
    for text in pages {
        let escaped = text
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        let content = format!("BT /F1 18 Tf 72 720 Td ({escaped}) Tj ET");
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let mut page = dictionary! {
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
        };
        if let Some(degrees) = rotation {
            page.set("Rotate", degrees);
        }
        page_ids.push(doc.add_object(page));
    }
    let kids: Vec<Object> = page_ids.iter().map(|id| Object::Reference(*id)).collect();
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => kids,
        "Count" => page_ids.len() as i64,
    });
    for page_id in page_ids {
        set_parent(&mut doc, page_id, pages_id);
    }
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

#[cfg(debug_assertions)]
fn zero_page_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => Vec::<Object>::new(),
        "Count" => 0,
    });
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

#[cfg(debug_assertions)]
fn image_pdf(width: u32, height: u32) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            if x < width / 2 {
                pixels.extend_from_slice(&[220, 30, 30]);
            } else {
                pixels.extend_from_slice(&[30, 30, 220]);
            }
            let _ = y;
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

#[cfg(debug_assertions)]
#[test]
fn text_layer_pdf_extracts_text_and_page_count() {
    let bytes = text_pdf(&["Ligpit invoice 4242", "Second page 7788"], None);
    assert_eq!(
        pdf::open(&bytes).expect("open returns a normal state"),
        PdfOpen::Ok(PdfDocumentInfo { pages: 2 })
    );
    let extracted = pdf::extract_text(&bytes).expect("text extraction should work");
    assert_eq!(extracted.pages, 2);
    let first = extracted
        .text
        .find("Ligpit invoice 4242")
        .expect("page one text");
    let second = extracted
        .text
        .find("Second page 7788")
        .expect("page two text");
    assert!(first < second, "pages should be extracted in order");
}

#[cfg(debug_assertions)]
#[test]
fn scanned_image_pdf_renders_at_requested_dpi() {
    let bytes = image_pdf(16, 16);
    assert_eq!(
        pdf::open(&bytes).expect("open returns a normal state"),
        PdfOpen::Ok(PdfDocumentInfo { pages: 1 })
    );

    let low = pdf::render_page(&bytes, 0, 72).expect("72 dpi render");
    assert_eq!((low.width(), low.height()), (72, 72));

    let high = pdf::render_page(&bytes, 0, 144).expect("144 dpi render");
    assert_eq!((high.width(), high.height()), (144, 144));
    let pixel = high.to_rgb8().get_pixel(36, 72).0;
    assert!(
        pixel[0] > 150 && pixel[2] < 100,
        "left half should be red: {pixel:?}"
    );
    let right_pixel = high.to_rgb8().get_pixel(108, 72).0;
    assert!(
        right_pixel[2] > 150 && right_pixel[0] < 100,
        "right half should be blue: {right_pixel:?}"
    );

    assert!(
        pdf::render_page(&bytes, 0, 0).is_err(),
        "zero dpi is rejected"
    );
    assert!(
        pdf::render_page(&bytes, 5, 72).is_err(),
        "out of range page is rejected"
    );
}

#[cfg(debug_assertions)]
#[test]
fn corrupt_and_truncated_pdfs_return_invalid() {
    assert_eq!(
        pdf::open(b"not a pdf at all").expect("invalid PDF is a normal state"),
        PdfOpen::Invalid
    );
    assert_eq!(
        pdf::open(b"").expect("empty input is a normal invalid state"),
        PdfOpen::Invalid
    );
    let truncated = &text_pdf(&["Ligpit token"], None)[..12];
    assert_eq!(
        pdf::open(truncated).expect("truncated PDF is a normal invalid state"),
        PdfOpen::Invalid
    );
    assert!(matches!(
        pdf::extract_text(b"not a pdf at all"),
        Err(PdfError::Invalid)
    ));
    assert!(matches!(
        pdf::render_page(b"not a pdf at all", 0, 72),
        Err(PdfError::Invalid)
    ));
}

#[cfg(debug_assertions)]
#[test]
fn locked_pdf_fixture_needs_password_without_panicking() {
    let bytes = include_bytes!("fixtures/locked.pdf");
    assert_eq!(
        pdf::open(bytes).expect("locked PDF is a normal state"),
        PdfOpen::NeedsPassword
    );
    assert!(matches!(
        pdf::extract_text(bytes),
        Err(PdfError::NeedsPassword)
    ));
    assert!(matches!(
        pdf::render_page(bytes, 0, 72),
        Err(PdfError::NeedsPassword)
    ));
}

#[cfg(debug_assertions)]
#[test]
fn zero_page_and_huge_page_and_very_long_files_return_normally() {
    let zero = zero_page_pdf();
    assert_eq!(
        pdf::open(&zero).expect("open returns a normal state"),
        PdfOpen::Ok(PdfDocumentInfo { pages: 0 })
    );
    let zero_text = pdf::extract_text(&zero).expect("zero-page extraction is normal");
    assert_eq!(zero_text.pages, 0);
    assert!(zero_text.text.is_empty());
    assert!(matches!(
        pdf::render_page(&zero, 0, 72),
        Err(PdfError::PageOutOfRange { .. })
    ));

    let huge = pdf_with_box(
        [0, 0, 100_000, 100_000],
        None,
        "q 0.2 0.4 0.8 rg 0 0 500 500 re f Q",
    );
    assert_eq!(
        pdf::open(&huge).expect("open returns a normal state"),
        PdfOpen::Ok(PdfDocumentInfo { pages: 1 })
    );
    let rendered =
        pdf::render_page(&huge, 0, 300).expect("huge pages are scaled down, not rejected");
    assert!(rendered.width() <= pdf::MAX_RENDER_EDGE_PX);
    assert!(rendered.height() <= pdf::MAX_RENDER_EDGE_PX);
    assert!(u64::from(rendered.width()) * u64::from(rendered.height()) <= pdf::MAX_RENDER_PIXELS);
    assert!(rendered.width() > 0 && rendered.height() > 0);

    let absurd = pdf::render_page(&huge, 0, 100_000).expect("absurd dpi is clamped");
    assert!(absurd.width() <= pdf::MAX_RENDER_EDGE_PX);
    assert!(absurd.height() <= pdf::MAX_RENDER_EDGE_PX);

    let small_pages: Vec<String> = (0..200)
        .map(|index| format!("Long document page {index}"))
        .collect();
    let large_pages: Vec<String> = (0..800)
        .map(|index| format!("Long document page {index}"))
        .collect();
    let small_refs: Vec<&str> = small_pages.iter().map(String::as_str).collect();
    let large_refs: Vec<&str> = large_pages.iter().map(String::as_str).collect();
    let small_pdf = text_pdf(&small_refs, None);
    let large_pdf = text_pdf(&large_refs, None);
    let extract = |bytes: &[u8], pages: usize| {
        let started = Instant::now();
        let open = pdf::open(bytes).expect("open returns a normal state");
        let extracted = pdf::extract_text(bytes).expect("long document extraction");
        let elapsed = started.elapsed();
        assert_eq!(open, PdfOpen::Ok(PdfDocumentInfo { pages }));
        assert_eq!(extracted.pages, pages);
        assert!(extracted.text.contains("Long document page 0"));
        assert!(extracted
            .text
            .contains(&format!("Long document page {}", pages - 1)));
        elapsed
    };
    let small = best_duration(5, "PDF text extraction at 200 pages", || {
        extract(&small_pdf, 200)
    });
    let large = best_duration(5, "PDF text extraction at 800 pages", || {
        extract(&large_pdf, 800)
    });
    let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-9);
    eprintln!("PDF text growth: 200 pages {small:?}, 800 pages {large:?} ({ratio:.2}x)");
    assert!(
        ratio < 8.0,
        "PDF text extraction must grow linearly with pages: 200 pages took {small:?}, 800 pages took {large:?} ({ratio:.1}x)"
    );
}

#[cfg(debug_assertions)]
#[test]
fn page_rotation_is_respected() {
    let bytes = pdf_with_box([0, 0, 100, 200], Some(90), "1 0 0 rg 0 100 50 100 re f");
    let rendered = pdf::render_page(&bytes, 0, 72).expect("rotated render");
    assert_eq!(
        (rendered.width(), rendered.height()),
        (200, 100),
        "a 90-degree rotated portrait page renders landscape"
    );
    let rgb = rendered.to_rgb8();
    let top_right = rgb.get_pixel(150, 25).0;
    assert!(
        top_right[0] > 180 && top_right[1] < 80,
        "rotated upper-left quadrant should be red at top right: {top_right:?}"
    );
    let top_left = rgb.get_pixel(50, 25).0;
    assert!(
        top_left[0] > 180 && top_left[1] > 180 && top_left[2] > 180,
        "top left should be white: {top_left:?}"
    );
    let bottom_left = rgb.get_pixel(50, 75).0;
    assert!(
        bottom_left[0] > 180 && bottom_left[1] > 180 && bottom_left[2] > 180,
        "bottom left should be white: {bottom_left:?}"
    );
}

#[cfg(debug_assertions)]
#[test]
fn helper_is_safe_from_multiple_threads() {
    let text = Arc::new(text_pdf(&["Thread safe token 9090"], None));
    let image = Arc::new(image_pdf(8, 8));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let text = Arc::clone(&text);
        let image = Arc::clone(&image);
        handles.push(std::thread::spawn(move || {
            for _ in 0..4 {
                assert_eq!(
                    pdf::open(&text).expect("open returns a normal state"),
                    PdfOpen::Ok(PdfDocumentInfo { pages: 1 })
                );
                let extracted = pdf::extract_text(&text).expect("threaded text extraction");
                assert!(extracted.text.contains("Thread safe token 9090"));
                let rendered = pdf::render_page(&image, 0, 72).expect("threaded render");
                assert_eq!((rendered.width(), rendered.height()), (72, 72));
            }
        }));
    }
    for handle in handles {
        handle.join().expect("worker thread should not panic");
    }
}

#[cfg(debug_assertions)]
#[test]
fn library_path_is_the_build_folder_and_not_a_system_search() {
    let path = pdf::library_path().expect("bundled PDFium path should resolve");
    let expected_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join("pdfium");
    assert!(
        path.starts_with(&expected_root),
        "unexpected PDFium path: {}",
        path.display()
    );
    assert!(
        path.is_file(),
        "PDFium library should exist at {}",
        path.display()
    );
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if cfg!(target_os = "macos") {
        assert_eq!(file_name, "libpdfium.dylib");
    } else if cfg!(target_os = "windows") {
        assert_eq!(file_name, "pdfium.dll");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_debug_bundle_contains_pdfium_at_the_loader_path() {
    let bundle_exe = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("debug")
        .join("bundle")
        .join("macos")
        .join("Ligpit.app")
        .join("Contents")
        .join("MacOS")
        .join("ligpit");
    if !bundle_exe.exists() {
        eprintln!("skipping: macOS debug bundle is not built yet");
        return;
    }
    let expected = bundle_exe
        .parent()
        .unwrap()
        .join("..")
        .join("Resources")
        .join("pdfium")
        .join("libpdfium.dylib");
    let resolved = pdf::library_path_for_executable(&bundle_exe).expect("bundle path resolves");
    assert_eq!(resolved, expected);
    assert!(
        expected.is_file(),
        "PDFium library should be inside Ligpit.app at {}",
        expected.display()
    );
    pdf::preload_library_for_executable(&bundle_exe).expect("PDFium loads from the app bundle");
}

#[cfg(debug_assertions)]
#[test]
fn dev_binary_resolves_its_built_library() {
    let executable_name = if cfg!(target_os = "windows") {
        "ligpit.exe"
    } else {
        "ligpit"
    };
    let dev_exe = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("debug")
        .join(executable_name);
    let resources = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join("pdfium");
    let resolved = pdf::library_path_for_executable(&dev_exe)
        .expect("tauri dev executable should resolve its built library");

    #[cfg(target_os = "macos")]
    {
        assert_eq!(resolved, resources.join("libpdfium.dylib"));
    }
    #[cfg(target_os = "windows")]
    {
        // tauri-build copies bundle resources next to the built executable, so
        // Windows finds target\debug\pdfium\pdfium.dll first; the source
        // build folder is the only other allowed location for a dev binary.
        let copied = dev_exe
            .parent()
            .expect("dev exe parent")
            .join("pdfium")
            .join("pdfium.dll");
        let source = resources.join("pdfium.dll");
        assert!(
            resolved == copied || resolved == source,
            "unexpected PDFium path for dev binary: {}",
            resolved.display()
        );
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        assert_eq!(
            resolved,
            resources.join(pdf::library_path().unwrap().file_name().unwrap())
        );
    }
}

#[test]
fn library_path_outside_the_app_or_build_folder_is_rejected() {
    let temp = TempDir::new().expect("temp dir");
    let unrelated_exe = temp.path().join("Somewhere").join("Ligpit");
    assert!(matches!(
        pdf::library_path_for_executable(&unrelated_exe),
        Err(PdfError::LibraryNotFound(_))
    ));
}

#[test]
fn bundle_resources_ship_pdfium_library_and_complete_licenses() {
    let config: serde_json::Value =
        serde_json::from_str(include_str!("../tauri.conf.json")).expect("valid tauri config");
    let resources = config
        .pointer("/bundle/resources")
        .and_then(serde_json::Value::as_object)
        .expect("bundle resources map");
    assert_eq!(
        resources
            .get("resources/pdfium/")
            .and_then(serde_json::Value::as_str),
        Some("pdfium/")
    );
    assert_eq!(
        resources
            .get("../docs/licenses/native/pdfium/")
            .and_then(serde_json::Value::as_str),
        Some("licenses/pdfium/")
    );
    assert_eq!(
        resources
            .get("../docs/licenses/THIRD_PARTY_NOTICES.md")
            .and_then(serde_json::Value::as_str),
        Some("licenses/THIRD_PARTY_NOTICES.md")
    );
}

#[test]
fn pdfium_loader_never_uses_a_system_search_path() {
    let source = include_str!("../src/pdf/mod.rs");
    assert!(!source.contains("bind_to_system_library"));
    assert!(!source.contains("Pdfium::default"));
    assert!(source.contains("bind_to_library"));
}

#[cfg(target_os = "windows")]
#[test]
fn windows_packaged_layout_resolves_pdfium_next_to_the_executable() {
    let temp = TempDir::new().expect("temp dir");
    let exe = temp.path().join("Ligpit.exe");
    let lib_dir = temp.path().join("pdfium");
    fs::create_dir_all(&lib_dir).expect("pdfium dir");
    let built_library = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join("pdfium")
        .join("pdfium.dll");
    fs::copy(&built_library, lib_dir.join("pdfium.dll")).expect("copy library");
    let resolved = pdf::library_path_for_executable(&exe).expect("packaged path resolves");
    assert_eq!(resolved, lib_dir.join("pdfium.dll"));
}

const PDF_CHECK_ARG: &str = "--ligpit-pdf-self-check";

fn staged_check_executable(temp: &TempDir, with_library: bool) -> PathBuf {
    let binary = Path::new(env!("CARGO_BIN_EXE_ligpit"));
    let library_name = if cfg!(target_os = "windows") {
        "pdfium.dll"
    } else {
        "libpdfium.dylib"
    };
    let built_library = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join("pdfium")
        .join(library_name);
    #[cfg(target_os = "macos")]
    let (exe, library) = (
        temp.path().join("Contents").join("MacOS").join("ligpit"),
        temp.path()
            .join("Contents")
            .join("Resources")
            .join("pdfium")
            .join(library_name),
    );
    #[cfg(target_os = "windows")]
    let (exe, library) = (
        temp.path().join("Ligpit.exe"),
        temp.path().join("pdfium").join(library_name),
    );
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let (exe, library) = (temp.path().join("Ligpit"), temp.path().join(library_name));
    fs::create_dir_all(exe.parent().expect("exe parent")).expect("exe dir");
    fs::copy(binary, &exe).expect("copy binary");
    if with_library {
        fs::create_dir_all(library.parent().expect("library parent")).expect("library dir");
        fs::copy(&built_library, &library).expect("copy library");
    }
    exe
}

#[test]
fn packaged_pdf_self_check_renders_one_page_with_the_bundled_library() {
    let temp = TempDir::new().expect("temp dir");
    let exe = staged_check_executable(&temp, true);
    let output = Command::new(&exe)
        .arg(PDF_CHECK_ARG)
        .output()
        .expect("run packaged check");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "check failed: {stderr}");
    assert_eq!(
        stdout.lines().count(),
        1,
        "expected one line, got: {stdout:?}"
    );
    assert!(
        stdout.contains("PDF check passed"),
        "unexpected line: {stdout:?}"
    );
    assert!(stderr.is_empty(), "success wrote to stderr: {stderr:?}");
}

#[test]
fn packaged_pdf_self_check_fails_plainly_without_the_bundled_library() {
    let temp = TempDir::new().expect("temp dir");
    let exe = staged_check_executable(&temp, false);
    let output = Command::new(&exe)
        .arg(PDF_CHECK_ARG)
        .output()
        .expect("run packaged check");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "check should fail without the library"
    );
    assert!(
        stdout.is_empty(),
        "failure should not print a success line: {stdout:?}"
    );
    assert_eq!(
        stderr.lines().count(),
        1,
        "expected one plain reason, got: {stderr:?}"
    );
    assert!(
        stderr.contains("was not found inside the app bundle"),
        "unexpected reason: {stderr:?}"
    );
    assert!(
        !stderr.contains("panicked"),
        "failure should be plain, not a panic: {stderr:?}"
    );
}
