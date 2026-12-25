//! Measures dropping 50 ordinary photos. Run with:
//! cargo test --test qr_folder_perf -- --ignored --nocapture
//! Fixtures are invented gradients with a little synthetic detail.

mod common;

use common::{temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, VaultState};
use ligpit_lib::intake::ImportStatus;
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use std::io::Cursor;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

struct Gate {
    open: Mutex<bool>,
    ready: Condvar,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            open: Mutex::new(false),
            ready: Condvar::new(),
        })
    }

    fn wait(&self) {
        let mut open = self.open.lock().expect("gate lock");
        while !*open {
            open = self.ready.wait(open).expect("gate wait");
        }
    }

    fn release(&self) {
        *self.open.lock().expect("gate lock") = true;
        self.ready.notify_all();
    }
}

struct HeldEngine {
    gate: Arc<Gate>,
}

impl OcrEngine for HeldEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.gate.wait();
        Ok(OcrOutput {
            text: "INVENTED PHOTO TEXT 1234".to_string(),
            lines: vec![OcrLine {
                text: "INVENTED PHOTO TEXT 1234".to_string(),
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

fn photo(seed: u32) -> Vec<u8> {
    let mut image = RgbImage::new(1200, 800);
    for y in 0..800u32 {
        for x in 0..1200u32 {
            let value = (x * 3 + y * 2 + seed * 97) % 256;
            let shade = ((x / 80) + (y / 60) + seed) % 7;
            let r = (value.wrapping_add(shade * 17) & 255) as u8;
            let g = (value.wrapping_add(seed * 11) & 255) as u8;
            let b = (value.wrapping_add(y / 3) & 255) as u8;
            image.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    let mut bytes = Vec::new();
    DynamicImage::ImageRgb8(image)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
        .expect("JPEG encodes");
    bytes
}

#[test]
#[ignore]
fn dropping_fifty_ordinary_photos_is_measured() {
    let mut timings = Vec::new();
    for round in 0..3u32 {
        let temp = temp_dir(&format!("qr-perf-{round}"));
        let app_data = temp.path().join("app-data");
        let root = temp.path().join("Vault");
        let source_dir = temp.path().join("source");
        let gate = Gate::new();
        let state = AppState::new(
            &app_data,
            Arc::new(HeldEngine {
                gate: Arc::clone(&gate),
            }),
        );
        state.vault_choose(&root).expect("vault chosen");
        let mut paths = Vec::new();
        for index in 0..50u32 {
            let path = source_dir.join(format!("photo-{index:02}.jpg"));
            write_file(&path, &photo(round * 100 + index));
            paths.push(path.to_string_lossy().into_owned());
        }
        let started = Instant::now();
        let results = state.import_paths(paths).expect("drop 50 photos");
        let elapsed = started.elapsed();
        gate.release();
        assert_eq!(results.len(), 50);
        for result in &results {
            assert_eq!(result.status, ImportStatus::Imported, "{result:?}");
            assert!(
                result
                    .path
                    .as_deref()
                    .is_some_and(|p| p.starts_with("Inbox/")),
                "{result:?}"
            );
        }
        assert_eq!(state.vault_status().state, VaultState::Ready);
        assert!(
            state.wait_until_ocr_idle(WAIT_TIMEOUT),
            "OCR finishes after measured drop"
        );
        timings.push(elapsed);
        println!("round {round}: {elapsed:?}");
    }
    timings.sort();
    let median = timings[timings.len() / 2];
    println!("median_ms={:.3}", median.as_secs_f64() * 1000.0);
}

#[test]
#[ignore]
fn measure_decode_one_photo_file() {
    let bytes = photo(1);
    println!("jpeg bytes={}", bytes.len());
    let start = Instant::now();
    let image = image::load_from_memory(&bytes).expect("decode");
    println!(
        "decode_ms={:.3} dims={}x{}",
        start.elapsed().as_secs_f64() * 1000.0,
        image.width(),
        image.height()
    );
    let start = Instant::now();
    let codes = ligpit_lib::qr_detect::detect_codes(&image).expect("detect");
    println!(
        "detect_ms={:.3} codes={}",
        start.elapsed().as_secs_f64() * 1000.0,
        codes.len()
    );
    #[cfg(debug_assertions)]
    {
        ligpit_lib::qr_detect::testing::reset_decoder_runs();
        let start = Instant::now();
        let _ = ligpit_lib::qr_detect::detect_codes(&image).expect("detect");
        println!(
            "detect_second_ms={:.3} decoder_runs={}",
            start.elapsed().as_secs_f64() * 1000.0,
            ligpit_lib::qr_detect::testing::decoder_runs()
        );
    }
    let temp = temp_dir("qr-perf-one-photo");
    let path = temp.path().join("photo.jpg");
    write_file(&path, &bytes);
    let start = Instant::now();
    let classified = ligpit_lib::qr::is_mainly_code_picture(&path);
    println!(
        "classify_ordinary_ms={:.3} result={classified}",
        start.elapsed().as_secs_f64() * 1000.0
    );
}
