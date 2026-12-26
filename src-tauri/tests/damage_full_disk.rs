//! Full-disk checks for amounts, reminders, QR labels and the updater cache
//! on a small disk image under /tmp that is always detached.
#![cfg(target_os = "macos")]

mod common;

use common::{entry_names, read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, VaultState};
use ligpit_lib::money;
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::qr::{self, QrKind};
use ligpit_lib::updates::{self, FoundRelease, UpdateError, UpdatePolicy};
use qrcode::{types::Color, EcLevel, QrCode};
use std::fs::{self, OpenOptions};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

struct FixedEngine;

impl OcrEngine for FixedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: "DISK WORDS".to_string(),
            lines: vec![OcrLine {
                text: "DISK WORDS".to_string(),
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

fn run_hdiutil(args: &[&str]) {
    let status = Command::new("hdiutil")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("hdiutil starts");
    assert!(status.success(), "hdiutil {args:?} failed: {status}");
}

struct DiskImage {
    image: PathBuf,
    mount: PathBuf,
}

impl DiskImage {
    fn create() -> Self {
        let image = PathBuf::from(format!(
            "/tmp/ligpit-damage-disk-{}.dmg",
            std::process::id()
        ));
        let mount = PathBuf::from(format!("/tmp/ligpit-damage-mnt-{}", std::process::id()));
        let _ = fs::remove_file(&image);
        let _ = fs::remove_dir_all(&mount);
        run_hdiutil(&[
            "create",
            "-size",
            "8m",
            "-fs",
            "HFS+",
            "-volname",
            "LigpitDamageDisk",
            image.to_str().expect("image path"),
        ]);
        fs::create_dir_all(&mount).expect("mountpoint");
        run_hdiutil(&[
            "attach",
            "-nobrowse",
            "-mountpoint",
            mount.to_str().expect("mount path"),
            image.to_str().expect("image path"),
        ]);
        Self { image, mount }
    }

    fn detach(&self) {
        let _ = Command::new("hdiutil")
            .args(["detach", self.mount.to_str().expect("mount path")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = fs::remove_dir_all(&self.mount);
        let _ = fs::remove_file(&self.image);
    }
}

impl Drop for DiskImage {
    fn drop(&mut self) {
        self.detach();
    }
}

fn fill_disk(filler: &Path) {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(filler)
        .expect("filler opens");
    let block = [0u8; 512];
    for _ in 0..(16 * 1024 * 1024 / 512) {
        if file.write_all(&block).is_err() {
            break;
        }
    }
    let _ = file.sync_all();
}

fn release(version: &str) -> FoundRelease {
    FoundRelease {
        version: version.to_string(),
        date: "2026-01-01".to_string(),
        notes: String::new(),
        raw_json: serde_json::json!({"invented": true}),
    }
}

#[test]
fn full_disk_during_money_reminder_qr_and_updater_saves_keeps_the_old_state() {
    let disk = DiskImage::create();
    let temp = temp_dir("ligpit-damage-full-disk");
    let app_data = disk.mount.join("app-data");
    let root = disk.mount.join("Vault");
    let sources = temp.path().join("sources");
    fs::create_dir_all(&sources).expect("sources");

    let state = AppState::new(&app_data, Arc::new(FixedEngine));
    state.vault_choose(&root).expect("vault chosen");
    assert_eq!(state.vault_status().state, VaultState::Ready);

    let paper_source = sources.join("paper.png");
    write_file(&paper_source, &synthetic_png(81));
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
                ..FileEdits::default()
            },
        )
        .expect("file paper");
    let paper_rel = filed.file.path;
    let paper_bytes = read_file(&root.join(&paper_rel));
    assert_eq!(read_file(&root.join(&paper_rel)), paper_bytes);
    state
        .money_set(id, Some("100"), None, None)
        .expect("amount");
    state
        .set_reminder(&sha, "2026-04-01", Some("Old note"))
        .expect("reminder");
    let record = money::record_path(&root, &sha);
    let money_before = read_file(&record);

    let qr_payload = "WIFI:T:WPA;S:Invented Home;P:not-a-real-secret;H:false;;";
    let qr_source = sources.join("wifi.png");
    write_file(&qr_source, &square_qr_png(qr_payload, 5));
    let qr_imported = state
        .import_paths(vec![qr_source.to_string_lossy().into_owned()])
        .expect("import QR");
    let qr_sha = qr_imported[0].sha256.clone().expect("qr sha");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let saved = state
        .qr_set_labels(
            &qr_sha,
            QrKind::Wifi,
            Some("Old Wi-Fi"),
            Some("Example App"),
        )
        .expect("initial QR labels");
    let qr_rel = saved.last_known_rel_path.clone();
    let qr_bytes = read_file(&root.join(&qr_rel));
    let qr_record = qr::record_path(&root, &qr_sha);
    let qr_record_before = read_file(&qr_record);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    let policy = UpdatePolicy::default();
    let old_bytes = b"old invented package bytes".to_vec();
    let old_release = release("9.0.1");
    updates::save_cached(&app_data, &old_release, &old_bytes, &policy)
        .expect("initial cached update");
    let pending_meta = app_data.join("updates").join("pending.json");
    let pending_pkg = app_data.join("updates").join("pending.pkg");
    let meta_before = read_file(&pending_meta);
    let pkg_before = read_file(&pending_pkg);

    let filler = disk.mount.join("filler.bin");
    fill_disk(&filler);

    let amount_error = state
        .money_set(id, Some("777"), None, None)
        .expect_err("full disk refuses amount");
    assert_eq!(amount_error.code, "moneyFailed", "{amount_error:?}");
    assert_eq!(read_file(&record), money_before);
    assert_eq!(
        money::read(&root, &sha)
            .expect("read money")
            .expect("record")
            .total_minor
            .as_deref(),
        Some("100")
    );

    let reminder_error = state
        .set_reminder(&sha, "2026-05-02", Some("New note"))
        .expect_err("full disk refuses reminder");
    assert!(!reminder_error.message.is_empty());
    let rows = state
        .list_reminders("2026-06-01")
        .expect("list reminders on full disk");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].due_date, "2026-04-01",
        "failed reminder changed a row"
    );
    assert_eq!(rows[0].note.as_deref(), Some("Old note"));

    let qr_error = state
        .qr_set_labels(&qr_sha, QrKind::Contact, Some("New Name"), Some("New App"))
        .expect_err("full disk refuses QR labels");
    assert!(!qr_error.message.is_empty());
    assert_eq!(read_file(&qr_record), qr_record_before);
    assert_eq!(read_file(&root.join(&qr_rel)), qr_bytes);
    assert!(!root.join("QR Codes/Contact").exists());

    let new_bytes = vec![b'x'; 64 * 1024];
    let new_release = release("9.0.2");
    let update_error = updates::save_cached(&app_data, &new_release, &new_bytes, &policy)
        .expect_err("full disk refuses update save");
    assert!(
        matches!(update_error, UpdateError::DiskFull | UpdateError::Storage),
        "unexpected update error: {update_error:?}"
    );
    assert_eq!(read_file(&pending_meta), meta_before);
    assert_eq!(read_file(&pending_pkg), pkg_before);
    let names = entry_names(&app_data.join("updates"));
    assert!(
        names
            .iter()
            .all(|name| !name.starts_with(".pending") && !name.contains(".part-")),
        "partial update files left behind: {names:?}"
    );
    let loaded = updates::load_cached_meta(&app_data, &policy).expect("old cache remains");
    assert_eq!(loaded.version, "9.0.1");

    fs::remove_file(&filler).expect("free the disk");
    let retried = state
        .money_set(id, Some("777"), None, None)
        .expect("amount works after space is freed");
    assert_eq!(
        retried.money.expect("money").total_minor.as_deref(),
        Some("777")
    );
    state
        .set_reminder(&sha, "2026-05-02", Some("New note"))
        .expect("reminder works after space is freed");
    let rows = state.list_reminders("2026-06-01").expect("reminders");
    assert_eq!(rows[0].due_date, "2026-05-02");
    let renamed = state
        .qr_set_labels(&qr_sha, QrKind::Contact, Some("New Name"), Some("New App"))
        .expect("QR labels work after space is freed");
    assert_eq!(renamed.person_label.as_deref(), Some("New Name"));
    assert_eq!(
        read_file(&root.join(&renamed.last_known_rel_path)),
        qr_bytes
    );
    updates::save_cached(&app_data, &new_release, &new_bytes, &policy)
        .expect("update save works after space is freed");
    assert_eq!(
        updates::load_cached_meta(&app_data, &policy)
            .expect("new cache")
            .version,
        "9.0.2"
    );
    drop(state);
    disk.detach();
}

fn wait_idle(state: &AppState) {
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "reading queue did not settle"
    );
    let _ = state.wait_until_money_idle(Duration::from_secs(5));
}
