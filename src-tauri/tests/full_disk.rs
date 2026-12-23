//! Full-disk checks on a small disk image under /tmp that is always detached.
#![cfg(target_os = "macos")]

mod common;

use common::{entry_names, partial_names, read_file, temp_dir, write_file};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, FileEdits, OcrState, VaultState};
use ligpit_lib::metadata;
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use std::fs::{self, File, OpenOptions};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

struct Engine;

impl OcrEngine for Engine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: "DISK TOKEN 4242".to_string(),
            lines: vec![OcrLine {
                text: "DISK TOKEN 4242".to_string(),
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
        let image = PathBuf::from(format!("/tmp/ligpit-disk-{}.dmg", std::process::id()));
        let mount = PathBuf::from(format!("/tmp/ligpit-disk-mnt-{}", std::process::id()));
        let _ = fs::remove_file(&image);
        let _ = fs::remove_dir_all(&mount);
        run_hdiutil(&[
            "create",
            "-size",
            "1m",
            "-fs",
            "HFS+",
            "-volname",
            "LigpitDiskTest",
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
    for _ in 0..(4 * 1024 * 1024 / 512) {
        if file.write_all(&block).is_err() {
            break;
        }
    }
    let _ = file.sync_all();
}

#[test]
fn full_disk_fails_safely_then_recovers_when_space_is_freed() {
    let disk = DiskImage::create();
    let temp = temp_dir("ligpit-full-disk");
    let app_data = temp.path().join("app-data");
    let source_dir = temp.path().join("sources");
    fs::create_dir_all(&source_dir).expect("sources");
    let root = disk.mount.join("Vault");
    let state = AppState::new(&app_data, Arc::new(Engine));
    assert_eq!(state.vault_status().state, VaultState::NoVault);
    state.vault_choose(&root).expect("vault on disk image");
    assert_eq!(state.vault_status().state, VaultState::Ready);

    let paper_bytes = synthetic_png(91);
    let paper_source = source_dir.join("paper.png");
    write_file(&paper_source, &paper_bytes);
    let imported = state
        .import_paths(vec![paper_source.to_string_lossy().into_owned()])
        .expect("initial import");
    let id = imported[0].id.expect("id");
    let sha = imported[0].sha256.clone().expect("sha");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    assert_eq!(state.get_file(id).expect("row").ocr_state, OcrState::Done);

    let filler = disk.mount.join("filler.bin");
    fill_disk(&filler);

    let extra_bytes = synthetic_png(92);
    let extra_source = source_dir.join("extra.png");
    write_file(&extra_source, &extra_bytes);
    let extra = state
        .import_paths(vec![extra_source.to_string_lossy().into_owned()])
        .expect("full import returns results");
    assert_eq!(
        extra[0].status,
        ligpit_lib::intake::ImportStatus::NotAdded,
        "full disk import result: {extra:?}"
    );
    assert_eq!(read_file(&extra_source), extra_bytes);
    assert_eq!(entry_names(&root.join("Inbox")), vec!["paper.png"]);
    assert!(partial_names(&root.join("Inbox")).is_empty());

    let filing = state.file_file(
        id,
        FileEdits {
            shelf: Some("Receipts".to_string()),
            date: Some("2026-03-14".to_string()),
            store: Some("Acme Hardware".to_string()),
            ..FileEdits::default()
        },
    );
    let error = filing.expect_err("full disk refuses filing");
    assert_eq!(error.code, "metadataFailed");
    assert_eq!(state.get_file(id).expect("row").path, "Inbox/paper.png");
    assert_eq!(
        read_file(&root.join("Inbox").join("paper.png")),
        paper_bytes
    );
    assert!(metadata::read_metadata(&root, &sha)
        .expect("metadata read")
        .is_none());

    let rotated = state
        .rotate_file(id, true)
        .expect_err("full disk refuses rotation");
    assert_eq!(rotated.code, "metadataFailed");
    assert_eq!(state.get_file(id).expect("row").rotated_deg, 0);

    let removed = state
        .undo_filing(id)
        .expect_err("nothing was filed to undo");
    assert_eq!(removed.code, "undoUnavailable");

    fs::remove_file(&filler).expect("free the disk");
    let source_after = source_dir.join("after.png");
    write_file(&source_after, &synthetic_png(93));
    let added = state
        .import_paths(vec![source_after.to_string_lossy().into_owned()])
        .expect("import after freeing space");
    assert_eq!(added[0].status, ligpit_lib::intake::ImportStatus::Imported);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("filing works after space is freed");
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    assert_eq!(read_file(&root.join(&filed.file.path)), paper_bytes);
    drop(state);
    let restarted = AppState::new(&app_data, Arc::new(Engine));
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    assert_eq!(restarted.list_shelf("Receipts").expect("shelf").len(), 1);
    drop(restarted);
    disk.detach();
    let _ = File::create(disk.mount.join("not-mounted"));
}
