mod common;

use common::best_cpu_duration;
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use std::io::Cursor;

struct QuickEngine;
impl OcrEngine for QuickEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: "SOME INVENTED WORDS 1234".to_string(),
            lines: Vec::new(),
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

fn png(image: &RgbImage) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image.clone())
        .write_to(&mut cursor, image::ImageFormat::Png)
        .unwrap();
    cursor.into_inner()
}

fn document_page(width: u32, height: u32) -> RgbImage {
    let mut page = RgbImage::from_pixel(width, height, Rgb([250, 249, 245]));
    // Fake printed lines with varied dark spans.
    for line in 0..36u32 {
        let y = 90 + line * 46;
        if y + 10 >= height {
            break;
        }
        let mut x = 100u32;
        for word in 0..(4 + line % 7) {
            let len = 35 + ((word * 13 + line * 7) % 70);
            for yy in y..y + 8 {
                for xx in x..(x + len).min(width - 80) {
                    page.put_pixel(xx, yy, Rgb([35, 35, 38]));
                }
            }
            x += len + 14;
            if x >= width - 120 {
                break;
            }
        }
    }
    page
}

fn printed_like(width: u32, height: u32) -> RgbImage {
    let mut page = RgbImage::from_pixel(width, height, Rgb([247, 245, 240]));
    for line in 0..(height / 70) {
        let y = 90 + line * 70;
        if y + 18 >= height {
            break;
        }
        let mut x = width / 14;
        for word in 0..(4 + (line as usize % 6)) {
            let len = width / 22 + ((word as u32 * 37 + line * 19) % (width / 12));
            let end = (x as usize + len as usize).min(width as usize - width as usize / 14);
            for yy in y..(y + 11).min(height) {
                for xx in x as usize..end {
                    let value = 30 + ((xx * 7 + yy as usize * 13 + line as usize * 31) % 25) as u8;
                    page.put_pixel(xx as u32, yy, Rgb([value, value, value + 2]));
                }
            }
            x += len + width / 90;
            if x >= width - width / 9 {
                break;
            }
        }
    }
    page
}

#[test]
#[ignore = "measurement harness; run with --ignored --nocapture"]
fn measure_no_code_overhead() {
    let engine = QuickEngine;
    for (name, image) in [
        (
            "blank 800x1000",
            RgbImage::from_pixel(800, 1000, Rgb([248, 248, 246])),
        ),
        ("text-like 1200x1600", document_page(1200, 1600)),
        ("printed 1600x1200", printed_like(1600, 1200)),
    ] {
        let bytes = png(&image);
        let old = best_cpu_duration(2, name, || {
            let _ = ligpit_lib::ocr::ocr_bytes(&bytes, &engine).unwrap();
        });
        let new = best_cpu_duration(2, name, || {
            let decoded = ligpit_lib::decode::decode_bytes(&bytes).unwrap();
            let _ = ligpit_lib::qr_detect::detect_codes(&decoded).unwrap();
            let _ = engine.ocr_image(&decoded).unwrap();
        });
        let only_detect = best_cpu_duration(2, name, || {
            let _ = ligpit_lib::qr_detect::detect_codes(&DynamicImage::ImageRgb8(image.clone()))
                .unwrap();
        });
        let mut old_wall = std::time::Duration::MAX;
        let mut new_wall = std::time::Duration::MAX;
        let mut detect_wall = std::time::Duration::MAX;
        for _ in 0..7 {
            let started = std::time::Instant::now();
            let _ = ligpit_lib::ocr::ocr_bytes(&bytes, &engine).unwrap();
            old_wall = old_wall.min(started.elapsed());
            let started = std::time::Instant::now();
            let decoded = ligpit_lib::decode::decode_bytes(&bytes).unwrap();
            let _ = ligpit_lib::qr_detect::detect_codes(&decoded).unwrap();
            let _ = engine.ocr_image(&decoded).unwrap();
            new_wall = new_wall.min(started.elapsed());
            let started = std::time::Instant::now();
            let _ = ligpit_lib::qr_detect::detect_codes(&decoded).unwrap();
            detect_wall = detect_wall.min(started.elapsed());
        }
        println!("{name}: cpu old={old:?} new={new:?} detect={only_detect:?} | wall old={old_wall:?} new={new_wall:?} detect={detect_wall:?} | wall slowdown={:.1}%", (new_wall.as_secs_f64() / old_wall.as_secs_f64() - 1.0) * 100.0);
    }
}
