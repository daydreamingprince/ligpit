//! Sudden process death while saving amounts, reminders, QR labels and the
//! updater cache. The real core runs in a child process and is killed.
#![cfg(unix)]

mod common;

use common::{entry_names, read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, VaultState};
use ligpit_lib::metadata;
use ligpit_lib::money;
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::qr::{self, QrKind};
use ligpit_lib::updates::{self, FoundRelease, UpdatePolicy};
use qrcode::{types::Color, EcLevel, QrCode};
use std::fs;
use std::io::{BufRead, BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

struct FixedEngine;

impl OcrEngine for FixedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: "KILL WORDS".to_string(),
            lines: vec![OcrLine {
                text: "KILL WORDS".to_string(),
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
        .expect("PNG encodes");
    cursor.into_inner()
}

fn square_qr_png(payload: &str, module: u32) -> Vec<u8> {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::Q)
        .expect("invented QR encodes");
    let colors = code.to_colors();
    let modules = code.width() as u32;
    let quiet = 4u32;
    let total = modules + quiet * 2;
    let side = total * module;
    let mut page = RgbImage::from_pixel(side, side, Rgb([250, 250, 250]));
    for my in 0..total {
        for mx in 0..total {
            let dark = mx >= quiet
                && my >= quiet
                && mx < modules + quiet
                && my < modules + quiet
                && colors[((my - quiet) * modules + (mx - quiet)) as usize] == Color::Dark;
            if !dark {
                continue;
            }
            for dy in 0..module {
                for dx in 0..module {
                    page.put_pixel(mx * module + dx, my * module + dy, Rgb([10, 10, 10]));
                }
            }
        }
    }
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(page)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("QR PNG encodes");
    cursor.into_inner()
}

fn wait_idle(state: &AppState) {
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "reading queue did not settle"
    );
    let _ = state.wait_until_money_idle(Duration::from_secs(5));
}

fn find_row(state: &AppState, sha: &str) -> Option<i64> {
    state
        .list_shelf("Receipts")
        .ok()?
        .into_iter()
        .find(|row| row.sha256 == sha)
        .map(|row| row.id)
}

fn updater_release(version: &str) -> FoundRelease {
    FoundRelease {
        version: version.to_string(),
        date: "2026-01-01".to_string(),
        notes: String::new(),
        raw_json: serde_json::json!({"invented": true}),
    }
}

fn child_main(mode: &str) {
    let app_data = PathBuf::from(std::env::var("LIGPIT_KILL_APP_DATA").expect("app data"));
    let sha = std::env::var("LIGPIT_KILL_SHA").unwrap_or_default();
    let qr_sha = std::env::var("LIGPIT_KILL_QR_SHA").unwrap_or_default();
    println!("GO");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    match mode {
        "money" => {
            let state = AppState::new(&app_data, Arc::new(FixedEngine));
            let _ = state.vault_status();
            wait_idle(&state);
            let Some(id) = find_row(&state, &sha) else {
                return;
            };
            let mut number = 0u32;
            loop {
                let total = if number.is_multiple_of(2) {
                    "100"
                } else {
                    "200"
                };
                let _ = state.money_set(id, Some(total), None, None);
                number = number.wrapping_add(1);
            }
        }
        "reminder" => {
            let state = AppState::new(&app_data, Arc::new(FixedEngine));
            let _ = state.vault_status();
            wait_idle(&state);
            let mut number = 0u32;
            loop {
                let (date, note) = if number.is_multiple_of(2) {
                    ("2026-04-01", "Old note")
                } else {
                    ("2026-05-02", "New note")
                };
                let _ = state.set_reminder(&sha, date, Some(note));
                number = number.wrapping_add(1);
            }
        }
        "qr" => {
            let state = AppState::new(&app_data, Arc::new(FixedEngine));
            let _ = state.vault_status();
            wait_idle(&state);
            let mut number = 0u32;
            loop {
                let (label, app) = if number.is_multiple_of(2) {
                    ("Old Name", "Old App")
                } else {
                    ("New Name", "New App")
                };
                let _ = state.qr_set_labels(&qr_sha, QrKind::Contact, Some(label), Some(app));
                number = number.wrapping_add(1);
            }
        }
        "updater" => {
            let policy = UpdatePolicy::default();
            let first = vec![b'a'; 4096];
            let second = vec![b'b'; 5000];
            let mut number = 0u32;
            loop {
                let result = if number.is_multiple_of(2) {
                    updates::save_cached(&app_data, &updater_release("9.1.0"), &first, &policy)
                } else {
                    updates::save_cached(&app_data, &updater_release("9.2.0"), &second, &policy)
                };
                let _ = result;
                number = number.wrapping_add(1);
            }
        }
        _ => {}
    }
}

#[test]
fn damage_kill_child_entry() {
    let Ok(mode) = std::env::var("LIGPIT_KILL_MODE") else {
        return;
    };
    child_main(&mode);
}

fn spawn_worker(
    mode: &str,
    app_data: &Path,
    root: &Path,
    sha: &str,
    qr_sha: &str,
) -> std::process::Child {
    let exe = std::env::current_exe().expect("test executable");
    let mut child = Command::new(exe)
        .args(["--exact", "damage_kill_child_entry", "--nocapture"])
        .env("LIGPIT_KILL_MODE", mode)
        .env("LIGPIT_KILL_APP_DATA", app_data)
        .env("LIGPIT_KILL_VAULT", root)
        .env("LIGPIT_KILL_SHA", sha)
        .env("LIGPIT_KILL_QR_SHA", qr_sha)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("child starts");
    let stdout = child.stdout.take().expect("child stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line).expect("child output");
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

fn kill_delay(iteration: usize) -> u64 {
    let mut value = (iteration as u64)
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    value ^= value >> 33;
    1 + value % 20
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).expect("folder reads").flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_under(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn sudden_kills_during_amount_reminder_qr_and_updater_saves_keep_old_or_new() {
    let temp = temp_dir("ligpit-damage-kills");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let source_dir = temp.path().join("sources");
    fs::create_dir_all(&source_dir).expect("sources");

    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    state.vault_choose(&root).expect("vault chosen");
    assert_eq!(state.vault_status().state, VaultState::Ready);

    let paper_source = source_dir.join("paper.png");
    let paper_bytes = synthetic_png(31);
    write_file(&paper_source, &paper_bytes);
    let imported = state
        .import_paths(vec![paper_source.to_string_lossy().into_owned()])
        .expect("import paper");
    let id = imported[0].id.expect("id");
    let sha = imported[0].sha256.clone().expect("sha");
    wait_idle(&state);
    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Invented Shop".to_string()),
                item: Some("Invented Item".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file paper");
    let paper_rel = filed.file.path.clone();
    state
        .money_set(id, Some("100"), None, None)
        .expect("amount");
    state
        .set_reminder(&sha, "2026-04-01", Some("Old note"))
        .expect("reminder");

    let qr_source = source_dir.join("wifi.png");
    write_file(
        &qr_source,
        &square_qr_png(
            "WIFI:T:WPA;S:Invented Home;P:not-a-real-secret;H:false;;",
            5,
        ),
    );
    let qr_imported = state
        .import_paths(vec![qr_source.to_string_lossy().into_owned()])
        .expect("import QR");
    let qr_sha = qr_imported[0].sha256.clone().expect("qr sha");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let qr_saved = state
        .qr_set_labels(&qr_sha, QrKind::Wifi, Some("Old Name"), Some("Old App"))
        .expect("initial QR labels");
    let qr_bytes = read_file(&root.join(&qr_saved.last_known_rel_path));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    drop(state);

    let policy = UpdatePolicy::default();
    let mut kills = 0usize;
    for (mode, rounds) in [("money", 12), ("reminder", 12), ("qr", 12), ("updater", 12)] {
        for round in 0..rounds {
            let iteration = kills;
            let mut child = spawn_worker(mode, &app_data, &root, &sha, &qr_sha);
            std::thread::sleep(Duration::from_millis(kill_delay(iteration)));
            child.kill().expect("SIGKILL child");
            let status = child.wait().expect("wait killed child");
            assert_eq!(status.code(), None, "child {mode} did not die by signal");
            kills += 1;

            if mode == "updater" {
                updates::cleanup_partial_saves(&app_data);
                let leftover = fs::read_dir(updates::updates_dir(&app_data))
                    .map(|entries| {
                        entries
                            .flatten()
                            .map(|entry| entry.file_name().to_string_lossy().into_owned())
                            .filter(|name| name.contains(".part-"))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                assert!(
                    leftover.is_empty(),
                    "partial update files left: {leftover:?}"
                );
                if let Some(cached) = updates::load_cached_meta(&app_data, &policy) {
                    let pkg = read_file(&updates::pending_pkg_path(&app_data));
                    match cached.version.as_str() {
                        "9.1.0" => assert_eq!(pkg, vec![b'a'; 4096]),
                        "9.2.0" => assert_eq!(pkg, vec![b'b'; 5000]),
                        other => panic!("unexpected cached version {other}"),
                    }
                }
                continue;
            }

            let reopened = AppState::new(&app_data, Arc::new(FixedEngine));
            let status = reopened.vault_status();
            assert_eq!(
                status.state,
                VaultState::Ready,
                "{mode} round {round}: {status:?}"
            );
            wait_idle(&reopened);
            assert!(
                status.recovery.is_empty(),
                "{mode} round {round}: unexpected recovery issues: {:?}",
                status.recovery
            );
            assert_eq!(
                read_file(&root.join(&paper_rel)),
                paper_bytes,
                "{mode} round {round}: paper bytes changed"
            );
            assert_eq!(
                reopened.list_shelf("Receipts").expect("shelf").len(),
                1,
                "{mode} round {round}: paper left the shelf"
            );
            match mode {
                "money" => {
                    let record = money::read(&root, &sha)
                        .unwrap_or_else(|error| {
                            panic!("{mode} round {round}: damaged money: {error}")
                        })
                        .unwrap_or_else(|| panic!("{mode} round {round}: money record missing"));
                    assert!(
                        matches!(record.total_minor.as_deref(), Some("100") | Some("200")),
                        "{mode} round {round}: unexpected amount {:?}",
                        record.total_minor
                    );
                    assert_eq!(record.last_known_rel_path, paper_rel);
                }
                "reminder" => {
                    let saved = metadata::read_metadata(&root, &sha)
                        .expect("metadata reads")
                        .expect("metadata exists");
                    let matches = matches!(
                        (saved.due_date.as_deref(), saved.reminder_note.as_deref()),
                        (Some("2026-04-01"), Some("Old note"))
                            | (Some("2026-05-02"), Some("New note"))
                    );
                    assert!(
                        matches,
                        "{mode} round {round}: mixed reminder {:?} {:?}",
                        saved.due_date, saved.reminder_note
                    );
                    assert_eq!(saved.store.as_deref(), Some("Invented Shop"));
                    assert_eq!(saved.item.as_deref(), Some("Invented Item"));
                    assert_eq!(
                        money::read(&root, &sha)
                            .expect("money reads")
                            .expect("money exists")
                            .total_minor
                            .as_deref(),
                        Some("100")
                    );
                    let rows = reopened
                        .list_reminders("2026-06-01")
                        .expect("list reminders");
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0].due_date, saved.due_date.clone().expect("due"));
                }
                "qr" => {
                    let saved = qr::read_record(&root, &qr_sha)
                        .unwrap_or_else(|error| panic!("{mode} round {round}: damaged QR: {error}"))
                        .unwrap_or_else(|| panic!("{mode} round {round}: QR record missing"));
                    let matches = matches!(
                        (saved.person_label.as_deref(), saved.app_label.as_deref()),
                        (Some("Old Name"), Some("Old App")) | (Some("New Name"), Some("New App"))
                    );
                    assert!(
                        matches,
                        "{mode} round {round}: mixed QR labels {:?} {:?}",
                        saved.person_label, saved.app_label
                    );
                    // A kill between the rename and its record can leave the
                    // record with the other name. Ligpit finds the picture by
                    // its contents, so it must be there once, whole, and open.
                    let pictures = files_under(&root.join("QR Codes"));
                    assert_eq!(pictures.len(), 1, "{mode} round {round}: {pictures:?}");
                    assert_eq!(
                        read_file(&pictures[0]),
                        qr_bytes,
                        "{mode} round {round}: QR picture bytes changed"
                    );
                    let listed = reopened.qr_list().expect("list QR codes");
                    assert_eq!(listed.len(), 1, "{mode} round {round}: QR code not listed");
                    assert_eq!(listed[0], saved);
                    let opened = reopened.qr_open(&qr_sha).unwrap_or_else(|error| {
                        panic!("{mode} round {round}: QR code did not open: {error:?}")
                    });
                    assert_eq!(opened.codes.len(), 1, "{mode} round {round}");
                }
                _ => {}
            }
            drop(reopened);
        }
    }
    assert_eq!(kills, 48);
    assert!(!root.join("Inbox").exists() || entry_names(&root.join("Inbox")).is_empty());
    assert_eq!(
        money::read(&root, &sha)
            .expect("money reads")
            .expect("money exists")
            .sha256,
        sha
    );
}
