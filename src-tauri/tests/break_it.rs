//! Hardening probes for volume, damaged state and hostile inputs. All fixtures are synthetic.

mod common;

use common::{cpu_duration, entry_names, read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, CommandError, FileEdits, OcrState, VaultState};
use ligpit_lib::db;
use ligpit_lib::fsops;
#[cfg(debug_assertions)]
use ligpit_lib::fsops::testing as fsops_testing;
use ligpit_lib::metadata;
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::vault;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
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

fn vault_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn choose_vault(state: &AppState, root: &Path) {
    state.vault_choose(root).expect("vault should be chosen");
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

#[cfg(unix)]
fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("/usr/bin/true")
        .spawn()
        .expect("true starts");
    let pid = child.id();
    child.wait().expect("true ends");
    pid
}

#[cfg(unix)]
fn host_name() -> String {
    let output = std::process::Command::new("hostname")
        .output()
        .expect("hostname runs");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn assert_error(error: CommandError, code: &str, needle: &str) {
    assert_eq!(error.code, code, "unexpected error: {error:?}");
    assert!(
        error.message.to_lowercase().contains(needle),
        "expected {needle:?} in {:?}",
        error.message
    );
}

#[test]
fn filing_detects_an_inbox_file_edited_while_running() {
    let temp = temp_dir("ligpit-break-edited-inbox");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, FixedEngine::new("EDITED TOKEN 1111"));
    choose_vault(&state, &root);
    let (id, rel, sha) = import_ready(&state, temp.path(), "photo.png", &synthetic_png(21));
    let path = vault_path(&root, &rel);
    let changed = b"edited in Finder before filing";
    write_file(&path, changed);
    let result = state.file_file(
        id,
        FileEdits {
            shelf: Some("Receipts".to_string()),
            date: Some("2026-03-14".to_string()),
            ..FileEdits::default()
        },
    );
    let err = result.expect_err("filing a changed file must refuse once");
    assert_error(err, "fileChanged", "changed");
    assert_eq!(read_file(&path), changed);
    let _ = state.wait_until_ocr_idle(std::time::Duration::from_secs(30));
    let row = state.get_file(id).expect("row still there");
    assert_eq!(row.path, rel);
    assert_ne!(row.sha256, sha);
    assert_eq!(row.bytes, changed.len() as u64);
    let second = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("the next press works");
    assert_eq!(second.file.sha256, row.sha256);
    assert_eq!(read_file(&vault_path(&root, &second.file.path)), changed);
}

#[test]
fn unplugging_the_vault_stops_reading_without_changing_the_index() {
    let temp = temp_dir("ligpit-break-unplug-close");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, FixedEngine::new("UNPLUG TOKEN 2222"));
    choose_vault(&state, &root);
    import_ready(&state, temp.path(), "photo.png", &synthetic_png(22));
    let index = db::index_path(&app_data);
    let index_before = read_file(&index);
    let detached = temp.path().join("Detached Vault");
    fs::rename(&root, &detached).expect("detach");
    let status = state.vault_status();
    assert_eq!(status.state, VaultState::Missing);
    assert_eq!(
        read_file(&index),
        index_before,
        "missing Vault must leave the index file untouched"
    );
    fs::rename(&detached, &root).expect("reattach");
    let ready = state.vault_status();
    assert_eq!(ready.state, VaultState::Ready);
    #[cfg(debug_assertions)]
    assert_eq!(db::testing::open_count_for(&index), 1);
}

#[cfg(debug_assertions)]
#[test]
fn broken_search_index_is_recovered_on_start() {
    let temp = temp_dir("ligpit-break-broken-fts");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, FixedEngine::new("FTS TOKEN 3333"));
    choose_vault(&state, &root);
    import_ready(&state, temp.path(), "photo.png", &synthetic_png(23));
    drop(state);
    let index = db::index_path(&app_data);
    {
        let conn = rusqlite::Connection::open(&index).expect("conn");
        conn.execute(
            "UPDATE files_fts_data SET block = randomblob(length(block)) WHERE id = (SELECT MAX(id) FROM files_fts_data)",
            [],
        )
        .expect("corrupt fts data block");
    }
    let restarted = AppState::new(&app_data, FixedEngine::new("unused"));
    let status = restarted.vault_status();
    assert_eq!(
        status.state,
        VaultState::Ready,
        "a broken search index must be rebuilt, got {status:?}"
    );
    assert_eq!(
        restarted
            .search("FTS")
            .expect("search after recovery")
            .len(),
        1
    );
}

#[cfg(debug_assertions)]
#[test]
fn import_refuses_a_source_changing_while_it_is_copied() {
    use std::io;
    let temp = temp_dir("ligpit-break-changing-import");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, FixedEngine::new("CHANGING TOKEN 4444"));
    choose_vault(&state, &root);
    let source = temp.path().join("big.png");
    let original = vec![b'a'; 300 * 1024];
    write_file(&source, &original);
    let source_for_fault = source.clone();
    let mut fired = false;
    fsops_testing::clear();
    fsops_testing::set_fault(move |point| {
        if point == fsops_testing::FaultPoint::MidCopyRead && !fired {
            fired = true;
            fs::write(&source_for_fault, vec![b'b'; 300 * 1024]).expect("change source");
        }
        let _ = io::Error::other("no fault");
        None
    });
    let results = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import returns a result");
    fsops_testing::clear();
    let result = &results[0];
    assert_eq!(
        result.status,
        ligpit_lib::intake::ImportStatus::NotAdded,
        "a source changing during copy must not be imported: {result:?}"
    );
    assert_eq!(result.code.as_deref(), Some("changedDuringCopy"));
    assert_eq!(entry_names(&root.join("Inbox")), Vec::<String>::new());
    assert_eq!(read_file(&source), vec![b'b'; 300 * 1024]);
}

#[cfg(unix)]
#[test]
fn failed_inbox_filing_leaves_no_new_metadata_behind() {
    use std::os::unix::fs::PermissionsExt;
    let temp = temp_dir("ligpit-break-readonly-filing");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let engine = FixedEngine::new("READONLY TOKEN 5555");
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &root);
    let (id, rel, sha) = import_ready(&state, temp.path(), "photo.png", &synthetic_png(25));
    let shelf_dir = root.join("Receipts");
    let original = fs::metadata(&shelf_dir).expect("meta").permissions();
    let mut read_only = original.clone();
    read_only.set_mode(0o555);
    fs::set_permissions(&shelf_dir, read_only).expect("read only");
    if fs::write(shelf_dir.join("probe"), b"x").is_ok() {
        fs::set_permissions(&shelf_dir, original).expect("restore");
        let _ = fs::remove_file(shelf_dir.join("probe"));
        eprintln!("skipping read-only filing assertion under a privileged user");
        return;
    }
    let result = state.file_file(
        id,
        FileEdits {
            shelf: Some("Receipts".to_string()),
            date: Some("2026-03-14".to_string()),
            store: Some("Acme Hardware".to_string()),
            ..FileEdits::default()
        },
    );
    fs::set_permissions(&shelf_dir, original).expect("restore");
    let error = result.expect_err("read-only drawer refuses filing");
    assert_error(error, "moveFailed", "still in inbox");
    assert_eq!(
        state.get_file(id).expect("row").path,
        rel,
        "paper stays in Inbox"
    );
    assert!(
        metadata::read_metadata(&root, &sha)
            .expect("metadata read")
            .is_none(),
        "a failed filing must not leave a new metadata record behind"
    );
    assert!(!shelf_dir.join("2026").exists());
}
#[cfg(target_os = "macos")]
#[test]
fn heic_with_an_invalid_orientation_stays_upright() {
    let mut bytes = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("oriented.heic"),
    )
    .expect("HEIC fixture");
    let needle = [
        0x01, 0x12, 0x00, 0x03, 0x00, 0x00, 0x00, 0x01, 0x00, 0x06, 0x00, 0x00,
    ];
    let position = bytes
        .windows(needle.len())
        .position(|window| window == needle)
        .expect("orientation tag in HEIC Exif");
    bytes[position + 8..position + 12].copy_from_slice(&[0x00, 0x09, 0x00, 0x00]);
    let irot = bytes
        .windows(4)
        .position(|window| window == b"irot")
        .expect("irot property");
    bytes[irot + 4] = 0;
    let image =
        ligpit_lib::decode::decode_bytes(&bytes).expect("HEIC with invalid orientation decodes");
    assert_eq!(
        (image.width(), image.height()),
        (80, 40),
        "an unknown orientation must be treated as upright"
    );
}

struct Gate {
    entered: Mutex<bool>,
    entered_cv: Condvar,
    released: Mutex<bool>,
    released_cv: Condvar,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            entered: Mutex::new(false),
            entered_cv: Condvar::new(),
            released: Mutex::new(false),
            released_cv: Condvar::new(),
        })
    }

    fn enter_and_wait(&self) {
        *self.entered.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.entered_cv.notify_all();
        let mut released = self.released.lock().unwrap_or_else(|p| p.into_inner());
        while !*released {
            released = self
                .released_cv
                .wait(released)
                .unwrap_or_else(|p| p.into_inner());
        }
    }

    fn wait_entered(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut entered = self.entered.lock().unwrap_or_else(|p| p.into_inner());
        while !*entered {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = self
                .entered_cv
                .wait_timeout(entered, deadline - now)
                .unwrap_or_else(|p| p.into_inner());
            entered = next;
        }
        true
    }

    fn release(&self) {
        *self.released.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.released_cv.notify_all();
    }
}

struct GatedEngine {
    gate: Arc<Gate>,
}

impl OcrEngine for GatedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.gate.enter_and_wait();
        Ok(OcrOutput {
            text: "UNPLUG TOKEN 7777".to_string(),
            lines: vec![OcrLine {
                text: "UNPLUG TOKEN 7777".to_string(),
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = 0xffff_ffffu32;
    for byte in kind.iter().chain(data.iter()) {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
    out
}

fn huge_png_header(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&png_chunk(b"IDAT", &[]));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

#[test]
fn damaged_and_hostile_vault_entries_are_handled() {
    let temp = temp_dir("ligpit-break-hostile-files");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let inbox = root.join("Inbox");
    write_file(&inbox.join("empty.png"), b"");
    let mut jpeg = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("oriented.jpg"),
    )
    .expect("fixture");
    jpeg.truncate(jpeg.len() / 2);
    write_file(&inbox.join("truncated.jpg"), &jpeg);
    let pdf_bytes = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("footer.pdf"),
    )
    .expect("pdf fixture");
    write_file(&inbox.join("wrong-extension.png"), &pdf_bytes);
    write_file(
        &inbox.join("huge-claim.png"),
        &huge_png_header(100_000, 100_000),
    );
    write_file(
        &inbox.join("folder-named-like-file.png").join("inside.png"),
        &synthetic_png(32),
    );
    let mut deep = inbox.join("deep");
    for level in 0..180 {
        deep = deep.join(format!("d{level}"));
    }
    write_file(&deep.join("bottom.png"), &synthetic_png(33));
    common::make_dir_link(&inbox, &inbox.join("loop-link")).expect("loop link");
    let engine = FixedEngine::new("HOSTILE TOKEN 8888");
    let state = AppState::new(&app_data, engine);
    state
        .vault_use_existing(&root)
        .expect("hostile vault still opens");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let inbox_rows = state.list_inbox().expect("inbox listed");
    let names: Vec<String> = inbox_rows.iter().map(|row| row.path.clone()).collect();
    for expected in [
        "Inbox/empty.png",
        "Inbox/truncated.jpg",
        "Inbox/huge-claim.png",
        "Inbox/folder-named-like-file.png/inside.png",
    ] {
        assert!(
            names.iter().any(|path| path == expected),
            "missing {expected} in {names:?}"
        );
    }
    assert!(names.iter().any(|path| path.ends_with("bottom.png")));
    for row in &inbox_rows {
        assert_ne!(
            row.ocr_state,
            OcrState::Running,
            "row left running: {row:?}"
        );
    }
    let truncated = inbox_rows
        .iter()
        .find(|row| row.filename == "truncated.jpg")
        .expect("truncated row");
    let image_error = state
        .get_page_image(truncated.id, 0, 64)
        .expect_err("truncated image cannot render");
    assert_eq!(image_error.code, "unreadable");
    let empty = inbox_rows
        .iter()
        .find(|row| row.filename == "empty.png")
        .expect("empty row");
    assert_eq!(
        state
            .get_page_image(empty.id, 0, 64)
            .expect_err("empty image cannot render")
            .code,
        "unreadable"
    );
    assert!(
        !state.search("TOKEN").expect("search").is_empty(),
        "readable files still found"
    );
}

#[test]
fn hostile_names_are_listed_searched_filed_and_restored_safely() {
    let temp = temp_dir("ligpit-break-hostile-names");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let inbox = root.join("Inbox");
    let long_name = format!("{}.png", "a".repeat(251));
    #[cfg(unix)]
    let names = vec![
        ("emoji \u{1f600} receipt.png".to_string(), 41u8),
        ("receipt \u{202e} rtl.png".to_string(), 42u8),
        ("line\nbreak.png".to_string(), 43u8),
        (long_name.clone(), 44u8),
        ("CON.png".to_string(), 45u8),
    ];
    #[cfg(not(unix))]
    let names = vec![
        ("emoji \u{1f600} receipt.png".to_string(), 41u8),
        ("receipt \u{202e} rtl.png".to_string(), 42u8),
        (long_name.clone(), 44u8),
    ];
    for (name, seed) in &names {
        write_file(&inbox.join(name), &synthetic_png(*seed));
    }
    let state = AppState::new(&app_data, FixedEngine::new("NAMES TOKEN 9999"));
    state.vault_use_existing(&root).expect("vault opens");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    let rows = state.list_inbox().expect("inbox");
    assert_eq!(rows.len(), names.len(), "rows: {rows:?}");
    for (name, seed) in &names {
        let row = rows
            .iter()
            .find(|row| row.path == format!("Inbox/{name}"))
            .unwrap_or_else(|| panic!("missing row for {name:?}"));
        assert_eq!(row.bytes, synthetic_png(*seed).len() as u64);
    }
    assert!(!state.search("emoji").expect("emoji search").is_empty());
    assert!(!state.search("rtl").expect("rtl search").is_empty());
    let long_row = rows
        .iter()
        .find(|row| row.path == format!("Inbox/{long_name}"))
        .expect("long row");
    let filed = state
        .file_file(
            long_row.id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Claw Hammer".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("long name files");
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    assert!(vault_path(&root, &filed.file.path).is_file());
    let rtl_row = rows
        .iter()
        .find(|row| row.path.contains("rtl.png"))
        .expect("rtl row");
    let rtl_filed = state
        .file_file(
            rtl_row.id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("rtl files");
    assert!(!rtl_filed.file.path.contains('\u{202e}'));
    let rtl_renamed = state
        .rename_file(rtl_row.id, "renamed \u{202e} rtl.png")
        .expect("rtl rename");
    assert!(!rtl_renamed.file.path.contains('\u{202e}'));
    #[cfg(unix)]
    {
        let newline_row = rows
            .iter()
            .find(|row| row.path.contains("line\nbreak.png"))
            .expect("newline row");
        let newline_filed = state
            .file_file(
                newline_row.id,
                FileEdits {
                    shelf: Some("Bills".to_string()),
                    date: Some("2026-03-14".to_string()),
                    ..FileEdits::default()
                },
            )
            .expect("newline name files");
        assert!(vault_path(&root, &newline_filed.file.path).is_file());
        assert!(!newline_filed.file.path.contains('\n'));
    }
    assert_eq!(
        state
            .undo_filing(long_row.id)
            .expect("long filing undo")
            .file
            .bytes,
        synthetic_png(44).len() as u64
    );
}

#[test]
fn unplugging_while_reading_keeps_the_paper_queued_for_the_next_start() {
    let temp = temp_dir("ligpit-break-unplug-reading");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let gate = Gate::new();
    let engine = Arc::new(GatedEngine {
        gate: Arc::clone(&gate),
    });
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &root);
    let source = temp.path().join("photo.png");
    let bytes = synthetic_png(51);
    write_file(&source, &bytes);
    let imported = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imported[0].id.expect("id");
    assert!(gate.wait_entered(Duration::from_secs(10)));
    let detached = temp.path().join("Detached Vault");
    fs::rename(&root, &detached).expect("unplug");
    let status = state.vault_status();
    assert_eq!(status.state, VaultState::Missing);
    gate.release();
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let failed_file = metadata::ocr_path(&detached, &imported[0].sha256.clone().expect("sha"));
    assert!(
        !failed_file.exists(),
        "a reading cancelled by unplugging must not save a failed record"
    );
    fs::rename(&detached, &root).expect("plug back");
    let ready = state.vault_status();
    assert_eq!(ready.state, VaultState::Ready);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(10)));
    let row = state.get_file(id).expect("row after replug");
    assert_eq!(row.ocr_state, OcrState::Done);
}

#[test]
fn damaged_ocr_and_metadata_records_do_not_stop_the_vault() {
    let temp = temp_dir("ligpit-break-damaged-records");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let paper = root.join("Inbox").join("paper.png");
    let bytes = synthetic_png(61);
    write_file(&paper, &bytes);
    let sha = fsops::sha256_file(&paper).expect("hash");
    let corrupt_meta = b"{cut metadata";
    write_file(&metadata::metadata_path(&root, &sha), corrupt_meta);
    write_file(&metadata::ocr_path(&root, &sha), b"engine: mock\nstate: do");
    let newer_hash = "f".repeat(64);
    let newer = serde_json::json!({
        "version": 99,
        "sha256": newer_hash,
        "last_known_rel_path": "Inbox/newer.png",
        "store": null, "item": null, "date": null, "due_date": null,
        "reminder_note": null, "state": "none", "snoozed_until": null
    });
    let newer_path = metadata::metadata_path(&root, &newer_hash);
    let newer_bytes = serde_json::to_vec(&newer).expect("json");
    write_file(&newer_path, &newer_bytes);
    write_file(&metadata::ocr_path(&root, "not-a-hash.txt"), b"x");
    let state = AppState::new(&app_data, FixedEngine::new("REPAIRED TOKEN 5555"));
    state.vault_use_existing(&root).expect("vault still opens");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    assert_eq!(
        read_file(&metadata::metadata_path(&root, &sha)),
        corrupt_meta
    );
    assert_eq!(read_file(&newer_path), newer_bytes);
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].sha256, sha);
    assert_eq!(inbox[0].ocr_state, OcrState::Done);
    assert!(!state.search("REPAIRED").expect("search").is_empty());
}

#[cfg(unix)]
#[test]
fn move_journal_only_tidies_identical_copies_it_proves_it_published() {
    use std::os::unix::fs::MetadataExt;
    let temp = temp_dir("ligpit-break-journal");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    vault::create_vault(&root).expect("vault");
    let source_rel = "Inbox/source.png";
    let destination_rel = "Receipts/2026/source.png";
    let bytes = synthetic_png(71);
    let source = vault_path(&root, source_rel);
    let destination = vault_path(&root, destination_rel);
    write_file(&source, &bytes);
    write_file(&destination, &bytes);
    let sha = fsops::sha256_file(&destination).expect("hash");
    let meta = fs::symlink_metadata(&destination).expect("meta");
    let identity = format!("unix:{}:{}", meta.dev(), meta.ino());
    let journal = serde_json::json!({
        "version": 1,
        "host": host_name(),
        "pid": dead_pid(),
        "sha256": sha,
        "source": source_rel,
        "destination": destination_rel,
        "expected_identity": identity,
        "complete": true
    });
    let journal_path = root.join(".ligpit").join("move-0000000000000001.json");
    write_file(&journal_path, &serde_json::to_vec(&journal).expect("json"));
    let state = AppState::new(&app_data, FixedEngine::new("JOURNAL 1111"));
    state.vault_use_existing(&root).expect("vault");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(source.is_file(), "source stays");
    assert!(
        !destination.exists(),
        "proven duplicate destination removed"
    );
    assert!(!journal_path.exists(), "journal removed");
    assert_eq!(state.list_inbox().expect("inbox").len(), 1);
    drop(state);

    // A journal whose proof does not match the destination leaves both copies.
    let app_data2 = temp.path().join("app-data2");
    let root2 = temp.path().join("Vault2");
    vault::create_vault(&root2).expect("vault2");
    let source2 = vault_path(&root2, source_rel);
    let destination2 = vault_path(&root2, destination_rel);
    write_file(&source2, &bytes);
    write_file(&destination2, &bytes);
    let sha2 = fsops::sha256_file(&destination2).expect("hash");
    let journal2 = serde_json::json!({
        "version": 1,
        "host": host_name(),
        "pid": dead_pid(),
        "sha256": sha2,
        "source": source_rel,
        "destination": destination_rel,
        "expected_identity": "unix:0:0",
        "complete": true
    });
    write_file(
        &root2.join(".ligpit").join("move-0000000000000002.json"),
        &serde_json::to_vec(&journal2).expect("json"),
    );
    let state2 = AppState::new(&app_data2, FixedEngine::new("JOURNAL 2222"));
    state2.vault_use_existing(&root2).expect("vault2");
    assert!(state2.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(source2.is_file());
    assert!(destination2.is_file(), "unproven identical copy left alone");
    assert_eq!(
        state2.list_inbox().expect("inbox").len()
            + state2.list_shelf("Receipts").expect("shelf").len(),
        2
    );
    drop(state2);

    // Byte-different files are never deleted even with the matching identity.
    let app_data3 = temp.path().join("app-data3");
    let root3 = temp.path().join("Vault3");
    vault::create_vault(&root3).expect("vault3");
    let source3 = vault_path(&root3, source_rel);
    let destination3 = vault_path(&root3, destination_rel);
    write_file(&source3, &bytes);
    write_file(&destination3, &synthetic_png(72));
    let sha3 = fsops::sha256_file(&source3).expect("hash");
    let meta3 = fs::symlink_metadata(&destination3).expect("meta");
    let identity3 = format!("unix:{}:{}", meta3.dev(), meta3.ino());
    let journal3 = serde_json::json!({
        "version": 1,
        "host": host_name(),
        "pid": dead_pid(),
        "sha256": sha3,
        "source": source_rel,
        "destination": destination_rel,
        "expected_identity": identity3,
        "complete": true
    });
    write_file(
        &root3.join(".ligpit").join("move-0000000000000003.json"),
        &serde_json::to_vec(&journal3).expect("json"),
    );
    let state3 = AppState::new(&app_data3, FixedEngine::new("JOURNAL 3333"));
    state3.vault_use_existing(&root3).expect("vault3");
    assert!(state3.wait_until_ocr_idle(Duration::from_secs(30)));
    assert!(source3.is_file());
    assert!(destination3.is_file(), "different bytes stay");
}

#[cfg(debug_assertions)]
#[test]
fn scanning_a_file_that_changes_during_the_hash_is_reported_not_indexed() {
    let temp = temp_dir("ligpit-break-scan-change");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    vault::create_vault(&root).expect("vault");
    let path = root.join("Inbox").join("changing.png");
    let old_bytes = synthetic_png(81);
    let new_bytes = synthetic_png(82);
    assert_eq!(old_bytes.len(), new_bytes.len());
    write_file(&path, &old_bytes);
    vault::testing::clear();
    vault::testing::change_file_after_hash_for(&path, &new_bytes);
    let db = db::Db::open(&app_data).expect("db");
    let report = vault::rebuild_index(&root, &db).expect("rebuild");
    vault::testing::clear();
    assert!(!report.complete, "changed file makes the scan incomplete");
    assert!(
        report
            .issues
            .iter()
            .any(|issue| issue.rel_path.as_deref() == Some("Inbox/changing.png")),
        "issues: {:?}",
        report.issues
    );
    assert!(db.files().expect("rows").is_empty());
    assert_eq!(read_file(&path), new_bytes);
    let report = vault::rebuild_index(&root, &db).expect("second rebuild");
    assert!(report.complete);
    let rows = db.files().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, fsops::sha256_file(&path).expect("hash"));
    assert_eq!(rows[0].bytes, new_bytes.len() as i64);
}

#[test]
fn huge_claimed_sizes_and_thousands_of_pdf_pages_stay_bounded() {
    use lopdf::{dictionary, Document, Object};
    let temp = temp_dir("ligpit-break-huge-files");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, FixedEngine::new("unused"));
    choose_vault(&state, &root);

    let sparse = temp.path().join("sparse.pdf");
    {
        let file = fs::File::create(&sparse).expect("sparse file");
        file.set_len(128 * 1024 * 1024 + 1).expect("sparse length");
    }
    let (results, elapsed) = cpu_duration("oversized sparse import", || {
        state
            .import_paths(vec![sparse.to_string_lossy().into_owned()])
            .expect("import result")
    });
    eprintln!("perf oversized sparse import: {elapsed:?} cpu");
    assert!(elapsed < Duration::from_secs(2));
    assert_eq!(
        results[0].status,
        ligpit_lib::intake::ImportStatus::NotAdded
    );
    assert_eq!(results[0].code.as_deref(), Some("tooLarge"));
    assert_eq!(entry_names(&root.join("Inbox")), Vec::<String>::new());

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
    });
    let count = 6000usize;
    let kids = vec![Object::Reference(page_id); count];
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => count as i64,
        }
        .into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF saves");
    let engine = FixedEngine::new("unused");
    let (in_process_result, elapsed) = cpu_duration("thousands of PDF pages", || {
        let opened = ligpit_lib::pdf::in_process::open(&bytes).expect("pdf open");
        assert!(matches!(
            opened,
            ligpit_lib::pdf::PdfOpen::Ok(info) if info.pages == count
        ));
        ligpit_lib::pdf::in_process::extract_pages(&bytes)
    });
    eprintln!("perf thousands of PDF pages: {elapsed:?} cpu");
    assert!(
        matches!(
            in_process_result,
            Err(ligpit_lib::pdf::PdfError::DocumentTooLarge)
        ),
        "unexpected in-process result: {in_process_result:?}"
    );
    assert!(elapsed < Duration::from_secs(5));
    // The public path must still put the same bounds around the helper.
    let opened = ligpit_lib::pdf::open(&bytes).expect("pdf open");
    assert!(matches!(
        opened,
        ligpit_lib::pdf::PdfOpen::Ok(info) if info.pages == count
    ));
    let result = ligpit_lib::ocr::ocr_bytes(&bytes, engine.as_ref());
    assert!(
        matches!(
            result,
            Err(ligpit_lib::ocr::OcrError::Pdf(
                ligpit_lib::pdf::PdfError::DocumentTooLarge
            ))
        ),
        "unexpected public result: {result:?}"
    );
    ligpit_lib::pdf::testing::clear_cached_document();
}

#[cfg(debug_assertions)]
#[test]
fn filing_a_not_downloaded_inbox_paper_refuses_without_downloading_it() {
    let engine = FixedEngine::new("PLACEHOLDER TOKEN 3131");
    let temp = temp_dir("ligpit-break-cloud-filing");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &root);
    let (id, rel, sha) = import_ready(&state, temp.path(), "cloud.png", &synthetic_png(95));
    let path = vault_path(&root, &rel);
    fsops_testing::mark_cloud_placeholder_for(&path);
    let result = state.file_file(
        id,
        FileEdits {
            shelf: Some("Receipts".to_string()),
            date: Some("2026-03-14".to_string()),
            ..FileEdits::default()
        },
    );
    fsops_testing::clear_cloud_placeholder_for(&path);
    let error = result.expect_err("not downloaded paper is refused");
    assert_error(error, "notDownloaded", "downloaded");
    assert_eq!(state.get_file(id).expect("row").path, rel);
    assert_eq!(read_file(&path), synthetic_png(95));
    assert!(metadata::read_metadata(&root, &sha)
        .expect("metadata")
        .is_none());
    assert!(entry_names(&root.join("Receipts")).is_empty());
}
