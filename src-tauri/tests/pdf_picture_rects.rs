//! Tests for finding vector codes and pictures inside forms and with pages
//! whose drawing box does not start at zero. All codes are synthetic.

use image::{Rgb, RgbImage};
use ligpit_lib::pdf::in_process::{page_picture_rects, render_picture_rect};
use ligpit_lib::pdf::PdfPictureRect;
use ligpit_lib::qr_detect::{check_codes, CodeCheck};
use lopdf::{dictionary, Document, Object, Stream};
use qrcode::{types::Color, EcLevel, QrCode, Version};

fn save_pdf(doc: &mut Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF saves");
    bytes
}

fn set_parent(doc: &mut Document, page_id: lopdf::ObjectId, pages_id: lopdf::ObjectId) {
    doc.get_object_mut(page_id)
        .expect("page object")
        .as_dict_mut()
        .expect("page dict")
        .set("Parent", pages_id);
}

struct PageSpec {
    media: [f32; 4],
    crop: Option<[f32; 4]>,
    rotate: Option<i64>,
    content: String,
    font: bool,
}

impl PageSpec {
    fn new(content: String) -> Self {
        Self {
            media: [0.0, 0.0, 612.0, 792.0],
            crop: None,
            rotate: None,
            content,
            font: false,
        }
    }
}

fn single_page_pdf(spec: PageSpec) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let mut resources = dictionary! {};
    if spec.font {
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding",
        });
        resources.set("Font", dictionary! { "F1" => font_id });
    }
    let content_id = doc.add_object(Stream::new(dictionary! {}, spec.content.into_bytes()));
    let mut page = dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Real(f64::from(spec.media[0])),
            Object::Real(f64::from(spec.media[1])),
            Object::Real(f64::from(spec.media[2])),
            Object::Real(f64::from(spec.media[3])),
        ],
        "Resources" => resources,
        "Contents" => content_id,
    };
    if let Some(crop) = spec.crop {
        page.set(
            "CropBox",
            vec![
                Object::Real(f64::from(crop[0])),
                Object::Real(f64::from(crop[1])),
                Object::Real(f64::from(crop[2])),
                Object::Real(f64::from(crop[3])),
            ],
        );
    }
    if let Some(rotate) = spec.rotate {
        page.set("Rotate", rotate);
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

fn qr_code(payload: &str, version: i16) -> (usize, Vec<Color>) {
    let code = QrCode::with_version(payload.as_bytes(), Version::Normal(version), EcLevel::Q)
        .expect("QR encodes");
    (code.width(), code.to_colors())
}

fn payload_for_version(version: i16) -> String {
    match version {
        1 => "V1TESTCODE".to_string(),
        4 => "VERSION FOUR INVENTED CODE 4444".to_string(),
        10 => {
            "VERSION TEN INVENTED CODE WITH ENOUGH WORDS TO FILL THE LARGER SQUARE 10101010101010101010".to_string()
        }
        other => format!("VERSION {other} INVENTED CODE"),
    }
}

#[derive(Clone, Copy, Debug)]
enum VectorStyle {
    DarkSeparate,
    DarkRuns,
    DarkOnePath,
    LightSeparate,
    LightRuns,
}

fn vector_ops(
    width: usize,
    colors: &[Color],
    style: VectorStyle,
    left: f32,
    bottom: f32,
    module: f32,
) -> String {
    let quiet = 4usize;
    let total = width + quiet * 2;
    let top = bottom + total as f32 * module;
    let is_dark = |row: usize, col: usize| colors[row * width + col] == Color::Dark;
    let mut ops = String::new();
    match style {
        VectorStyle::DarkSeparate | VectorStyle::DarkRuns | VectorStyle::DarkOnePath => {
            ops.push_str("q\n0 0 0 rg\n");
            if matches!(style, VectorStyle::DarkOnePath) {
                for row in 0..width {
                    for col in 0..width {
                        if !is_dark(row, col) {
                            continue;
                        }
                        let x = left + (quiet + col) as f32 * module;
                        let y = top - (quiet + row + 1) as f32 * module;
                        ops.push_str(&format!("{x} {y} {module} {module} re\n"));
                    }
                }
                ops.push_str("f\nQ\n");
            } else if matches!(style, VectorStyle::DarkSeparate) {
                for row in 0..width {
                    for col in 0..width {
                        if !is_dark(row, col) {
                            continue;
                        }
                        let x = left + (quiet + col) as f32 * module;
                        let y = top - (quiet + row + 1) as f32 * module;
                        ops.push_str(&format!("{x} {y} {module} {module} re f\n"));
                    }
                }
                ops.push_str("Q\n");
            } else {
                for row in 0..width {
                    let y = top - (quiet + row + 1) as f32 * module;
                    let mut col = 0usize;
                    while col < width {
                        if !is_dark(row, col) {
                            col += 1;
                            continue;
                        }
                        let start = col;
                        while col < width && is_dark(row, col) {
                            col += 1;
                        }
                        let run = (col - start) as f32 * module;
                        let x = left + (quiet + start) as f32 * module;
                        ops.push_str(&format!("{x} {y} {run} {module} re f\n"));
                    }
                }
                ops.push_str("Q\n");
            }
        }
        VectorStyle::LightSeparate | VectorStyle::LightRuns => {
            let side = total as f32 * module;
            ops.push_str(&format!(
                "q\n0 0 0 rg\n{left} {bottom} {side} {side} re f\n1 1 1 rg\n"
            ));
            if matches!(style, VectorStyle::LightSeparate) {
                for row in 0..width {
                    for col in 0..width {
                        if !is_dark(row, col) {
                            continue;
                        }
                        let x = left + (quiet + col) as f32 * module;
                        let y = top - (quiet + row + 1) as f32 * module;
                        ops.push_str(&format!("{x} {y} {module} {module} re f\n"));
                    }
                }
            } else {
                for row in 0..width {
                    let y = top - (quiet + row + 1) as f32 * module;
                    let mut col = 0usize;
                    while col < width {
                        if !is_dark(row, col) {
                            col += 1;
                            continue;
                        }
                        let start = col;
                        while col < width && is_dark(row, col) {
                            col += 1;
                        }
                        let run = (col - start) as f32 * module;
                        let x = left + (quiet + start) as f32 * module;
                        ops.push_str(&format!("{x} {y} {run} {module} re f\n"));
                    }
                }
            }
            ops.push_str("Q\n");
        }
    }
    ops
}

fn decoded_payload(pdf: &[u8], rect: PdfPictureRect) -> Vec<u8> {
    let image = render_picture_rect(pdf, 0, rect, 250).expect("picture rect renders");
    match check_codes(&image) {
        CodeCheck::Codes(codes) => {
            assert_eq!(codes.len(), 1, "expected one code in {rect:?}");
            codes[0].payload.expose().to_vec()
        }
        other => panic!("expected a code in {rect:?}, got {other:?}"),
    }
}

fn assert_rect_close(actual: PdfPictureRect, expected: PdfPictureRect, label: &str) {
    let tolerance = 2.0;
    assert!(
        (actual.left - expected.left).abs() <= tolerance
            && (actual.top - expected.top).abs() <= tolerance
            && (actual.right - expected.right).abs() <= tolerance
            && (actual.bottom - expected.bottom).abs() <= tolerance,
        "{label}: expected {expected:?}, got {actual:?}"
    );
}

#[test]
fn vector_qr_codes_of_21_33_and_57_modules_are_found_light_dark_and_run_drawn() {
    for version in [1i16, 4, 10] {
        let expected_modules = (17 + version * 4) as usize;
        let payload = payload_for_version(version);
        let (width, colors) = qr_code(&payload, version);
        assert_eq!(width, expected_modules);
        for style in [
            VectorStyle::DarkSeparate,
            VectorStyle::DarkRuns,
            VectorStyle::DarkOnePath,
            VectorStyle::LightSeparate,
            VectorStyle::LightRuns,
        ] {
            let left = 80.0;
            let bottom = 300.0;
            let module = 3.0;
            let total = (width + 8) as f32 * module;
            let ops = vector_ops(width, &colors, style, left, bottom, module);
            let pdf = single_page_pdf(PageSpec::new(ops));
            let rects = page_picture_rects(&pdf, 0).expect("picture rects");
            assert_eq!(rects.len(), 1, "v{version} {style:?}: {rects:?}");
            let rect = rects[0];
            let expected = PdfPictureRect {
                left,
                top: 792.0 - (bottom + total),
                right: left + total,
                bottom: 792.0 - bottom,
            };
            assert_rect_close(rect, expected, &format!("v{version} {style:?}"));
            let found = decoded_payload(&pdf, rect);
            assert_eq!(
                found,
                payload.as_bytes(),
                "v{version} {style:?} decoded wrong payload"
            );
        }
    }
}

#[test]
fn ordinary_vector_graphics_are_not_picture_rects() {
    let mut ops = String::new();
    // A table of stroked cells and some filled cells.
    ops.push_str("0 0 0 RG\n1 w\n");
    for row in 0..8 {
        for col in 0..5 {
            let x = 40 + col * 80;
            let y = 500 - row * 40;
            ops.push_str(&format!("{x} {y} 80 40 re S\n"));
        }
    }
    // A logo of a few circles and curves.
    ops.push_str("0 0 0 rg\n");
    for index in 0..5 {
        let x = 70 + index * 15;
        let y = 250 + index * 10;
        ops.push_str(&format!(
            "{x} {y} 12 12 re f\n{x} {y} 6 24 re f\n{x} {y} 24 6 re f\n"
        ));
    }
    // A bar chart.
    for index in 0..12 {
        let x = 300 + index * 20;
        let height = 30 + (index % 5) * 40;
        ops.push_str(&format!("{x} 120 12 {height} re f\n"));
    }
    // A barcode and long lines.
    for index in 0..80 {
        let x = 40 + index * 5;
        ops.push_str(&format!(
            "{x} 70 {} 90 re f\n",
            if index % 3 == 0 { 3 } else { 1 }
        ));
    }
    for index in 0..20 {
        let y = 20 + index * 3;
        ops.push_str(&format!("10 {y} 580 0.5 re f\n"));
    }
    let pdf = single_page_pdf(PageSpec::new(ops));
    let rects = page_picture_rects(&pdf, 0).expect("picture rects");
    assert!(
        rects.is_empty(),
        "tables, logos, charts, barcodes and lines must not become picture rects: {rects:?}"
    );
}

#[test]
fn past_the_vector_object_cap_the_page_is_one_box() {
    let mut ops = String::new();
    ops.push_str("0 0 0 rg\n");
    for index in 0..6000 {
        let x = 10.0 + (index % 75) as f32 * 8.0;
        let y = 10.0 + (index / 75) as f32 * 8.0;
        ops.push_str(&format!("{x} {y} 1 1 re f\n"));
    }
    let pdf = single_page_pdf(PageSpec::new(ops));
    let rects = page_picture_rects(&pdf, 0).expect("picture rects");
    assert_eq!(rects.len(), 1, "{rects:?}");
    assert_rect_close(
        rects[0],
        PdfPictureRect {
            left: 0.0,
            top: 0.0,
            right: 612.0,
            bottom: 792.0,
        },
        "capped page box",
    );
}

fn image_qr(payload: &str, module: u32) -> RgbImage {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::Q).expect("QR");
    let width = code.width() as u32;
    let colors = code.to_colors();
    let quiet = 4u32;
    let total = width + quiet * 2;
    let side = total * module;
    let mut page = RgbImage::from_pixel(side, side, Rgb([250, 250, 250]));
    let width_usize = width as usize;
    for row in 0..width_usize {
        for col in 0..width_usize {
            if colors[row * width_usize + col] != Color::Dark {
                continue;
            }
            let col = col as u32;
            let row = row as u32;
            for dy in 0..module {
                for dx in 0..module {
                    let x = (quiet + col) * module + dx;
                    let y = (quiet + row) * module + dy;
                    page.put_pixel(x, y, Rgb([10, 10, 10]));
                }
            }
        }
    }
    page
}

fn single_page_pdf_with_image(spec: PageSpec, image: &RgbImage, rect: [f32; 4]) -> Vec<u8> {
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
    let mut resources = dictionary! {};
    if spec.font {
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding",
        });
        resources.set("Font", dictionary! { "F1" => font_id });
    }
    let mut xobjects = dictionary! {};
    xobjects.set("Im0", image_id);
    resources.set("XObject", xobjects);
    let content = format!(
        "q {} 0 0 {} {} {} cm /Im0 Do Q\n{}",
        rect[2] - rect[0],
        rect[3] - rect[1],
        rect[0],
        rect[1],
        spec.content
    );
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let mut page = dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Real(f64::from(spec.media[0])),
            Object::Real(f64::from(spec.media[1])),
            Object::Real(f64::from(spec.media[2])),
            Object::Real(f64::from(spec.media[3])),
        ],
        "Resources" => resources,
        "Contents" => content_id,
    };
    if let Some(crop) = spec.crop {
        page.set(
            "CropBox",
            vec![
                Object::Real(f64::from(crop[0])),
                Object::Real(f64::from(crop[1])),
                Object::Real(f64::from(crop[2])),
                Object::Real(f64::from(crop[3])),
            ],
        );
    }
    if let Some(rotate) = spec.rotate {
        page.set("Rotate", rotate);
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

fn expected_display_rect(object: [f32; 4], box_rect: [f32; 4], rotation: i64) -> PdfPictureRect {
    let left = object[0] - box_rect[0];
    let bottom = object[1] - box_rect[1];
    let right = object[2] - box_rect[0];
    let top = object[3] - box_rect[1];
    let width = box_rect[2] - box_rect[0];
    let height = box_rect[3] - box_rect[1];
    let (display_left, display_top, display_right, display_bottom) = match rotation {
        0 => (left, height - top, right, height - bottom),
        90 => (bottom, left, top, right),
        180 => (width - right, bottom, width - left, top),
        270 => (height - top, width - right, height - bottom, width - left),
        _ => unreachable!(),
    };
    PdfPictureRect {
        left: display_left,
        top: display_top,
        right: display_right,
        bottom: display_bottom,
    }
}

#[test]
fn picture_rects_follow_nonzero_and_negative_media_and_crop_boxes_with_rotation() {
    let payload = "BOXORIGINSECRET7719";
    let image = image_qr(payload, 4);
    for (label, media, crop, object) in [
        (
            "negative media origin",
            [-200.0, -150.0, 412.0, 642.0],
            None,
            [-100.0, -50.0, 40.0, 90.0],
        ),
        (
            "positive media with crop box",
            [10.0, 20.0, 600.0, 800.0],
            Some([100.0, 100.0, 500.0, 700.0]),
            [200.0, 250.0, 340.0, 390.0],
        ),
    ] {
        let box_rect = crop.unwrap_or(media);
        for rotation in [0i64, 90, 180, 270] {
            let spec = PageSpec {
                media,
                crop,
                rotate: Some(rotation),
                content: String::new(),
                font: false,
            };
            let pdf = single_page_pdf_with_image(spec, &image, object);
            let rects = page_picture_rects(&pdf, 0).expect("picture rects");
            assert_eq!(rects.len(), 1, "{label} rot {rotation}: {rects:?}");
            let expected = expected_display_rect(object, box_rect, rotation);
            assert_rect_close(rects[0], expected, &format!("{label} rot {rotation}"));
            let found = decoded_payload(&pdf, rects[0]);
            assert_eq!(
                found,
                payload.as_bytes(),
                "{label} rot {rotation} decoded wrong payload"
            );
        }
    }
}

fn form_object(
    doc: &mut Document,
    bbox: [f32; 4],
    matrix: Option<[f32; 6]>,
    resources: lopdf::Dictionary,
    content: String,
) -> lopdf::ObjectId {
    let mut form = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "BBox" => vec![
            Object::Real(f64::from(bbox[0])),
            Object::Real(f64::from(bbox[1])),
            Object::Real(f64::from(bbox[2])),
            Object::Real(f64::from(bbox[3])),
        ],
        "Resources" => resources,
    };
    if let Some(matrix) = matrix {
        form.set(
            "Matrix",
            vec![
                Object::Real(f64::from(matrix[0])),
                Object::Real(f64::from(matrix[1])),
                Object::Real(f64::from(matrix[2])),
                Object::Real(f64::from(matrix[3])),
                Object::Real(f64::from(matrix[4])),
                Object::Real(f64::from(matrix[5])),
            ],
        );
    }
    doc.add_object(Stream::new(form, content.into_bytes()))
}

fn image_xobject(doc: &mut Document, image: &RgbImage) -> lopdf::ObjectId {
    let width = image.width();
    let height = image.height();
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for pixel in image.pixels() {
        pixels.extend_from_slice(&pixel.0);
    }
    doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => width as i64,
            "Height" => height as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
        },
        pixels,
    ))
}

fn finish_form_page(mut doc: Document, resources: lopdf::Dictionary, page_ops: String) -> Vec<u8> {
    let content_id = doc.add_object(Stream::new(dictionary! {}, page_ops.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => resources,
        "Contents" => content_id,
    });
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => vec![Object::Reference(page_id)],
        "Count" => 1,
    });
    set_parent(&mut doc, page_id, pages_id);
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

#[test]
fn picture_and_vector_codes_in_scaled_moved_turned_and_nested_forms_are_found() {
    let payload = "FORMSECRET7720";
    let image = image_qr(payload, 4);
    for (label, matrix, expected_object) in [
        (
            "scaled and moved form",
            [2.0, 0.0, 0.0, 2.0, 150.0, 250.0],
            [150.0, 250.0, 350.0, 450.0],
        ),
        (
            "turned and moved form",
            [0.0, 1.5, -1.5, 0.0, 300.0, 200.0],
            [150.0, 200.0, 300.0, 350.0],
        ),
    ] {
        // Picture inside a form whose local coordinates are far from its page position.
        let mut doc = Document::with_version("1.7");
        let image_id = image_xobject(&mut doc, &image);
        let mut form_resources = dictionary! {};
        let mut xobjects = dictionary! {};
        xobjects.set("Im0", image_id);
        form_resources.set("XObject", xobjects);
        let form_id = form_object(
            &mut doc,
            [0.0, 0.0, 100.0, 100.0],
            Some(matrix),
            form_resources,
            "q 100 0 0 100 0 0 cm /Im0 Do Q\n".to_string(),
        );
        let mut page_resources = dictionary! {};
        let mut page_xobjects = dictionary! {};
        page_xobjects.set("Fm0", form_id);
        page_resources.set("XObject", page_xobjects);
        let pdf = finish_form_page(doc, page_resources, "q /Fm0 Do Q\n".to_string());
        let rects = page_picture_rects(&pdf, 0).expect("picture rects");
        assert_eq!(rects.len(), 1, "{label}: {rects:?}");
        let expected = PdfPictureRect {
            left: expected_object[0],
            top: 792.0 - expected_object[3],
            right: expected_object[2],
            bottom: 792.0 - expected_object[1],
        };
        assert_rect_close(rects[0], expected, label);
        let found = decoded_payload(&pdf, rects[0]);
        assert_eq!(found, payload.as_bytes(), "{label} decoded wrong payload");

        // Vector code inside a form drawn in the form's own small coordinate space.
        let vpayload = "FORMVECTOR7721";
        let (width, colors) = qr_code(vpayload, 1);
        let ops = vector_ops(width, &colors, VectorStyle::DarkSeparate, 10.0, 20.0, 2.0);
        let mut doc = Document::with_version("1.7");
        let form_id = form_object(
            &mut doc,
            [0.0, 0.0, 100.0, 120.0],
            Some(matrix),
            dictionary! {},
            ops,
        );
        let mut page_resources = dictionary! {};
        let mut page_xobjects = dictionary! {};
        page_xobjects.set("Fm0", form_id);
        page_resources.set("XObject", page_xobjects);
        let pdf = finish_form_page(doc, page_resources, "q /Fm0 Do Q\n".to_string());
        let rects = page_picture_rects(&pdf, 0).expect("vector form rects");
        assert_eq!(rects.len(), 1, "vector {label}: {rects:?}");
        let found = decoded_payload(&pdf, rects[0]);
        assert_eq!(
            found,
            vpayload.as_bytes(),
            "vector {label} decoded wrong payload"
        );
    }

    // A form inside a form.
    let mut doc = Document::with_version("1.7");
    let image_id = image_xobject(&mut doc, &image);
    let mut inner_resources = dictionary! {};
    let mut inner_xobjects = dictionary! {};
    inner_xobjects.set("Im0", image_id);
    inner_resources.set("XObject", inner_xobjects);
    let inner_id = form_object(
        &mut doc,
        [0.0, 0.0, 100.0, 100.0],
        Some([1.0, 0.0, 0.0, 1.0, 10.0, 20.0]),
        inner_resources,
        "q 100 0 0 100 0 0 cm /Im0 Do Q\n".to_string(),
    );
    let mut outer_resources = dictionary! {};
    let mut outer_xobjects = dictionary! {};
    outer_xobjects.set("FmInner", inner_id);
    outer_resources.set("XObject", outer_xobjects);
    let outer_id = form_object(
        &mut doc,
        [0.0, 0.0, 220.0, 220.0],
        Some([2.0, 0.0, 0.0, 2.0, 100.0, 100.0]),
        outer_resources,
        "q /FmInner Do Q\n".to_string(),
    );
    let mut page_resources = dictionary! {};
    let mut page_xobjects = dictionary! {};
    page_xobjects.set("FmOuter", outer_id);
    page_resources.set("XObject", page_xobjects);
    let pdf = finish_form_page(doc, page_resources, "q /FmOuter Do Q\n".to_string());
    let rects = page_picture_rects(&pdf, 0).expect("nested form rects");
    assert_eq!(rects.len(), 1, "nested form text: {rects:?}");
    let expected = PdfPictureRect {
        left: 120.0,
        top: 792.0 - 340.0,
        right: 320.0,
        bottom: 792.0 - 140.0,
    };
    assert_rect_close(rects[0], expected, "nested form");
    let found = decoded_payload(&pdf, rects[0]);
    assert_eq!(
        found,
        payload.as_bytes(),
        "nested form decoded wrong payload"
    );

    // Nested vector form too.
    let vpayload = "NESTEDVECTOR7722";
    let (width, colors) = qr_code(vpayload, 1);
    let ops = vector_ops(width, &colors, VectorStyle::DarkRuns, 10.0, 20.0, 2.0);
    let mut doc = Document::with_version("1.7");
    let inner_id = form_object(
        &mut doc,
        [0.0, 0.0, 100.0, 120.0],
        Some([1.0, 0.0, 0.0, 1.0, 10.0, 20.0]),
        dictionary! {},
        ops,
    );
    let mut outer_resources = dictionary! {};
    let mut outer_xobjects = dictionary! {};
    outer_xobjects.set("FmInner", inner_id);
    outer_resources.set("XObject", outer_xobjects);
    let outer_id = form_object(
        &mut doc,
        [0.0, 0.0, 220.0, 220.0],
        Some([2.0, 0.0, 0.0, 2.0, 100.0, 100.0]),
        outer_resources,
        "q /FmInner Do Q\n".to_string(),
    );
    let mut page_resources = dictionary! {};
    let mut page_xobjects = dictionary! {};
    page_xobjects.set("FmOuter", outer_id);
    page_resources.set("XObject", page_xobjects);
    let pdf = finish_form_page(doc, page_resources, "q /FmOuter Do Q\n".to_string());
    let rects = page_picture_rects(&pdf, 0).expect("nested vector form rects");
    assert_eq!(rects.len(), 1, "nested vector form: {rects:?}");
    let found = decoded_payload(&pdf, rects[0]);
    assert_eq!(
        found,
        vpayload.as_bytes(),
        "nested vector form decoded wrong payload"
    );
}

#[test]
fn content_stream_placement_is_composed_with_a_forms_own_matrix() {
    let payload = "CONTENTFORM7723";
    let image = image_qr(payload, 4);
    let mut doc = Document::with_version("1.7");
    let image_id = image_xobject(&mut doc, &image);
    let mut form_resources = dictionary! {};
    let mut xobjects = dictionary! {};
    xobjects.set("Im0", image_id);
    form_resources.set("XObject", xobjects);
    let form_id = form_object(
        &mut doc,
        [0.0, 0.0, 100.0, 100.0],
        Some([1.0, 0.0, 0.0, 1.0, 10.0, 20.0]),
        form_resources,
        "q 100 0 0 100 0 0 cm /Im0 Do Q\n".to_string(),
    );
    let mut page_resources = dictionary! {};
    let mut page_xobjects = dictionary! {};
    page_xobjects.set("Fm0", form_id);
    page_resources.set("XObject", page_xobjects);
    let pdf = finish_form_page(
        doc,
        page_resources,
        "q 1 0 0 1 40 50 cm /Fm0 Do Q\n".to_string(),
    );
    let rects = page_picture_rects(&pdf, 0).expect("picture rects");
    assert_eq!(rects.len(), 1, "{rects:?}");
    let expected = PdfPictureRect {
        left: 50.0,
        top: 792.0 - 170.0,
        right: 150.0,
        bottom: 792.0 - 70.0,
    };
    assert_rect_close(rects[0], expected, "content placement plus form matrix");
    let found = decoded_payload(&pdf, rects[0]);
    assert_eq!(found, payload.as_bytes());
}
