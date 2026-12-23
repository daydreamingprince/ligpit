//! Volume checks for a 10,000-paper Vault. All fixtures are synthetic.

mod common;

use common::{cpu_duration, cpu_duration_once, min_cpu_span, temp_dir, write_file};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, VaultState};
use ligpit_lib::fsops;
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::vault;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct FixedEngine {
    text: String,
    calls: AtomicUsize,
}

impl FixedEngine {
    fn new(text: &str) -> Arc<Self> {
        Arc::new(Self {
            text: text.to_string(),
            calls: AtomicUsize::new(0),
        })
    }
}

impl OcrEngine for FixedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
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

fn synthetic_png(seed: u8) -> Vec<u8> {
    let image = RgbImage::from_fn(16, 16, |x, y| {
        Rgb([
            seed,
            seed.wrapping_add((x * 3) as u8),
            seed.wrapping_add((y * 5) as u8),
        ])
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("synthetic PNG encodes");
    cursor.into_inner()
}

fn choose_vault(state: &AppState, root: &Path) {
    state.vault_choose(root).expect("vault should be chosen");
}

fn vault_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn import_ready(state: &AppState, temp: &Path, name: &str, bytes: &[u8]) -> (i64, String, String) {
    let source = temp.join(name);
    write_file(&source, bytes);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    assert_eq!(
        imported[0].status,
        ligpit_lib::intake::ImportStatus::Imported,
        "{imported:?}"
    );
    let id = imported[0].id.expect("id");
    let path = imported[0].path.clone().expect("path");
    let sha = imported[0].sha256.clone().expect("sha");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    (id, path, sha)
}

fn file_paper(state: &AppState, id: i64, shelf: &str, date: &str, filename: &str) {
    let result = state
        .file_file(
            id,
            FileEdits {
                shelf: Some(shelf.to_string()),
                date: Some(date.to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Claw Hammer".to_string()),
                filename: Some(filename.to_string()),
                due_date: Some("2028-03-04".to_string()),
                reminder_note: Some("Keep the receipt".to_string()),
                total_minor: None,
                currency: None,
                money_direction: None,
            },
        )
        .expect("filing should succeed");
    assert_eq!(result.file.filename, filename);
}

fn rss_kb() -> Option<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    String::from_utf8(output.stdout)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
}

#[test]
fn volume_ten_thousand_papers_stays_responsive() {
    let temp = temp_dir("ligpit-volume-ten-thousand");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let shelves = [
        "Receipts",
        "Warranties",
        "Bills",
        "IDs",
        "Medical",
        "Important",
    ];
    let mut hashes = Vec::with_capacity(10_000);
    let mut texts = Vec::with_capacity(10_000);
    for index in 0..10_000u32 {
        let shelf = shelves[index as usize % shelves.len()];
        let rel = format!("{shelf}/2026/paper-{index:05}.png");
        let path = vault_path(&root, &rel);
        let bytes = format!("synthetic paper {index} for volume measurement").into_bytes();
        write_file(&path, &bytes);
        let sha = fsops::sha256_file(&path).expect("hash");
        let mut record = Metadata::new(&sha, &rel);
        record.date = Some("2026-03-14".to_string());
        record.store = Some(format!("Store {}", index % 97));
        record.item = Some(format!("Item {}", index % 53));
        record.filed_at_us = Some(1_000_000 + index as i64);
        let json = serde_json::to_vec(&record).expect("metadata json");
        write_file(&metadata::metadata_path(&root, &sha), &json);
        let text = format!("VOLUME TOKEN {index:05}");
        let ocr = format!("engine: mock\nstate: done\n\n{text}\n");
        write_file(&metadata::ocr_path(&root, &sha), ocr.as_bytes());
        hashes.push(sha);
        texts.push(text);
    }
    {
        let setup_state = AppState::new(&app_data, FixedEngine::new("unused"));
        choose_vault(&setup_state, &root);
        drop(setup_state);
    }

    let before_rss = rss_kb().unwrap_or(0);
    let mut start_elapsed = Duration::MAX;
    let mut state = AppState::new(&app_data, FixedEngine::new("unused"));
    for run in 0..3 {
        if run > 0 {
            drop(state);
        }
        let (next, elapsed) = cpu_duration("volume start", || {
            AppState::new(&app_data, FixedEngine::new("unused"))
        });
        state = next;
        start_elapsed = start_elapsed.min(elapsed);
    }
    let after_rss = rss_kb().unwrap_or(0);
    assert_eq!(state.vault_status().state, VaultState::Ready);

    let mut search_elapsed = Duration::MAX;
    for _ in 0..3 {
        let (hits, elapsed) = cpu_duration("volume search", || {
            state.search("VOLUME TOKEN").expect("search")
        });
        search_elapsed = search_elapsed.min(elapsed);
        assert_eq!(hits.len(), 30);
    }

    let mut list_elapsed = Duration::MAX;
    for _ in 0..3 {
        let (receipts, elapsed) = cpu_duration("volume list", || {
            state.list_shelf("Receipts").expect("list shelf")
        });
        list_elapsed = list_elapsed.min(elapsed);
        assert!(!receipts.is_empty());
    }

    // Warm the one-time rules setup so the measured filings are the same
    // steady-state work the old best-of-three loop timed.
    let warm_name = "new-paper-warmup.png".to_string();
    let (warm_id, _, _) = import_ready(&state, temp.path(), &warm_name, &synthetic_png(76));
    file_paper(&state, warm_id, "Receipts", "2026-03-15", &warm_name);

    // Filing changes state, so it cannot repeat the same paper. File batches
    // of independent papers in one measured span until the span is at least
    // ten clock steps long, then divide by the batch size.
    let target = min_cpu_span();
    let mut next_paper = 0usize;
    let mut batch_size = 3usize;
    let file_elapsed = loop {
        let mut batch = Vec::with_capacity(batch_size);
        for _ in 0..batch_size {
            let index = next_paper;
            next_paper += 1;
            let name = format!("new-paper-{index}.png");
            let seed = 77u8.wrapping_add(index as u8);
            let (filing_id, _, _) = import_ready(&state, temp.path(), &name, &synthetic_png(seed));
            batch.push((filing_id, name));
        }
        let ((), elapsed) = cpu_duration_once("volume file batch", || {
            for (filing_id, name) in &batch {
                file_paper(&state, *filing_id, "Receipts", "2026-03-15", name);
            }
        });
        if elapsed >= target {
            break elapsed / u32::try_from(batch_size).expect("batch size fits in u32");
        }
        batch_size *= 2;
    };

    eprintln!(
        "volume 10000 cpu: start={start_elapsed:?} search={search_elapsed:?} list={list_elapsed:?} file={file_elapsed:?} rss_before={before_rss}kb rss_after={after_rss}kb"
    );
    // Debug builds run this scan unoptimized; the strict user threshold is
    // checked for interactive operations below and this bound catches the old
    // multi-second sidecar-reading regression.
    assert!(
        start_elapsed < Duration::from_secs(6),
        "debug start with 10000 papers regressed to {start_elapsed:?}"
    );
    assert!(
        search_elapsed < Duration::from_millis(500),
        "search took {search_elapsed:?}"
    );
    assert!(
        list_elapsed < Duration::from_millis(500),
        "opening a drawer with 10000 papers took {list_elapsed:?}"
    );
    assert!(
        file_elapsed < Duration::from_millis(500),
        "filing one paper took {file_elapsed:?}"
    );
    let _ = hashes;
    let _ = texts;
}

#[test]
fn suggestion_scans_a_full_year_folder_without_noticeable_delay() {
    let temp = temp_dir("ligpit-volume-suggest");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let state = AppState::new(
        &app_data,
        FixedEngine::new(
            "ACME HARDWARE\nOFFICIAL RECEIPT\nDate: 2026-03-14\nItem: Claw Hammer\nTotal: 12.00",
        ),
    );
    choose_vault(&state, &root);
    let year_dir = vault_path(&root, "Receipts/2026");
    std::fs::create_dir_all(&year_dir).expect("year folder");
    for index in 0..10_000u32 {
        std::fs::write(year_dir.join(format!("paper-{index:05}.png")), b"synthetic")
            .expect("paper in year folder");
    }
    let (id, _, _) = import_ready(&state, temp.path(), "new-receipt.png", &synthetic_png(88));
    let mut best = Duration::MAX;
    let mut last = String::new();
    for _ in 0..3 {
        let started = Instant::now();
        let suggestion = state.suggest_file(id).expect("suggestion");
        best = best.min(started.elapsed());
        last = suggestion.filename;
    }
    eprintln!("suggest_file in a 10000 file year folder took {best:?} ({last})");
    assert!(
        best < Duration::from_millis(100),
        "suggestion took {best:?} in a 10000 file year folder"
    );
}
