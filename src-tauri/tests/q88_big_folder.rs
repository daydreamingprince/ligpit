//! A big invented folder (5,000 and 10,000 papers) for the speed work.
//! Everything here is synthetic: plain tiny files, invented names and words,
//! inside a temporary folder. The generator is shared by the measurement
//! probe and the work-count tests.

mod common;

use chrono::{Local, NaiveDate};
use common::temp_dir;
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, VaultState};
use ligpit_lib::db::{self, Db};
use ligpit_lib::fsops;
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::money::{self, DocKind, MoneyDirection, MoneyRecord, MoneySource};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::qr::{self, Marks, QrKind, QrRecord, QR_RECORD_VERSION};
use ligpit_lib::search;
use ligpit_lib::trash::{Trash, TrashError};
use ligpit_lib::vault::{self, VaultLayout};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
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

struct SlowEngine {
    delay: Duration,
    calls: AtomicUsize,
}

impl OcrEngine for SlowEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        std::thread::sleep(self.delay);
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(OcrOutput {
            text: "Invented slow reading".to_string(),
            lines: Vec::new(),
            engine: "slow".to_string(),
            duration_ms: self.delay.as_millis() as u64,
        })
    }
}

fn new_state_with_engine(
    app_data: &Path,
    root_base: &Path,
    engine: Arc<dyn OcrEngine + Send + Sync>,
) -> Arc<AppState> {
    let trash = FakeTrash::new(root_base.join("TestTrash"));
    Arc::new(AppState::new_with_trash(app_data, engine, trash))
}

struct BlockingEngine {
    entered: (Mutex<bool>, Condvar),
    release: (Mutex<bool>, Condvar),
}

impl BlockingEngine {
    fn new() -> Self {
        Self {
            entered: (Mutex::new(false), Condvar::new()),
            release: (Mutex::new(false), Condvar::new()),
        }
    }

    fn wait_entered(&self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut entered = self.entered.0.lock().unwrap_or_else(|p| p.into_inner());
        while !*entered {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            entered = self
                .entered
                .1
                .wait_timeout(entered, deadline - now)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        true
    }

    fn release(&self) {
        *self.release.0.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.release.1.notify_all();
    }
}

impl OcrEngine for BlockingEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        *self.entered.0.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.entered.1.notify_all();
        let mut release = self.release.0.lock().unwrap_or_else(|p| p.into_inner());
        while !*release {
            release = self
                .release
                .1
                .wait(release)
                .unwrap_or_else(|p| p.into_inner());
        }
        Ok(OcrOutput {
            text: "Invented blocked reading".to_string(),
            lines: Vec::new(),
            engine: "blocking".to_string(),
            duration_ms: 1,
        })
    }
}

struct FakeTrash {
    root: PathBuf,
}

impl FakeTrash {
    fn new(root: PathBuf) -> Arc<Self> {
        fs::create_dir_all(&root).expect("fake trash folder");
        Arc::new(Self { root })
    }
}

impl Trash for FakeTrash {
    fn can_trash(&self, _path: &Path) -> bool {
        true
    }

    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or(TrashError::Unavailable)?;
        let mut number = 1usize;
        loop {
            let candidate = if number == 1 {
                self.root.join(name)
            } else {
                self.root.join(format!("{number}-{name}"))
            };
            if fs::symlink_metadata(&candidate).is_err() {
                fs::rename(path, &candidate).map_err(|_| TrashError::Failed)?;
                return Ok(Some(candidate));
            }
            number += 1;
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn qr_png(seed: usize) -> Vec<u8> {
    let color = Rgb([
        (seed as u8).wrapping_mul(37).wrapping_add(11),
        (seed as u8).wrapping_mul(53).wrapping_add(29),
        (seed as u8).wrapping_mul(17).wrapping_add(71),
    ]);
    let tag = [
        (seed & 0xff) as u8,
        ((seed >> 8) & 0xff) as u8,
        ((seed >> 16) & 0xff) as u8,
    ];
    let image = RgbImage::from_fn(12, 12, |x, y| {
        if x == 0 && y == 0 {
            Rgb(tag)
        } else {
            Rgb([color[0] ^ x as u8, color[1] ^ y as u8, color[2]])
        }
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("synthetic PNG encodes");
    cursor.into_inner()
}

fn write_new(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent folder");
    }
    fs::write(path, bytes).expect("synthetic file");
}

const SHELVES: [&str; 6] = [
    "Receipts",
    "Warranties",
    "Bills",
    "IDs",
    "Medical",
    "Important",
];
const CURRENCIES: [(&str, u8); 5] = [("PHP", 2), ("USD", 2), ("EUR", 2), ("JPY", 0), ("GBP", 2)];

#[allow(dead_code)]
struct BigFolder {
    app_data: PathBuf,
    papers: usize,
    qr_papers: usize,
    duplicates: usize,
    money_records: usize,
    reminders: usize,
}

/// Builds a synthetic Vault with `papers` picture rows:
/// - 6 drawers spread over 2019..2026, plus 2% Inbox
/// - 5% QR code pictures in `QR Codes/<Kind>/` with saved QR records
/// - 2% duplicate copies sharing bytes and records
/// - ~90% of filed papers have a money record, some typed
/// - ~10% have a reminder due date, some pending/snoozed/done
/// - every 17th name is long; some papers carry notes
fn build_big_folder(root: &Path, app_data: &Path, papers: usize) -> BigFolder {
    let layout: VaultLayout = vault::create_vault(root).expect("create vault");
    let today = Local::now().date_naive();
    let mut last_unique: Option<(String, Vec<u8>)> = None;
    let mut qr_papers = 0usize;
    let mut duplicates = 0usize;
    let mut money_records = 0usize;
    let mut reminders = 0usize;
    let mut qr_index = 0usize;
    for i in 0..papers {
        // Every 50th row is a second copy of the paper before it in another drawer.
        if i > 0 && i % 50 == 49 {
            let Some((hash, bytes)) = last_unique.clone() else {
                continue;
            };
            let shelf = SHELVES[(i / 50) % SHELVES.len()];
            let year = 2019 + (i / 50) % 8;
            let rel = format!("{shelf}/{year}/copy-{i:05}-of-receipt.pdf");
            write_new(&root.join(&rel), &bytes);
            let _ = hash;
            duplicates += 1;
            continue;
        }
        if i % 20 == 0 {
            // A QR code picture in its own kind folder.
            let kind = QrKind::ALL[qr_index % QrKind::ALL.len()];
            qr_index += 1;
            let bytes = qr_png(i);
            let hash = sha256_hex(&bytes);
            let folder = kind.display_name().replace(' ', "-");
            let rel = format!("QR Codes/{folder}/{kind:?}-code-{i:05}.png");
            write_new(&root.join(&rel), &bytes);
            let record = QrRecord {
                version: QR_RECORD_VERSION,
                sha256: hash.clone(),
                last_known_rel_path: rel.clone(),
                kind,
                person_label: if i % 40 == 0 {
                    Some(format!("Invented Person {i}"))
                } else {
                    None
                },
                app_label: Some(format!("Invented App {i}")),
                masked_details: vec![format!("ending {}", 1000 + i % 9000)],
                marks: Marks::default(),
                contains_sign_in_code: Some(kind == QrKind::SignInCode),
            };
            let bytes = {
                let mut bytes = serde_json::to_vec_pretty(&record).expect("qr record json");
                bytes.push(b'\n');
                bytes
            };
            write_new(
                &layout.ligpit.join("qr").join(format!("{hash}.json")),
                &bytes,
            );
            write_records_for(
                &layout,
                &hash,
                &rel,
                i,
                today,
                false,
                &mut money_records,
                false,
            );
            qr_papers += 1;
            last_unique = Some((hash, bytes));
            continue;
        }
        let inbox = i % 50 == 0;
        let (rel, bytes) = if inbox {
            let rel = format!("Inbox/invented-waiting-{i:05}.png");
            let bytes = qr_png(i + 1_000_000);
            (rel, bytes)
        } else {
            let shelf = SHELVES[i % SHELVES.len()];
            let year = 2019 + (i / SHELVES.len()) % 8;
            let long = if i % 17 == 0 {
                format!(
                    "_invented-shop-name-with-many-ordinary-words-{}",
                    "extra-".repeat(12)
                )
            } else {
                String::new()
            };
            let ext = if i % 4 == 0 { "png" } else { "pdf" };
            let name = format!(
                "{year}-{:02}-{:02}_invented-shop-{i:05}{long}.{ext}",
                1 + i % 12,
                1 + i % 27
            );
            let rel = format!("{shelf}/{year}/{name}");
            let bytes = format!(
                "Invented paper {i}; total paid {}.{:02}",
                12 + i % 900,
                i % 100
            )
            .into_bytes();
            (rel, bytes)
        };
        let hash = sha256_hex(&bytes);
        write_new(&root.join(&rel), &bytes);
        let has_reminder = i % 10 == 0 && !inbox;
        if has_reminder {
            reminders += 1;
        }
        write_records_for(
            &layout,
            &hash,
            &rel,
            i,
            today,
            has_reminder,
            &mut money_records,
            !inbox,
        );
        last_unique = Some((hash, bytes));
    }
    // Settings point at this folder so a fresh launch opens it directly.
    fs::create_dir_all(app_data).expect("app data");
    let settings = serde_json::json!({ "vault_path": root });
    fs::write(app_data.join("settings.json"), settings.to_string()).expect("settings");
    BigFolder {
        app_data: app_data.to_path_buf(),
        papers,
        qr_papers,
        duplicates,
        money_records,
        reminders,
    }
}

#[allow(clippy::too_many_arguments)]
fn write_records_for(
    layout: &VaultLayout,
    hash: &str,
    rel: &str,
    i: usize,
    today: NaiveDate,
    has_reminder: bool,
    money_records: &mut usize,
    filed: bool,
) {
    let mut meta = Metadata::new(hash, rel);
    if filed {
        meta.store = Some(format!("Invented Shop {}", i % 97));
        meta.item = Some(format!("Invented item {}", i % 211));
        meta.date = Some(format!(
            "{}-{:02}-{:02}",
            2019 + (i / 6) % 8,
            1 + i % 12,
            1 + i % 27
        ));
        meta.filed_at_us = Some(1_700_000_000_000_000 + i as i64);
    }
    if has_reminder {
        let offset = (i / 10) as i64 % 45 - 7;
        let due = today + chrono::Duration::days(offset);
        meta.due_date = Some(due.format("%Y-%m-%d").to_string());
        meta.reminder_note = Some(format!("Invented note for paper {i}"));
        meta.state = match (i / 10) % 4 {
            0 => "none",
            1 => "pending",
            2 => "snoozed",
            _ => "done",
        }
        .to_string();
        if meta.state == "snoozed" {
            meta.snoozed_until = Some(
                (today + chrono::Duration::days(3))
                    .format("%Y-%m-%d")
                    .to_string(),
            );
        }
    }
    let meta_bytes = serde_json::to_vec_pretty(&meta).expect("metadata json");
    write_new(
        &layout.ligpit.join("metadata").join(format!("{hash}.json")),
        &meta_bytes,
    );

    let text = format!(
        "INVENTED SHOP {i}\nReceipt or bill number {i:05}\nTOTAL {} {}.{:02}\nThank you for your custom",
        CURRENCIES[i % CURRENCIES.len()].0,
        12 + i % 900,
        i % 100
    );
    let ocr = format!("engine: quiet\nstate: done\ncode-check: 2\nhas-code: no\n\n{text}");
    write_new(
        &layout.ligpit.join("ocr").join(format!("{hash}.txt")),
        ocr.as_bytes(),
    );

    if filed && i % 10 != 3 {
        let (currency, places) = CURRENCIES[i % CURRENCIES.len()];
        let typed = i.is_multiple_of(11);
        let mut record = MoneyRecord::new(
            hash,
            rel,
            match i % 4 {
                0 => DocKind::Receipt,
                1 => DocKind::Bill,
                2 => DocKind::Receipt,
                _ => DocKind::Other,
            },
            if typed {
                MoneySource::Typed
            } else {
                MoneySource::Read
            },
        );
        record.total_minor = Some(format!("{}{}", 12 + i % 900, "00".repeat(places as usize)));
        record.places = places;
        record.currency = Some(currency.to_string());
        record.money_direction = Some(if i.is_multiple_of(7) {
            MoneyDirection::In
        } else {
            MoneyDirection::Out
        });
        if typed {
            record.total_typed = Some(true);
            record.currency_typed = Some(true);
            record.extra.insert(
                "typed_at_us".to_string(),
                serde_json::Value::from(1_700_000_000_000_000i64 + i as i64),
            );
        }
        let mut bytes = serde_json::to_vec_pretty(&record).expect("money json");
        bytes.push(b'\n');
        write_new(
            &layout.ligpit.join("money").join(format!("{hash}.json")),
            &bytes,
        );
        *money_records += 1;
    }
}

fn new_state(app_data: &Path, root_base: &Path) -> Arc<AppState> {
    let trash = FakeTrash::new(root_base.join("TestTrash"));
    Arc::new(AppState::new_with_trash(
        app_data,
        Arc::new(QuietEngine),
        trash,
    ))
}

struct RssMonitor {
    stop: Arc<AtomicBool>,
    peak: Arc<AtomicU64>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl RssMonitor {
    fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let peak = Arc::new(AtomicU64::new(0));
        let stop_flag = Arc::clone(&stop);
        let peak_flag = Arc::clone(&peak);
        let handle = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::SeqCst) {
                let now = rss_kb();
                peak_flag.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(50));
            }
            let now = rss_kb();
            peak_flag.fetch_max(now, Ordering::SeqCst);
        });
        Self {
            stop,
            peak,
            handle: Some(handle),
        }
    }

    fn finish(mut self) -> u64 {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        self.peak.load(Ordering::SeqCst)
    }
}

#[cfg(debug_assertions)]
fn reset_open_read_counters() {
    metadata::testing::reset_reads();
    metadata::testing::reset_ocr_mark_reads();
}

#[cfg(not(debug_assertions))]
fn reset_open_read_counters() {}

#[cfg(debug_assertions)]
fn open_read_counts() -> (usize, usize) {
    (
        metadata::testing::read_count(),
        metadata::testing::ocr_mark_reads(),
    )
}

#[cfg(not(debug_assertions))]
fn open_read_counts() -> (usize, usize) {
    (0, 0)
}

#[cfg(debug_assertions)]
fn reset_testing_counters() {
    metadata::testing::reset_reads();
    money::testing::reset_reads();
    qr::testing::reset_record_reads();
}

#[cfg(not(debug_assertions))]
fn reset_testing_counters() {}

#[cfg(debug_assertions)]
fn testing_counts() -> (usize, usize, usize) {
    (
        metadata::testing::read_count(),
        money::testing::read_count(),
        qr::testing::record_reads(),
    )
}

#[cfg(not(debug_assertions))]
fn testing_counts() -> (usize, usize, usize) {
    (0, 0, 0)
}

fn timed<T>(label: &str, mut run: impl FnMut() -> T) -> T {
    let started = Instant::now();
    let value = run();
    println!(
        "Q88 time {} {:.2} ms",
        label,
        started.elapsed().as_secs_f64() * 1000.0
    );
    value
}

fn delete_index(app_data: &Path) {
    for name in ["index.sqlite3", "index.sqlite3-wal", "index.sqlite3-shm"] {
        let path = app_data.join(name);
        let _ = fs::remove_file(path);
    }
}

fn rss_kb() -> u64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .unwrap_or(0)
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    values[values.len() / 2]
}

#[test]
#[ignore]
fn big_folder_measure() {
    let papers: usize = std::env::var("Q88_PAPERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1000);
    let owned_temp = if std::env::var_os("Q88_ROOT").is_some() {
        None
    } else {
        Some(temp_dir("ligpit-q88-measure"))
    };
    let root_base = std::env::var("Q88_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| owned_temp.as_ref().expect("temp").path().to_path_buf());
    let root = root_base.join("Vault");
    let app_data = root_base.join("app-data");
    let fixture_marker = root_base.join("fixture.json");
    let generate = !fixture_marker.exists();
    let setup = Instant::now();
    let _fixture = if generate {
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&app_data);
        let fixture = build_big_folder(&root, &app_data, papers);
        fs::write(&fixture_marker, format!("{{\"papers\":{papers}}}")).expect("marker");
        fixture
    } else {
        BigFolder {
            app_data: app_data.clone(),
            papers,
            qr_papers: 0,
            duplicates: 0,
            money_records: 0,
            reminders: 0,
        }
    };
    println!(
        "Q88 fixture papers={} generated={} seconds={:.2} rss_kb={}",
        papers,
        generate,
        setup.elapsed().as_secs_f64(),
        rss_kb()
    );

    // First open with no index: 3 runs, each deletes the index outside the timed region.
    let mut first_opens = Vec::new();
    for run in 0..3 {
        delete_index(&app_data);
        reset_open_read_counters();
        let rss_before = rss_kb();
        let monitor = if run == 0 {
            Some(RssMonitor::start())
        } else {
            None
        };
        let started = Instant::now();
        let state = new_state(&app_data, &root_base);
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        let peak_after_ready = monitor.as_ref().map(|_| rss_kb());
        assert!(state.vault_status().state == VaultState::Ready);
        let wait_started = Instant::now();
        let idle = state.wait_until_ocr_idle(Duration::from_secs(120));
        let ocr_idle_ms = wait_started.elapsed().as_secs_f64() * 1000.0;
        let (open_meta_reads, open_mark_reads) = open_read_counts();
        let peak = monitor.map(|m| m.finish()).unwrap_or(0);
        first_opens.push(elapsed);
        println!("Q88 first_open run={} ms={:.2} meta_reads={} ocr_mark_reads={} rss_before_kb={} rss_ready_kb={:?} peak_kb={} ocr_idle={} ocr_idle_ms={:.2}", run, elapsed, open_meta_reads, open_mark_reads, rss_before, peak_after_ready, peak, idle, ocr_idle_ms);
        if run == 0 {
            let inbox = timed("first_inbox", || state.list_inbox().expect("inbox"));
            let shelves = timed("first_shelves", || state.shelf_summary().expect("summary"));
            let first_shelf = timed("first_list_shelf", || {
                state.list_shelf("Receipts").expect("shelf")
            });
            let search = timed("first_search", || state.search("invented").expect("search"));
            let coming = timed("first_coming_up", || {
                state
                    .coming_up(Local::now().date_naive().format("%Y-%m-%d").to_string())
                    .expect("coming")
            });
            let qr = timed("first_qr_list", || state.qr_list().expect("qr list"));
            println!("Q88 first_counts inbox={} shelves={} shelf_rows={} search_total={} coming={} qr={}",
                inbox.len(), shelves.len(), first_shelf.len(), search.total, coming.len(), qr.len());
        }
        // Let background work settle before the next run.
        let _ = state.wait_until_ocr_idle(Duration::from_secs(120));
        let _ = state.wait_until_money_idle(Duration::from_secs(120));
        drop(state);
    }

    // Later opens: 3 runs with the index present.
    let mut later_opens = Vec::new();
    for run in 0..3 {
        reset_open_read_counters();
        let started = Instant::now();
        let state = new_state(&app_data, &root_base);
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        assert!(state.vault_status().state == ligpit_lib::commands::VaultState::Ready);
        let idle_started = Instant::now();
        let _ = state.wait_until_ocr_idle(Duration::from_secs(120));
        let ocr_idle_ms = idle_started.elapsed().as_secs_f64() * 1000.0;
        let money_started = Instant::now();
        let _ = state.wait_until_money_idle(Duration::from_secs(120));
        let money_idle_ms = money_started.elapsed().as_secs_f64() * 1000.0;
        let (open_meta_reads, open_mark_reads) = open_read_counts();
        later_opens.push(elapsed);
        println!("Q88 later_open run={} ms={:.2} meta_reads={} ocr_mark_reads={} ocr_idle_ms={:.2} money_idle_ms={:.2}", run, elapsed, open_meta_reads, open_mark_reads, ocr_idle_ms, money_idle_ms);
        if run == 0 {
            let inbox = timed("later_inbox", || state.list_inbox().expect("inbox"));
            let detailed: Vec<_> = inbox.iter().take(5).map(|view| view.id).collect();
            for id in detailed {
                let _ = timed("later_get_file", || state.get_file(id).expect("file"));
            }
            let _ = timed("later_shelf_summary", || {
                state.shelf_summary().expect("summary")
            });
            let _ = timed("later_list_shelf", || {
                state.list_shelf("Receipts").expect("shelf")
            });
            let _ = timed("later_recent", || state.recent_filings(10).expect("recent"));
            let _ = timed("later_coming_up", || {
                state
                    .coming_up(Local::now().date_naive().format("%Y-%m-%d").to_string())
                    .expect("coming")
            });
            let _ = timed("later_list_reminders", || {
                state
                    .list_reminders(Local::now().date_naive().format("%Y-%m-%d").to_string())
                    .expect("reminders")
            });
            let _ = timed("later_qr_list", || state.qr_list().expect("qr list"));
            let search_prefixes = [
                "i",
                "in",
                "inv",
                "inve",
                "inven",
                "invent",
                "invented",
                "invented s",
                "invented shop 12",
                "12",
            ];
            for query in search_prefixes {
                let answer = timed("later_search", || state.search(query).expect("search"));
                println!("Q88 search query={query:?} total={}", answer.total);
            }
            // Open one shelf row and read its details.
            let rows = state.list_shelf("Receipts").expect("shelf");
            if let Some(row) = rows.first() {
                let _ = timed("later_get_file_shelf", || {
                    state.get_file(row.id).expect("file")
                });
            }
            let _ = timed("later_coming_up_again", || {
                state
                    .coming_up(Local::now().date_naive().format("%Y-%m-%d").to_string())
                    .expect("coming")
            });
        }
        let _ = state.wait_until_ocr_idle(Duration::from_secs(120));
        let _ = state.wait_until_money_idle(Duration::from_secs(120));
        drop(state);
    }

    // Later open after 50 outside changes (rename 25, edit 25) x3.
    let mut outside_opens = Vec::new();
    for round in 0..3 {
        let receipts = root.join("Receipts").join("2026");
        let mut changed = 0;
        for shelf in SHELVES {
            for year in 2019..=2026 {
                let dir = root.join(shelf).join(year.to_string());
                let Ok(entries) = fs::read_dir(&dir) else {
                    continue;
                };
                for entry in entries.flatten() {
                    if changed >= 50 {
                        break;
                    }
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) != Some("pdf") {
                        continue;
                    }
                    let name = path.file_name().unwrap().to_string_lossy().into_owned();
                    if name.starts_with("outside-") {
                        continue;
                    }
                    if changed % 2 == 0 {
                        let target = dir.join(format!("outside-r{round}-{name}"));
                        if fs::rename(&path, &target).is_ok() {
                            changed += 1;
                        }
                    } else {
                        let mut bytes = fs::read(&path).unwrap_or_default();
                        bytes.extend_from_slice(format!(" outside {}", round).as_bytes());
                        if fs::write(&path, &bytes).is_ok() {
                            changed += 1;
                        }
                    }
                }
                if changed >= 50 {
                    break;
                }
            }
            if changed >= 50 {
                break;
            }
        }
        let _ = receipts;
        println!("Q88 outside_changes round={} changed={}", round, changed);
        let started = Instant::now();
        let state = new_state(&app_data, &root_base);
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        assert!(state.vault_status().state == ligpit_lib::commands::VaultState::Ready);
        outside_opens.push(elapsed);
        println!("Q88 outside_open round={} ms={:.2}", round, elapsed);
        let _ = state.wait_until_ocr_idle(Duration::from_secs(120));
        let _ = state.wait_until_money_idle(Duration::from_secs(120));
        drop(state);
    }

    // One-paper actions on the big folder: file, move, rename, undo, remove, restore.
    {
        let state = new_state(&app_data, &root_base);
        assert!(state.vault_status().state == VaultState::Ready);
        let _ = state.wait_until_ocr_idle(Duration::from_secs(120));
        let _ = state.wait_until_money_idle(Duration::from_secs(120));
        let inbox = state.list_inbox().expect("inbox");
        let mut picked = Vec::new();
        for row in inbox {
            if row.path.starts_with("Inbox/") {
                picked.push(row);
                if picked.len() == 2 {
                    break;
                }
            }
        }
        assert!(picked.len() == 2);
        let first = picked[0].id;
        let filed = timed("action_file", || {
            state
                .file_file(
                    first,
                    FileEdits {
                        shelf: Some("Receipts".to_string()),
                        date: Some("2025-02-03".to_string()),
                        store: Some("Invented Action Shop".to_string()),
                        item: Some("Invented Action Item".to_string()),
                        ..FileEdits::default()
                    },
                )
                .expect("file paper")
        });
        println!(
            "Q88 action filed id={} path={}",
            filed.file.id, filed.file.path
        );
        let moved = timed("action_move", || {
            state
                .move_file(first, "Warranties", Some("2025-02-03"))
                .expect("move paper")
        });
        println!("Q88 action moved path={}", moved.file.path);
        let renamed = timed("action_rename", || {
            state
                .rename_file(first, "renamed-action-paper.pdf")
                .expect("rename paper")
        });
        println!("Q88 action renamed path={}", renamed.file.path);
        let undone = timed("action_undo_filing", || {
            state.undo_filing(first).expect("undo rename")
        });
        println!("Q88 action undo_filing path={}", undone.file.path);
        let second = picked[1].id;
        let _ = timed("action_file_second", || {
            state
                .file_file(
                    second,
                    FileEdits {
                        shelf: Some("Bills".to_string()),
                        date: Some("2025-03-04".to_string()),
                        store: Some("Invented Bill Shop".to_string()),
                        item: Some("Invented Bill Item".to_string()),
                        ..FileEdits::default()
                    },
                )
                .expect("file second paper")
        });
        let check = timed("action_removal_check", || {
            state.removal_check(second).expect("removal check")
        });
        println!(
            "Q88 action removal_check copies={} can_trash={} reading={}",
            check.other_copies, check.can_trash, check.reading
        );
        let removed = timed("action_remove", || {
            state.remove_file(second).expect("remove paper")
        });
        println!("Q88 action removed path={}", removed.file.path);
        let restored = timed("action_restore_removed", || {
            state.restore_removed(second).expect("restore paper")
        });
        println!("Q88 action restored path={}", restored.file.path);
        let _ = state.wait_until_ocr_idle(Duration::from_secs(120));
        let _ = state.wait_until_money_idle(Duration::from_secs(120));
        drop(state);
    }

    println!(
        "Q88 summary papers={} first_median={:.2} later_median={:.2} outside_median={:.2} rss_end_kb={}",
        papers,
        median(first_opens),
        median(later_opens),
        median(outside_opens),
        rss_kb()
    );
    // Keep fixture around for repeat runs unless explicitly removed by caller.
}

#[test]
#[ignore]
fn components_measure() {
    let root_base = std::env::var("Q88_ROOT")
        .map(PathBuf::from)
        .expect("Q88_ROOT");
    let root = root_base.join("Vault");
    let app_data = root_base.join("app-data");
    let t = Instant::now();
    let (db, status) = Db::open_with_status(&app_data).expect("open db");
    println!(
        "Q88 comp db_open_ms={:.2} status={status:?}",
        t.elapsed().as_secs_f64() * 1000.0
    );
    let t = Instant::now();
    reset_testing_counters();
    let report = vault::reconcile_index(&root, &db).expect("reconcile");
    let (reconcile_meta_reads, reconcile_money_reads, _) = testing_counts();
    println!(
        "Q88 comp reconcile_ms={:.2} files={} reminders={} money_reads={} meta_reads={}",
        t.elapsed().as_secs_f64() * 1000.0,
        report.files_indexed,
        report.reminders,
        reconcile_money_reads,
        reconcile_meta_reads
    );
    let t = Instant::now();
    let rows = db.files().expect("files");
    println!(
        "Q88 comp db_files_ms={:.2} rows={}",
        t.elapsed().as_secs_f64() * 1000.0,
        rows.len()
    );
    let t = Instant::now();
    #[cfg(debug_assertions)]
    qr::testing::reset_record_reads();
    search::refresh_qr_search(&root, &db).expect("qr search");
    #[cfg(debug_assertions)]
    let qr_reads = qr::testing::record_reads();
    #[cfg(not(debug_assertions))]
    let qr_reads = 0usize;
    println!(
        "Q88 comp refresh_qr_search_ms={:.2} qr_reads={}",
        t.elapsed().as_secs_f64() * 1000.0,
        qr_reads
    );
    let t = Instant::now();
    let queued = db.queued_ocr_rows().expect("queued");
    println!(
        "Q88 comp queued_ocr_ms={:.2} rows={}",
        t.elapsed().as_secs_f64() * 1000.0,
        queued.len()
    );
    let t = Instant::now();
    #[cfg(debug_assertions)]
    money::testing::reset_reads();
    let records = money::list(&root).expect("money list");
    #[cfg(debug_assertions)]
    let money_list_reads = money::testing::read_count();
    #[cfg(not(debug_assertions))]
    let money_list_reads = 0usize;
    println!(
        "Q88 comp money_list_ms={:.2} records={} reads={}",
        t.elapsed().as_secs_f64() * 1000.0,
        records.len(),
        money_list_reads
    );
    drop(records);
    let t = Instant::now();
    #[cfg(debug_assertions)]
    metadata::testing::reset_reads();
    let typed = rows.iter().filter(|r| r.shelf.is_some()).count();
    #[cfg(debug_assertions)]
    let meta_reads_after = metadata::testing::read_count();
    #[cfg(not(debug_assertions))]
    let meta_reads_after = 0usize;
    println!(
        "Q88 comp shelved={} meta_reads_before={}",
        typed, meta_reads_after
    );
    // QR records read count via qr_list on state not here.
    drop(db);
    let _ = t;
}

#[cfg(debug_assertions)]
static Q88_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(debug_assertions)]
fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    Q88_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(debug_assertions)]
struct OpenedCase {
    _temp: tempfile::TempDir,
    root: PathBuf,
    app_data: PathBuf,
}

#[cfg(debug_assertions)]
fn opened_case(prefix: &str, papers: usize) -> OpenedCase {
    let temp = temp_dir(prefix);
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    let fixture = build_big_folder(&root, &app_data, papers);
    let state = new_state(&fixture.app_data, temp.path());
    assert!(state.vault_status().state == VaultState::Ready);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(state.wait_until_money_idle(Duration::from_secs(30)));
    drop(state);
    OpenedCase {
        _temp: temp,
        root,
        app_data,
    }
}

#[cfg(debug_assertions)]
#[test]
fn later_open_reads_no_metadata_money_or_ocr_records() {
    let _lock = test_lock();
    let case = opened_case("ligpit-q88-later-open", 240);
    metadata::testing::reset_reads();
    metadata::testing::reset_ocr_mark_reads();
    metadata::testing::reset_ocr_full_reads();
    money::testing::reset_reads();
    qr::testing::reset_record_reads();
    let state = new_state(&case.app_data, case._temp.path());
    assert!(state.vault_status().state == VaultState::Ready);
    assert_eq!(
        qr::testing::record_reads(),
        0,
        "opening must not read every QR record again"
    );
    assert_eq!(
        metadata::testing::read_count(),
        0,
        "opening must not read metadata records"
    );
    assert_eq!(
        metadata::testing::ocr_mark_reads(),
        0,
        "opening must not read every OCR header for a checked vault"
    );
    assert_eq!(
        metadata::testing::ocr_full_reads(),
        0,
        "opening must not read OCR record bodies for a checked vault"
    );
    assert_eq!(
        money::testing::read_count(),
        0,
        "opening must not read money records to follow paths"
    );
    let _ = state.wait_until_ocr_idle(Duration::from_secs(30));
    assert_eq!(
        metadata::testing::ocr_mark_reads(),
        0,
        "background idle wait must not scan every OCR header"
    );
    assert!(state.wait_until_money_idle(Duration::from_secs(30)));
    drop(state);
}

#[cfg(debug_assertions)]
#[test]
fn opening_after_outside_changes_reads_only_changed_records() {
    let _lock = test_lock();
    let case = opened_case("ligpit-q88-outside-open", 300);
    // Two papers change content and one is moved in Finder while closed.
    let receipt_dir = case.root.join("Receipts").join("2020");
    let bills_dir = case.root.join("Bills").join("2021");
    let receipts: Vec<PathBuf> = fs::read_dir(&receipt_dir)
        .expect("receipts")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext == "png" || ext == "pdf")
        })
        .collect();
    assert!(receipts.len() >= 4);
    for path in receipts.iter().take(2) {
        let mut bytes = fs::read(path).expect("read paper");
        bytes.extend_from_slice(b" outside change");
        fs::write(path, bytes).expect("change paper");
    }
    let first_bill = fs::read_dir(&bills_dir)
        .expect("bills")
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "pdf"))
        .or_else(|| {
            fs::read_dir(&bills_dir)
                .expect("bills again")
                .flatten()
                .map(|entry| entry.path())
                .next()
        })
        .expect("bill exists");
    let renamed = bills_dir.join("outside-renamed-paper.pdf");
    fs::rename(&first_bill, &renamed).expect("rename paper");

    metadata::testing::reset_reads();
    metadata::testing::reset_ocr_mark_reads();
    metadata::testing::reset_ocr_full_reads();
    money::testing::reset_reads();
    let state = new_state(&case.app_data, case._temp.path());
    assert!(state.vault_status().state == VaultState::Ready);
    let meta_reads = metadata::testing::read_count();
    let money_reads = money::testing::read_count();
    let mark_reads = metadata::testing::ocr_mark_reads();
    println!(
        "Q88 work outside_open meta_reads={} money_reads={} mark_reads={}",
        meta_reads, money_reads, mark_reads
    );
    assert!(
        meta_reads <= 10,
        "opening should read at most the changed metadata records, read {meta_reads}"
    );
    assert!(
        money_reads <= 12,
        "opening should read at most the changed money records, read {money_reads}"
    );
    assert_eq!(mark_reads, 0, "checked OCR headers stay unread");
    let full_reads = metadata::testing::ocr_full_reads();
    println!(
        "Q88 work outside_open meta_reads={} money_reads={} mark_reads={} full_reads={}",
        meta_reads, money_reads, mark_reads, full_reads
    );
    assert!(
        full_reads <= 12,
        "only changed papers may need a full OCR record read, read {full_reads}"
    );
    let _ = state.wait_until_ocr_idle(Duration::from_secs(30));
    assert!(state.wait_until_money_idle(Duration::from_secs(30)));
    drop(state);
}

#[cfg(debug_assertions)]
fn unique_paper_id(state: &AppState, marker: &str) -> i64 {
    for shelf in SHELVES {
        let rows = state.list_shelf(shelf).expect("shelf rows");
        if let Some(row) = rows.into_iter().find(|row| row.path.contains(marker)) {
            return row.id;
        }
    }
    panic!("paper {marker} not found");
}

#[cfg(debug_assertions)]
#[test]
fn removal_check_and_remove_do_not_hash_unchanged_other_papers() {
    let _lock = test_lock();
    let case = opened_case("ligpit-q88-remove-work", 300);
    let state = new_state(&case.app_data, case._temp.path());
    assert!(state.vault_status().state == VaultState::Ready);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(state.wait_until_money_idle(Duration::from_secs(30)));
    // i=100 shares its byte length with about 200 other papers.
    let id = unique_paper_id(&state, "_invented-shop-00101.");
    fsops::testing::reset_hash_file_calls();
    let check = state.removal_check(id).expect("removal check");
    assert_eq!(check.other_copies, 0, "this paper has no copy");
    let hashes_for_check = fsops::testing::hash_file_calls();
    assert_eq!(
        hashes_for_check, 0,
        "checking copies must not read unchanged other papers, hashed {hashes_for_check}"
    );
    fsops::testing::reset_hash_file_calls();
    state.remove_file(id).expect("remove paper");
    let hashes_for_remove = fsops::testing::hash_file_calls();
    assert!(
        hashes_for_remove <= 2,
        "removing one paper must read at most that paper, hashed {hashes_for_remove}"
    );
    drop(state);
}

#[cfg(debug_assertions)]
#[test]
fn undo_filing_does_not_load_every_index_row() {
    let _lock = test_lock();
    let case = opened_case("ligpit-q88-undo-work", 240);
    let state = new_state(&case.app_data, case._temp.path());
    assert!(state.vault_status().state == VaultState::Ready);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(state.wait_until_money_idle(Duration::from_secs(30)));
    let inbox = state.list_inbox().expect("inbox");
    let paper = inbox
        .iter()
        .find(|row| row.path.starts_with("Inbox/") && !row.path.ends_with(".pdf"))
        .expect("inbox paper");
    state
        .file_file(
            paper.id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2025-05-06".to_string()),
                store: Some("Invented Undo Shop".to_string()),
                item: Some("Invented Undo Item".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file inbox paper");
    db::testing::reset_full_files_loads();
    state.undo_filing(paper.id).expect("undo filing");
    assert_eq!(
        db::testing::full_files_loads(),
        0,
        "undo must look up this paper's copies, not load every row"
    );
    let _ = state.wait_until_ocr_idle(Duration::from_secs(30));
    assert!(state.wait_until_money_idle(Duration::from_secs(30)));
    drop(state);
}

#[cfg(debug_assertions)]
#[test]
fn shelf_summary_does_not_load_every_paper() {
    let _lock = test_lock();
    let case = opened_case("ligpit-q88-shelf-summary", 240);
    let state = new_state(&case.app_data, case._temp.path());
    assert!(state.vault_status().state == VaultState::Ready);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(state.wait_until_money_idle(Duration::from_secs(30)));
    db::testing::reset_full_files_loads();
    let summary = state.shelf_summary().expect("shelf summary");
    assert_eq!(summary.len(), 6);
    let receipts = summary
        .iter()
        .find(|row| row.shelf == "Receipts")
        .expect("Receipts summary");
    assert!(receipts.count > 0);
    assert_eq!(
        db::testing::full_files_loads(),
        0,
        "shelf summary must count rows in SQL, not load every paper"
    );
    drop(state);
}

#[cfg(debug_assertions)]
#[test]
fn qr_screen_and_open_refresh_do_not_load_every_paper() {
    let _lock = test_lock();
    let case = opened_case("ligpit-q88-qr-rows", 240);
    // There are 12 QR pictures among 240 rows.
    let db = Db::open(&case.app_data).expect("open index");
    db::testing::reset_full_files_loads();
    qr::testing::reset_record_reads();
    search::refresh_qr_search(&case.root, &db).expect("refresh QR search");
    assert_eq!(
        db::testing::full_files_loads(),
        0,
        "refreshing QR search must not load every paper"
    );
    drop(db);
    let state = new_state(&case.app_data, case._temp.path());
    assert!(state.vault_status().state == VaultState::Ready);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(state.wait_until_money_idle(Duration::from_secs(30)));
    db::testing::reset_full_files_loads();
    let records = state.qr_list().expect("qr list");
    assert_eq!(records.len(), 12);
    assert_eq!(
        db::testing::full_files_loads(),
        0,
        "the QR screen must query only QR rows"
    );
    drop(state);
}

#[test]
fn commands_answer_while_the_reader_is_busy() {
    let temp = temp_dir("ligpit-q88-busy-reader");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    let _fixture = build_big_folder(&root, &app_data, 60);
    let engine = Arc::new(BlockingEngine::new());
    let state = new_state_with_engine(&app_data, temp.path(), engine.clone());
    assert!(state.vault_status().state == VaultState::Ready);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(state.wait_until_money_idle(Duration::from_secs(30)));
    let source = temp.path().join("busy.png");
    write_new(&source, &qr_png(8_888_888));
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import busy paper");
    assert_eq!(imported.len(), 1);
    assert!(engine.wait_entered(), "the reader should be busy");
    let id = imported[0].id.expect("imported id");
    let inbox = state.list_inbox().expect("inbox while reading");
    assert!(inbox.iter().any(|row| row.id == id));
    assert!(state.list_shelf("Receipts").is_ok());
    let answer = state.search("invented").expect("search while reading");
    assert!(!answer.results.is_empty());
    assert_eq!(state.get_file(id).expect("file while reading").id, id);
    assert!(state.shelf_summary().is_ok());
    engine.release();
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    drop(state);
}

#[test]
#[ignore]
fn window_responsive_measure() {
    let root_base = std::env::var("Q88_ROOT")
        .map(PathBuf::from)
        .expect("Q88_ROOT");
    let root = root_base.join("Vault");
    let app_data = root_base.join("app-data");
    // First open with no index: the window constructor must return at once
    // while the folder is scanned on the background startup thread.
    for name in ["index.sqlite3", "index.sqlite3-wal", "index.sqlite3-shm"] {
        let _ = fs::remove_file(app_data.join(name));
    }
    let started = Instant::now();
    let state = AppState::deferred(&app_data, Arc::new(QuietEngine), Arc::new(|_| {}));
    let deferred_return_ms = started.elapsed().as_secs_f64() * 1000.0;
    let ready_started = Instant::now();
    let status = state.vault_status();
    let init_ms = ready_started.elapsed().as_secs_f64() * 1000.0;
    assert!(status.state == VaultState::Ready);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    assert!(state.wait_until_money_idle(Duration::from_secs(60)));
    drop(state);
    let _ = root;

    // While the queue is reading 20 new papers slowly, commands stay quick.
    let slow = Arc::new(SlowEngine {
        delay: Duration::from_millis(200),
        calls: AtomicUsize::new(0),
    });
    let state = new_state_with_engine(&app_data, &root_base, slow.clone());
    assert!(state.vault_status().state == VaultState::Ready);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    assert!(state.wait_until_money_idle(Duration::from_secs(60)));
    let sources = root_base.join("sources");
    let _ = fs::remove_dir_all(&sources);
    fs::create_dir_all(&sources).expect("sources");
    let mut paths = Vec::new();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_nanos() as usize)
        .unwrap_or(0);
    for index in 0..20 {
        let path = sources.join(format!("slow-{index:02}.png"));
        write_new(&path, &qr_png((stamp + index) % 16_000_000));
        paths.push(path.to_string_lossy().into_owned());
    }
    let import_started = Instant::now();
    let imported = state.import_paths(paths).expect("import slow papers");
    let import_ms = import_started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(imported.len(), 20);
    let reading_started = Instant::now();
    let mut command_ms = Vec::new();
    let mut active_during = true;
    let inbox = state.list_inbox().expect("inbox");
    let target = inbox
        .iter()
        .find(|row| row.path.contains("slow-"))
        .map(|row| row.id)
        .unwrap_or(0);
    while reading_started.elapsed() < Duration::from_millis(500) {
        let t = Instant::now();
        let _ = state.list_inbox().expect("inbox while reading");
        command_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        let t = Instant::now();
        let _ = state.list_shelf("Receipts").expect("shelf while reading");
        command_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        let t = Instant::now();
        let _ = state.search("invented").expect("search while reading");
        command_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        if target != 0 {
            let t = Instant::now();
            let _ = state.get_file(target).expect("file while reading");
            command_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        if state.wait_until_ocr_idle(Duration::from_millis(1)) {
            active_during = false;
            break;
        }
    }
    let commands_max = command_ms.iter().copied().fold(0.0f64, f64::max);
    let commands_median = median(command_ms.clone());
    let reading_ms = reading_started.elapsed().as_secs_f64() * 1000.0;
    let finished = state.wait_until_ocr_idle(Duration::from_secs(60));
    println!(
        "Q88 window deferred_return_ms={:.2} init_ms={:.2} import_ms={:.2} reading_active_during_commands={} commands={} median_ms={:.2} max_ms={:.2} reading_elapsed_ms={:.2} engine_calls={} idle={}",
        deferred_return_ms,
        init_ms,
        import_ms,
        active_during,
        command_ms.len(),
        commands_median,
        commands_max,
        reading_ms,
        slow.calls.load(Ordering::SeqCst),
        finished
    );
    drop(state);
}
