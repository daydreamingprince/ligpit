//! Reading integration tests for QR codes: secrets printed beside sign-in and
//! Wi-Fi codes never reach saved text, the index, file names or command
//! replies. Every code, picture and secret below is invented in test code.

mod common;

use common::{read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, OcrProgressPayload, OcrState};
use ligpit_lib::fsops::testing as fsops_testing;
use ligpit_lib::metadata::{self, Metadata, OcrRecord};
use ligpit_lib::money::{self, DocKind, MoneyDirection, MoneyRecord, MoneySource};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::qr::{self, Marks, QrKind, QrRecord, QR_RECORD_VERSION};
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
    pdf_page_with_lines_rotated(lines, extra_ops, picture, None)
}

fn pdf_page_with_lines_rotated(
    lines: &[&str],
    extra_ops: &str,
    picture: Option<(&RgbImage, [i64; 4])>,
    rotate: Option<i64>,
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
    let first_y = if rotate.is_some() { 500 } else { 740 };
    for (index, line) in lines.iter().enumerate() {
        let y = first_y - index as i64 * 16;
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
    if let Some(degrees) = rotate {
        doc.get_object_mut(page_id)
            .expect("page object")
            .as_dict_mut()
            .expect("page dictionary")
            .set("Rotate", degrees);
    }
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

fn picture_strips_pdf(lines: &[&str], pictures: &[(&RgbImage, [i64; 4])]) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let mut xobjects = dictionary! {};
    let mut content = String::new();
    for (index, (image, rect)) in pictures.iter().enumerate() {
        let width = image.width();
        let height = image.height();
        let mut pixels = Vec::with_capacity((width * height * 3) as usize);
        for pixel in image.pixels() {
            pixels.extend_from_slice(&pixel.0);
        }
        let name = format!("Im{index}");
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
        xobjects.set(name.as_str(), image_id);
        content.push_str(&format!(
            "q {} 0 0 {} {} {} cm /{name} Do Q\n",
            rect[2], rect[3], rect[0], rect[1]
        ));
    }
    let resources = dictionary! {
        "Font" => dictionary! { "F1" => font_id },
        "XObject" => xobjects,
    };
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

fn text_picture_pdf_pages(pages: &[(&[&str], &RgbImage, [i64; 4])]) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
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
    for (page_index, (lines, image, rect)) in pages.iter().enumerate() {
        let width = image.width();
        let height = image.height();
        let mut pixels = Vec::with_capacity((width * height * 3) as usize);
        for pixel in image.pixels() {
            pixels.extend_from_slice(&pixel.0);
        }
        let image_name = format!("Im{page_index}");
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
        let mut xobjects = dictionary! {};
        xobjects.set(image_name.as_str(), image_id);
        let resources = dictionary! {
            "Font" => dictionary! { "F1" => font_id },
            "XObject" => xobjects,
        };
        let mut content = format!(
            "q {} 0 0 {} {} {} cm /{image_name} Do Q\n",
            rect[2], rect[3], rect[0], rect[1]
        );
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
            "Parent" => pages_id,
            "MediaBox" => vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Integer(612),
                Object::Integer(792),
            ],
            "Resources" => resources,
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
    let count = pages.len() as i64;
    doc.get_object_mut(pages_id)
        .and_then(|object| object.as_dict_mut())
        .expect("pages dict")
        .set("Count", count);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF saves");
    bytes
}

fn picture_form_pdf(lines: &[&str], picture: &RgbImage, rect: [i64; 4]) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let width = picture.width();
    let height = picture.height();
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for pixel in picture.pixels() {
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
    let form_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![Object::Integer(0), Object::Integer(0), Object::Integer(rect[2]), Object::Integer(rect[3])],
            "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => image_id } },
        },
        format!("q {} 0 0 {} 0 0 cm /Im0 Do Q\n", rect[2], rect[3]).into_bytes(),
    ));
    let mut content = format!("q 1 0 0 1 {} {} cm /Fm0 Do Q\n", rect[0], rect[1]);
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
        "MediaBox" => vec![Object::Integer(0), Object::Integer(0), Object::Integer(612), Object::Integer(792)],
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font_id },
            "XObject" => dictionary! { "Fm0" => form_id },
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
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF saves");
    bytes
}

fn picture_text_pdf_rotated(
    lines: &[&str],
    picture: &RgbImage,
    rect: [i64; 4],
    rotate: i64,
) -> Vec<u8> {
    pdf_page_with_lines_rotated(lines, "", Some((picture, rect)), Some(rotate))
}

// ---------------------------------------------------------------------------
// Engines
// ---------------------------------------------------------------------------

struct TextEngine {
    text: Mutex<String>,
    calls: AtomicUsize,
}

impl TextEngine {
    fn new(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: Mutex::new(text.to_string()),
            calls: AtomicUsize::new(0),
        })
    }

    fn set_text(&self, text: &str) {
        *self.text.lock().expect("text lock") = text.to_string();
    }
}

impl OcrEngine for TextEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(OcrOutput {
            text: self.text.lock().expect("text lock").clone(),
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

fn import_text_image(
    label: &str,
    text: &str,
    image: &RgbImage,
) -> (tempfile::TempDir, AppState, i64) {
    let temp = temp_dir(&format!("ligpit-qr-pwd-{label}"));
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = TextEngine::new(text);
    let state = AppState::new(&app_data, engine);
    state.vault_choose(&vault_root).expect("choose vault");
    let source = temp.path().join("sample.png");
    write_file(&source, &png_bytes(image));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    (temp, state, id)
}

// ---------------------------------------------------------------------------
// Reading tests
// ---------------------------------------------------------------------------

#[test]
fn sign_in_code_saves_no_text_without_words_and_never_prints_its_secret() {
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
    assert_eq!(preview.state, OcrState::NoText);
    assert_eq!(preview.text, "");
    let file = state.get_file(id).expect("file");
    assert_eq!(file.ocr_state, OcrState::NoText);
    let search = state.search(secret).expect("search secret");
    assert!(search.is_empty(), "secret search hits: {search:?}");
    let search = state.search("Account setup").expect("search text");
    assert!(search.is_empty(), "all text from sign-in page must be gone");
    let hash = file.sha256.clone();
    let record = metadata::read_ocr_record(&vault_root, &hash)
        .expect("record read")
        .expect("record");
    assert_eq!(record.state, "no_text");
    assert_eq!(record.text, "");
    let mut scanned = 0usize;
    assert_bytes_do_not_contain(
        &vault_root.join(".ligpit/ocr").join(format!("{hash}.txt")),
        secret,
        &mut scanned,
    );
    let bytes = read_file(&vault_root.join(".ligpit/ocr").join(format!("{hash}.txt")));
    assert!(
        String::from_utf8_lossy(&bytes).contains("state: no_text"),
        "record state should be saved as no_text: {}",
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
fn old_done_record_without_words_shows_no_text_without_rewriting() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-old-wordless");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let rel = "Inbox/old-wordless.png";
    let bytes = png_bytes(&square_qr_page(
        "https://example.invalid/invented-old-wordless-8842",
        6,
    ));
    write_file(&vault_root.join(rel), &bytes);
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("initial index");
    let hash = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row")
        .sha256;
    metadata::write_ocr_record_checked_with_qr(
        &vault_root,
        &hash,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: String::new(),
        },
        None,
        Some(metadata::OCR_CODE_CHECK_VERSION),
        Some(false),
    )
    .expect("old wordless done record");
    vault::rebuild_index(&vault_root, &db).expect("cache old record");
    db.complete_ocr_hash(&hash, "done", Some("mock"), "")
        .expect("old done row");
    let record_path = vault_root.join(".ligpit/ocr").join(format!("{hash}.txt"));
    let before = fs::read(&record_path).expect("old record bytes");
    drop(db);

    let engine = TextEngine::new("SHOULD NOT RUN 8842");
    let state = AppState::new(&app_data, engine.clone());
    state
        .vault_use_existing(&vault_root)
        .expect("open old vault");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let inbox = state.list_inbox().expect("inbox");
    let file = inbox
        .into_iter()
        .find(|file| file.path == rel)
        .expect("file row");
    assert_eq!(file.ocr_state, OcrState::NoText);
    let preview = state.get_preview_text(file.id).expect("preview");
    assert_eq!(preview.state, OcrState::NoText);
    assert_eq!(preview.text, "");
    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        0,
        "an old wordless reading must not be read again on open"
    );
    assert_eq!(
        fs::read(&record_path).expect("record after open"),
        before,
        "showing an old wordless reading as noText must not rewrite its file"
    );
    let db = ligpit_lib::db::Db::open(&app_data).expect("db after open");
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row after open");
    assert_eq!(row.ocr_state, "no_text");
    drop(db);
    drop(state);

    let restarted = AppState::new(&app_data, engine.clone());
    restarted
        .vault_use_existing(&vault_root)
        .expect("restart old vault");
    assert!(restarted.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        0,
        "an old wordless reading must not be read again on restart"
    );
    let inbox = restarted.list_inbox().expect("inbox after restart");
    let file = inbox
        .into_iter()
        .find(|file| file.path == rel)
        .expect("file after restart");
    assert_eq!(file.ocr_state, OcrState::NoText);
    assert_eq!(
        fs::read(&record_path).expect("record after restart"),
        before,
        "restart must leave the old record file untouched"
    );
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
fn pdf_page_with_sign_in_code_saves_no_text_with_empty_text() {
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
    assert_eq!(preview.state, OcrState::NoText);
    assert_eq!(preview.text, "");
    let file = state.get_file(id).expect("file");
    assert_eq!(file.ocr_state, OcrState::NoText);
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
fn turned_paper_with_code_saves_no_text_empty_again_after_rotation() {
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
    assert_eq!(preview.state, OcrState::NoText);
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
fn opening_checked_papers_defers_record_header_reads_and_hides_unmarked_signed_secret_at_once() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-open-deferred-mark");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    let signed_rel = "Inbox/signed-unmarked.png";
    let mut checked_texts = Vec::new();
    for index in 0..40u8 {
        let rel = format!("Inbox/safe-{index:02}.png");
        let image = RgbImage::from_fn(24, 24, |x, y| Rgb([index, (x * 3) as u8, (y * 5) as u8]));
        write_file(&vault_root.join(&rel), &png_bytes(&image));
        checked_texts.push((rel, format!("Safe checked line {index:03}")));
    }
    let signed_image = RgbImage::from_fn(26, 26, |x, y| Rgb([200, (x * 7) as u8, (y * 2) as u8]));
    let signed_path = vault_root.join(signed_rel);
    write_file(&signed_path, &png_bytes(&signed_image));
    vault::rebuild_index(&vault_root, &db).expect("initial index");
    let rows = db.files().expect("files");
    let hash_for = |rel: &str| {
        rows.iter()
            .find(|row| row.vault_rel_path == rel)
            .expect("row")
            .sha256
            .clone()
    };
    for (rel, text) in &checked_texts {
        metadata::write_ocr_record_checked_with_rotation(
            &vault_root,
            &hash_for(rel),
            &OcrRecord {
                engine: Some("mock".to_string()),
                state: "done".to_string(),
                text: text.clone(),
            },
            None,
            Some(metadata::OCR_CODE_CHECK_VERSION),
        )
        .expect("checked record");
    }
    let secret = "IMMEDIATEOPENSECRET7733";
    metadata::write_ocr_record(
        &vault_root,
        &hash_for(signed_rel),
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: format!("Wi-Fi password: {secret}\nSaved old line"),
        },
    )
    .expect("unmarked signed record");
    drop(db);
    ligpit_lib::ocr::queue::testing::mark_cloud_placeholder_for(&signed_path);
    let engine = TextEngine::new("SHOULD NOT RUN 0110");
    {
        let first = AppState::new(&app_data, engine.clone());
        first.vault_choose(&vault_root).expect("first choose vault");
        assert!(first.wait_until_ocr_idle(WAIT_TIMEOUT));
    }
    metadata::testing::reset_ocr_mark_reads();
    ligpit_lib::ocr::queue::testing::hold_unmarked_scan(true);
    let state = AppState::new(&app_data, engine.clone());
    state.vault_use_existing(&vault_root).expect("reopen vault");
    assert_eq!(
        metadata::testing::ocr_mark_reads(),
        0,
        "opening must not read every OCR record header before background scan"
    );
    assert!(
        state.search(secret).expect("search secret").is_empty(),
        "an unmarked signed record must not be searchable immediately after opening"
    );
    assert_eq!(
        state
            .search("Safe checked line 000")
            .expect("search safe checked")
            .len(),
        1,
        "checked ordinary records are usable at once"
    );
    let signed_id = state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|row| row.path.ends_with("signed-unmarked.png"))
        .expect("signed row")
        .id;
    let preview = state.get_preview_text(signed_id).expect("preview signed");
    assert!(!preview.text.contains(secret), "{}", preview.text);
    ligpit_lib::ocr::queue::testing::hold_unmarked_scan(false);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        metadata::testing::ocr_mark_reads() > 0,
        "the background scan must read record headers after opening"
    );
    assert!(
        state.search(secret).expect("search after check").is_empty(),
        "an unmarked secret still cannot be shown before it is checked"
    );
    ligpit_lib::ocr::queue::testing::clear_cloud_placeholder_for(&signed_path);
    drop(state);
}

#[test]
fn cached_signed_reading_shows_at_once_only_when_its_record_is_checked() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-cached-signed-cloud");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let checked_rel = "Inbox/checked-warranty.png";
    let unchecked_rel = "Inbox/unchecked-wifi.png";
    let ordinary_rel = "Inbox/ordinary-safe.png";
    let checked_path = vault_root.join(checked_rel);
    let unchecked_path = vault_root.join(unchecked_rel);
    let ordinary_path = vault_root.join(ordinary_rel);
    let checked_image = RgbImage::from_fn(25, 25, |x, y| Rgb([10, (x * 3) as u8, (y * 5) as u8]));
    let unchecked_image = RgbImage::from_fn(27, 27, |x, y| Rgb([20, (x * 7) as u8, (y * 2) as u8]));
    let ordinary_image =
        RgbImage::from_fn(29, 29, |x, y| Rgb([30, (x * 11) as u8, (y * 13) as u8]));
    write_file(&checked_path, &png_bytes(&checked_image));
    write_file(&unchecked_path, &png_bytes(&unchecked_image));
    write_file(&ordinary_path, &png_bytes(&ordinary_image));
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("initial index");
    let rows = db.files().expect("files");
    let hash_for = |rel: &str| {
        rows.iter()
            .find(|row| row.vault_rel_path == rel)
            .expect("row")
            .sha256
            .clone()
    };
    let checked_hash = hash_for(checked_rel);
    let unchecked_hash = hash_for(unchecked_rel);
    let ordinary_hash = hash_for(ordinary_rel);
    let checked_text = "Warranty says Password: covered\nKeep warranty line 1201";
    metadata::write_ocr_record_checked_with_rotation(
        &vault_root,
        &checked_hash,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: checked_text.to_string(),
        },
        None,
        Some(metadata::OCR_CODE_CHECK_VERSION),
    )
    .expect("checked signed record");
    let ordinary_text = "Safe ordinary line 1203";
    metadata::write_ocr_record_checked_with_rotation(
        &vault_root,
        &ordinary_hash,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: ordinary_text.to_string(),
        },
        None,
        Some(metadata::OCR_CODE_CHECK_VERSION),
    )
    .expect("ordinary checked record");
    let secret = "UNCHECKEDSECRET5544";
    metadata::write_ocr_record(
        &vault_root,
        &unchecked_hash,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: format!("Saved old line\nWi-Fi password: {secret}\nOther words"),
        },
    )
    .expect("unchecked signed record");
    vault::rebuild_index(&vault_root, &db).expect("rebuild records");
    let checked_record_path = vault_root
        .join(".ligpit/ocr")
        .join(format!("{checked_hash}.txt"));
    let unchecked_record_path = vault_root
        .join(".ligpit/ocr")
        .join(format!("{unchecked_hash}.txt"));
    let checked_before = fs::read(&checked_record_path).expect("checked record bytes");
    let unchecked_before = fs::read(&unchecked_record_path).expect("unchecked record bytes");
    fsops_testing::mark_cloud_placeholder_for(&checked_path);
    fsops_testing::mark_cloud_placeholder_for(&unchecked_path);
    fsops_testing::mark_cloud_placeholder_for(&ordinary_path);
    for opening in ["first", "second"] {
        metadata::testing::reset_ocr_mark_reads();
        vault::reconcile_index(&vault_root, &db).expect("reopen folder");
        assert_eq!(
            metadata::testing::ocr_mark_reads(),
            1,
            "{opening}: only the signed cached paper may read its record header"
        );
        let rows = db.files().expect("files");
        let checked_row = rows
            .iter()
            .find(|row| row.vault_rel_path == checked_rel)
            .expect("checked row");
        let unchecked_row = rows
            .iter()
            .find(|row| row.vault_rel_path == unchecked_rel)
            .expect("unchecked row");
        let ordinary_row = rows
            .iter()
            .find(|row| row.vault_rel_path == ordinary_rel)
            .expect("ordinary row");
        assert_eq!(
            checked_row.ocr_state, "done",
            "{opening}: a checked signed paper must show at once"
        );
        assert_eq!(checked_row.ocr_engine.as_deref(), Some("mock"), "{opening}");
        assert_eq!(
            ligpit_lib::search::search(&db, "Keep warranty line 1201")
                .expect("search checked")
                .len(),
            1,
            "{opening}: checked safe words are searchable at once"
        );
        assert_eq!(
            ordinary_row.ocr_state, "done",
            "{opening}: an ordinary checked paper must show at once"
        );
        assert_eq!(
            ligpit_lib::search::search(&db, "Safe ordinary line 1203")
                .expect("search ordinary")
                .len(),
            1,
            "{opening}: ordinary words are searchable at once"
        );
        assert_eq!(
            unchecked_row.ocr_state, "queued",
            "{opening}: an unchecked signed paper stays hidden at once"
        );
        assert!(
            ligpit_lib::search::search(&db, secret)
                .expect("search secret")
                .is_empty(),
            "{opening}"
        );
        assert!(
            ligpit_lib::search::search(&db, "Saved old line")
                .expect("search old")
                .is_empty(),
            "{opening}"
        );
    }
    assert_eq!(
        fs::read(&checked_record_path).expect("checked record after opens"),
        checked_before,
        "a checked reading must be left untouched when the file cannot be read"
    );
    assert_eq!(
        fs::read(&unchecked_record_path).expect("unchecked record after opens"),
        unchecked_before,
        "an unchecked reading must be left untouched when the file cannot be read"
    );
    fsops_testing::clear_cloud_placeholder_for(&checked_path);
    fsops_testing::clear_cloud_placeholder_for(&unchecked_path);
    fsops_testing::clear_cloud_placeholder_for(&ordinary_path);
}

#[test]
fn unmarked_safe_reading_is_usable_at_once_and_checked_in_background() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-unmarked-visible");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let secret = "UNMARKEDCARDSECRET77";
    let payload = format!("WIFI:T:WPA;S:OldNet;P:{secret};;");
    let picture = square_qr_page(&payload, 6);
    let rel = "Inbox/old-safe.png";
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
            text: format!("Safe old line\nCard value {secret}\nAnother kept line"),
        },
    )
    .expect("unmarked old record");
    let report = vault::rebuild_index(&vault_root, &db).expect("rebuild unmarked");
    assert_eq!(
        report.requeued_ocr, 0,
        "an ordinary unmarked reading is not queued as hidden"
    );
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "done");
    assert_eq!(
        ligpit_lib::search::search(&db, "Safe old line")
            .expect("search")
            .len(),
        1,
        "unmarked ordinary reading is usable at once"
    );
    let record_path = vault_root.join(".ligpit/ocr").join(format!("{hash}.txt"));
    let before = fs::read(&record_path).expect("old record bytes");
    let engine = TextEngine::new("SHOULD NOT RUN 0007");
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    let (record, _, code_check) = metadata::read_ocr_record_full(&vault_root, &hash)
        .expect("record read")
        .expect("record");
    assert_eq!(code_check, Some(metadata::OCR_CODE_CHECK_VERSION));
    assert!(
        !compact(&record.text).contains(&compact(secret)),
        "{}",
        record.text
    );
    assert!(record.text.contains("Safe old line"), "{}", record.text);
    assert!(record.text.contains("Another kept line"), "{}", record.text);
    assert!(ligpit_lib::search::search(&db, secret)
        .expect("search secret")
        .is_empty());
    assert_eq!(
        ligpit_lib::search::search(&db, "Safe old line")
            .expect("search safe")
            .len(),
        1
    );
    assert_ne!(before, fs::read(&record_path).expect("new record bytes"));
    drop(queue);
}

#[test]
fn unmarked_reading_with_sign_is_hidden_while_cloud_file_stays_untouched() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-cloud-saved");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let secret = "SAMECLOUDSECRET7712";
    let payload = format!("WIFI:T:WPA;S:CloudNet;P:{secret};;");
    let picture = square_qr_page(&payload, 6);
    let rel = "Inbox/cloud-old.png";
    let path = vault_root.join(rel);
    let bytes = png_bytes(&picture);
    write_file(&path, &bytes);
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
            text: format!("Saved old line\nWi-Fi password: {secret}\nKeep this safe line"),
        },
    )
    .expect("unmarked old record");
    vault::rebuild_index(&vault_root, &db).expect("rebuild unmarked");
    let record_path = vault_root.join(".ligpit/ocr").join(format!("{hash}.txt"));
    let before = fs::read(&record_path).expect("old record bytes");
    ligpit_lib::ocr::queue::testing::mark_cloud_placeholder_for(&path);
    let engine = TextEngine::new("SHOULD NOT RUN 0008");
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        fs::read(&record_path).expect("record after cloud check"),
        before,
        "a saved reading for a file that could not be opened must not be rewritten"
    );
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "queued");
    assert!(ligpit_lib::search::search(&db, "SAMECLOUDSECRET")
        .expect("search secret")
        .is_empty());
    assert!(ligpit_lib::search::search(&db, "Saved old line")
        .expect("search hidden")
        .is_empty());
    ligpit_lib::ocr::queue::testing::clear_cloud_placeholder_for(&path);
    assert_eq!(queue.resume_queued().expect("resume"), 1);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "done");
    let (record, _, code_check) = metadata::read_ocr_record_full(&vault_root, &hash)
        .expect("record read")
        .expect("record");
    assert_eq!(code_check, Some(metadata::OCR_CODE_CHECK_VERSION));
    assert!(
        !compact(&record.text).contains(&compact(secret)),
        "{}",
        record.text
    );
    assert!(
        record.text.contains("Keep this safe line"),
        "{}",
        record.text
    );
    assert!(!record.text.to_ascii_lowercase().contains("password"));
    assert!(ligpit_lib::search::search(&db, secret)
        .expect("search secret")
        .is_empty());
    assert_eq!(
        ligpit_lib::search::search(&db, "Keep this safe line")
            .expect("search kept")
            .len(),
        1
    );
    assert_eq!(
        ligpit_lib::search::search(&db, "Saved old line")
            .expect("search hidden old")
            .len(),
        1
    );
    drop(queue);
}

struct GatedEngine {
    text: String,
    calls: AtomicUsize,
    entered: Mutex<usize>,
    entered_changed: std::sync::Condvar,
    release: Mutex<bool>,
    release_changed: std::sync::Condvar,
}

impl GatedEngine {
    fn new(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: text.to_string(),
            calls: AtomicUsize::new(0),
            entered: Mutex::new(0),
            entered_changed: std::sync::Condvar::new(),
            release: Mutex::new(false),
            release_changed: std::sync::Condvar::new(),
        })
    }

    fn wait_entered(&self, wanted: usize) -> bool {
        let mut entered = self.entered.lock().expect("entered lock");
        let mut waited = std::time::Duration::ZERO;
        while *entered < wanted {
            if waited >= WAIT_TIMEOUT {
                return false;
            }
            let (next, timeout) = self
                .entered_changed
                .wait_timeout(entered, std::time::Duration::from_millis(50))
                .expect("entered wait");
            entered = next;
            if timeout.timed_out() {
                waited += std::time::Duration::from_millis(50);
            }
        }
        true
    }

    fn release(&self) {
        *self.release.lock().expect("release lock") = true;
        self.release_changed.notify_all();
    }
}

impl OcrEngine for GatedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        {
            *self.entered.lock().expect("entered lock") += 1;
        }
        self.entered_changed.notify_all();
        let mut release = self.release.lock().expect("release lock");
        while !*release {
            release = self.release_changed.wait(release).expect("release wait");
        }
        Ok(OcrOutput {
            text: self.text.clone(),
            lines: Vec::new(),
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

#[test]
fn unmarked_scan_waits_for_reading_stays_out_of_waiting_and_continues_after_restart() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-unmarked-restart");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let old_rel = "Inbox/old-unmarked.png";
    let new_rel = "Inbox/new-paper.png";
    let old_image = RgbImage::from_pixel(20, 20, Rgb([240, 240, 240]));
    let new_image = RgbImage::from_pixel(24, 24, Rgb([235, 235, 235]));
    write_file(&vault_root.join(old_rel), &png_bytes(&old_image));
    write_file(&vault_root.join(new_rel), &png_bytes(&new_image));
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("rebuild");
    let rows = db.files().expect("files");
    let old_hash = rows
        .iter()
        .find(|row| row.vault_rel_path == old_rel)
        .expect("old row")
        .sha256
        .clone();
    let new_hash = rows
        .iter()
        .find(|row| row.vault_rel_path == new_rel)
        .expect("new row")
        .sha256
        .clone();
    metadata::write_ocr_record(
        &vault_root,
        &old_hash,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "Safe older line 5512".to_string(),
        },
    )
    .expect("unmarked old record");
    vault::rebuild_index(&vault_root, &db).expect("rebuild unmarked");
    let gated = GatedEngine::new("New paper words 7731");
    let queue = ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), gated.clone())
        .expect("queue");
    assert!(gated.wait_entered(1), "ordinary reading should start first");
    std::thread::sleep(std::time::Duration::from_millis(80));
    let old_row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == old_rel)
        .expect("old row");
    assert_eq!(
        old_row.ocr_state, "done",
        "the unmarked reading must stay usable while another paper is being read"
    );
    assert_eq!(
        metadata::read_ocr_record_mark(&vault_root, &old_hash).expect("old mark"),
        metadata::OcrRecordMark::Unmarked,
        "background check must wait until ordinary papers are finished"
    );
    assert_eq!(
        ligpit_lib::search::search(&db, "Safe older line")
            .expect("search")
            .len(),
        1
    );
    queue.shutdown();
    gated.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    drop(queue);
    assert_eq!(
        metadata::read_ocr_record_mark(&vault_root, &old_hash).expect("old mark after stop"),
        metadata::OcrRecordMark::Unmarked
    );
    assert_eq!(
        db.files()
            .expect("files")
            .into_iter()
            .find(|row| row.vault_rel_path == old_rel)
            .expect("old row")
            .ocr_state,
        "done"
    );

    let engine = TextEngine::new("New paper words 7731");
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("restarted queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(
        metadata::read_ocr_record_mark(&vault_root, &old_hash).expect("old mark after restart"),
        metadata::OcrRecordMark::Checked(metadata::OCR_CODE_CHECK_VERSION)
    );
    let (record, _, _) = metadata::read_ocr_record_full(&vault_root, &old_hash)
        .expect("old record read")
        .expect("old record");
    assert_eq!(record.text, "Safe older line 5512");
    assert_eq!(
        metadata::read_ocr_record_mark(&vault_root, &new_hash).expect("new mark"),
        metadata::OcrRecordMark::Checked(metadata::OCR_CODE_CHECK_VERSION)
    );
    for row in db.files().expect("files") {
        assert_eq!(
            row.ocr_state, "done",
            "paper state must not go back to waiting"
        );
    }
    drop(queue);
}

#[test]
fn unreadable_file_keeps_safe_unmarked_reading_visible_and_unchanged() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-unreadable-safe");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let rel = "Inbox/cloud-broken.png";
    let bytes = b"not an image yet 8842";
    write_file(&vault_root.join(rel), bytes);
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
            text: "Safe old words 8842 that stay readable".to_string(),
        },
    )
    .expect("unmarked old record");
    vault::rebuild_index(&vault_root, &db).expect("rebuild unmarked");
    let record_path = vault_root.join(".ligpit/ocr").join(format!("{hash}.txt"));
    let before = fs::read(&record_path).expect("old record bytes");
    let engine = TextEngine::new("SHOULD NOT RUN 0009");
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        fs::read(&record_path).expect("record after failed check"),
        before,
        "a file that could not be opened must not overwrite a saved reading"
    );
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "done");
    assert_eq!(
        ligpit_lib::search::search(&db, "Safe old words")
            .expect("search")
            .len(),
        1
    );
    drop(queue);
}

#[test]
fn unreadable_file_keeps_signed_unmarked_reading_hidden_and_unchanged() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-unreadable-signed");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let rel = "Inbox/cloud-broken-hidden.png";
    let bytes = b"not an image yet 9912";
    write_file(&vault_root.join(rel), bytes);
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
            text: "Saved old line\nWi-Fi password: SECRETSTILLHERE9912\nOther words".to_string(),
        },
    )
    .expect("unmarked old record");
    vault::rebuild_index(&vault_root, &db).expect("rebuild unmarked");
    let record_path = vault_root.join(".ligpit/ocr").join(format!("{hash}.txt"));
    let before = fs::read(&record_path).expect("old record bytes");
    let engine = TextEngine::new("SHOULD NOT RUN 0010");
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        fs::read(&record_path).expect("record after failed check"),
        before,
        "an unreadable file must leave the saved reading on disk untouched"
    );
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "queued");
    assert!(ligpit_lib::search::search(&db, "SECRETSTILLHERE")
        .expect("search secret")
        .is_empty());
    assert!(ligpit_lib::search::search(&db, "Saved old line")
        .expect("search hidden")
        .is_empty());
    drop(queue);
}

#[test]
fn bill_picture_is_read_from_its_rectangle_at_code_resolution() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-bill-picture-rect");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let secret = "BILLRECTSECRET7714";
    let payload = format!("WIFI:T:WPA;S:BillNet;P:{secret};;");
    let picture = square_qr_page(&payload, 6);
    let line = "Sample Hardware receipt number 8842 dated March 14 with a claw hammer, sandpaper, two paint brushes and a small bag of nails. Total paid 42.10 thanks for shopping with us today and have a pleasant afternoon.";
    let pdf = picture_text_pdf(&[line], &picture, [60, 300, 220, 220]);
    let engine = TextEngine::new("ENGINE SHOULD NOT RUN 0100");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    let source = temp.path().join("bill-picture.pdf");
    write_file(&source, &pdf);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 1);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 1);
    let sizes = ligpit_lib::ocr::testing::page_draw_sizes();
    assert_eq!(sizes.len(), 1);
    assert!(
        sizes[0].0 < 1200 && sizes[0].1 < 1200,
        "only the picture rectangle should be drawn, got {sizes:?}"
    );
    assert!(
        sizes[0].0 > 500 && sizes[0].1 > 500,
        "the picture should be drawn sharply enough for its code, got {sizes:?}"
    );
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert!(
        preview.text.contains("Sample Hardware receipt"),
        "{}",
        preview.text
    );
    assert!(!preview.text.contains(secret), "{}", preview.text);
    assert!(state.search(secret).expect("search").is_empty());
}

#[test]
fn touching_picture_strips_are_joined_before_checking() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-bill-strips");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let secret = "STRIPSECRET7715";
    let payload = format!("WIFI:T:WPA;S:StripNet;P:{secret};;");
    let picture = square_qr_page(&payload, 6);
    let width = picture.width();
    let height = picture.height();
    let mut strips = Vec::new();
    let mut y = 300i64;
    let mut made = 0u32;
    let pieces = 4u32;
    let mut left = 60i64;
    for piece in 0..pieces {
        let x0 = piece * width / pieces;
        let x1 = (piece + 1) * width / pieces;
        let strip = image::imageops::crop_imm(&picture, x0, 0, x1 - x0, height).to_image();
        let strip_width = strip.width() as i64;
        strips.push((strip, [left, y, strip_width, height as i64]));
        left += strip_width;
        made += 1;
    }
    assert_eq!(made, pieces);
    y += height as i64;
    let _ = y;
    let line = "Sample Hardware receipt number 8842 dated March 14 with a claw hammer, sandpaper, two paint brushes and a small bag of nails. Total paid 42.10 thanks for shopping with us today and have a pleasant afternoon.";
    let refs: Vec<(&RgbImage, [i64; 4])> = strips.iter().map(|(img, rect)| (img, *rect)).collect();
    let pdf = picture_strips_pdf(&[line], &refs);
    let engine = TextEngine::new("ENGINE SHOULD NOT RUN 0101");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    let source = temp.path().join("bill-strips.pdf");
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
    assert_eq!(preview.state, OcrState::Done);
    assert!(!preview.text.contains(secret), "{}", preview.text);
    assert!(
        preview.text.contains("Sample Hardware receipt"),
        "{}",
        preview.text
    );
    assert!(state.search(secret).expect("search").is_empty());
}

#[test]
fn turned_pdf_page_picture_code_is_found_in_its_rectangle() {
    let _serial = serial();
    for degrees in [90i64, 180, 270] {
        let temp = temp_dir(&format!("ligpit-qr-turned-pdf-{degrees}"));
        let app_data = temp.path().join("app-data");
        let vault_root = temp.path().join("Vault");
        let secret = format!("TURNEDPDFSECRET{degrees}7716");
        let payload = format!("WIFI:T:WPA;S:TurnNet;P:{secret};;");
        let picture = square_qr_page(&payload, 6);
        let line = "Sample Hardware receipt number 8842 dated March 14 with a claw hammer, sandpaper, two paint brushes and a small bag of nails. Total paid 42.10 thanks for shopping with us today and have a pleasant afternoon.";
        let pdf = picture_text_pdf_rotated(&[line], &picture, [100, 200, 220, 220], degrees);
        let engine = TextEngine::new("ENGINE SHOULD NOT RUN 0102");
        let state = AppState::new(&app_data, engine.clone());
        state.vault_choose(&vault_root).expect("choose vault");
        ligpit_lib::ocr::testing::reset_activity();
        let source = temp.path().join("turned-pdf.pdf");
        write_file(&source, &pdf);
        let imported = state
            .import_paths(vec![source.to_string_lossy().into_owned()])
            .expect("import");
        let id = imported[0].id.expect("id");
        assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
        assert_eq!(engine.calls.load(Ordering::SeqCst), 0, "{degrees}");
        assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 1, "{degrees}");
        assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 1, "{degrees}");
        let preview = state.get_preview_text(id).expect("preview");
        assert_eq!(preview.state, OcrState::Done);
        assert!(
            !preview.text.contains(&secret),
            "{degrees}: {}",
            preview.text
        );
        assert!(
            preview.text.contains("Sample Hardware receipt"),
            "{degrees}: {}",
            preview.text
        );
        assert!(state.search(&secret).expect("search").is_empty());
    }
}

#[test]
fn small_but_readable_picture_code_is_found_and_too_small_is_skipped() {
    let _serial = serial();
    for (size_pt, expect_draw, label) in [(72i64, true, "readable"), (48, false, "tiny")] {
        let temp = temp_dir(&format!("ligpit-qr-picture-size-{label}"));
        let app_data = temp.path().join("app-data");
        let vault_root = temp.path().join("Vault");
        let secret = format!("SIZESECRET{size_pt}7717");
        let payload = format!("WIFI:T:WPA;S:SizeNet;P:{secret};;");
        let picture = square_qr_page(&payload, 6);
        let line = "Sample Hardware receipt number 8842 dated March 14 with a claw hammer, sandpaper, two paint brushes and a small bag of nails. Total paid 42.10 thanks for shopping with us today and have a pleasant afternoon.";
        let pdf = picture_text_pdf(&[line], &picture, [60, 300, size_pt, size_pt]);
        let engine = TextEngine::new("ENGINE SHOULD NOT RUN 0103");
        let state = AppState::new(&app_data, engine.clone());
        state.vault_choose(&vault_root).expect("choose vault");
        ligpit_lib::ocr::testing::reset_activity();
        let source = temp.path().join(format!("bill-{label}.pdf"));
        write_file(&source, &pdf);
        let imported = state
            .import_paths(vec![source.to_string_lossy().into_owned()])
            .expect("import");
        let id = imported[0].id.expect("id");
        assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
        assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
        if expect_draw {
            assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 1, "{label}");
            assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 1, "{label}");
            let preview = state.get_preview_text(id).expect("preview");
            assert_eq!(preview.state, OcrState::Done);
            assert!(!preview.text.contains(&secret), "{label}: {}", preview.text);
            assert!(preview.text.contains("Sample Hardware receipt"), "{label}");
            assert!(state.search(&secret).expect("search").is_empty());
        } else {
            assert_eq!(
                ligpit_lib::ocr::testing::page_drawings(),
                0,
                "{label}: a picture too small for a readable code is skipped"
            );
            assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 0, "{label}");
            let preview = state.get_preview_text(id).expect("preview");
            assert_eq!(preview.state, OcrState::Done);
            assert!(
                preview.text.contains("Sample Hardware receipt"),
                "{label}: {}",
                preview.text
            );
        }
    }
}

#[test]
fn picture_inside_form_x_object_is_found_in_its_rectangle() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-form-picture");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let secret = "FORMPHOTOSECRET7718";
    let payload = format!("WIFI:T:WPA;S:FormNet;P:{secret};;");
    let picture = square_qr_page(&payload, 6);
    let line = "Sample Hardware receipt number 8842 dated March 14 with a claw hammer, sandpaper, two paint brushes and a small bag of nails. Total paid 42.10 thanks for shopping with us today and have a pleasant afternoon.";
    let pdf = picture_form_pdf(&[line], &picture, [100, 200, 220, 220]);
    let engine = TextEngine::new("ENGINE SHOULD NOT RUN 0104");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    let source = temp.path().join("form-picture.pdf");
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
    assert_eq!(preview.state, OcrState::Done);
    assert!(!preview.text.contains(secret), "{}", preview.text);
    assert!(
        preview.text.contains("Sample Hardware receipt"),
        "{}",
        preview.text
    );
    assert!(state.search(secret).expect("search").is_empty());
}

#[test]
fn failed_picture_check_keeps_mark_for_read_again() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-failed-mark-reread");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
    ligpit_lib::qr_detect::testing::clear();
    ligpit_lib::qr_detect::testing::fail_size(137, 89, ligpit_lib::qr_detect::DetectError::TooSlow);
    ligpit_lib::qr_detect::testing::fail_size(69, 45, ligpit_lib::qr_detect::DetectError::TooSlow);
    let engine = TextEngine::new("Old words that cannot be trusted");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    let source = temp.path().join("failed-mark.png");
    write_file(&source, &png_bytes(&image));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let file = state.get_file(id).expect("file");
    let record_path = vault_root
        .join(".ligpit/ocr")
        .join(format!("{}.txt", file.sha256));
    let raw = read_file(&record_path);
    let raw = String::from_utf8(raw).expect("record utf8");
    assert_eq!(
        raw,
        "engine: mock\nstate: done\ncode-check: 2\nhas-code: no\n\nOld words that cannot be trusted"
    );
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, "Old words that cannot be trusted");
    assert_eq!(state.search("Old words").expect("search").len(), 1);
    ligpit_lib::qr_detect::testing::clear();
    engine.set_text("New safe words 5512 after reading again");
    state.read_again(id).expect("read again");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 2);
    let preview = state.get_preview_text(id).expect("preview again");
    assert_eq!(preview.state, OcrState::Done);
    assert!(
        preview.text.contains("New safe words 5512"),
        "{}",
        preview.text
    );
    let raw = String::from_utf8(read_file(&record_path)).expect("record utf8");
    assert!(raw.contains("code-check: 2\n"), "{raw}");
    assert!(raw.contains("New safe words 5512"), "{raw}");
    assert_eq!(state.search("New safe words").expect("search new").len(), 1);
}

#[test]
fn an_older_failed_reading_mark_is_read_again_by_a_later_check_version() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-failed-mark-later");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let rel = "Inbox/old-failed-mark.png";
    let image = RgbImage::from_pixel(130, 90, Rgb([245, 245, 245]));
    let bytes = png_bytes(&image);
    write_file(&vault_root.join(rel), &bytes);
    let hash = ligpit_lib::fsops::sha256_file(&vault_root.join(rel)).expect("hash");
    metadata::write_ocr_record_checked_with_rotation(
        &vault_root,
        &hash,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: String::new(),
        },
        None,
        Some(0),
    )
    .expect("old failed mark record");
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("rebuild");
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "no_text");
    let engine = TextEngine::new("Later version read these words 6612");
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    let (record, _, code_check) = metadata::read_ocr_record_full(&vault_root, &hash)
        .expect("record read")
        .expect("record");
    assert_eq!(code_check, Some(metadata::OCR_CODE_CHECK_VERSION));
    assert_eq!(record.text, "Later version read these words 6612");
    assert_eq!(
        ligpit_lib::search::search(&db, "Later version")
            .expect("search")
            .len(),
        1
    );
    drop(queue);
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
    assert_eq!(setup_preview.state, OcrState::NoText);
    assert_eq!(setup_preview.text, "");
    let could_preview = state.get_preview_text(could_id).expect("could preview");
    assert_eq!(could_preview.state, OcrState::NoText);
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
    assert_eq!(sign_in_preview.state, OcrState::NoText);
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

#[test]
fn proof_older_saved_secret_and_returning_cloud_file_never_leak() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-proof-older-cloud");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let older_secret = "PROOFOLDERLEAK5541";
    let cloud_secret = "PROOFCLOUDRETURN5542";
    let older_payload = format!("WIFI:T:WPA;S:OlderNet;P:{older_secret};;");
    let cloud_payload = format!("WIFI:T:WPA;S:CloudNet;P:{cloud_secret};;");
    let older_picture = square_qr_page(&older_payload, 6);
    let cloud_picture = square_qr_page(&cloud_payload, 6);
    let older_rel = "Inbox/older-saved.png";
    let cloud_rel = "Inbox/cloud-returns.png";
    let older_path = vault_root.join(older_rel);
    let cloud_path = vault_root.join(cloud_rel);
    write_file(&older_path, &png_bytes(&older_picture));
    write_file(&cloud_path, &png_bytes(&cloud_picture));
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("rebuild");
    let older_hash = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == older_rel)
        .expect("older row")
        .sha256;
    let cloud_hash = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == cloud_rel)
        .expect("cloud row")
        .sha256;
    metadata::write_ocr_record(
        &vault_root,
        &older_hash,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: format!("Old saved line\nPassword: {older_secret}\nKeep older line"),
        },
    )
    .expect("older unmarked record");
    metadata::write_ocr_record(
        &vault_root,
        &cloud_hash,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: format!("Cloud saved line\nWi-Fi password: {cloud_secret}\nKeep cloud line"),
        },
    )
    .expect("cloud unmarked record");
    vault::rebuild_index(&vault_root, &db).expect("rebuild unmarked");
    let cloud_record_path = vault_root
        .join(".ligpit/ocr")
        .join(format!("{cloud_hash}.txt"));
    let cloud_before = fs::read(&cloud_record_path).expect("cloud record bytes");
    ligpit_lib::ocr::queue::testing::mark_cloud_placeholder_for(&cloud_path);
    drop(db);

    let engine = TextEngine::new("SHOULD NOT RUN 0105");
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
    state
        .vault_use_existing(&vault_root)
        .expect("open existing vault");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);

    let mut replies: Vec<String> = Vec::new();
    let inbox = state.list_inbox().expect("inbox");
    replies.push(format!("{inbox:?}"));
    replies.push(serde_json::to_string(&inbox).expect("inbox JSON"));
    let files = state.list_inbox().expect("inbox files");
    for file in &files {
        let full = state.get_file(file.id).expect("get file");
        replies.push(format!("{full:?}"));
        replies.push(serde_json::to_string(&full).expect("file JSON"));
        if let Ok(preview) = state.get_preview_text(file.id) {
            replies.push(format!("{preview:?}"));
            replies.push(serde_json::to_string(&preview).expect("preview JSON"));
        }
    }
    for query in [
        older_secret,
        cloud_secret,
        "Keep older line",
        "Keep cloud line",
    ] {
        let hits = state.search(query).expect("search");
        replies.push(format!("{hits:?}"));
        replies.push(serde_json::to_string(&hits).expect("search JSON"));
    }
    parse_replies(&replies, "older/cloud command", older_secret);
    parse_replies(&replies, "older/cloud command", cloud_secret);

    let older_row = files
        .iter()
        .find(|row| row.path.ends_with(older_rel))
        .cloned()
        .expect("older state row");
    let cloud_row = files
        .iter()
        .find(|row| row.path.ends_with(cloud_rel))
        .cloned()
        .expect("cloud state row");
    let older_preview = state.get_preview_text(older_row.id).expect("older preview");
    assert_eq!(older_preview.state, OcrState::Done);
    assert!(
        !older_preview.text.contains(older_secret),
        "{}",
        older_preview.text
    );
    assert!(
        older_preview.text.contains("Keep older line"),
        "{}",
        older_preview.text
    );
    let (older_record, _, older_check) = metadata::read_ocr_record_full(&vault_root, &older_hash)
        .expect("older record read")
        .expect("older record");
    assert_eq!(older_check, Some(metadata::OCR_CODE_CHECK_VERSION));
    assert!(
        !older_record.text.contains(older_secret),
        "{}",
        older_record.text
    );
    assert!(!older_record.text.to_ascii_lowercase().contains("password"));
    assert!(
        older_record.text.contains("Keep older line"),
        "{}",
        older_record.text
    );
    assert!(state.search(older_secret).expect("search older").is_empty());

    let cloud_preview = state.get_preview_text(cloud_row.id);
    if let Ok(preview) = cloud_preview {
        assert!(!preview.text.contains(cloud_secret), "{}", preview.text);
    }
    assert_eq!(
        fs::read(&cloud_record_path).expect("cloud record bytes while cloud"),
        cloud_before,
        "a cloud file's saved reading is left untouched"
    );
    assert!(state.search(cloud_secret).expect("search cloud").is_empty());
    assert!(state
        .search("Cloud saved line")
        .expect("search cloud line")
        .is_empty());

    ligpit_lib::ocr::queue::testing::clear_cloud_placeholder_for(&cloud_path);
    state.rebuild_index().expect("rebuild after cloud return");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    let cloud_preview = state
        .get_preview_text(cloud_row.id)
        .expect("cloud preview after return");
    assert_eq!(cloud_preview.state, OcrState::Done);
    assert!(
        !cloud_preview.text.contains(cloud_secret),
        "{}",
        cloud_preview.text
    );
    assert!(
        cloud_preview.text.contains("Keep cloud line"),
        "{}",
        cloud_preview.text
    );
    let (cloud_record, _, cloud_check) = metadata::read_ocr_record_full(&vault_root, &cloud_hash)
        .expect("cloud record read")
        .expect("cloud record");
    assert_eq!(cloud_check, Some(metadata::OCR_CODE_CHECK_VERSION));
    assert!(
        !cloud_record.text.contains(cloud_secret),
        "{}",
        cloud_record.text
    );
    assert!(!cloud_record.text.to_ascii_lowercase().contains("password"));
    assert!(
        cloud_record.text.contains("Keep cloud line"),
        "{}",
        cloud_record.text
    );
    assert!(state
        .search(cloud_secret)
        .expect("search cloud after")
        .is_empty());
    assert_eq!(
        state
            .search("Keep cloud line")
            .expect("search cloud kept")
            .len(),
        1
    );
    for id in [older_row.id, cloud_row.id] {
        let full = state.get_file(id).expect("get file after return");
        replies.push(format!("{full:?}"));
        replies.push(serde_json::to_string(&full).expect("file after return JSON"));
        let preview = state.get_preview_text(id).expect("preview after return");
        replies.push(format!("{preview:?}"));
        replies.push(serde_json::to_string(&preview).expect("preview after return JSON"));
    }
    let after_return = state.list_inbox().expect("inbox after return");
    replies.push(format!("{after_return:?}"));
    replies.push(serde_json::to_string(&after_return).expect("inbox after return JSON"));
    for query in [older_secret, cloud_secret] {
        let hits = state.search(query).expect("final search");
        replies.push(format!("{hits:?}"));
        replies.push(serde_json::to_string(&hits).expect("final search JSON"));
    }
    for secret in [older_secret, cloud_secret] {
        parse_replies(&replies, "command", secret);
    }
    let mut event_lines = events.lock().expect("events lock").clone();
    for secret in [older_secret, cloud_secret] {
        parse_replies(&event_lines, "progress", secret);
    }
    event_lines.extend(replies);

    let mut file_bytes_scanned = 0usize;
    for path in files_under(&vault_root.join(".ligpit")) {
        for secret in [older_secret, cloud_secret] {
            assert_bytes_do_not_contain(&path, secret, &mut file_bytes_scanned);
        }
    }
    let app_files = files_under(&app_data);
    let wal_seen = app_files.iter().any(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with("-wal"))
    });
    println!("older/cloud proof scanned {file_bytes_scanned} .ligpit files; index WAL present: {wal_seen}");
    for path in &app_files {
        for secret in [older_secret, cloud_secret] {
            assert_bytes_do_not_contain(path, secret, &mut file_bytes_scanned);
        }
    }
    let mut names_scanned = 0usize;
    for secret in [older_secret, cloud_secret] {
        assert_names_do_not_contain(&vault_root, secret, &mut names_scanned);
        assert_names_do_not_contain(&app_data, secret, &mut names_scanned);
    }
    assert!(names_scanned > 0);
    drop(state);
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
    assert_eq!(preview.state, OcrState::NoText);
    assert_eq!(preview.text, "");
    assert!(state.search(secret).expect("search secret").is_empty());
    assert!(state.search("Account").expect("search account").is_empty());
    let file = state.get_file(id).expect("file");
    let record_path = vault_root
        .join(".ligpit/ocr")
        .join(format!("{}.txt", file.sha256));
    let raw = String::from_utf8(read_file(&record_path)).expect("record utf8");
    assert!(raw.contains("code-check: 2\n"), "{raw}");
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
    let file = state.get_file(id).expect("file");
    let raw = String::from_utf8(read_file(
        &vault_root
            .join(".ligpit/ocr")
            .join(format!("{}.txt", file.sha256)),
    ))
    .expect("record utf8");
    assert!(raw.contains("code-check: 2\n"), "{raw}");
}

#[test]
fn could_not_check_after_two_tries_keeps_no_text_and_marks_the_record() {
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
        assert_eq!(preview.state, OcrState::NoText, "{label}");
        assert_eq!(
            preview.text, "",
            "{label}: no text is kept after a failed check"
        );
        assert!(
            state.search(sign_secret).expect("search").is_empty(),
            "{label}"
        );
        assert!(
            state.search("Keep this line").expect("search").is_empty(),
            "{label}: safe words are not kept either"
        );
        let file = state.get_file(id).expect("file");
        let raw = String::from_utf8(read_file(
            &vault_root
                .join(".ligpit/ocr")
                .join(format!("{}.txt", file.sha256)),
        ))
        .expect("record utf8");
        assert!(raw.contains("code-check: 2\n"), "{label}: {raw}");
        assert!(!raw.contains("Keep this line"), "{label}: {raw}");
        assert!(!raw.contains(sign_secret), "{label}: {raw}");
        ligpit_lib::qr_detect::testing::clear();
    }

    assert_eq!(ligpit_lib::ocr::queue::testing::could_not_check_count(), 3);

    // A reading without a secret sign keeps its words after a failed check,
    // and still carries the current mark.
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
    assert_eq!(preview.text, no_sign_text);
    assert_eq!(state.search("Receipt total").expect("search").len(), 1);
    let file = state.get_file(id).expect("file");
    let raw = String::from_utf8(read_file(
        &vault_root
            .join(".ligpit/ocr")
            .join(format!("{}.txt", file.sha256)),
    ))
    .expect("record utf8");
    assert!(raw.contains("code-check: 2\n"), "{raw}");
    assert!(raw.contains("has-code: no\n"), "{raw}");
    assert!(raw.contains(no_sign_text), "{raw}");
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
    assert_eq!(preview.state, OcrState::NoText);
    assert_eq!(preview.text, "");
    assert!(state.search(secret).expect("search").is_empty());
    let file = state.get_file(id).expect("file");
    let raw = String::from_utf8(read_file(
        &vault_root
            .join(".ligpit/ocr")
            .join(format!("{}.txt", file.sha256)),
    ))
    .expect("record utf8");
    assert!(raw.contains("code-check: 2\n"), "{raw}");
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
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 0);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 0);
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
    assert!(raw.contains("code-check: 2\n"), "{raw}");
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
    assert_eq!(header_lines[0], "engine: none");
    assert_eq!(header_lines[1], "state: no_text");
    assert_eq!(header_lines.len(), 4, "{header_lines:?}");
    assert_eq!(header_lines[2], "code-check: 2");
    assert_eq!(header_lines[3], "has-code: yes");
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

#[cfg(debug_assertions)]
#[test]
fn an_unmarked_mark_scan_does_not_mark_a_reading_replaced_after_its_header_was_read() {
    use ligpit_lib::db::Db;
    let _serial = serial();
    let temp = temp_dir("ligpit-q88-unmarked-mark-race");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let rel = "Inbox/race-paper.png";
    let image = RgbImage::from_pixel(24, 24, Rgb([230, 230, 230]));
    write_file(&vault_root.join(rel), &png_bytes(&image));
    let db = Db::open(&app_data).expect("db");
    vault::rebuild_index(&vault_root, &db).expect("first index");
    let sha = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row")
        .sha256;
    metadata::write_ocr_record_checked_with_rotation(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "Checked old reading words 8811".to_string(),
        },
        None,
        Some(metadata::OCR_CODE_CHECK_VERSION),
    )
    .expect("checked old record");
    vault::rebuild_index(&vault_root, &db).expect("index checked record");
    drop(db);
    {
        let conn = rusqlite::Connection::open(ligpit_lib::db::index_path(&app_data))
            .expect("index connection");
        conn.execute("DELETE FROM ocr_code_marks WHERE sha256 = ?1", [&sha])
            .expect("remove cached mark so the row needs checking");
    }
    let db = Arc::new(Db::open(&app_data).expect("reopen db"));
    let pause = ligpit_lib::ocr::queue::testing::pause_unmarked_scan_after_mark(&sha);
    let queue = ligpit_lib::ocr::OcrQueue::with_engine(
        &vault_root,
        db,
        TextEngine::new("SHOULD NOT RUN 8822"),
    )
    .expect("queue");
    assert!(
        pause.wait_started(WAIT_TIMEOUT),
        "the background scan should read the header and pause before taking its stamp"
    );
    metadata::write_ocr_record(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "Replaced unmarked reading words 8822 with more text".to_string(),
        },
    )
    .expect("replace record while paused");
    pause.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    queue.shutdown();
    let conn = rusqlite::Connection::open(ligpit_lib::db::index_path(&app_data))
        .expect("index connection");
    let marks: Vec<i64> = conn
        .prepare("SELECT code_check FROM ocr_code_marks WHERE sha256 = ?1")
        .expect("prepare marks")
        .query_map([&sha], |row| row.get(0))
        .expect("query marks")
        .map(|row| row.expect("mark"))
        .collect();
    assert!(
        marks.is_empty(),
        "a reading replaced after its header was read must not receive a checked mark: {marks:?}"
    );
    let _ = fs::read(metadata::ocr_path(&vault_root, &sha)).expect("new record readable");
}

#[test]
fn a_dropped_paper_is_read_before_the_old_code_check_work() {
    const OLD: usize = 120;
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-new-before-old");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    for i in 0..OLD {
        let picture = RgbImage::from_pixel(20 + i as u32, 20, Rgb([240, 240, 240]));
        write_file(
            &vault_root.join(format!("Inbox/old-{i:03}.png")),
            &png_bytes(&picture),
        );
    }
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("rebuild");
    let old_hashes: Vec<String> = db
        .files()
        .expect("files")
        .into_iter()
        .map(|row| row.sha256)
        .collect();
    for hash in &old_hashes {
        metadata::write_ocr_record(
            &vault_root,
            hash,
            &OcrRecord {
                engine: Some("mock".to_string()),
                state: "done".to_string(),
                text: "Older invented line".to_string(),
            },
        )
        .expect("unmarked old record");
    }
    vault::rebuild_index(&vault_root, &db).expect("rebuild unmarked");

    // Holds the old work at its first saves until the new paper is in line.
    let gate = metadata::lock_rotation_gate();
    let engine = GatedEngine::new("New paper words 4410");
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue");
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let new_path = vault_root.join("Inbox/new-paper.png");
    write_file(
        &new_path,
        &png_bytes(&RgbImage::from_pixel(300, 40, Rgb([235, 235, 235]))),
    );
    queue.enqueue(vec![new_path]);
    assert_eq!(queue.progress().total, 1, "old work is not counted");
    drop(gate);
    assert!(engine.wait_entered(1), "the new paper is read");
    let unchecked = old_hashes
        .iter()
        .filter(|hash| {
            metadata::read_ocr_record_mark(&vault_root, hash).expect("mark")
                == metadata::OcrRecordMark::Unmarked
        })
        .count();
    engine.release();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert!(
        unchecked >= OLD - 8,
        "the new paper waited behind old work: {unchecked} of {OLD} left"
    );
}

#[cfg(unix)]
#[test]
fn closing_midway_through_the_old_code_check_goes_on_where_it_was() {
    use std::os::unix::fs::MetadataExt;
    const OLD: usize = 120;
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-old-midway");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    for i in 0..OLD {
        let picture = RgbImage::from_pixel(20 + i as u32, 20, Rgb([240, 240, 240]));
        write_file(
            &vault_root.join(format!("Inbox/old-{i:03}.png")),
            &png_bytes(&picture),
        );
    }
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("rebuild");
    let hashes: Vec<String> = db
        .files()
        .expect("files")
        .into_iter()
        .map(|row| row.sha256)
        .collect();
    for hash in &hashes {
        metadata::write_ocr_record(
            &vault_root,
            hash,
            &OcrRecord {
                engine: Some("mock".to_string()),
                state: "done".to_string(),
                text: "Older invented line".to_string(),
            },
        )
        .expect("unmarked old record");
    }
    vault::rebuild_index(&vault_root, &db).expect("rebuild unmarked");
    let checked = || -> Vec<(PathBuf, u64)> {
        hashes
            .iter()
            .filter(|hash| {
                metadata::read_ocr_record_mark(&vault_root, hash).expect("mark")
                    != metadata::OcrRecordMark::Unmarked
            })
            .map(|hash| {
                let path = vault_root.join(".ligpit/ocr").join(format!("{hash}.txt"));
                let id = fs::metadata(&path).expect("record").ino();
                (path, id)
            })
            .collect()
    };
    let engine = TextEngine::new("SHOULD NOT RUN 0009");
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue");
    let start = std::time::Instant::now();
    while checked().len() < 5 {
        assert!(start.elapsed() < WAIT_TIMEOUT);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    queue.shutdown();
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    drop(queue);
    let before = checked();
    assert!(before.len() < OLD, "closed midway");

    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue again");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(checked().len(), OLD);
    for (path, id) in before {
        assert_eq!(
            fs::metadata(&path).expect("record").ino(),
            id,
            "checked once"
        );
    }
    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        0,
        "no paper is read again"
    );
    for row in db.files().expect("files") {
        assert_eq!(row.ocr_state, "done");
    }
    drop(queue);
}

#[test]
fn a_second_reading_of_a_copied_code_paper_keeps_its_code_mark() {
    let _serial = serial();
    for (index, first_name) in ["original.png", "copy.png"].into_iter().enumerate() {
        let second_name = if first_name == "original.png" {
            "copy.png"
        } else {
            "original.png"
        };
        let temp = temp_dir(&format!("ligpit-qr-copy-mark-{index}"));
        let app_data = temp.path().join("app-data");
        let vault_root = temp.path().join("Vault");
        vault::create_vault(&vault_root).expect("vault");
        let bytes = png_bytes(&square_qr_page(
            "https://example.invalid/invented-copy-code-8842",
            6,
        ));
        let first_path = vault_root.join("Inbox").join(first_name);
        let second_path = vault_root.join("Inbox").join(second_name);
        write_file(&first_path, &bytes);
        let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
        vault::rebuild_index(&vault_root, &db).expect("index first");
        let engine = TextEngine::new("Saved words beside the code 8842");
        let queue =
            ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
                .expect("queue");
        assert!(queue.wait_until_idle(WAIT_TIMEOUT));
        let sha = ligpit_lib::fsops::sha256_file(&first_path).expect("hash");
        let record_path = vault_root.join(".ligpit/ocr").join(format!("{sha}.txt"));
        let raw = String::from_utf8(read_file(&record_path)).expect("record utf8");
        assert!(
            raw.contains("has-code: yes\n"),
            "{first_name} read first: {raw}"
        );
        write_file(&second_path, &bytes);
        vault::rebuild_index(&vault_root, &db).expect("index second");
        queue.enqueue(vec![second_path.clone()]);
        assert!(queue.wait_until_idle(WAIT_TIMEOUT));
        let raw = String::from_utf8(read_file(&record_path)).expect("record utf8");
        assert!(
            raw.contains("has-code: yes\n"),
            "{first_name} then {second_name}: {raw}"
        );
        assert_eq!(
            engine.calls.load(Ordering::SeqCst),
            1,
            "the copy reuses the saved words"
        );
        let saved = metadata::read_ocr_record(&vault_root, &sha)
            .expect("record read")
            .expect("record present");
        assert!(
            saved.text.contains("Saved words beside the code 8842"),
            "{first_name} then {second_name}: {}",
            saved.text
        );
    }
}

#[test]
fn a_second_reading_of_a_cached_sign_in_code_keeps_its_filed_record_flag() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-cached-signin-flag");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let secret = "COPYOTPSECRET6731";
    let payload = format!("otpauth://totp/Sample:copy?secret={secret}&issuer=Sample");
    let bytes = png_bytes(&square_qr_page(&payload, 6));
    let rel = "QR Codes/SignInCode/setup.png";
    let filed_path = vault_root.join(rel);
    write_file(&filed_path, &bytes);
    let sha = ligpit_lib::fsops::sha256_file(&filed_path).expect("hash");
    let filed = QrRecord {
        version: QR_RECORD_VERSION,
        sha256: sha.clone(),
        last_known_rel_path: rel.to_string(),
        kind: QrKind::SignInCode,
        person_label: Some("Sample".to_string()),
        app_label: None,
        masked_details: Vec::new(),
        marks: Marks::default(),
        contains_sign_in_code: Some(true),
    };
    qr::write_record(&vault_root, &filed).expect("filed record");
    metadata::write_ocr_record_checked_with_qr(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "no_text".to_string(),
            text: String::new(),
        },
        None,
        Some(metadata::OCR_CODE_CHECK_VERSION),
        Some(true),
    )
    .expect("checked saved reading");
    let copy_path = vault_root.join("Inbox/copy.png");
    write_file(&copy_path, &bytes);
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("index");
    let engine = TextEngine::new("SHOULD NOT RUN 6731");
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue");
    queue.enqueue(vec![copy_path]);
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        0,
        "the checked saved reading is reused"
    );
    let after = qr::read_record(&vault_root, &sha)
        .expect("record read")
        .expect("record present");
    assert_eq!(
        after.contains_sign_in_code,
        Some(true),
        "the second reading cleared the filed sign-in record flag"
    );
    let record_path = vault_root.join(".ligpit/ocr").join(format!("{sha}.txt"));
    let raw = String::from_utf8(read_file(&record_path)).expect("record utf8");
    assert!(raw.contains("has-code: yes\n"), "second read: {raw}");
}

#[test]
fn read_again_during_old_code_check_reads_new_words_once() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-read-again-old-check");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = TextEngine::new("NEW WORDS AFTER PRESS 8821");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    let rel = "Inbox/old-check.png";
    let picture = RgbImage::from_pixel(320, 240, Rgb([245, 245, 240]));
    let path = vault_root.join(rel);
    write_file(&path, &png_bytes(&picture));
    let sha = ligpit_lib::fsops::sha256_file(&path).expect("hash");
    metadata::write_ocr_record(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "OLD SAVED WORDS 4159".to_string(),
        },
    )
    .expect("old record");
    let gate = metadata::lock_rotation_gate();
    ligpit_lib::ocr::testing::reset_activity();
    state.rebuild_index().expect("rebuild");
    let started = std::time::Instant::now();
    while ligpit_lib::qr_detect::testing::finder_runs_for(320, 240) == 0 {
        assert!(
            started.elapsed() < WAIT_TIMEOUT,
            "the old code check did not start"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let id = state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|row| row.path.ends_with("old-check.png"))
        .expect("row")
        .id;
    state.read_again(id).expect("read again during old check");
    drop(gate);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        1,
        "one press runs the reader once"
    );
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.text, "NEW WORDS AFTER PRESS 8821");
    let saved = metadata::read_ocr_record(&vault_root, &sha)
        .expect("record read")
        .expect("record present");
    assert_eq!(saved.text, "NEW WORDS AFTER PRESS 8821");
    assert_eq!(
        state.search("NEW WORDS AFTER PRESS").expect("search").len(),
        1
    );
    assert!(state
        .search("OLD SAVED WORDS")
        .expect("old search")
        .is_empty());
}

#[test]
fn read_again_after_old_check_started_but_before_its_force_read_runs_once() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-read-again-old-check-early");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = TextEngine::new("NEW WORDS AFTER EARLY PRESS 9937");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    let rel = "Inbox/old-check.png";
    let picture = RgbImage::from_pixel(320, 240, Rgb([245, 245, 240]));
    let path = vault_root.join(rel);
    write_file(&path, &png_bytes(&picture));
    let sha = ligpit_lib::fsops::sha256_file(&path).expect("hash");
    metadata::write_ocr_record(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "OLD SAVED WORDS 7241".to_string(),
        },
    )
    .expect("old record");
    let pause = ligpit_lib::ocr::queue::testing::pause_before_force_read(&path);
    ligpit_lib::ocr::testing::reset_activity();
    state.rebuild_index().expect("rebuild");
    assert!(
        pause.wait_started(WAIT_TIMEOUT),
        "the old code check did not start"
    );
    let id = state
        .list_inbox()
        .expect("inbox")
        .into_iter()
        .find(|row| row.path.ends_with("old-check.png"))
        .expect("row")
        .id;
    state
        .read_again(id)
        .expect("read again after the old check became active");
    pause.release();
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        1,
        "one press runs the reader once"
    );
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.text, "NEW WORDS AFTER EARLY PRESS 9937");
    let saved = metadata::read_ocr_record(&vault_root, &sha)
        .expect("record read")
        .expect("record present");
    assert_eq!(saved.text, "NEW WORDS AFTER EARLY PRESS 9937");
    assert_eq!(
        state
            .search("NEW WORDS AFTER EARLY PRESS")
            .expect("search")
            .len(),
        1
    );
    assert!(state
        .search("OLD SAVED WORDS")
        .expect("old search")
        .is_empty());
}

#[test]
fn unsure_scan_of_ordinary_receipt_keeps_all_words_and_state_done() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let receipt = "Receipt total 27.40\nThank you for shopping today";
    for (label, error) in [
        ("too-slow", ligpit_lib::qr_detect::DetectError::TooSlow),
        ("failed", ligpit_lib::qr_detect::DetectError::Failed),
    ] {
        let temp = temp_dir(&format!("ligpit-qr-unsure-receipt-{label}"));
        let app_data = temp.path().join("app-data");
        let vault_root = temp.path().join("Vault");
        let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
        ligpit_lib::qr_detect::testing::clear();
        ligpit_lib::qr_detect::testing::fail_size(137, 89, error);
        ligpit_lib::qr_detect::testing::fail_size(69, 45, error);
        let engine = TextEngine::new(receipt);
        let state = AppState::new(&app_data, engine.clone());
        state.vault_choose(&vault_root).expect("choose vault");
        let source = temp.path().join("receipt.png");
        write_file(&source, &png_bytes(&image));
        let imported = state
            .import_paths(vec![source.to_string_lossy().into_owned()])
            .expect("import");
        let id = imported[0].id.expect("id");
        assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
        assert_eq!(engine.calls.load(Ordering::SeqCst), 1, "{label}");
        let preview = state.get_preview_text(id).expect("preview");
        assert_eq!(preview.state, OcrState::Done, "{label}");
        assert_eq!(preview.text, receipt, "{label}");
        assert_eq!(
            state.search("Receipt total").expect("search total").len(),
            1,
            "{label}"
        );
        assert_eq!(
            state.search("Thank you").expect("search thanks").len(),
            1,
            "{label}"
        );
        let file = state.get_file(id).expect("file");
        let raw = String::from_utf8(read_file(&metadata::ocr_path(&vault_root, &file.sha256)))
            .expect("record utf8");
        assert!(raw.contains("state: done\n"), "{label}: {raw}");
        assert!(raw.contains("code-check: 2\n"), "{label}: {raw}");
        assert!(raw.contains("has-code: no\n"), "{label}: {raw}");
        assert!(raw.contains(receipt), "{label}: {raw}");
        ligpit_lib::qr_detect::testing::clear();
    }
}

#[test]
fn unsure_scan_drops_password_lines_and_next_value_but_keeps_other_words() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let inline_secret = "LocalWifiPass42";
    let next_line_secret = "NextLineValue84";
    let text = format!(
        "Receipt total 31.20\nWiFi password: {inline_secret}\nKeep this line\nNetwork password:\n{next_line_secret}\nThank you for shopping"
    );
    let expected = "Receipt total 31.20\nKeep this line\nThank you for shopping";
    for (label, error) in [
        ("too-slow", ligpit_lib::qr_detect::DetectError::TooSlow),
        ("failed", ligpit_lib::qr_detect::DetectError::Failed),
    ] {
        let temp = temp_dir(&format!("ligpit-qr-unsure-password-{label}"));
        let app_data = temp.path().join("app-data");
        let vault_root = temp.path().join("Vault");
        let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
        ligpit_lib::qr_detect::testing::clear();
        ligpit_lib::qr_detect::testing::fail_size(137, 89, error);
        ligpit_lib::qr_detect::testing::fail_size(69, 45, error);
        let engine = TextEngine::new(&text);
        let state = AppState::new(&app_data, engine.clone());
        state.vault_choose(&vault_root).expect("choose vault");
        let source = temp.path().join("password.png");
        write_file(&source, &png_bytes(&image));
        let imported = state
            .import_paths(vec![source.to_string_lossy().into_owned()])
            .expect("import");
        let id = imported[0].id.expect("id");
        assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
        let preview = state.get_preview_text(id).expect("preview");
        assert_eq!(preview.state, OcrState::Done, "{label}");
        assert_eq!(preview.text, expected, "{label}");
        assert!(
            !preview.text.to_ascii_lowercase().contains("password"),
            "{label}"
        );
        assert!(!preview.text.contains(inline_secret), "{label}");
        assert!(!preview.text.contains(next_line_secret), "{label}");
        assert_eq!(
            state.search("Keep this line").expect("search kept").len(),
            1,
            "{label}"
        );
        assert_eq!(
            state.search("Thank you").expect("search thanks").len(),
            1,
            "{label}"
        );
        assert!(
            state
                .search(inline_secret)
                .expect("search inline")
                .is_empty(),
            "{label}"
        );
        assert!(
            state
                .search(next_line_secret)
                .expect("search next")
                .is_empty(),
            "{label}"
        );
        let file = state.get_file(id).expect("file");
        let raw = String::from_utf8(read_file(&metadata::ocr_path(&vault_root, &file.sha256)))
            .expect("record utf8");
        assert!(raw.contains("code-check: 2\n"), "{label}: {raw}");
        assert!(raw.contains("has-code: no\n"), "{label}: {raw}");
        assert!(!raw.contains(inline_secret), "{label}: {raw}");
        assert!(!raw.contains(next_line_secret), "{label}: {raw}");
        assert!(raw.contains(expected), "{label}: {raw}");
        ligpit_lib::qr_detect::testing::clear();
    }
}

#[test]
fn unsure_scan_keeps_sc_pwd_receipt_fields_and_drops_wifi_password() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let inline_secret = "LocalWifiPass42";
    let next_line_secret = "NextLineValue84";
    let receipt_secret = "ReceiptSecret99";
    let text = format!(
        "Receipt total 571.20\nSC/PWD ID No.: ____\nSC/PWD Name: ____\nSC/PWD Signature: ____\nSC/PWD Discount: ____\nSC/PWD password: {receipt_secret}\nWiFi password: {inline_secret}\nKeep this line\nNetwork password:\n{next_line_secret}\nThank you for shopping"
    );
    let expected = "Receipt total 571.20\nSC/PWD ID No.: ____\nSC/PWD Name: ____\nSC/PWD Signature: ____\nSC/PWD Discount: ____\nKeep this line\nThank you for shopping";
    for (label, error) in [
        ("too-slow", ligpit_lib::qr_detect::DetectError::TooSlow),
        ("failed", ligpit_lib::qr_detect::DetectError::Failed),
    ] {
        let temp = temp_dir(&format!("ligpit-qr-unsure-sc-pwd-{label}"));
        let app_data = temp.path().join("app-data");
        let vault_root = temp.path().join("Vault");
        let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
        ligpit_lib::qr_detect::testing::clear();
        ligpit_lib::qr_detect::testing::fail_size(137, 89, error);
        ligpit_lib::qr_detect::testing::fail_size(69, 45, error);
        let engine = TextEngine::new(&text);
        let state = AppState::new(&app_data, engine.clone());
        state.vault_choose(&vault_root).expect("choose vault");
        let source = temp.path().join("sc-pwd.png");
        write_file(&source, &png_bytes(&image));
        let imported = state
            .import_paths(vec![source.to_string_lossy().into_owned()])
            .expect("import");
        let id = imported[0].id.expect("id");
        assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
        let preview = state.get_preview_text(id).expect("preview");
        assert_eq!(preview.state, OcrState::Done, "{label}");
        assert_eq!(preview.text, expected, "{label}");
        assert!(!preview.text.contains(inline_secret), "{label}");
        assert!(!preview.text.contains(next_line_secret), "{label}");
        assert!(!preview.text.contains(receipt_secret), "{label}");
        assert_eq!(
            state
                .search("SC/PWD Discount")
                .expect("search discount")
                .len(),
            1,
            "{label}"
        );
        let file = state.get_file(id).expect("file");
        let raw = String::from_utf8(read_file(&metadata::ocr_path(&vault_root, &file.sha256)))
            .expect("record utf8");
        assert!(raw.contains("code-check: 2\n"), "{label}: {raw}");
        assert!(raw.contains("has-code: no\n"), "{label}: {raw}");
        assert!(!raw.contains(inline_secret), "{label}: {raw}");
        assert!(!raw.contains(next_line_secret), "{label}: {raw}");
        assert!(!raw.contains(receipt_secret), "{label}: {raw}");
        assert!(raw.contains(expected), "{label}: {raw}");
        ligpit_lib::qr_detect::testing::clear();
    }
}

#[test]
fn unsure_scan_with_setup_key_still_withholds_all_words() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let secret = "INVENTEDUNSUREKEY5521";
    let text = format!("Setup key {secret}\nSafe words beside the key");
    for (label, error) in [
        ("too-slow", ligpit_lib::qr_detect::DetectError::TooSlow),
        ("failed", ligpit_lib::qr_detect::DetectError::Failed),
    ] {
        let temp = temp_dir(&format!("ligpit-qr-unsure-setup-key-{label}"));
        let app_data = temp.path().join("app-data");
        let vault_root = temp.path().join("Vault");
        let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
        ligpit_lib::qr_detect::testing::clear();
        ligpit_lib::qr_detect::testing::fail_size(137, 89, error);
        ligpit_lib::qr_detect::testing::fail_size(69, 45, error);
        let engine = TextEngine::new(&text);
        let state = AppState::new(&app_data, engine.clone());
        state.vault_choose(&vault_root).expect("choose vault");
        let source = temp.path().join("setup-key.png");
        write_file(&source, &png_bytes(&image));
        let imported = state
            .import_paths(vec![source.to_string_lossy().into_owned()])
            .expect("import");
        let id = imported[0].id.expect("id");
        assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
        assert_eq!(engine.calls.load(Ordering::SeqCst), 1, "{label}");
        let preview = state.get_preview_text(id).expect("preview");
        assert_eq!(preview.state, OcrState::NoText, "{label}");
        assert_eq!(preview.text, "", "{label}");
        assert!(
            state.search(secret).expect("search secret").is_empty(),
            "{label}"
        );
        assert!(
            state.search("Safe words").expect("search safe").is_empty(),
            "{label}"
        );
        let file = state.get_file(id).expect("file");
        let raw = String::from_utf8(read_file(&metadata::ocr_path(&vault_root, &file.sha256)))
            .expect("record utf8");
        assert!(raw.contains("state: no_text\n"), "{label}: {raw}");
        assert!(raw.contains("code-check: 2\n"), "{label}: {raw}");
        assert!(raw.contains("has-code: no\n"), "{label}: {raw}");
        assert!(!raw.contains(secret), "{label}: {raw}");
        assert!(!raw.contains("Safe words"), "{label}: {raw}");
        ligpit_lib::qr_detect::testing::clear();
    }
}

#[test]
fn mixed_pdf_with_unsure_page_and_wifi_code_keeps_words_and_drops_password() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let temp = temp_dir("ligpit-qr-mixed-pdf-unsure");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let wifi_secret = "MIXEDPDFWIFI7721";
    let payload = format!("WIFI:T:WPA;S:MixedNet;P:{wifi_secret};;");
    let wifi_picture = square_qr_page(&payload, 6);
    let blank_picture = RgbImage::from_pixel(120, 80, Rgb([210, 220, 230]));
    let page_one_line = "Sample Hardware receipt number 8842 dated March 14 with a claw hammer, sandpaper, two paint brushes and a small bag of nails. Total paid 42.10 thanks for shopping with us today and have a pleasant afternoon.";
    let page_two_line = "Sample Community Library notice number 7719 dated April 02 says the reading room closes early on Friday for floor cleaning and all borrowed books may be returned at the front desk.";
    let page_one_lines = [
        page_one_line,
        "Password is MixedPageOne42",
        "Closing line one",
    ];
    let page_two_lines = [
        page_two_line,
        "Password is MixedPageTwo84",
        "Closing line two",
    ];
    let pdf = text_picture_pdf_pages(&[
        (&page_one_lines, &blank_picture, [60, 300, 180, 120]),
        (&page_two_lines, &wifi_picture, [60, 300, 220, 220]),
    ]);
    let rects =
        ligpit_lib::pdf::in_process::page_picture_rects(&pdf, 0).expect("page one picture rects");
    assert_eq!(rects.len(), 1, "one picture on page one");
    let rendered = ligpit_lib::pdf::in_process::render_picture_rect(
        &pdf,
        0,
        rects[0],
        ligpit_lib::ocr::PDF_RENDER_DPI,
    )
    .expect("render page one picture");
    let (width, height) = (rendered.width(), rendered.height());
    ligpit_lib::qr_detect::testing::clear();
    ligpit_lib::qr_detect::testing::fail_size(
        width,
        height,
        ligpit_lib::qr_detect::DetectError::TooSlow,
    );
    ligpit_lib::qr_detect::testing::fail_size(
        width.div_ceil(2),
        height.div_ceil(2),
        ligpit_lib::qr_detect::DetectError::TooSlow,
    );
    let engine = TextEngine::new("ENGINE SHOULD NOT RUN 7722");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    let source = temp.path().join("mixed.pdf");
    write_file(&source, &pdf);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 2);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 2);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert!(
        preview.text.contains("Sample Hardware receipt"),
        "{}",
        preview.text
    );
    assert!(
        preview.text.contains("Closing line one"),
        "{}",
        preview.text
    );
    assert!(
        preview.text.contains("Sample Community Library"),
        "{}",
        preview.text
    );
    assert!(
        preview.text.contains("Closing line two"),
        "{}",
        preview.text
    );
    assert!(
        !preview.text.to_ascii_lowercase().contains("password"),
        "{}",
        preview.text
    );
    assert!(!preview.text.contains("MixedPageOne42"), "{}", preview.text);
    assert!(!preview.text.contains("MixedPageTwo84"), "{}", preview.text);
    assert!(!preview.text.contains(wifi_secret), "{}", preview.text);
    assert_eq!(state.search("Hardware").expect("search hardware").len(), 1);
    assert_eq!(
        state
            .search("Closing line two")
            .expect("search closing")
            .len(),
        1
    );
    assert!(state
        .search(wifi_secret)
        .expect("search wifi secret")
        .is_empty());
    assert!(state
        .search("MixedPageOne42")
        .expect("search page one secret")
        .is_empty());
    assert!(state
        .search("MixedPageTwo84")
        .expect("search page two secret")
        .is_empty());
    let file = state.get_file(id).expect("file");
    let raw = String::from_utf8(read_file(&metadata::ocr_path(&vault_root, &file.sha256)))
        .expect("record utf8");
    assert!(raw.contains("code-check: 2\n"), "{raw}");
    assert!(raw.contains("has-code: yes\n"), "{raw}");
    assert!(!raw.contains("password:"), "{raw}");
    assert!(!raw.contains("Password is"), "{raw}");
    assert!(!raw.contains("MixedPageOne42"), "{raw}");
    assert!(!raw.contains("MixedPageTwo84"), "{raw}");
    assert!(!raw.contains(wifi_secret), "{raw}");
}

#[test]
fn unsure_scan_keeps_pwd_discount_id_and_person_lines_and_lines_after_them() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let text = [
        "SAMPLE RECEIPT",
        "SC/PWD Discount",
        "After SC PWD Discount",
        "PWD Discount:",
        "After PWD Discount",
        "PWD ID No:",
        "After PWD ID",
        "Less: PWD 20%",
        "After Less PWD",
        "Senior/PWD Disc",
        "After Senior PWD",
        "SC/PWD/NAAC/SP",
        "After SC PWD NAAC SP",
        "Less SC-PWD",
        "After Less SC PWD",
        "SC / PWD ID No.",
        "After SC spaced PWD ID",
        "TIN / PWD ID",
        "After TIN PWD ID",
        "PWD Name:",
        "After PWD Name",
        "Scpwd Disc",
        "After Scpwd Disc",
        "PWD:",
        "After bare PWD",
        "pwd:",
        "After lower pwd",
        "PW:",
        "After bare PW",
        "Thank you",
    ]
    .join("\n");
    let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
    ligpit_lib::qr_detect::testing::clear();
    ligpit_lib::qr_detect::testing::fail_size(137, 89, ligpit_lib::qr_detect::DetectError::TooSlow);
    ligpit_lib::qr_detect::testing::fail_size(69, 45, ligpit_lib::qr_detect::DetectError::TooSlow);
    let (_temp, state, id) = import_text_image("pwd-kept-receipt", &text, &image);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, text);
    assert_eq!(state.search("After PWD Name").expect("search").len(), 1);
    assert_eq!(state.search("After bare PWD").expect("search").len(), 1);
}

#[test]
fn unsure_scan_keeps_pwd_lines_with_discount_or_person_signs_near_network_words() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let text = [
        "Sample counter",
        "WiFi PWD SC",
        "After sc",
        "Wi-Fi PW senior",
        "After senior",
        "WLAN PWD osca",
        "After osca",
        "Network PW naac",
        "After naac",
        "SSID PWD solo parent",
        "After solo parent",
        "Internet PW discount",
        "After discount",
        "Router PWD disc",
        "After disc",
        "Hotspot PW less",
        "After less",
        "WiFi PWD id",
        "After id",
        "WiFi PW name",
        "After name",
        "WiFi PWD signature",
        "After signature",
        "WiFi PW vat",
        "After vat",
        "WiFi PWD exempt",
        "After exempt",
        "WiFi PW 20%",
        "After percent",
        "Network",
        "PWD senior citizen",
        "After senior context",
        "End",
    ]
    .join("\n");
    let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
    ligpit_lib::qr_detect::testing::clear();
    ligpit_lib::qr_detect::testing::fail_size(137, 89, ligpit_lib::qr_detect::DetectError::TooSlow);
    ligpit_lib::qr_detect::testing::fail_size(69, 45, ligpit_lib::qr_detect::DetectError::TooSlow);
    let (_temp, state, id) = import_text_image("pwd-discount-signs", &text, &image);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, text);
}

#[test]
fn unsure_scan_keeps_bare_pwd_and_pw_without_network_context_and_keeps_next_line() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let text = [
        "Receipt note",
        "PWD: public note one",
        "PW: public note two",
        "pw: public note three",
        "pw = public note four",
        "PWD:",
        "next safe line",
        "Pw: mixed case note",
        "After mixed",
        "Thank you",
    ]
    .join("\n");
    let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
    ligpit_lib::qr_detect::testing::clear();
    ligpit_lib::qr_detect::testing::fail_size(137, 89, ligpit_lib::qr_detect::DetectError::TooSlow);
    ligpit_lib::qr_detect::testing::fail_size(69, 45, ligpit_lib::qr_detect::DetectError::TooSlow);
    let (_temp, state, id) = import_text_image("pwd-kept-bare", &text, &image);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, text);
}

#[test]
fn unsure_scan_hides_bare_pwd_and_pw_near_every_network_sign() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let text = [
        "Safe start",
        "wifi PWD: HiddenNetOne",
        "Keep one",
        "wi-fi pwd: HiddenNetTwo",
        "Keep two",
        "wi fi PW: HiddenNetThree",
        "Keep three",
        "wlan pw = HiddenNetFour",
        "Keep four",
        "network pw: HiddenNetFive",
        "Keep five",
        "ssid PWD: HiddenNetSix",
        "Keep six",
        "internet PWD: HiddenNetSeven",
        "Keep seven",
        "router pw = HiddenNetEight",
        "Keep eight",
        "hotspot PWD: HiddenNetNine",
        "Keep nine",
        "Safe end",
        "Bare PWD: PublicNote",
        "After bare note",
    ]
    .join("\n");
    let expected = [
        "Safe start",
        "Keep one",
        "Keep two",
        "Keep three",
        "Keep four",
        "Keep five",
        "Keep six",
        "Keep seven",
        "Keep eight",
        "Keep nine",
        "Safe end",
        "Bare PWD: PublicNote",
        "After bare note",
    ]
    .join("\n");
    let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
    ligpit_lib::qr_detect::testing::clear();
    ligpit_lib::qr_detect::testing::fail_size(137, 89, ligpit_lib::qr_detect::DetectError::TooSlow);
    ligpit_lib::qr_detect::testing::fail_size(69, 45, ligpit_lib::qr_detect::DetectError::TooSlow);
    let (_temp, state, id) = import_text_image("pwd-network-signs", &text, &image);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, expected);
}

#[test]
fn unsure_scan_uses_two_previous_and_next_non_empty_lines_for_network_context() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let text = [
        "Safe start",
        "SSID: Sample Cafe",
        "PWD: HiddenPrevOne",
        "Keep prev one",
        "Flush one",
        "Flush two",
        "Flush three",
        "Router setup",
        "Note between",
        "PW: HiddenPrevTwo",
        "Keep prev two",
        "Flush four",
        "Flush five",
        "Flush six",
        "Internet",
        "",
        "PWD: HiddenPrevBlank",
        "Keep blank prev",
        "Flush seven",
        "Flush eight",
        "Flush nine",
        "SSID: Cafe",
        "PWD:",
        "HiddenContinuation",
        "Keep continuation",
        "Flush ten",
        "Flush eleven",
        "Flush twelve",
        "Before next",
        "PWD: HiddenNext",
        "WLAN",
        "Keep next",
        "Flush thirteen",
        "Flush fourteen",
        "Flush fifteen",
        "Before next blank",
        "pw: HiddenNextBlank",
        "",
        "Wi-Fi",
        "Keep next blank",
        "Flush sixteen",
        "Flush seventeen",
        "Flush eighteen",
        "Before equals",
        "pw = HiddenNextEquals",
        "Hotspot",
        "Keep equals",
        "Flush nineteen",
        "Flush twenty",
        "Flush twentyone",
        "WiFi",
        "Neutral one",
        "Neutral two",
        "PWD: SafeTooFar",
        "Keep too far",
        "Flush twentytwo",
        "Flush twentythree",
        "Flush twentyfour",
        "PWD: SafeNextTooFar",
        "Neutral next",
        "WiFi",
        "Keep next too far",
        "Safe end",
    ]
    .join("\n");
    let expected = [
        "Safe start",
        "SSID: Sample Cafe",
        "Keep prev one",
        "Flush one",
        "Flush two",
        "Flush three",
        "Router setup",
        "Note between",
        "Keep prev two",
        "Flush four",
        "Flush five",
        "Flush six",
        "Internet",
        "",
        "Keep blank prev",
        "Flush seven",
        "Flush eight",
        "Flush nine",
        "SSID: Cafe",
        "Keep continuation",
        "Flush ten",
        "Flush eleven",
        "Flush twelve",
        "Before next",
        "WLAN",
        "Keep next",
        "Flush thirteen",
        "Flush fourteen",
        "Flush fifteen",
        "Before next blank",
        "",
        "Wi-Fi",
        "Keep next blank",
        "Flush sixteen",
        "Flush seventeen",
        "Flush eighteen",
        "Before equals",
        "Hotspot",
        "Keep equals",
        "Flush nineteen",
        "Flush twenty",
        "Flush twentyone",
        "WiFi",
        "Neutral one",
        "Neutral two",
        "PWD: SafeTooFar",
        "Keep too far",
        "Flush twentytwo",
        "Flush twentythree",
        "Flush twentyfour",
        "PWD: SafeNextTooFar",
        "Neutral next",
        "WiFi",
        "Keep next too far",
        "Safe end",
    ]
    .join("\n");
    let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
    ligpit_lib::qr_detect::testing::clear();
    ligpit_lib::qr_detect::testing::fail_size(137, 89, ligpit_lib::qr_detect::DetectError::TooSlow);
    ligpit_lib::qr_detect::testing::fail_size(69, 45, ligpit_lib::qr_detect::DetectError::TooSlow);
    let (_temp, state, id) = import_text_image("pwd-network-context", &text, &image);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, expected);
}

#[test]
fn unsure_scan_hides_strong_password_names_in_any_form_without_network_context() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let text = [
        "Before strong",
        "Password: StrongHiddenOne",
        "Keep one",
        "Pass Phrase: StrongHiddenTwo",
        "Keep two",
        "Pass Word = StrongHiddenThree",
        "Keep three",
        "Passcode StrongHiddenFour",
        "Keep four",
        "Pass Code: StrongHiddenFive",
        "Keep five",
        "pass: StrongHiddenSix",
        "Keep six",
        "pass = StrongHiddenSeven",
        "Keep seven",
        "pass is StrongHiddenEight",
        "Keep eight",
        "Network password:",
        "StrongNextLine",
        "Keep nine",
        "Safe end",
    ]
    .join("\n");
    let expected = [
        "Before strong",
        "Keep one",
        "Keep two",
        "Keep three",
        "Keep four",
        "Keep five",
        "Keep six",
        "Keep seven",
        "Keep eight",
        "Keep nine",
        "Safe end",
    ]
    .join("\n");
    let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
    ligpit_lib::qr_detect::testing::clear();
    ligpit_lib::qr_detect::testing::fail_size(137, 89, ligpit_lib::qr_detect::DetectError::TooSlow);
    ligpit_lib::qr_detect::testing::fail_size(69, 45, ligpit_lib::qr_detect::DetectError::TooSlow);
    let (_temp, state, id) = import_text_image("pwd-strong-names", &text, &image);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, expected);
}

#[test]
fn unsure_scan_pwd_discount_and_id_before_total_keep_lines_and_read_amount() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
    for (label, text) in [
        (
            "pwd-discount",
            "SAMPLE RECEIPT\nPWD Discount:\n\nTOTAL 237.00\nCASH 250.00\nCHANGE 13.00",
        ),
        (
            "sc-pwd-id",
            "SAMPLE RECEIPT\nSC/PWD ID No:\nTOTAL 237.00\nCASH 250.00\nCHANGE 13.00",
        ),
    ] {
        ligpit_lib::qr_detect::testing::clear();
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
        let (temp, state, id) = import_text_image(label, text, &image);
        let preview = state.get_preview_text(id).expect("preview");
        assert_eq!(preview.state, OcrState::Done, "{label}");
        assert_eq!(preview.text, text, "{label}");
        assert!(preview.text.contains("TOTAL 237.00"), "{label}");
        state
            .file_file(
                id,
                FileEdits {
                    shelf: Some("Receipts".to_string()),
                    ..FileEdits::default()
                },
            )
            .expect("file receipt");
        assert!(state.wait_until_money_idle(WAIT_TIMEOUT), "{label}");
        let file = state.get_file(id).expect("file");
        let record = money::read(&temp.path().join("Vault"), &file.sha256)
            .expect("money read")
            .expect("money record");
        assert_eq!(record.total_minor.as_deref(), Some("23700"), "{label}");
        ligpit_lib::qr_detect::testing::clear();
    }
}

#[test]
fn unsure_scan_keeps_ocr_spaced_pwd_discount_lines_and_hides_spaced_network_passwords() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let text = [
        "   SAMPLE RECEIPT",
        "   Wi  Fi",
        "\tpwd : HiddenSpaceOne",
        "  Keep one",
        "     SSID:   Cafe",
        "",
        "\tPWD:\tHiddenSpaceTwo",
        "  Keep two",
        "\tSSID:\tCafe",
        "  PWD : HiddenSpaceThree",
        "  Keep three",
        "  Wi-Fi\tpwd: HiddenSpaceFour",
        "  Keep four",
        "  Pass Phrase: HiddenSpaceFive",
        "  Keep five",
        "  Pass  Code : HiddenSpaceSix",
        "  Keep six",
        "  \tSC / PWD \t Discount :\t",
        "  Keep seven",
        "  \tPWD   ID   No:\t",
        "  Keep eight",
        "  \tPWD  Name :\t",
        "  Keep nine",
        "Safe end",
    ]
    .join("\n");
    let expected = [
        "   SAMPLE RECEIPT",
        "   Wi  Fi",
        "  Keep one",
        "     SSID:   Cafe",
        "",
        "  Keep two",
        "\tSSID:\tCafe",
        "  Keep three",
        "  Keep four",
        "  Keep five",
        "  Keep six",
        "  \tSC / PWD \t Discount :\t",
        "  Keep seven",
        "  \tPWD   ID   No:\t",
        "  Keep eight",
        "  \tPWD  Name :\t",
        "  Keep nine",
        "Safe end",
    ]
    .join("\n");
    let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
    ligpit_lib::qr_detect::testing::clear();
    ligpit_lib::qr_detect::testing::fail_size(137, 89, ligpit_lib::qr_detect::DetectError::TooSlow);
    ligpit_lib::qr_detect::testing::fail_size(69, 45, ligpit_lib::qr_detect::DetectError::TooSlow);
    let (_temp, state, id) = import_text_image("pwd-ocr-spacing", &text, &image);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, expected);
}

#[test]
fn wifi_code_with_pwd_keeps_discount_id_person_lines_and_hides_bare_pwd_and_pw() {
    let _serial = serial();
    let wifi_secret = "WIFIPWDEXAMPLE7741";
    let payload = format!("WIFI:T:WPA;S:SampleCafe;P:{wifi_secret};;");
    let picture = square_qr_page(&payload, 6);
    let hidden_inline = "HiddenInlinePwd8841";
    let hidden_bare = "HiddenBarePwd8842";
    let hidden_bare_pw = "HiddenBarePw8843";
    let hidden_leading = "HiddenLeadingPw8844";
    let text = [
        "Sample Cafe Home".to_string(),
        format!("Wi-Fi pwd: {hidden_inline}"),
        "SSID: Sample Cafe".to_string(),
        format!("PWD: {hidden_bare}"),
        format!("PW: {hidden_bare_pw}"),
        format!("pw = {hidden_leading}"),
        "SC/PWD Discount".to_string(),
        "PWD Discount:".to_string(),
        "PWD ID No:".to_string(),
        "Less: PWD 20%".to_string(),
        "Senior/PWD Disc".to_string(),
        "SC/PWD/NAAC/SP".to_string(),
        "PWD Name:".to_string(),
        "Scpwd Disc".to_string(),
        "Solo Parent PWD".to_string(),
        "TIN / PWD ID".to_string(),
        "PWD:".to_string(),
        "After bare label".to_string(),
        "Keep this line".to_string(),
    ]
    .join("\n");
    let expected = [
        "Sample Cafe Home",
        "SSID: Sample Cafe",
        "SC/PWD Discount",
        "PWD Discount:",
        "PWD ID No:",
        "Less: PWD 20%",
        "Senior/PWD Disc",
        "SC/PWD/NAAC/SP",
        "PWD Name:",
        "Scpwd Disc",
        "Solo Parent PWD",
        "TIN / PWD ID",
        "After bare label",
        "Keep this line",
    ]
    .join("\n");
    let (_temp, state, id) = import_text_image("wifi-pwd-mix", &text, &picture);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert_eq!(preview.text, expected);
    for hidden in [hidden_inline, hidden_bare, hidden_bare_pw, hidden_leading] {
        assert!(!preview.text.contains(hidden), "{hidden}: {}", preview.text);
        assert!(state.search(hidden).expect("search hidden").is_empty());
    }
    assert_eq!(
        state.search("Keep this line").expect("search kept").len(),
        1
    );
}

#[test]
fn mixed_pdf_with_unsure_page_and_wifi_code_keeps_pwd_discount_lines_and_hides_bare_pwd() {
    let _serial = serial();
    let _fault_guard = FaultGuard;
    let temp = temp_dir("ligpit-qr-pwd-mixed-pdf-unsure");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let wifi_secret = "MIXEDPDFPWDPROOF9921";
    let hidden_pwd = "UnsureHiddenWifiOne";
    let hidden_pw = "UnsureHiddenWifiTwo";
    let payload = format!("WIFI:T:WPA;S:MixedPwdNet;P:{wifi_secret};;");
    let wifi_picture = square_qr_page(&payload, 6);
    let blank_picture = RgbImage::from_pixel(120, 80, Rgb([210, 220, 230]));
    let page_one_line = "Sample Shop receipt number 5521 dated May 09 lists one desk lamp, two notebooks and a box of pencils with a total paid of 64.20 thanks for visiting today.";
    let page_two_line = "Sample Library notice number 6632 dated June 11 says the reading room opens late on Monday for shelf repairs and all borrowed items may be returned at the front desk.";
    let page_one_lines = [
        page_one_line,
        "PWD Discount:",
        "TIN / PWD ID",
        "Closing page one",
    ];
    let hidden_pwd_line = format!("PWD: {hidden_pwd}");
    let hidden_pw_line = format!("PW: {hidden_pw}");
    let page_two_lines = [
        page_two_line,
        hidden_pwd_line.as_str(),
        hidden_pw_line.as_str(),
        "SC/PWD ID No:",
        "Senior/PWD Disc",
        "Closing page two",
    ];
    let pdf = text_picture_pdf_pages(&[
        (&page_one_lines, &blank_picture, [60, 300, 180, 120]),
        (&page_two_lines, &wifi_picture, [60, 300, 220, 220]),
    ]);
    let rects =
        ligpit_lib::pdf::in_process::page_picture_rects(&pdf, 0).expect("page one picture rects");
    assert_eq!(rects.len(), 1, "one picture on page one");
    let rendered = ligpit_lib::pdf::in_process::render_picture_rect(
        &pdf,
        0,
        rects[0],
        ligpit_lib::ocr::PDF_RENDER_DPI,
    )
    .expect("render page one picture");
    let (width, height) = (rendered.width(), rendered.height());
    ligpit_lib::qr_detect::testing::clear();
    ligpit_lib::qr_detect::testing::fail_size(
        width,
        height,
        ligpit_lib::qr_detect::DetectError::TooSlow,
    );
    ligpit_lib::qr_detect::testing::fail_size(
        width.div_ceil(2),
        height.div_ceil(2),
        ligpit_lib::qr_detect::DetectError::TooSlow,
    );
    let engine = TextEngine::new("ENGINE SHOULD NOT RUN 7723");
    let state = AppState::new(&app_data, engine.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    ligpit_lib::ocr::testing::reset_activity();
    let source = temp.path().join("mixed-pwd.pdf");
    write_file(&source, &pdf);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 2);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 2);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    for kept in [
        "PWD Discount:",
        "TIN / PWD ID",
        "SC/PWD ID No:",
        "Senior/PWD Disc",
        "Closing page one",
        "Closing page two",
    ] {
        assert!(preview.text.contains(kept), "{kept}: {}", preview.text);
    }
    assert!(!preview.text.contains(hidden_pwd), "{}", preview.text);
    assert!(!preview.text.contains(hidden_pw), "{}", preview.text);
    assert!(!preview.text.contains(wifi_secret), "{}", preview.text);
    assert!(state
        .search(hidden_pwd)
        .expect("search hidden pwd")
        .is_empty());
    assert!(state
        .search(hidden_pw)
        .expect("search hidden pw")
        .is_empty());
    assert_eq!(
        state
            .search("Closing page two")
            .expect("search closing")
            .len(),
        1
    );
}

#[test]
fn old_empty_mark_one_record_is_reread_once_and_then_current() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-old-empty-mark-one");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let rel = "Inbox/old-empty.png";
    let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
    write_file(&vault_root.join(rel), &png_bytes(&image));
    let sha = ligpit_lib::fsops::sha256_file(&vault_root.join(rel)).expect("hash");
    let mut paper_metadata = Metadata::new(&sha, rel);
    paper_metadata.store = Some("Sample Hardware".to_string());
    paper_metadata.item = Some("Receipt".to_string());
    paper_metadata.date = Some("2026-03-14".to_string());
    metadata::write_metadata(&vault_root, &paper_metadata).expect("paper metadata");
    let mut amount = MoneyRecord::new(&sha, rel, DocKind::Receipt, MoneySource::Typed);
    amount.total_minor = Some("4210".to_string());
    amount.places = 2;
    amount.currency = Some("PHP".to_string());
    amount.money_direction = Some(MoneyDirection::Out);
    money::write(&vault_root, &amount).expect("paper amount");
    let metadata_path = metadata::metadata_path(&vault_root, &sha);
    let metadata_before = read_file(&metadata_path);
    let money_path = money::record_path(&vault_root, &sha);
    let money_before = read_file(&money_path);
    metadata::write_ocr_record_checked_with_qr(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "no_text".to_string(),
            text: String::new(),
        },
        None,
        Some(1),
        Some(false),
    )
    .expect("old empty record");
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("rebuild old empty record");
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "no_text");
    assert_eq!(row.store_text.as_deref(), Some("Sample Hardware"));
    assert_eq!(row.item_text.as_deref(), Some("Receipt"));
    assert_eq!(row.date_text.as_deref(), Some("2026-03-14"));
    let words = "Fresh words from the old mark 8843";
    let engine = TextEngine::new(words);
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    let (record, _, code_check) = metadata::read_ocr_record_full(&vault_root, &sha)
        .expect("record read")
        .expect("record");
    assert_eq!(record.state, "done");
    assert_eq!(record.text, words);
    assert_eq!(code_check, Some(metadata::OCR_CODE_CHECK_VERSION));
    let raw =
        String::from_utf8(read_file(&metadata::ocr_path(&vault_root, &sha))).expect("record utf8");
    assert!(raw.contains("code-check: 2\n"), "{raw}");
    assert!(raw.contains("has-code: no\n"), "{raw}");
    assert!(raw.contains(words), "{raw}");
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "done");
    assert_eq!(
        ligpit_lib::search::search(&db, "Fresh words")
            .expect("search")
            .len(),
        1
    );
    assert_eq!(
        read_file(&metadata_path),
        metadata_before,
        "paper details stay"
    );
    assert_eq!(read_file(&money_path), money_before, "amount stays");
    let saved_metadata = metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .expect("metadata");
    assert_eq!(saved_metadata.last_known_rel_path, rel);
    assert_eq!(saved_metadata.store.as_deref(), Some("Sample Hardware"));
    assert_eq!(saved_metadata.item.as_deref(), Some("Receipt"));
    assert_eq!(saved_metadata.date.as_deref(), Some("2026-03-14"));
    let saved_amount = money::read(&vault_root, &sha)
        .expect("money read")
        .expect("money");
    assert_eq!(saved_amount.last_known_rel_path, rel);
    assert_eq!(saved_amount.total_minor.as_deref(), Some("4210"));
    assert_eq!(saved_amount.currency.as_deref(), Some("PHP"));
    assert_eq!(saved_amount.money_direction, Some(MoneyDirection::Out));
    assert!(vault_root.join(rel).is_file(), "paper path stays");
    drop(queue);

    ligpit_lib::ocr::testing::reset_activity();
    vault::rebuild_index(&vault_root, &db).expect("rebuild after reread");
    let second =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("second queue");
    assert!(second.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 0);
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 0);
    let record = metadata::read_ocr_record(&vault_root, &sha)
        .expect("record read")
        .expect("record");
    assert_eq!(record.state, "done");
    assert_eq!(record.text, words);
    assert_eq!(
        ligpit_lib::search::search(&db, "Fresh words")
            .expect("search")
            .len(),
        1
    );
    assert_eq!(
        read_file(&metadata_path),
        metadata_before,
        "paper details stay"
    );
    assert_eq!(read_file(&money_path), money_before, "amount stays");
    drop(second);
}

#[test]
fn old_record_with_words_and_mark_one_stays_current_without_reading_or_checking() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-old-worded-mark-one");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let rel = "Inbox/old-worded.png";
    let image = RgbImage::from_pixel(320, 240, Rgb([245, 245, 240]));
    write_file(&vault_root.join(rel), &png_bytes(&image));
    let sha = ligpit_lib::fsops::sha256_file(&vault_root.join(rel)).expect("hash");
    let words = "Ordinary saved words from version one 6617";
    metadata::write_ocr_record_checked_with_qr(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: words.to_string(),
        },
        None,
        Some(1),
        Some(false),
    )
    .expect("old worded record");
    let record_path = metadata::ocr_path(&vault_root, &sha);
    let before = read_file(&record_path);
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("rebuild old worded record");
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "done");
    assert_eq!(
        ligpit_lib::search::search(&db, "Ordinary saved words")
            .expect("search")
            .len(),
        1
    );
    ligpit_lib::ocr::testing::reset_activity();
    let engine = TextEngine::new("SHOULD NOT RUN 6618");
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 0);
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 0);
    assert_eq!(
        read_file(&record_path),
        before,
        "old worded record stays untouched"
    );
    let raw = String::from_utf8(read_file(&record_path)).expect("record utf8");
    assert!(raw.contains("code-check: 1\n"), "{raw}");
    assert!(raw.contains(words), "{raw}");
    let saved = metadata::read_ocr_record(&vault_root, &sha)
        .expect("record read")
        .expect("record");
    assert_eq!(saved.state, "done");
    assert_eq!(saved.text, words);
    assert_eq!(
        ligpit_lib::search::search(&db, "Ordinary saved words")
            .expect("search")
            .len(),
        1
    );
    drop(queue);
}

#[test]
fn old_empty_mark_one_blank_picture_is_reread_once_and_marked_two() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-old-blank-mark-one");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let rel = "Inbox/old-blank.png";
    let image = RgbImage::from_pixel(137, 89, Rgb([240, 240, 240]));
    write_file(&vault_root.join(rel), &png_bytes(&image));
    let sha = ligpit_lib::fsops::sha256_file(&vault_root.join(rel)).expect("hash");
    metadata::write_ocr_record_checked_with_qr(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "no_text".to_string(),
            text: String::new(),
        },
        None,
        Some(1),
        Some(false),
    )
    .expect("old blank record");
    let record_path = metadata::ocr_path(&vault_root, &sha);
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("rebuild old blank record");
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "no_text");
    let engine = TextEngine::new("");
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    let (record, _, code_check) = metadata::read_ocr_record_full(&vault_root, &sha)
        .expect("record read")
        .expect("record");
    assert_eq!(record.state, "no_text");
    assert_eq!(record.text, "");
    assert_eq!(code_check, Some(metadata::OCR_CODE_CHECK_VERSION));
    let raw = String::from_utf8(read_file(&record_path)).expect("record utf8");
    assert!(raw.contains("code-check: 2\n"), "{raw}");
    assert!(raw.contains("has-code: no\n"), "{raw}");
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "no_text");
    drop(queue);

    ligpit_lib::ocr::testing::reset_activity();
    vault::rebuild_index(&vault_root, &db).expect("rebuild after blank reread");
    let second =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("second queue");
    assert!(second.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 0);
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 0);
    let (_, _, code_check) = metadata::read_ocr_record_full(&vault_root, &sha)
        .expect("record read")
        .expect("record");
    assert_eq!(code_check, Some(metadata::OCR_CODE_CHECK_VERSION));
    drop(second);
}

#[test]
fn old_sign_in_code_mark_one_stays_withheld_without_reading_or_checking() {
    let _serial = serial();
    let temp = temp_dir("ligpit-qr-old-signin-mark-one");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let secret = "OLD SIGN IN SECRET 5534";
    let payload = format!("otpauth://totp/Sample:old?secret={secret}&issuer=Sample");
    let picture = square_qr_page(&payload, 6);
    let rel = "Inbox/old-signin.png";
    write_file(&vault_root.join(rel), &png_bytes(&picture));
    let sha = ligpit_lib::fsops::sha256_file(&vault_root.join(rel)).expect("hash");
    metadata::write_ocr_record_checked_with_qr(
        &vault_root,
        &sha,
        &OcrRecord {
            engine: Some("mock".to_string()),
            state: "no_text".to_string(),
            text: String::new(),
        },
        None,
        Some(1),
        Some(true),
    )
    .expect("old sign-in record");
    let record_path = metadata::ocr_path(&vault_root, &sha);
    let before = read_file(&record_path);
    let db = Arc::new(ligpit_lib::db::Db::open(&app_data).expect("db"));
    vault::rebuild_index(&vault_root, &db).expect("rebuild old sign-in record");
    let row = db
        .files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel)
        .expect("row");
    assert_eq!(row.ocr_state, "no_text");
    ligpit_lib::ocr::testing::reset_activity();
    let engine = TextEngine::new(&format!("Setup key {secret}\nSafe words"));
    let queue =
        ligpit_lib::ocr::OcrQueue::with_engine(&vault_root, Arc::clone(&db), engine.clone())
            .expect("queue");
    assert!(queue.wait_until_idle(WAIT_TIMEOUT));
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
    assert_eq!(ligpit_lib::ocr::testing::finder_runs(), 0);
    assert_eq!(ligpit_lib::ocr::testing::page_drawings(), 0);
    assert_eq!(
        read_file(&record_path),
        before,
        "sign-in record stays withheld"
    );
    assert!(ligpit_lib::search::search(&db, secret)
        .expect("search secret")
        .is_empty());
    assert!(ligpit_lib::search::search(&db, "Safe words")
        .expect("search safe")
        .is_empty());
    drop(queue);
}
