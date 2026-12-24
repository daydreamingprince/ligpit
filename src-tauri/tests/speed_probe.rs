//! Ignored timing probes for the speed work. Run with:
//! `cargo test --test speed_probe -- --ignored --nocapture`
//! All papers and files are invented, inside a temporary folder.

mod common;

use common::{temp_dir, write_file};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, OcrProgressPayload};
use ligpit_lib::db::Db;
use ligpit_lib::fsops;
use ligpit_lib::metadata;
use ligpit_lib::money;
use ligpit_lib::money::{DocKind as MoneyDocKind, MoneyRecord, MoneySource};
use ligpit_lib::money_backfill;
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::search;
use ligpit_lib::vault;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct QuietEngine;

impl OcrEngine for QuietEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: String::new(),
            lines: Vec::new(),
            engine: "quiet".to_string(),
            duration_ms: 0,
        })
    }
}

struct GatedEngine {
    state: (Mutex<GateState>, Condvar),
}

struct GateState {
    released: bool,
    hold_ms: u64,
    active: usize,
}

impl GatedEngine {
    fn new(released: bool, hold_ms: u64) -> Self {
        Self {
            state: (
                Mutex::new(GateState {
                    released,
                    hold_ms,
                    active: 0,
                }),
                Condvar::new(),
            ),
        }
    }
}

impl OcrEngine for GatedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        {
            let (lock, cv) = &self.state;
            let mut gate = lock.lock().unwrap();
            gate.active += 1;
            if !gate.released {
                gate = cv.wait(gate).unwrap();
            }
            let hold_ms = gate.hold_ms;
            drop(gate);
            if hold_ms > 0 {
                std::thread::sleep(Duration::from_millis(hold_ms));
            }
            let mut gate = lock.lock().unwrap();
            gate.active -= 1;
        }
        Ok(OcrOutput {
            text: String::new(),
            lines: Vec::new(),
            engine: "gated".to_string(),
            duration_ms: 0,
        })
    }
}

fn synthetic_png() -> Vec<u8> {
    let image = RgbImage::from_pixel(16, 16, Rgb([40, 90, 160]));
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("synthetic PNG encodes");
    cursor.into_inner()
}

#[test]
#[ignore]
fn five_thousand_papers() {
    let temp = temp_dir("speed");
    let root = temp.path().join("Vault");
    let data = temp.path().join("app-data");
    vault::create_vault(&root).unwrap();
    let setup = Instant::now();
    for i in 0..5000 {
        let p = root.join(format!("Receipts/{}/paper-{i:05}.pdf", 2016 + i % 10));
        write_file(&p, format!("paper {i}").as_bytes());
        let hash = fsops::sha256_file(&p).unwrap();
        let text = format!("acme receipt {i} {}", "total paid thank you ".repeat(120));
        metadata::write_ocr_text_with_engine(&root, &hash, "vision", &text).unwrap();
    }
    println!("setup {:?}", setup.elapsed());
    let db = Db::open(&data).unwrap();
    let t = Instant::now();
    vault::reconcile_index(&root, &db).unwrap();
    println!("first reconcile {:?}", t.elapsed());
    drop(db);
    let t = Instant::now();
    let db = Db::open(&data).unwrap();
    println!("open index {:?}", t.elapsed());
    let t = Instant::now();
    vault::reconcile_index(&root, &db).unwrap();
    println!("unchanged reconcile {:?}", t.elapsed());
    let t = Instant::now();
    db.files().unwrap();
    println!("load all rows (shelf_summary) {:?}", t.elapsed());
    for word in ["acme", "ac", "zzqxv"] {
        let t = Instant::now();
        search::search(&db, word).unwrap();
        println!("search {word} {:?}", t.elapsed());
    }
    let t = Instant::now();
    search::search(&db, "zzqxv").unwrap();
    println!("search zzqxv (second) {:?}", t.elapsed());

    drop(db);
    let state = AppState::new(&data, Arc::new(QuietEngine));
    state.vault_choose(&root).unwrap();
    let t = Instant::now();
    let summary = state.shelf_summary().unwrap();
    println!(
        "shelf_summary {:?} ({} shelves)",
        t.elapsed(),
        summary.len()
    );
    let first = state.list_inbox().unwrap();
    let all = state.list_shelf("Receipts").unwrap_or_default();
    let id = all
        .first()
        .map(|file| file.id)
        .or_else(|| first.first().map(|file| file.id))
        .expect("one row");
    let t = Instant::now();
    for _ in 0..200 {
        state.get_file(id).unwrap();
    }
    println!("get_file x200 {:?}", t.elapsed());
}

#[test]
#[ignore]
fn large_queue_and_progress() {
    let temp = temp_dir("speed-queue");
    let root = temp.path().join("Vault");
    let data = temp.path().join("app-data");
    vault::create_vault(&root).unwrap();
    let png = synthetic_png();
    let inbox = root.join("Inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    for i in 0..5000 {
        std::fs::write(inbox.join(format!("paper-{i:05}.png")), &png).unwrap();
    }
    let db = Db::open(&data).unwrap();
    let t = Instant::now();
    vault::reconcile_index(&root, &db).unwrap();
    println!("queue setup reconcile {:?}", t.elapsed());
    drop(db);

    let payloads = Arc::new(AtomicUsize::new(0));
    let changed_total = Arc::new(AtomicUsize::new(0));
    let biggest = Arc::new(AtomicUsize::new(0));
    let running_payloads = Arc::clone(&payloads);
    let running_changed = Arc::clone(&changed_total);
    let running_biggest = Arc::clone(&biggest);
    let sink = Arc::new(move |payload: OcrProgressPayload| {
        running_payloads.fetch_add(1, Ordering::SeqCst);
        running_changed.fetch_add(payload.files.len(), Ordering::SeqCst);
        running_biggest.fetch_max(payload.files.len(), Ordering::SeqCst);
    });
    let engine = Arc::new(GatedEngine::new(true, 2));
    let state = AppState::new_with_sink(&data, Arc::clone(&engine) as _, sink);
    let t = Instant::now();
    state.vault_choose(&root).unwrap();
    println!("attach+reconcile {:?}", t.elapsed());
    let listing = state.list_inbox().unwrap();
    let id = listing[0].id;
    let t = Instant::now();
    for _ in 0..200 {
        state.get_file(id).unwrap();
    }
    println!("get_file x200 with 5000 queued {:?}", t.elapsed());
    println!(
        "progress payloads {} changed_total {} biggest {} (right after get_file)",
        payloads.load(Ordering::SeqCst),
        changed_total.load(Ordering::SeqCst),
        biggest.load(Ordering::SeqCst)
    );
    std::thread::sleep(Duration::from_millis(1000));
    println!(
        "progress payloads {} changed_total {} biggest {} (+1s)",
        payloads.load(Ordering::SeqCst),
        changed_total.load(Ordering::SeqCst),
        biggest.load(Ordering::SeqCst)
    );
}

#[test]
#[ignore]
fn page_image_cost() {
    let temp = temp_dir("speed-pages");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let source = temp.path().join("source");
    std::fs::create_dir_all(&source).unwrap();
    let big = DynamicImage::ImageRgb8(RgbImage::from_pixel(4000, 3000, Rgb([120, 80, 40])));
    let big_path = source.join("big.png");
    big.save(&big_path).unwrap();
    let pdf_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("footer.pdf");
    let pdf_copy = source.join("footer.pdf");
    std::fs::copy(&pdf_path, &pdf_copy).unwrap();

    let state = AppState::new(&app_data, Arc::new(QuietEngine));
    state.vault_choose(&vault_root).unwrap();
    let imports = state
        .import_paths(vec![
            big_path.to_string_lossy().into_owned(),
            pdf_copy.to_string_lossy().into_owned(),
        ])
        .unwrap();
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let big_id = imports[0].id.unwrap();
    let pdf_id = imports[1].id.unwrap();
    for (label, id) in [("photo", big_id), ("pdf", pdf_id)] {
        for round in 0..2 {
            let t = Instant::now();
            let image = state.get_page_image(id, 0, 240).unwrap();
            println!(
                "{label} get_page_image(240) #{round}: {:?} ({}x{})",
                t.elapsed(),
                image.width,
                image.height
            );
        }
    }
    let t = Instant::now();
    let image = state.get_page_image(pdf_id, 0, 1800).unwrap();
    println!(
        "pdf get_page_image(1800): {:?} ({}x{})",
        t.elapsed(),
        image.width,
        image.height
    );
}

#[test]
#[ignore]
fn shelf_summary_probe() {
    let temp = temp_dir("speed-shelf");
    let root = temp.path().join("Vault");
    let data = temp.path().join("app-data");
    vault::create_vault(&root).unwrap();
    let png = synthetic_png();
    for i in 0..5000 {
        let dir = root.join(format!("Receipts/{}", 2016 + i % 10));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("paper-{i:05}.png")), &png).unwrap();
    }
    let db = Db::open(&data).unwrap();
    let t = Instant::now();
    vault::reconcile_index(&root, &db).unwrap();
    println!("shelf probe reconcile {:?}", t.elapsed());
    let t = Instant::now();
    db.files().unwrap();
    println!("shelf probe files() {:?}", t.elapsed());
    drop(db);
    let state = AppState::new(&data, Arc::new(QuietEngine));
    state.vault_choose(&root).unwrap();
    let t = Instant::now();
    let summary = state.shelf_summary().unwrap();
    println!(
        "shelf probe shelf_summary {:?} total {}",
        t.elapsed(),
        summary.iter().map(|row| row.count).sum::<usize>()
    );
    let t = Instant::now();
    let summary = state.shelf_summary().unwrap();
    println!(
        "shelf probe shelf_summary second {:?} total {}",
        t.elapsed(),
        summary.iter().map(|row| row.count).sum::<usize>()
    );
}

fn count_money_files(root: &Path) -> usize {
    std::fs::read_dir(root.join(".ligpit").join("money"))
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.file_name().to_string_lossy().ends_with(".json"))
                .count()
        })
        .unwrap_or(0)
}

#[test]
#[ignore]
fn money_5000_papers_probe() {
    let temp = temp_dir("speed-money");
    let root = temp.path().join("Vault");
    let data = temp.path().join("app-data");
    vault::create_vault(&root).unwrap();
    let paper_count: usize = std::env::var("MONEY_PROBE_PAPERS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(5000);
    let typed_count: usize = std::env::var("MONEY_PROBE_TYPED")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(500);
    let text = "ACME HARDWARE\nTOTAL PHP 1,250.00";
    let setup = Instant::now();
    for i in 0..paper_count {
        let rel = format!("Receipts/2026/paper-{i:05}.png");
        let path = root.join(&rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("invented paper {i}")).unwrap();
        let sha = fsops::sha256_file(&path).unwrap();
        metadata::write_ocr_record(
            &root,
            &sha,
            &metadata::OcrRecord {
                engine: Some("mock".to_string()),
                state: "done".to_string(),
                text: text.to_string(),
            },
        )
        .unwrap();
        let mut meta = metadata::Metadata::new(&sha, &rel);
        meta.store = Some(format!("Shop {}", i % 20));
        meta.date = Some("2026-03-14".to_string());
        meta.state = "none".to_string();
        meta.filed_at_us = Some(1_700_000_000_000_000 + i as i64);
        metadata::write_metadata(&root, &meta).unwrap();
        if i >= paper_count - typed_count {
            let mut record =
                MoneyRecord::new(&sha, &rel, MoneyDocKind::Receipt, MoneySource::Typed);
            record.total_minor = Some("125000".to_string());
            record.currency = Some("PHP".to_string());
            record.places = 2;
            money::write(&root, &record).unwrap();
        }
    }
    let inbox_rel = "Inbox/guess.png";
    let inbox_path = root.join(inbox_rel);
    std::fs::create_dir_all(inbox_path.parent().unwrap()).unwrap();
    std::fs::write(&inbox_path, b"invented inbox paper").unwrap();
    let inbox_sha = fsops::sha256_file(&inbox_path).unwrap();
    metadata::write_ocr_record(
        &root,
        &inbox_sha,
        &metadata::OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: "CORNER SHOP\nTOTAL 45.00".to_string(),
        },
    )
    .unwrap();
    let file_rel = "Inbox/file.png";
    let file_path = root.join(file_rel);
    std::fs::write(&file_path, b"invented filing paper").unwrap();
    let file_sha = fsops::sha256_file(&file_path).unwrap();
    metadata::write_ocr_record(
        &root,
        &file_sha,
        &metadata::OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: text.to_string(),
        },
    )
    .unwrap();
    println!("setup {:?}", setup.elapsed());

    let pause = money_backfill::testing::pause_at_index(0);
    let state = AppState::new(&data, Arc::new(QuietEngine));
    let t = Instant::now();
    state.vault_choose(&root).unwrap();
    println!("open vault {:?}", t.elapsed());
    assert!(
        pause.wait_reached(Duration::from_secs(60)),
        "backfill paused at first untyped paper"
    );
    let inbox_id = state
        .list_inbox()
        .unwrap()
        .iter()
        .find(|row| row.path == inbox_rel)
        .unwrap()
        .id;

    let t = Instant::now();
    let first = state.suggest_file(inbox_id).unwrap();
    println!("one suggestion (first, loads list) {:?}", t.elapsed());
    assert!(first.money.is_some());
    let t = Instant::now();
    for _ in 0..200 {
        state.suggest_file(inbox_id).unwrap();
    }
    println!("200 suggestions {:?}", t.elapsed());

    let file_id = state
        .list_inbox()
        .unwrap()
        .iter()
        .find(|row| row.path == file_rel)
        .unwrap()
        .id;
    let t = Instant::now();
    state
        .file_file(
            file_id,
            ligpit_lib::commands::FileEdits {
                shelf: Some("Receipts".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
    println!("one filing {:?}", t.elapsed());
    let before_release = count_money_files(&root);
    pause.release();
    money_backfill::testing::clear();
    let t = Instant::now();
    let target = paper_count + 1;
    while count_money_files(&root) < target {
        if t.elapsed() > Duration::from_secs(300) {
            panic!(
                "backfill did not finish: {} of {} (before release {})",
                count_money_files(&root),
                target,
                before_release
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    println!(
        "whole backfill of {} papers with {} typed {:?} (records before release {})",
        paper_count,
        typed_count,
        t.elapsed(),
        before_release
    );
}
