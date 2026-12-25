//! Temporary measurement for search with 1,000 code pictures.

mod common;

use common::{temp_dir, write_file};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, VaultState};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::qr::{write_record, Marks, QrKind, QrRecord};
use sha2::{Digest, Sha256};
use std::io::Cursor;
use std::sync::Arc;
use std::time::Instant;

struct EmptyEngine;

impl OcrEngine for EmptyEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: String::new(),
            lines: Vec::<OcrLine>::new(),
            engine: "mock".to_string(),
            duration_ms: 0,
        })
    }
}

#[test]
#[ignore]
fn search_with_1000_code_pictures() {
    let temp = temp_dir("qr-search-perf");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(EmptyEngine));
    state.vault_choose(&root).expect("choose");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    let dir = root.join("QR Codes").join("Wi-Fi");
    std::fs::create_dir_all(&dir).expect("qr dir");
    let started = Instant::now();
    for index in 0..1000u32 {
        let image = RgbImage::from_pixel(
            8,
            8,
            Rgb([(index % 256) as u8, ((index / 256) % 256) as u8, 30]),
        );
        let mut png = Vec::new();
        DynamicImage::ImageRgb8(image)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("png");
        let name = format!("code-{index:04}.png");
        let path = dir.join(&name);
        write_file(&path, &png);
        let digest = Sha256::digest(&png);
        let sha: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let rel = format!("QR Codes/Wi-Fi/{name}");
        write_record(
            &root,
            &QrRecord {
                version: 1,
                sha256: sha.clone(),
                last_known_rel_path: rel,
                kind: QrKind::Wifi,
                person_label: Some(format!("Shop {index:04}")),
                app_label: None,
                masked_details: vec!["security: WPA".to_string()],
                marks: Marks::default(),
                contains_sign_in_code: Some(false),
            },
        )
        .expect("record");
    }
    state.rebuild_index().expect("rebuild");
    let set_ms = started.elapsed().as_secs_f64() * 1000.0;
    let _ = state.search("Shop 0500").expect("warm search");
    ligpit_lib::qr::testing::reset_record_reads();
    let search_started = Instant::now();
    let answer = state.search("Shop 0500").expect("search");
    let search_ms = search_started.elapsed().as_secs_f64() * 1000.0;
    let reads = ligpit_lib::qr::testing::record_reads();
    eprintln!(
        "SEARCH1000 set_ms={set_ms:.3} search_ms={search_ms:.3} record_reads={reads} total={}",
        answer.total
    );
    assert_eq!(answer.total, 1);
}
