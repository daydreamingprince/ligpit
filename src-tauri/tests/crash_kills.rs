//! Sudden-death checks. The real core runs in a child process and is ended
//! with SIGKILL at random moments, then started again and verified.
#![cfg(unix)]

mod common;

use common::{temp_dir, write_file};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits};
use ligpit_lib::db::{self, Db};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::vault;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

struct DelayEngine {
    delay_ms: u64,
}

impl OcrEngine for DelayEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        if self.delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(self.delay_ms));
        }
        Ok(OcrOutput {
            text: "CRASH TOKEN 9393".to_string(),
            lines: Vec::new(),
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

fn synthetic_png(seed: u32) -> Vec<u8> {
    let image = RgbImage::from_fn(8, 8, |x, y| {
        let value = seed
            .wrapping_mul(2654435761)
            .wrapping_add(x * 31)
            .wrapping_add(y * 17);
        Rgb([
            (value & 0xff) as u8,
            ((value >> 8) & 0xff) as u8,
            ((value >> 16) & 0xff) as u8,
        ])
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("synthetic PNG encodes");
    cursor.into_inner()
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unique_source_bytes(number: u64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(8 * 1024);
    let mut state = number.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(1);
    while bytes.len() < 8 * 1024 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend_from_slice(&state.to_le_bytes());
    }
    bytes.truncate(8 * 1024);
    bytes
}

fn edits(shelf: &str) -> FileEdits {
    FileEdits {
        shelf: Some(shelf.to_string()),
        date: Some("2026-03-14".to_string()),
        ..FileEdits::default()
    }
}

fn first_inbox_id(state: &AppState) -> Option<i64> {
    state
        .list_inbox()
        .ok()
        .and_then(|rows| rows.first().map(|row| row.id))
}

fn find_filed_id(state: &AppState) -> i64 {
    for shelf in [
        "Receipts",
        "Warranties",
        "Bills",
        "IDs",
        "Medical",
        "Important",
    ] {
        if let Ok(rows) = state.list_shelf(shelf) {
            if let Some(row) = rows.first() {
                return row.id;
            }
        }
    }
    panic!("no filed paper to exercise");
}

fn write_source(sources: &Path, counter: &AtomicUsize) -> PathBuf {
    let number = counter.fetch_add(1, Ordering::SeqCst) as u64;
    let pid = std::process::id();
    let path = sources.join(format!("source-{pid}-{number}.png"));
    fs::write(&path, unique_source_bytes(pid as u64 * 1_000_003 + number)).expect("source written");
    path
}

fn child_main(mode: &str) {
    let app_data = PathBuf::from(std::env::var("LIGPIT_CRASH_APP_DATA").expect("app data"));
    let root = PathBuf::from(std::env::var("LIGPIT_CRASH_VAULT").expect("vault"));
    let sources = PathBuf::from(std::env::var("LIGPIT_CRASH_SOURCES").expect("sources"));
    let delay_ms = if mode == "read" { 30 } else { 0 };
    let state = AppState::new(&app_data, Arc::new(DelayEngine { delay_ms }));
    assert_eq!(
        state.vault_status().vault.as_deref(),
        Some(root.to_string_lossy().as_ref())
    );

    if mode == "undo" {
        let id = first_inbox_id(&state).expect("parent seeds an inbox paper for undo");
        state
            .file_file(id, edits("Receipts"))
            .expect("pre-step filing for undo");
    }
    let filed_id = match mode {
        "move" | "rename" | "rotate" | "read" => Some(find_filed_id(&state)),
        _ => None,
    };
    let undo_id = if mode == "undo" {
        first_inbox_id(&state).or_else(|| {
            let rows = state.list_shelf("Receipts").expect("receipts");
            rows.first().map(|row| row.id)
        })
    } else {
        None
    };

    println!("GO");
    std::io::stdout().flush().expect("flush GO");
    let counter = AtomicUsize::new(0);
    match mode {
        "add" => loop {
            let path = write_source(&sources, &counter);
            let _ = state.import_paths(vec![path.to_string_lossy().into_owned()]);
        },
        "file" => loop {
            let Some(id) = first_inbox_id(&state) else {
                let path = write_source(&sources, &counter);
                let _ = state.import_paths(vec![path.to_string_lossy().into_owned()]);
                continue;
            };
            let _ = state.file_file(id, edits("Receipts"));
            let _ = state.undo_filing(id);
        },
        "undo" => {
            let id = undo_id.expect("pre-step paper");
            loop {
                let _ = state.undo_filing(id);
                let _ = state.file_file(id, edits("Receipts"));
            }
        }
        "move" => {
            let id = filed_id.expect("filed id");
            loop {
                let row = state.get_file(id).expect("row");
                let target = if row.path.starts_with("Receipts/") {
                    "Bills"
                } else {
                    "Receipts"
                };
                let _ = state.move_file(id, target, Some("2026-03-14"));
            }
        }
        "rename" => {
            let id = filed_id.expect("filed id");
            loop {
                let row = state.get_file(id).expect("row");
                let name = if row.filename.starts_with("crash-a") {
                    "crash-b.png"
                } else {
                    "crash-a.png"
                };
                let _ = state.rename_file(id, name);
            }
        }
        "rotate" => {
            let id = filed_id.expect("filed id");
            loop {
                let _ = state.rotate_file(id, true);
            }
        }
        "read" => {
            let id = filed_id.expect("filed id");
            loop {
                let _ = state.read_again(id);
                let _ = state.wait_until_ocr_idle(Duration::from_millis(200));
            }
        }
        other => panic!("unknown crash worker mode {other}"),
    }
}

#[test]
fn crash_worker_entry() {
    let Ok(mode) = std::env::var("LIGPIT_CRASH_MODE") else {
        return;
    };
    #[cfg(debug_assertions)]
    if std::env::var("LIGPIT_CRASH_COPY_FALLBACK").is_ok() {
        ligpit_lib::fsops::testing::set_publish_strategy(
            ligpit_lib::fsops::testing::PublishStrategy::ForceHardLinkFallback,
        );
    }
    #[cfg(debug_assertions)]
    if std::env::var("LIGPIT_CRASH_SLEEP_DELETE").is_ok() {
        ligpit_lib::fsops::testing::set_fault(|point| {
            if point == ligpit_lib::fsops::testing::FaultPoint::DeleteSource {
                std::thread::sleep(Duration::from_millis(300));
            }
            None
        });
    }
    child_main(&mode);
}

fn spawn_worker(
    mode: &str,
    app_data: &Path,
    vault: &Path,
    sources: &Path,
    copy_fallback: bool,
    sleep_delete: bool,
) -> std::process::Child {
    let exe = std::env::current_exe().expect("test executable");
    let mut command = Command::new(exe);
    command
        .args(["--exact", "crash_worker_entry", "--nocapture"])
        .env("LIGPIT_CRASH_MODE", mode)
        .env("LIGPIT_CRASH_APP_DATA", app_data)
        .env("LIGPIT_CRASH_VAULT", vault)
        .env("LIGPIT_CRASH_SOURCES", sources)
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    if copy_fallback {
        command.env("LIGPIT_CRASH_COPY_FALLBACK", "1");
    }
    if sleep_delete {
        command.env("LIGPIT_CRASH_SLEEP_DELETE", "1");
    }
    let mut child = command.spawn().expect("child starts");
    let stdout = child.stdout.take().expect("child stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line).expect("read child output");
        if read == 0 {
            let status = child.wait().expect("wait failed child");
            panic!("child exited before GO: {status:?}");
        }
        if line.trim() == "GO" {
            break;
        }
    }
    child
}

fn random_delay(seed: u64, low: u64, high: u64) -> u64 {
    let mut value = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    value ^= value >> 33;
    low + value % (high - low)
}

fn list_vault_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if name == ".ligpit" {
                continue;
            }
            list_vault_files(&path, out);
        } else if name.starts_with('.')
            || name.contains(".ligpit-partial-")
            || name.eq_ignore_ascii_case("desktop.ini")
            || name.eq_ignore_ascii_case("thumbs.db")
        {
            continue;
        } else {
            out.push(path);
        }
    }
}

fn validate(
    app_data: &Path,
    root: &Path,
    expected: &HashMap<String, Vec<u8>>,
    required: &mut HashSet<String>,
    iteration: usize,
) {
    let state = AppState::new(app_data, Arc::new(DelayEngine { delay_ms: 0 }));
    assert!(
        state.wait_until_ocr_idle(Duration::from_secs(10)),
        "iteration {iteration}: OCR did not settle after restart"
    );
    let db_handle = Db::open(app_data).expect("second index handle");
    let rows = db_handle.files().expect("index rows");
    drop(db_handle);

    let mut paths = Vec::new();
    list_vault_files(root, &mut paths);
    let mut actual: HashMap<String, (String, Vec<u8>)> = HashMap::new();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for path in paths {
        let bytes = fs::read(&path).expect("paper readable");
        let sha = sha256_bytes(&bytes);
        let rel = path
            .strip_prefix(root)
            .expect("inside vault")
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        assert!(
            actual
                .insert(rel.clone(), (sha.clone(), bytes.clone()))
                .is_none(),
            "iteration {iteration}: duplicate path {rel}"
        );
        *counts.entry(sha.clone()).or_insert(0) += 1;
    }
    for sha in required.iter() {
        assert_eq!(
            counts.get(sha).copied().unwrap_or(0),
            1,
            "iteration {iteration}: required paper {sha} is missing or duplicated"
        );
    }
    for sha in counts.keys() {
        required.insert(sha.clone());
    }
    for (sha, count) in &counts {
        assert_eq!(
            *count, 1,
            "iteration {iteration}: paper {sha} exists {count} times"
        );
        let expected_bytes = expected
            .get(sha)
            .unwrap_or_else(|| panic!("iteration {iteration}: unknown paper bytes {sha}"));
        let (_, (_, bytes)) = actual
            .iter()
            .find(|(_, (actual_sha, _))| actual_sha == sha)
            .expect("present");
        assert_eq!(
            bytes, expected_bytes,
            "iteration {iteration}: paper bytes changed for {sha}"
        );
    }
    let index: HashMap<String, (String, u64)> = rows
        .iter()
        .map(|row| {
            (
                row.vault_rel_path.clone(),
                (row.sha256.clone(), row.bytes.max(0) as u64),
            )
        })
        .collect();
    let files: HashMap<String, (String, u64)> = actual
        .iter()
        .map(|(path, (sha, bytes))| (path.clone(), (sha.clone(), bytes.len() as u64)))
        .collect();
    assert_eq!(
        index, files,
        "iteration {iteration}: index and folders disagree"
    );
    let journals: Vec<String> = fs::read_dir(root.join(".ligpit"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with("move-") && name.ends_with(".json"))
                .collect()
        })
        .unwrap_or_default();
    assert!(
        journals.is_empty(),
        "iteration {iteration}: unfinished move records left behind: {journals:?}"
    );
    drop(state);
}

#[test]
fn sigkill_three_hundred_times_preserves_every_paper() {
    let temp = temp_dir("ligpit-crash-kills");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let sources = temp.path().join("sources");
    fs::create_dir_all(&sources).expect("sources dir");
    let state = AppState::new(&app_data, Arc::new(DelayEngine { delay_ms: 0 }));
    state.vault_choose(&root).expect("vault chosen");

    let mut expected: HashMap<String, Vec<u8>> = HashMap::new();
    let mut required: HashSet<String> = HashSet::new();
    let mut seen_sources: HashSet<String> = HashSet::new();
    let mut import_paths = Vec::new();
    for index in 0..4u32 {
        let bytes = synthetic_png(100 + index);
        let path = temp.path().join(format!("base-{index}.png"));
        write_file(&path, &bytes);
        let sha = sha256_bytes(&bytes);
        expected.insert(sha.clone(), bytes);
        required.insert(sha);
        import_paths.push(path.to_string_lossy().into_owned());
    }
    let imported = state.import_paths(import_paths).expect("import baseline");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(10)));
    let ids: Vec<i64> = imported
        .iter()
        .map(|file| file.id.expect("baseline id"))
        .collect();
    state
        .file_file(
            ids[0],
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                filename: Some("base-receipt.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file baseline receipt");
    state
        .file_file(
            ids[1],
            FileEdits {
                shelf: Some("Bills".to_string()),
                date: Some("2026-03-14".to_string()),
                filename: Some("base-bill.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file baseline bill");
    drop(state);

    let modes = ["add", "file", "move", "rename", "rotate", "read", "undo"];
    let iterations_per_mode = 45usize;
    let mut kills = 0usize;
    let mut seed_counter = 1000u32;
    for iteration in 0..(modes.len() * iterations_per_mode) {
        let mode = modes[iteration % modes.len()];
        if matches!(mode, "file" | "undo") {
            let inbox = root.join("Inbox");
            let has_inbox = fs::read_dir(&inbox)
                .map(|entries| {
                    entries.flatten().any(|entry| {
                        entry.path().is_file()
                            && !entry.file_name().to_string_lossy().starts_with('.')
                    })
                })
                .unwrap_or(false);
            if !has_inbox {
                let bytes = synthetic_png(seed_counter);
                seed_counter += 1;
                write_file(&inbox.join(format!("seed-{iteration}.png")), &bytes);
                let sha = sha256_bytes(&bytes);
                expected.insert(sha.clone(), bytes);
                required.insert(sha);
            }
        }
        let copy_fallback = mode == "move" && iteration % 2 == 0;
        let sleep_delete = mode == "move" && iteration % 2 == 0;
        let stop_scan = Arc::new(AtomicBool::new(false));
        let scanner = if mode == "move" {
            let scan_root = root.clone();
            let stop = Arc::clone(&stop_scan);
            Some(std::thread::spawn(move || {
                let mut scans = 0usize;
                while !stop.load(Ordering::SeqCst) {
                    let _ = vault::scan_vault(&scan_root);
                    scans += 1;
                }
                scans
            }))
        } else {
            None
        };
        let mut child = spawn_worker(
            mode,
            &app_data,
            &root,
            &sources,
            copy_fallback,
            sleep_delete,
        );
        let (low, high) = if sleep_delete { (20, 120) } else { (0, 15) };
        let delay = random_delay(iteration as u64 + 17, low, high);
        std::thread::sleep(Duration::from_millis(delay));
        child.kill().expect("SIGKILL child");
        let status = child.wait().expect("wait killed child");
        assert_eq!(
            status.signal(),
            Some(9),
            "iteration {iteration} ({mode}) did not end with SIGKILL: {status:?}"
        );
        kills += 1;
        stop_scan.store(true, Ordering::SeqCst);
        if let Some(scanner) = scanner {
            let scans = scanner.join().expect("scanner thread joins");
            assert!(
                scans > 0,
                "iteration {iteration}: scanner never ran during move"
            );
        }

        for entry in fs::read_dir(&sources).expect("sources readable").flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if seen_sources.insert(name) {
                if let Ok(bytes) = fs::read(entry.path()) {
                    expected.insert(sha256_bytes(&bytes), bytes);
                }
            }
        }
        validate(&app_data, &root, &expected, &mut required, iteration);
    }
    assert!(kills >= 300, "only {kills} SIGKILL runs completed");
    assert!(!db::index_path(&app_data).exists() || db::index_path(&app_data).is_file());
}
