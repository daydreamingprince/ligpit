//! Exhaustive finder matrix: every width from 150 to 700 in steps of 7,
//! sharp and JPEG at quality 70, error levels L/M/Q/H, at 0/12/25/45 degrees.
//! Every payload and picture is invented in test code.
//!
//! Run explicitly:
//! cargo test --test qr_detect_matrix -- --ignored --nocapture

use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::qr_detect::detect_codes;
use qrcode::{types::Color, EcLevel, QrCode};

const PAYLOAD: &str = "https://example.test/invented-matrix-code";
const WIDTHS: std::ops::RangeInclusive<u32> = 150..=700;
const STEP: u32 = 7;
const LEVELS: [EcLevel; 4] = [EcLevel::L, EcLevel::M, EcLevel::Q, EcLevel::H];
const ANGLES: [f32; 4] = [0.0, 12.0, 25.0, 45.0];

fn level_name(level: EcLevel) -> &'static str {
    match level {
        EcLevel::L => "L",
        EcLevel::M => "M",
        EcLevel::Q => "Q",
        EcLevel::H => "H",
    }
}

fn draw_base(width: u32, level: EcLevel) -> RgbImage {
    let code = QrCode::with_error_correction_level(PAYLOAD.as_bytes(), level)
        .expect("invented matrix payload encodes");
    let modules = code.width();
    let colors = code.to_colors();
    let total = modules as u32 + 8;
    let mut image = RgbImage::from_pixel(width, width, Rgb([250, 250, 250]));
    for y in 0..width {
        let my = ((y as u64 * total as u64) / width as u64) as usize;
        for x in 0..width {
            let mx = ((x as u64 * total as u64) / width as u64) as usize;
            let dark = mx >= 4
                && my >= 4
                && mx < modules + 4
                && my < modules + 4
                && colors[(my - 4) * modules + (mx - 4)] == Color::Dark;
            if dark {
                image.put_pixel(x, y, Rgb([10, 10, 10]));
            }
        }
    }
    image
}

fn rotate_nearest(image: &RgbImage, degrees: f32) -> RgbImage {
    let radians = degrees.to_radians();
    let (sin, cos) = radians.sin_cos();
    let width = image.width();
    let height = image.height();
    let (new_width, new_height) = if degrees == 0.0 {
        (width, height)
    } else {
        (
            (width as f32 * cos.abs() + height as f32 * sin.abs()).ceil() as u32,
            (width as f32 * sin.abs() + height as f32 * cos.abs()).ceil() as u32,
        )
    };
    let mut out = RgbImage::from_pixel(new_width, new_height, Rgb([250, 250, 250]));
    let cx = (width as f32 - 1.0) / 2.0;
    let cy = (height as f32 - 1.0) / 2.0;
    let ncx = (new_width as f32 - 1.0) / 2.0;
    let ncy = (new_height as f32 - 1.0) / 2.0;
    for y in 0..new_height {
        for x in 0..new_width {
            let dx = x as f32 - ncx;
            let dy = y as f32 - ncy;
            let sx = dx * cos + dy * sin + cx;
            let sy = -dx * sin + dy * cos + cy;
            let ix = sx.round() as i32;
            let iy = sy.round() as i32;
            if ix >= 0 && iy >= 0 && (ix as u32) < width && (iy as u32) < height {
                out.put_pixel(x, y, *image.get_pixel(ix as u32, iy as u32));
            }
        }
    }
    out
}

fn jpeg_roundtrip(image: &RgbImage) -> DynamicImage {
    let mut bytes = Vec::new();
    DynamicImage::ImageRgb8(image.clone())
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Jpeg,
        )
        .expect("JPEG encodes");
    image::load_from_memory(&bytes).expect("JPEG decodes")
}

#[test]
#[ignore = "exhaustive QR finder matrix; run explicitly"]
fn every_width_error_level_angle_and_format_is_read() {
    struct Row {
        total: usize,
        missed: usize,
        misses: Vec<String>,
    }
    let blank = || Row {
        total: 0,
        missed: 0,
        misses: Vec::new(),
    };
    let mut sharp: Vec<Vec<Row>> = LEVELS
        .iter()
        .map(|_| ANGLES.iter().map(|_| blank()).collect::<Vec<_>>())
        .collect();
    let mut jpeg: Vec<Vec<Row>> = LEVELS
        .iter()
        .map(|_| ANGLES.iter().map(|_| blank()).collect::<Vec<_>>())
        .collect();
    for (level_index, &level) in LEVELS.iter().enumerate() {
        for width in WIDTHS.step_by(STEP as usize) {
            let base = draw_base(width, level);
            for (angle_index, &angle) in ANGLES.iter().enumerate() {
                let rotated = rotate_nearest(&base, angle);
                let sharp_image = DynamicImage::ImageRgb8(rotated.clone());
                let jpeg_image = jpeg_roundtrip(&rotated);
                for (table, image) in [(&mut sharp, sharp_image), (&mut jpeg, jpeg_image)] {
                    let row = &mut table[level_index][angle_index];
                    row.total += 1;
                    let found = detect_codes(&image)
                        .map(|codes| !codes.is_empty())
                        .unwrap_or(false);
                    if !found {
                        row.missed += 1;
                        row.misses.push(format!("{width}"));
                    }
                }
            }
        }
    }
    let mut total = 0usize;
    let mut missed_total = 0usize;
    for (format_name, table) in [("sharp", &sharp), ("jpeg", &jpeg)] {
        for (level_index, &level) in LEVELS.iter().enumerate() {
            for (angle_index, &angle) in ANGLES.iter().enumerate() {
                let row = &table[level_index][angle_index];
                total += row.total;
                missed_total += row.missed;
                println!(
                    "{format_name} level={} angle={angle}: {} / {} read; missed {}: {:?}",
                    level_name(level),
                    row.total - row.missed,
                    row.total,
                    row.missed,
                    row.misses
                );
            }
        }
    }
    println!(
        "TOTAL {} / {} read; missed {}",
        total - missed_total,
        total,
        missed_total
    );
    assert_eq!(
        missed_total, 0,
        "matrix missed {missed_total} of {total} codes"
    );
}
