//! Integration tests for the M1 slice commands: drop, read, suggest, file and search.

mod common;

use common::{entry_names, make_file_symlink, read_file, temp_dir, write_file};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{
    testing as commands_testing, AppState, FileEdits, OcrProgressPayload, OcrState, VaultState,
};
#[cfg(debug_assertions)]
use ligpit_lib::db::testing as db_testing;
use ligpit_lib::db::{self, Db, FileRow};
use ligpit_lib::decode::{self, DecodeError};
use ligpit_lib::fsops;
use ligpit_lib::intake;
use ligpit_lib::metadata;
#[cfg(debug_assertions)]
use ligpit_lib::ocr::queue::testing as queue_testing;
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::paths;
use ligpit_lib::settings;
use ligpit_lib::sync::SyncKind;
use ligpit_lib::vault;
use lopdf::{dictionary, Document, Object, Stream};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Barrier, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn synthetic_png(seed: u8) -> Vec<u8> {
    static CACHE: OnceLock<Mutex<std::collections::HashMap<u8, Vec<u8>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Some(bytes) = cache.lock().expect("png cache lock").get(&seed) {
        return bytes.clone();
    }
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
    let bytes = cursor.into_inner();
    cache
        .lock()
        .expect("png cache lock")
        .insert(seed, bytes.clone());
    bytes
}

fn save_pdf(doc: &mut Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF should save");
    bytes
}

fn set_parent(doc: &mut Document, page_id: lopdf::ObjectId, pages_id: lopdf::ObjectId) {
    doc.get_object_mut(page_id)
        .expect("page object")
        .as_dict_mut()
        .expect("page dict")
        .set("Parent", pages_id);
}

fn text_only_pdf(text: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let escaped = text
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)");
    let mut content = String::new();
    for (index, line) in escaped.lines().enumerate() {
        let y = 720 - (index as i64) * 18;
        content.push_str(&format!("BT /F1 14 Tf 72 {y} Td ({line}) Tj ET\n"));
    }
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(612),
            Object::Integer(792),
        ],
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        },
        "Contents" => content_id,
    });
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => vec![Object::Reference(page_id)],
        "Count" => 1,
    });
    set_parent(&mut doc, page_id, pages_id);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

fn two_page_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let mut pages = Vec::new();
    for index in 1..=2 {
        let content = format!("BT /F1 14 Tf 72 720 Td (Page number {index}) Tj ET");
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "MediaBox" => vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Integer(612),
                Object::Integer(792),
            ],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_id },
            },
            "Contents" => content_id,
        });
        pages.push(page_id);
    }
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => pages.iter().map(|id| Object::Reference(*id)).collect::<Vec<_>>(),
        "Count" => 2,
    });
    for page_id in pages {
        set_parent(&mut doc, page_id, pages_id);
    }
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

fn square_pdf(points: i64) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let content_id = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(points),
            Object::Integer(points),
        ],
        "Contents" => content_id,
    });
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => vec![Object::Reference(page_id)],
        "Count" => 1,
    });
    set_parent(&mut doc, page_id, pages_id);
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

struct MockEngine {
    engine_id: &'static str,
    text: &'static str,
    calls: AtomicUsize,
    unavailable: bool,
    gate: Option<Arc<Gate>>,
}

impl MockEngine {
    fn new(text: &'static str) -> Self {
        Self {
            engine_id: "mock",
            text,
            calls: AtomicUsize::new(0),
            unavailable: false,
            gate: None,
        }
    }

    fn unavailable(text: &'static str) -> Self {
        Self {
            unavailable: true,
            ..Self::new(text)
        }
    }

    fn gated(text: &'static str, gate: Arc<Gate>) -> Self {
        Self {
            gate: Some(gate),
            ..Self::new(text)
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl OcrEngine for MockEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(gate) = &self.gate {
            gate.enter();
            gate.wait();
        }
        if self.unavailable {
            return Err(ligpit_lib::ocr::OcrError::Decode(
                DecodeError::HeicUnavailable,
            ));
        }
        let text = if call > 0 {
            self.text.to_string()
        } else {
            String::new()
        };
        Ok(OcrOutput {
            text: text.clone(),
            lines: vec![OcrLine {
                text,
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: self.engine_id.to_string(),
            duration_ms: 1,
        })
    }
}

struct Gate {
    started: Mutex<usize>,
    permits: Mutex<usize>,
    started_cv: Condvar,
    permits_cv: Condvar,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            started: Mutex::new(0),
            permits: Mutex::new(0),
            started_cv: Condvar::new(),
            permits_cv: Condvar::new(),
        })
    }

    fn enter(&self) {
        let mut started = self.started.lock().expect("started lock");
        *started += 1;
        self.started_cv.notify_all();
    }

    fn wait(&self) {
        let mut permits = self.permits.lock().expect("permits lock");
        while *permits == 0 {
            permits = self.permits_cv.wait(permits).expect("permits wait");
        }
        *permits -= 1;
    }

    fn wait_started(&self, timeout: Duration) -> bool {
        self.wait_started_count(1, timeout)
    }

    fn wait_started_count(&self, count: usize, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut started = self.started.lock().expect("started lock");
        while *started < count {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = self
                .started_cv
                .wait_timeout(started, deadline - now)
                .expect("started wait");
            started = next;
        }
        true
    }

    fn release(&self, permits: usize) {
        let mut available = self.permits.lock().expect("permits lock");
        *available += permits;
        self.permits_cv.notify_all();
    }
}

fn engine(text: &'static str) -> Arc<MockEngine> {
    Arc::new(MockEngine::new(text))
}

fn choose_vault(state: &AppState, root: &Path) {
    let choice = state.vault_choose(root).expect("vault should be chosen");
    assert_eq!(
        PathBuf::from(&choice.vault),
        root.to_path_buf(),
        "chosen vault path should be returned"
    );
}

fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    condition()
}

fn file_row_for(rel_path: &str, sha256: &str, ocr_state: &str) -> FileRow {
    FileRow {
        id: 0,
        vault_rel_path: rel_path.to_string(),
        sha256: sha256.to_string(),
        bytes: 100,
        mtime_ms: 0,
        ext: "png".to_string(),
        shelf: None,
        year: None,
        date_text: None,
        store_text: None,
        item_text: None,
        due_date: None,
        reminder_note: None,
        state: Some("none".to_string()),
        snoozed_until: None,
        ocr_state: ocr_state.to_string(),
        ocr_engine: None,
        rotated_deg: 0,
        filed_at_us: None,
    }
}

#[test]
fn drop_import_suggest_file_search_and_mute_flow() {
    let temp = temp_dir("ligpit-slice-flow");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let source_dir = temp.path().join("source");
    let engine = engine("LOREM IPSUM 4711");
    let state = AppState::new(&app_data, engine.clone());

    choose_vault(&state, &vault_root);
    assert_eq!(state.vault_status().state, VaultState::Ready);

    let photo_bytes = synthetic_png(7);
    let photo_src = source_dir.join("photo.png");
    write_file(&photo_src, &photo_bytes);

    let pdf_text = "ACME HARDWARE\nOFFICIAL RECEIPT\nPDFWORD 8821\nDate: 03/04/2026\nItem: Claw Hammer\nTotal: 12.00";
    let pdf_bytes = text_only_pdf(pdf_text);
    let pdf_src = source_dir.join("statement.pdf");
    write_file(&pdf_src, &pdf_bytes);

    let locked_bytes = read_file(&fixture("locked.pdf"));
    let locked_src = source_dir.join("locked.pdf");
    write_file(&locked_src, &locked_bytes);

    let imports = state
        .import_paths(vec![
            photo_src.to_string_lossy().into_owned(),
            pdf_src.to_string_lossy().into_owned(),
            locked_src.to_string_lossy().into_owned(),
        ])
        .expect("import should succeed");
    assert_eq!(imports.len(), 3);
    for imported in &imports {
        assert_eq!(
            imported.status,
            intake::ImportStatus::Imported,
            "unexpected import result: {imported:?}"
        );
        assert!(imported.id.is_some());
        assert!(imported
            .path
            .as_deref()
            .is_some_and(|path| path.starts_with("Inbox/")));
    }
    assert_eq!(read_file(&photo_src), photo_bytes);
    assert_eq!(read_file(&pdf_src), pdf_bytes);
    assert_eq!(read_file(&locked_src), locked_bytes);

    assert!(
        state.wait_until_ocr_idle(Duration::from_secs(60)),
        "OCR queue should finish"
    );

    let inbox = state.list_inbox().expect("inbox list");
    assert_eq!(inbox.len(), 3);
    let photo = inbox
        .iter()
        .find(|file| file.filename == "photo.png")
        .expect("photo row");
    let statement = inbox
        .iter()
        .find(|file| file.filename == "statement.pdf")
        .expect("statement row");
    let locked = inbox
        .iter()
        .find(|file| file.filename == "locked.pdf")
        .expect("locked row");

    assert_eq!(photo.ocr_state, OcrState::Done);
    assert_eq!(photo.ocr_engine.as_deref(), Some("mock"));
    assert_eq!(statement.ocr_state, OcrState::Done);
    assert_eq!(statement.ocr_engine.as_deref(), Some("pdf_text"));
    assert_eq!(locked.ocr_state, OcrState::NeedsPassword);
    assert_eq!(
        engine.calls(),
        1,
        "only the image should call the OCR engine; locked and text PDFs do not"
    );

    let hits = state.search("LOREM").expect("search OCR word");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, photo.path);
    let pdf_hits = state.search("PDFWORD").expect("search PDF text");
    assert_eq!(pdf_hits.len(), 1);
    assert_eq!(pdf_hits[0].path, statement.path);

    let pdf_id = statement.id;
    let suggestion = state.suggest_file(pdf_id).expect("suggest PDF");
    assert_eq!(suggestion.doc_kind, "receipt");
    assert!(
        suggestion.date_needs_check,
        "ambiguous date should be flagged"
    );
    assert!(suggestion.alt_date.is_some());
    assert!(
        suggestion
            .doubtful_fields
            .iter()
            .any(|field| field == "date"),
        "doubtful fields: {:?}",
        suggestion.doubtful_fields
    );
    assert_eq!(suggestion.shelf.as_deref(), Some("Receipts"));
    assert!(!suggestion.filename.is_empty());

    let photo_id = photo.id;
    let photo_suggestion = state.suggest_file(photo_id).expect("suggest image");
    assert_eq!(photo_suggestion.shelf, None);
    assert_eq!(photo_suggestion.doc_kind, "unknown");

    let missing_shelf = state
        .file_file(photo_id, FileEdits::default())
        .expect_err("shelf is required");
    assert_eq!(missing_shelf.code, "shelfRequired");
    let bad_shelf = state
        .file_file(
            photo_id,
            FileEdits {
                shelf: Some("Nope".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("invalid shelf is rejected");
    assert_eq!(bad_shelf.code, "invalidShelf");

    let filed = state
        .file_file(
            photo_id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Claw Hammer".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file photo");
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    assert_eq!(filed.file.shelf.as_deref(), Some("Receipts"));
    assert_eq!(filed.file.year, Some(2026));
    assert_eq!(filed.file.date.as_deref(), Some("2026-03-14"));
    assert_eq!(filed.file.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(filed.file.item.as_deref(), Some("Claw Hammer"));
    assert_eq!(filed.from, photo.path);
    let filed_path = vault_root.join(&filed.file.path);
    assert_eq!(read_file(&filed_path), photo_bytes);
    assert_eq!(
        read_file(&photo_src),
        photo_bytes,
        "the original outside the Vault stays byte-identical"
    );
    assert!(!vault_root.join(&photo.path).exists());

    let stored = metadata::read_metadata(&vault_root, &photo.sha256)
        .expect("metadata read")
        .expect("metadata exists");
    assert_eq!(stored.last_known_rel_path, filed.file.path);
    assert_eq!(stored.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(stored.item.as_deref(), Some("Claw Hammer"));
    assert_eq!(stored.date.as_deref(), Some("2026-03-14"));

    let locked_id = locked.id;
    let locked_filed = state
        .file_file(
            locked_id,
            FileEdits {
                shelf: Some("Bills".to_string()),
                date: Some("2026-03-15".to_string()),
                store: Some("Northlight Power".to_string()),
                item: Some("Electricity".to_string()),
                due_date: Some("2026-04-01".to_string()),
                reminder_note: Some("Pay the bill".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("locked PDF still files normally");
    assert!(locked_filed.file.path.starts_with("Bills/2026/"));
    assert_eq!(locked_filed.file.ocr_state, OcrState::NeedsPassword);
    assert_eq!(locked_filed.file.due_date.as_deref(), Some("2026-04-01"));
    assert_eq!(
        locked_filed.file.reminder_note.as_deref(),
        Some("Pay the bill")
    );
    assert_eq!(locked_filed.file.state.as_deref(), Some("pending"));
    assert_eq!(
        read_file(&vault_root.join(&locked_filed.file.path)),
        locked_bytes
    );
    let locked_meta = metadata::read_metadata(&vault_root, &locked.sha256)
        .expect("locked metadata read")
        .expect("locked metadata exists");
    assert_eq!(locked_meta.due_date.as_deref(), Some("2026-04-01"));
    assert_eq!(locked_meta.state, "pending");
    {
        let index_db = Db::open(&app_data).expect("index handle");
        assert_eq!(
            index_db
                .reminders()
                .expect("reminders")
                .iter()
                .filter(|row| row.sha256 == locked.sha256)
                .count(),
            1
        );
    }

    assert!(!state.get_settings().expect("settings").mute);
    let muted = state.set_mute(true).expect("mute");
    assert!(muted.mute);
    drop(state);

    let restarted = AppState::new(&app_data, engine.clone());
    assert!(
        restarted
            .get_settings()
            .expect("settings after restart")
            .mute
    );
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    assert_eq!(
        restarted
            .list_shelf("Receipts")
            .expect("receipts shelf")
            .len(),
        1
    );
    drop(restarted);

    let index = db::index_path(&app_data);
    fs::remove_file(&index).expect("index file should be removable after close");
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", index.display()));
        if fs::symlink_metadata(&sidecar).is_ok() {
            fs::remove_file(&sidecar).expect("index sidecar should be removable after close");
        }
    }
    let rebuilt = AppState::new(&app_data, engine);
    assert_eq!(rebuilt.vault_status().state, VaultState::Ready);
    let receipts = rebuilt.list_shelf("Receipts").expect("rebuilt receipts");
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].path, filed.file.path);
    assert_eq!(receipts[0].date.as_deref(), Some("2026-03-14"));
    assert_eq!(receipts[0].store.as_deref(), Some("Acme Hardware"));
    assert_eq!(receipts[0].item.as_deref(), Some("Claw Hammer"));
    assert_eq!(receipts[0].ocr_state, OcrState::Done);
    assert_eq!(
        rebuilt.search("LOREM").expect("search after rebuild").len(),
        1
    );
    let bills = rebuilt.list_shelf("Bills").expect("rebuilt bills");
    assert_eq!(bills.len(), 1);
    assert_eq!(bills[0].ocr_state, OcrState::NeedsPassword);
}

#[test]
fn vault_choose_reports_sync_kind_and_use_existing_keeps_files() {
    let temp = temp_dir("ligpit-slice-sync");
    let app_data = temp.path().join("app-data");
    let engine = engine("LOREM IPSUM 4711");
    let state = AppState::new(&app_data, engine);
    let root = temp.path().join("Google Drive").join("My Vault");
    let existing = root.join("Receipts").join("2025").join("existing.pdf");
    write_file(&existing, b"existing synthetic bytes");

    let choice = state.vault_use_existing(&root).expect("use existing vault");
    assert_eq!(choice.sync_kind, Some(SyncKind::GoogleDrive));
    assert_eq!(PathBuf::from(&choice.vault), root);
    assert!(root.join("Inbox").is_dir());
    for shelf in paths::shelves() {
        assert!(paths::shelf_dir(&root, shelf).is_dir());
    }
    assert_eq!(read_file(&existing), b"existing synthetic bytes");
    let _ = state.wait_until_ocr_idle(Duration::from_secs(60));
    let receipts = state.list_shelf("Receipts").expect("existing index");
    assert!(receipts
        .iter()
        .any(|file| file.path == "Receipts/2025/existing.pdf"));
}

#[test]
fn missing_vault_folder_is_reported_and_settings_are_kept() {
    let temp = temp_dir("ligpit-slice-missing");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = engine("LOREM IPSUM 4711");
    let state = AppState::new(&app_data, engine.clone());
    choose_vault(&state, &vault_root);
    drop(state);
    let index = db::index_path(&app_data);
    let index_before = read_file(&index);

    fs::remove_dir_all(&vault_root).expect("remove vault fixture");
    assert!(!vault_root.exists());

    let settings = settings::read_settings(&app_data).expect("settings");
    assert_eq!(settings.vault_path.as_deref(), Some(vault_root.as_path()));

    let restarted = AppState::new(&app_data, engine);
    let status = restarted.vault_status();
    assert_eq!(status.state, VaultState::Missing);
    assert_eq!(status.code.as_deref(), Some("vaultMissing"));
    assert_eq!(
        status.vault.as_deref(),
        Some(vault_root.to_string_lossy().as_ref())
    );
    assert!(status.message.is_some());
    assert!(
        !vault_root.exists(),
        "a missing Vault must not be replaced by a new empty one"
    );
    assert_eq!(
        read_file(&index),
        index_before,
        "a missing Vault leaves the index alone"
    );
    assert_eq!(
        settings::read_settings(&app_data)
            .expect("settings after missing vault")
            .vault_path
            .as_deref(),
        Some(vault_root.as_path())
    );

    let list_error = restarted.list_inbox().expect_err("list needs a vault");
    assert_eq!(list_error.code, "vaultMissing");
    let import_error = restarted
        .import_paths(vec![temp
            .path()
            .join("x.png")
            .to_string_lossy()
            .into_owned()])
        .expect_err("import needs a vault");
    assert_eq!(import_error.code, "vaultMissing");
}

#[test]
fn same_file_dropped_twice_reports_existing_copy() {
    let temp = temp_dir("ligpit-slice-duplicate");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = engine("LOREM IPSUM 4711");
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_root);
    let source = temp.path().join("photo.png");
    let bytes = synthetic_png(21);
    write_file(&source, &bytes);

    let first = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("first import");
    assert_eq!(first[0].status, intake::ImportStatus::Imported);
    let first_path = first[0].path.clone().expect("first path");
    let first_id = first[0].id.expect("first id");

    let second = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("second import");
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].status, intake::ImportStatus::Duplicate);
    assert_eq!(second[0].path.as_deref(), Some(first_path.as_str()));
    assert_eq!(second[0].duplicate_of.as_deref(), Some(first_path.as_str()));
    assert_eq!(second[0].id, Some(first_id));
    assert_eq!(entry_names(&vault_root.join("Inbox")), vec!["photo.png"]);
    assert_eq!(read_file(&source), bytes);
    assert!(
        state.wait_until_ocr_idle(Duration::from_secs(60)),
        "reading finishes before the test ends"
    );
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 1);
}

#[test]
fn import_rejections_each_get_a_plain_result() {
    let temp = temp_dir("ligpit-slice-rejections");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = engine("LOREM IPSUM 4711");
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_root);
    let sources = temp.path().join("sources");
    fs::create_dir_all(&sources).expect("sources dir");

    let folder = sources.join("folder");
    fs::create_dir_all(&folder).expect("folder");
    let empty = sources.join("empty.png");
    write_file(&empty, b"");
    let unsupported = sources.join("notes.txt");
    write_file(&unsupported, b"not taken");
    let oversized = sources.join("huge.png");
    fs::File::create(&oversized)
        .expect("huge file")
        .set_len(ligpit_lib::decode::MAX_IMAGE_BYTES + 1)
        .expect("sparse huge file");
    let cloud = sources.join("cloud.png");
    write_file(&cloud, &synthetic_png(81));
    vault::testing::mark_cloud_placeholder_for(&cloud);
    let missing = sources.join("missing.png");
    let inside = vault_root.join("Inbox").join("inside.png");
    write_file(&inside, &synthetic_png(82));

    let mut inputs = vec![
        folder.to_string_lossy().into_owned(),
        empty.to_string_lossy().into_owned(),
        unsupported.to_string_lossy().into_owned(),
        oversized.to_string_lossy().into_owned(),
        cloud.to_string_lossy().into_owned(),
        missing.to_string_lossy().into_owned(),
        inside.to_string_lossy().into_owned(),
    ];
    let link = sources.join("link.png");
    let have_link = make_file_symlink(&sources.join("cloud.png"), &link).is_ok();
    if have_link {
        inputs.push(link.to_string_lossy().into_owned());
    }
    let results = state.import_paths(inputs).expect("import results");
    vault::testing::clear();
    let mut index = 0;
    assert_eq!(results[index].status, intake::ImportStatus::NotAdded);
    assert_eq!(results[index].code.as_deref(), Some("folder"));
    index += 1;
    assert_eq!(results[index].code.as_deref(), Some("emptyFile"));
    index += 1;
    assert_eq!(results[index].code.as_deref(), Some("unsupportedType"));
    index += 1;
    assert_eq!(results[index].code.as_deref(), Some("tooLarge"));
    index += 1;
    assert_eq!(results[index].code.as_deref(), Some("notDownloaded"));
    index += 1;
    assert_eq!(results[index].code.as_deref(), Some("notFound"));
    index += 1;
    assert_eq!(results[index].status, intake::ImportStatus::AlreadyInVault);
    assert_eq!(results[index].path.as_deref(), Some("Inbox/inside.png"));
    index += 1;
    if have_link {
        assert_eq!(results[index].code.as_deref(), Some("link"));
    }
    for result in &results {
        if result.status != intake::ImportStatus::Imported {
            assert!(
                result.message.is_some(),
                "result needs a plain sentence: {result:?}"
            );
        }
    }
    assert_eq!(entry_names(&vault_root.join("Inbox")), vec!["inside.png"]);
    assert_eq!(read_file(&inside), synthetic_png(82));
    assert_eq!(
        fs::symlink_metadata(&oversized)
            .expect("oversized exists")
            .len(),
        ligpit_lib::decode::MAX_IMAGE_BYTES + 1
    );
    assert!(state.list_inbox().expect("inbox").is_empty());
}

#[test]
fn fifty_images_drop_returns_quickly() {
    let temp = temp_dir("ligpit-slice-fifty");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let source_dir = temp.path().join("source");
    let gate = Gate::new();
    let engine = Arc::new(MockEngine::gated("LOREM IPSUM 4711", Arc::clone(&gate)));
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_root);

    let mut paths = Vec::new();
    for index in 0..50u8 {
        let path = source_dir.join(format!("photo-{index:02}.png"));
        write_file(&path, &synthetic_png(index));
        paths.push(path.to_string_lossy().into_owned());
    }
    let (sender, receiver) = mpsc::channel();
    let imports = std::thread::scope(|scope| {
        let state_ref = &state;
        let sender = sender.clone();
        scope.spawn(move || {
            let _ = sender.send(state_ref.import_paths(paths));
        });
        match receiver.recv_timeout(common::WAIT_TIMEOUT) {
            Ok(result) => result.expect("import 50 images"),
            Err(error) => {
                gate.release(1_000);
                panic!("importing 50 images waited for the reading to finish: {error:?}");
            }
        }
    });
    assert_eq!(imports.len(), 50);
    assert!(imports
        .iter()
        .all(|item| item.status == intake::ImportStatus::Imported));
    assert!(
        gate.wait_started_count(2, common::WAIT_TIMEOUT),
        "two readings should be held while the rest wait"
    );
    gate.release(1_000);
    assert!(
        state.wait_until_ocr_idle(Duration::from_secs(60)),
        "OCR of 50 images should finish"
    );
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 50);
    assert!(inbox.iter().all(|file| file.ocr_state == OcrState::Done));
}

#[test]
fn fifty_file_drop_with_one_bad_file_continues() {
    let temp = temp_dir("ligpit-slice-one-bad");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let source_dir = temp.path().join("source");
    let engine = engine("LOREM IPSUM 4711");
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_root);

    let mut paths = Vec::new();
    for index in 0..49u8 {
        let path = source_dir.join(format!("photo-{index:02}.png"));
        write_file(&path, &synthetic_png(index));
        paths.push(path.to_string_lossy().into_owned());
    }
    let bad = source_dir.join("notes.txt");
    write_file(&bad, b"not a document type Ligpit takes");
    paths.push(bad.to_string_lossy().into_owned());

    let imports = state.import_paths(paths).expect("drop with bad file");
    assert_eq!(imports.len(), 50);
    let imported = imports
        .iter()
        .filter(|item| item.status == intake::ImportStatus::Imported)
        .count();
    let rejected: Vec<_> = imports
        .iter()
        .filter(|item| item.status == intake::ImportStatus::NotAdded)
        .collect();
    assert_eq!(imported, 49);
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].code.as_deref(), Some("unsupportedType"));
    assert!(rejected[0].message.is_some());
    assert!(
        state.wait_until_ocr_idle(Duration::from_secs(60)),
        "OCR should finish for the good files"
    );
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 49);
    assert!(inbox.iter().all(|file| file.ocr_state == OcrState::Done));
    assert_eq!(read_file(&bad), b"not a document type Ligpit takes");
}

#[test]
fn filing_while_ocr_runs_updates_the_filed_row() {
    let temp = temp_dir("ligpit-slice-filing-while-reading");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let gate = Gate::new();
    let engine = Arc::new(MockEngine::gated("LOREM READING 4321", Arc::clone(&gate)));
    let state = AppState::new(&app_data, engine.clone());
    choose_vault(&state, &vault_root);

    let source = temp.path().join("photo.png");
    let bytes = synthetic_png(33);
    write_file(&source, &bytes);
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imports[0].id.expect("id");
    assert!(gate.wait_started(Duration::from_secs(60)));
    assert_eq!(
        state.list_inbox().expect("inbox")[0].ocr_state,
        OcrState::Running
    );

    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-05-01".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Claw Hammer".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("a file still being read can be filed");
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    assert!(!vault_root.join(&filed.from).exists());
    assert_eq!(read_file(&vault_root.join(&filed.file.path)), bytes);

    gate.release(1_000);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let receipts = state.list_shelf("Receipts").expect("shelf");
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].path, filed.file.path);
    assert_eq!(receipts[0].ocr_state, OcrState::Done);
    assert_eq!(receipts[0].ocr_engine.as_deref(), Some("mock"));
    let hits = state.search("LOREM").expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, filed.file.path);
    assert!(state.list_inbox().expect("inbox").is_empty());
}

#[test]
fn two_quick_file_file_calls_file_once() {
    let temp = temp_dir("ligpit-slice-double-file");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = engine("LOREM IPSUM 4711");
    let state = Arc::new(AppState::new(&app_data, engine.clone()));
    choose_vault(&state, &vault_root);
    let source = temp.path().join("photo.png");
    let bytes = synthetic_png(41);
    write_file(&source, &bytes);
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imports[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));

    let barrier = Arc::new(Barrier::new(2));
    let edits = FileEdits {
        shelf: Some("Receipts".to_string()),
        date: Some("2026-06-02".to_string()),
        store: Some("Acme Hardware".to_string()),
        item: Some("Claw Hammer".to_string()),
        ..FileEdits::default()
    };
    let mut handles = Vec::new();
    for _ in 0..2 {
        let state = Arc::clone(&state);
        let barrier = Arc::clone(&barrier);
        let edits = edits.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            state.file_file(id, edits)
        }));
    }
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("thread").expect("file_file result"))
        .collect();
    assert_eq!(results.len(), 2);
    assert_eq!(
        results[0].file.path, results[1].file.path,
        "both quick calls should report the same filed copy"
    );
    assert!(results[0].file.path.starts_with("Receipts/2026/"));
    let filed_dir = vault_root.join("Receipts").join("2026");
    assert_eq!(
        entry_names(&filed_dir).len(),
        1,
        "only one copy should be filed: {:?}",
        entry_names(&filed_dir)
    );
    assert!(entry_names(&vault_root.join("Inbox")).is_empty());
    assert_eq!(state.list_shelf("Receipts").expect("shelf").len(), 1);
}

#[test]
fn id_outside_the_vault_is_refused() {
    let temp = temp_dir("ligpit-slice-outside");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = engine("LOREM IPSUM 4711");
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_root);
    let outside = temp.path().join("outside.png");
    let outer_bytes = synthetic_png(55);
    write_file(&outside, &outer_bytes);
    let outside_sha = fsops::sha256_file(&outside).expect("hash outside file");

    let other_db = Db::open(&app_data).expect("second db handle");
    let relative_id = other_db
        .insert_file_row(&file_row_for("../outside.png", &outside_sha, "done"))
        .expect("insert bad relative row");
    let absolute_path = outside.to_string_lossy().replace('\\', "/");
    let absolute_id = other_db
        .insert_file_row(&file_row_for(&absolute_path, &outside_sha, "done"))
        .expect("insert absolute row");
    drop(other_db);

    for bad_id in [relative_id, absolute_id] {
        assert_eq!(
            state.get_file(bad_id).expect_err("get_file refuses").code,
            "outsideVault"
        );
        assert_eq!(
            state
                .suggest_file(bad_id)
                .expect_err("suggest refuses")
                .code,
            "outsideVault"
        );
        assert_eq!(
            state
                .get_preview_text(bad_id)
                .expect_err("preview text refuses")
                .code,
            "outsideVault"
        );
        assert_eq!(
            state
                .get_page_image(bad_id, 0, 64)
                .expect_err("page image refuses")
                .code,
            "outsideVault"
        );
        assert_eq!(
            state
                .file_file(
                    bad_id,
                    FileEdits {
                        shelf: Some("Receipts".to_string()),
                        date: Some("2026-03-14".to_string()),
                        ..FileEdits::default()
                    }
                )
                .expect_err("filing refuses")
                .code,
            "outsideVault"
        );
    }
    assert_eq!(read_file(&outside), outer_bytes);
    assert_eq!(
        state.get_file(9_999_999).expect_err("missing id").code,
        "notFound"
    );

    let link = vault_root.join("Inbox").join("link.png");
    if make_file_symlink(&outside, &link).is_ok() {
        let other_db = Db::open(&app_data).expect("second db handle");
        let link_id = other_db
            .insert_file_row(&file_row_for("Inbox/link.png", &outside_sha, "done"))
            .expect("insert link row");
        drop(other_db);
        assert_eq!(
            state
                .get_page_image(link_id, 0, 64)
                .expect_err("linked file refuses")
                .code,
            "outsideVault"
        );
        assert_eq!(read_file(&outside), outer_bytes);
    }
}

#[test]
fn rebuild_after_interrupted_filing_preserves_file_and_metadata() {
    let temp = temp_dir("ligpit-slice-interrupted");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = engine("LOREM IPSUM 4711");
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_root);
    let source = temp.path().join("photo.png");
    let bytes = synthetic_png(61);
    write_file(&source, &bytes);
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imports[0].id.expect("id");
    let sha = imports[0].sha256.clone().expect("sha");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));

    commands_testing::fail_next_index_update();
    let error = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Claw Hammer".to_string()),
                filename: Some("filed.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("index write is interrupted");
    assert_eq!(error.code, "moveFailed");

    let expected = "Receipts/2026/filed.png";
    assert!(!vault_root.join("Inbox").join("photo.png").exists());
    assert!(vault_root.join(expected).is_file());
    let stored = metadata::read_metadata(&vault_root, &sha)
        .expect("metadata read")
        .expect("metadata survives");
    assert_eq!(stored.last_known_rel_path, expected);
    assert_eq!(stored.store.as_deref(), Some("Acme Hardware"));
    assert_eq!(stored.item.as_deref(), Some("Claw Hammer"));
    assert_eq!(stored.date.as_deref(), Some("2026-03-14"));

    state.rebuild_index().expect("rebuild index");
    let receipts = state.list_shelf("Receipts").expect("shelf");
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].path, expected);
    assert_eq!(receipts[0].store.as_deref(), Some("Acme Hardware"));
    assert_eq!(receipts[0].item.as_deref(), Some("Claw Hammer"));
    assert_eq!(receipts[0].date.as_deref(), Some("2026-03-14"));
    assert_eq!(receipts[0].ocr_state, OcrState::Done);
    let hits = state.search("LOREM").expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, expected);
}

#[test]
fn year_comes_from_the_chosen_date_and_names_are_sanitized() {
    let temp = temp_dir("ligpit-slice-year");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = engine("LOREM IPSUM 4711");
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_root);
    let source = temp.path().join("photo.png");
    let bytes = synthetic_png(63);
    write_file(&source, &bytes);
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imports[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));

    let filed = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2024-02-29".to_string()),
                filename: Some("..\\bad:name?.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file with chosen date");
    assert!(
        filed.file.path.starts_with("Receipts/2024/"),
        "year must come from the chosen date: {}",
        filed.file.path
    );
    assert_eq!(filed.file.year, Some(2024));
    assert_eq!(filed.file.date.as_deref(), Some("2024-02-29"));
    let filename = &filed.file.filename;
    assert!(!filename.contains('/'));
    assert!(!filename.contains('\\'));
    assert!(!filename.contains(':'));
    assert!(!filename.contains('?'));
    assert!(!filename.contains(".."));
    assert!(filename.ends_with(".png"));
    assert!(vault_root.join(&filed.file.path).is_file());
    assert_eq!(
        fsops::sha256_file(&vault_root.join(&filed.file.path)).expect("hash"),
        filed.file.sha256
    );
    assert_eq!(filed.file.sha256, imports[0].sha256.clone().expect("sha"));
    assert_eq!(read_file(&source), bytes);
}

#[test]
fn page_images_work_for_images_rotated_photos_heic_and_pdfs() {
    let temp = temp_dir("ligpit-slice-pages");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = engine("LOREM IPSUM 4711");
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_root);

    let sources = [
        fixture("oriented.jpg"),
        fixture("receipt.heic"),
        fixture("footer.pdf"),
    ];
    let imports = state
        .import_paths(
            sources
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
        )
        .expect("import fixtures");
    assert_eq!(imports.len(), 3);
    assert!(imports
        .iter()
        .all(|item| item.status == intake::ImportStatus::Imported));
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));

    let jpg = &imports[0];
    let heic = &imports[1];
    let pdf = &imports[2];
    let jpg_id = jpg.id.expect("jpg id");
    let heic_id = heic.id.expect("heic id");
    let pdf_id = pdf.id.expect("pdf id");

    let jpg_image = state
        .get_page_image(jpg_id, 0, 50)
        .expect("oriented photo renders");
    assert_eq!(jpg_image.width.max(jpg_image.height), 50);
    let decoded = image::load_from_memory(&jpg_image.bytes).expect("PNG bytes");
    assert_eq!(
        (decoded.width(), decoded.height()),
        (jpg_image.width, jpg_image.height)
    );
    assert!(
        jpg_image.height > jpg_image.width,
        "EXIF orientation should make the photo portrait, got {}x{}",
        jpg_image.width,
        jpg_image.height
    );

    let pdf_image = state
        .get_page_image(pdf_id, 0, 200)
        .expect("PDF page renders");
    let pdf_decoded = image::load_from_memory(&pdf_image.bytes).expect("PDF PNG bytes");
    assert!(pdf_decoded.width().max(pdf_decoded.height()) <= 200);
    assert!(state.get_page_image(pdf_id, 5, 200).is_err());
    assert!(state.get_page_image(pdf_id, 0, 0).is_err());
    let big_pdf = state
        .get_page_image(pdf_id, 0, 1_000_000)
        .expect("large max_px is capped");
    assert!(big_pdf.width.max(big_pdf.height) <= 3500);

    match decode::decode_image(&fixture("receipt.heic")) {
        Ok(_) => {
            let heic_image = state
                .get_page_image(heic_id, 0, 100)
                .expect("HEIC renders when the system can decode it");
            let heic_decoded = image::load_from_memory(&heic_image.bytes).expect("HEIC PNG bytes");
            assert!(heic_decoded.width().max(heic_decoded.height()) <= 100);
        }
        Err(DecodeError::HeicUnavailable) => {
            let error = state
                .get_page_image(heic_id, 0, 100)
                .expect_err("HEIC missing support is a plain error");
            assert_eq!(error.code, "heicUnavailable");
            assert_eq!(
                error.message,
                "Install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store to open this HEIC photo."
            );
        }
        Err(other) => panic!("unexpected HEIC decode error: {other}"),
    }

    let connection = rusqlite::Connection::open(db::index_path(&app_data)).expect("index open");
    connection
        .busy_timeout(Duration::from_secs(60))
        .expect("busy timeout");
    connection
        .execute("UPDATE files SET rotated_deg = 90 WHERE id = ?1", [jpg_id])
        .expect("set rotation");
    drop(connection);
    let rotated = state
        .get_page_image(jpg_id, 0, 100)
        .expect("rotated photo renders");
    assert!(
        rotated.width > rotated.height,
        "90 degree rotation should turn the portrait photo landscape, got {}x{}",
        rotated.width,
        rotated.height
    );
}

#[test]
fn describe_files_answers_a_list_with_a_limit_and_isolates_a_bad_paper() {
    let temp = temp_dir("ligpit-slice-describe-list");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let source_dir = temp.path().join("source");
    let state = AppState::new(&app_data, engine("MADE UP SHOP\nMADE UP ITEM\n12.00"));
    choose_vault(&state, &vault_root);
    let mut paths = Vec::new();
    for index in 0..3u8 {
        let path = source_dir.join(format!("list-{index}.png"));
        write_file(&path, &synthetic_png(index.wrapping_add(240)));
        paths.push(path.to_string_lossy().into_owned());
    }
    let imported = state.import_paths(paths).expect("import list");
    let ids: Vec<i64> = imported.iter().map(|file| file.id.expect("id")).collect();
    // Both answers below must see the same words, so reading ends first.
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let described = state
        .describe_files(&[ids[0], 9_999_999, ids[1], ids[2]])
        .expect("describe list");
    assert_eq!(described.len(), 4);
    assert_eq!(described[0].id, ids[0]);
    assert!(described[0].suggestion.is_some());
    assert!(described[0].error.is_none());
    assert_eq!(described[1].id, 9_999_999);
    assert!(described[1].suggestion.is_none());
    assert_eq!(
        described[1].error.as_ref().map(|error| error.code.as_str()),
        Some("notFound")
    );
    assert_eq!(described[2].id, ids[1]);
    assert!(described[2].suggestion.is_some());
    assert_eq!(described[3].id, ids[2]);
    assert!(described[3].suggestion.is_some());
    assert_eq!(
        state.suggest_file(ids[0]).expect("single suggestion"),
        described[0].suggestion.clone().expect("first suggestion")
    );

    let empty = state.describe_files(&[]).expect("empty list");
    assert!(empty.is_empty());
    let too_many = vec![ids[0]; 101];
    let error = state
        .describe_files(&too_many)
        .expect_err("more than the limit is refused");
    assert_eq!(error.code, "tooMany");
    let at_limit = state
        .describe_files(&vec![ids[0]; 100])
        .expect("100 allowed");
    assert_eq!(at_limit.len(), 100);
}

#[test]
fn copied_files_are_in_inbox_and_reading_while_the_rest_are_still_copying() {
    let temp = temp_dir("ligpit-slice-import-early");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let source_dir = temp.path().join("source");
    let gate = Gate::new();
    let state = Arc::new(AppState::new(
        &app_data,
        Arc::new(MockEngine::gated("MADE UP EARLY 77", Arc::clone(&gate))),
    ));
    choose_vault(&state, &vault_root);

    let mut paths = Vec::new();
    for index in 0..4u8 {
        let path = source_dir.join(format!("slow-{index}.png"));
        write_file(&path, &synthetic_png(index.wrapping_add(220)));
        paths.push(path.to_string_lossy().into_owned());
    }
    let pause = commands_testing::pause_import_after("slow-", 2);
    let worker_state = Arc::clone(&state);
    let worker = std::thread::spawn(move || worker_state.import_paths(paths));
    assert!(
        pause.wait_started(Duration::from_secs(60)),
        "copying should pause after two files"
    );
    assert!(
        wait_until(Duration::from_secs(60), || {
            state.list_inbox().expect("inbox").len() == 2
        }),
        "the first two copied files should already be listed"
    );
    let early = state.list_inbox().expect("inbox");
    assert_eq!(early.len(), 2);
    for file in &early {
        assert!(
            matches!(file.ocr_state, OcrState::Queued | OcrState::Running),
            "a copied file should already be in the reading queue: {file:?}"
        );
    }
    assert!(!worker.is_finished(), "the rest should still be copying");
    pause.release();
    gate.release(1_000);
    let imported = worker
        .join()
        .expect("import thread")
        .expect("import results");
    assert_eq!(imported.len(), 4);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let final_inbox = state.list_inbox().expect("inbox");
    assert_eq!(final_inbox.len(), 4);
    assert!(final_inbox
        .iter()
        .all(|file| file.ocr_state == OcrState::Done));
}

#[test]
fn a_second_drop_waits_its_turn_and_copies_nothing_twice() {
    let temp = temp_dir("ligpit-slice-import-wait");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let source_dir = temp.path().join("source");
    let state = Arc::new(AppState::new(
        &app_data,
        engine("MADE UP SHOP\nMADE UP ITEM\n12.00"),
    ));
    choose_vault(&state, &vault_root);

    let mut first_paths = Vec::new();
    let mut second_paths = Vec::new();
    for index in 0..2u8 {
        let first = source_dir.join(format!("wait-first-{index}.png"));
        write_file(&first, &synthetic_png(index.wrapping_add(231)));
        first_paths.push(first.to_string_lossy().into_owned());
        let second = source_dir.join(format!("wait-second-{index}.png"));
        write_file(&second, &synthetic_png(index.wrapping_add(235)));
        second_paths.push(second.to_string_lossy().into_owned());
    }
    let pause = commands_testing::pause_next_import("wait-first-");
    let first_state = Arc::clone(&state);
    let first_worker = std::thread::spawn(move || first_state.import_paths(first_paths));
    assert!(pause.wait_started(Duration::from_secs(60)));
    let second_state = Arc::clone(&state);
    let second_paths_for_thread = second_paths.clone();
    let second_done = Arc::new(AtomicUsize::new(0));
    let done_flag = Arc::clone(&second_done);
    let second_worker = std::thread::spawn(move || {
        let result = second_state.import_paths(second_paths_for_thread);
        done_flag.store(1, Ordering::SeqCst);
        result
    });
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(
        second_done.load(Ordering::SeqCst),
        0,
        "the second drop should wait for the first"
    );
    assert!(
        state.list_inbox().expect("inbox").is_empty(),
        "nothing should be copied while the first is paused"
    );
    pause.release();
    let first = first_worker
        .join()
        .expect("first thread")
        .expect("first results");
    let second = second_worker
        .join()
        .expect("second thread")
        .expect("second results");
    assert_eq!(first.len(), 2);
    assert_eq!(second.len(), 2);
    assert!(first
        .iter()
        .all(|r| r.status == intake::ImportStatus::Imported));
    assert!(second
        .iter()
        .all(|r| r.status == intake::ImportStatus::Imported));
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 4);

    // Dropping the same files again while the first copy is under way adds no twins.
    let pause = commands_testing::pause_next_import("wait-first-");
    let first_state = Arc::clone(&state);
    let same_first = first_paths_clone(&source_dir);
    let first_worker = std::thread::spawn(move || first_state.import_paths(same_first));
    assert!(pause.wait_started(Duration::from_secs(60)));
    let second_state = Arc::clone(&state);
    let same_second = first_paths_clone(&source_dir);
    let second_worker = std::thread::spawn(move || second_state.import_paths(same_second));
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(
        state.list_inbox().expect("inbox").len(),
        4,
        "while the first is paused no twin has landed"
    );
    pause.release();
    let first = first_worker
        .join()
        .expect("first same thread")
        .expect("first same results");
    let second = second_worker
        .join()
        .expect("second same thread")
        .expect("second same results");
    assert!(first
        .iter()
        .all(|r| r.status == intake::ImportStatus::Duplicate));
    assert!(second
        .iter()
        .all(|r| r.status == intake::ImportStatus::Duplicate));
    assert_eq!(state.list_inbox().expect("inbox").len(), 4);
}

fn first_paths_clone(source_dir: &Path) -> Vec<String> {
    (0..2)
        .map(|index| {
            source_dir
                .join(format!("wait-first-{index}.png"))
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

#[test]
fn import_progress_is_throttled_and_always_ends_with_the_total() {
    let temp = temp_dir("ligpit-slice-import-progress");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let source_dir = temp.path().join("source");
    let events: Arc<Mutex<Vec<(Instant, ligpit_lib::commands::ImportProgressPayload)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let sink_events = Arc::clone(&events);
    let import_sink: ligpit_lib::commands::ImportProgressSink = Arc::new(move |payload| {
        sink_events
            .lock()
            .expect("events lock")
            .push((Instant::now(), payload));
    });
    let state = AppState::new_with_sinks(
        &app_data,
        engine("MADE UP SHOP\nMADE UP ITEM\n12.00"),
        Arc::new(|_| {}),
        import_sink,
    );
    choose_vault(&state, &vault_root);

    let mut paths = Vec::new();
    for index in 0..60u8 {
        let path = source_dir.join(format!("drop-{index:02}.png"));
        write_file(&path, &synthetic_png(index.wrapping_add(150)));
        paths.push(path.to_string_lossy().into_owned());
    }
    let started = Instant::now();
    let imports = state.import_paths(paths).expect("import batch");
    let elapsed = started.elapsed();
    assert_eq!(imports.len(), 60);
    assert_eq!(
        imports
            .iter()
            .filter(|result| result.status == intake::ImportStatus::Imported)
            .count(),
        60
    );

    let captured = events.lock().expect("events lock").clone();
    assert!(!captured.is_empty(), "progress should be sent");
    let last = captured.last().expect("last progress");
    assert_eq!(last.1.done, 60);
    assert_eq!(last.1.total, 60);
    for (_, payload) in &captured {
        assert_eq!(payload.total, 60);
        assert!(payload.done <= 60);
    }
    // Counts only, no names or paths.
    let json = serde_json::to_value(&last.1).expect("payload json");
    let object = json.as_object().expect("payload object");
    assert_eq!(
        object.len(),
        2,
        "payload should hold only done and total: {json}"
    );
    assert!(object.contains_key("done"));
    assert!(object.contains_key("total"));

    let mut previous_done = 0;
    for (_, payload) in &captured {
        assert!(
            payload.done >= previous_done,
            "done should not go backwards"
        );
        previous_done = payload.done;
    }
    // Updates are spaced at least about a tenth of a second apart, including the last one.
    for pair in captured.windows(2) {
        let gap = pair[1].0.duration_since(pair[0].0);
        assert!(
            gap >= Duration::from_millis(80),
            "progress updates came too close together: {gap:?} (elapsed {elapsed:?})"
        );
    }
    let updates = captured.len() as u64;
    assert!(
        updates <= elapsed.as_millis() as u64 / 80 + 2,
        "too many updates for the time taken: {updates} in {elapsed:?}"
    );
}

#[test]
fn ocr_progress_events_are_throttled_and_always_send_the_last_one() {
    let temp = temp_dir("ligpit-slice-progress");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let source_dir = temp.path().join("source");
    let gate = Gate::new();
    let engine = Arc::new(MockEngine::gated("LOREM BATCH 1234", Arc::clone(&gate)));
    let events: Arc<Mutex<Vec<(Instant, OcrProgressPayload)>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_events = Arc::clone(&events);
    let state = AppState::new_with_sink(
        &app_data,
        engine,
        Arc::new(move |payload| {
            sink_events
                .lock()
                .expect("events lock")
                .push((Instant::now(), payload));
        }),
    );
    choose_vault(&state, &vault_root);

    let mut paths = Vec::new();
    for index in 0..50u8 {
        let path = source_dir.join(format!("batch-{index:02}.png"));
        write_file(&path, &synthetic_png(index.wrapping_add(100)));
        paths.push(path.to_string_lossy().into_owned());
    }
    let imports = state.import_paths(paths).expect("import batch");
    assert_eq!(imports.len(), 50);
    assert!(
        gate.wait_started_count(2, Duration::from_secs(60)),
        "two workers should start reading"
    );
    assert!(
        wait_until(Duration::from_secs(60), || !events
            .lock()
            .expect("events lock")
            .is_empty()),
        "the first progress update should be sent"
    );

    gate.release(2);
    assert!(
        wait_until(Duration::from_secs(60), || {
            let events = events.lock().expect("events lock");
            events
                .last()
                .is_some_and(|(_, payload)| payload.completed == 2)
        }),
        "an intermediate update should arrive after two files finish"
    );
    gate.release(1_000);
    assert!(
        wait_until(Duration::from_secs(60), || {
            let events = events.lock().expect("events lock");
            events
                .last()
                .is_some_and(|(_, payload)| payload.total == 50 && payload.completed == 50)
        }),
        "the last payload should be sent after the batch finishes"
    );

    let captured = events.lock().expect("events lock").clone();
    assert!(
        captured.len() >= 2,
        "a large batch should report more than one update: {}",
        captured.len()
    );
    for pair in captured.windows(2) {
        let gap = pair[1].0.saturating_duration_since(pair[0].0);
        assert!(
            gap >= Duration::from_millis(80),
            "events must be limited to about 10 a second, got gap {gap:?}"
        );
    }
    let (_, last) = captured.last().expect("last event");
    assert_eq!(last.total, 50);
    assert_eq!(last.completed, 50);
    assert_eq!(last.running, 0);
    assert_eq!(last.queued, 0);
    assert_eq!(last.waiting, 0);
    assert_eq!(last.failed, 0);
    assert!(last.files.iter().all(|file| file.state == OcrState::Done));
}

#[test]
fn ocr_progress_for_large_batches_is_spaced_further_apart() {
    let temp = temp_dir("ligpit-slice-progress-large");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let gate = Gate::new();
    let engine = Arc::new(MockEngine::gated("LARGE BATCH 7777", Arc::clone(&gate)));
    let events: Arc<Mutex<Vec<(Instant, OcrProgressPayload)>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_events = Arc::clone(&events);
    let state = AppState::new_with_sink(
        &app_data,
        engine,
        Arc::new(move |payload| {
            sink_events
                .lock()
                .expect("events lock")
                .push((Instant::now(), payload));
        }),
    );
    let papers_dir = vault_root.join("Bills").join("2026");
    fs::create_dir_all(&papers_dir).expect("papers dir");
    for index in 0..250u32 {
        fs::write(
            papers_dir.join(format!("p{index:03}.png")),
            synthetic_png((index % 256) as u8),
        )
        .expect("paper file");
    }
    choose_vault(&state, &vault_root);
    assert!(
        gate.wait_started_count(2, Duration::from_secs(60)),
        "two workers should start reading"
    );
    assert!(
        wait_until(Duration::from_secs(60), || !events
            .lock()
            .expect("events lock")
            .is_empty()),
        "the first progress update should be sent"
    );

    gate.release(1);
    assert!(
        wait_until(Duration::from_secs(60), || {
            let events = events.lock().expect("events lock");
            events
                .last()
                .is_some_and(|(_, payload)| payload.completed >= 1)
        }),
        "an update should arrive after one paper finishes"
    );

    let captured = events.lock().expect("events lock").clone();
    assert!(captured.len() >= 2, "captured events: {captured:?}");
    for pair in captured.windows(2) {
        let gap = pair[1].0.saturating_duration_since(pair[0].0);
        assert!(
            gap >= Duration::from_millis(400),
            "a batch over 200 papers should update about twice a second, got gap {gap:?}"
        );
    }
    gate.release(1_000);
}

#[test]
fn first_photo_warmup_runs_once_per_version_in_the_background() {
    let temp = temp_dir("ligpit-slice-warmup");
    let app_data = temp.path().join("app-data");
    let gate = Gate::new();
    let engine = Arc::new(MockEngine::gated("", Arc::clone(&gate)));
    let dyn_engine: Arc<dyn OcrEngine + Send + Sync> = engine.clone();

    let (sender, receiver) = std::sync::mpsc::channel();
    let thread_data = app_data.clone();
    let thread_engine = dyn_engine.clone();
    let handle = std::thread::spawn(move || {
        let launched = intake::start_first_photo_warmup(&thread_data, thread_engine, "9.9.9");
        let _ = sender.send(launched);
    });
    let launched = receiver
        .recv_timeout(Duration::from_secs(60))
        .expect("warm-up must return without waiting for the reading");
    assert!(launched);
    handle.join().expect("warm-up caller thread");
    assert!(
        gate.wait_started(Duration::from_secs(60)),
        "warm-up should start a background reading"
    );
    gate.release(1);
    assert!(wait_until(Duration::from_secs(60), || {
        fs::read_to_string(app_data.join(intake::WARMUP_MARKER_FILE))
            .map(|text| text.trim() == "9.9.9")
            .unwrap_or(false)
    }));
    assert_eq!(engine.calls(), 1);
    assert_eq!(
        entry_names(&app_data),
        vec![intake::WARMUP_MARKER_FILE],
        "warm-up only writes its marker in app data and never touches a Vault"
    );

    let again = intake::start_first_photo_warmup(&app_data, dyn_engine.clone(), "9.9.9");
    assert!(!again, "same app version must not read again");
    assert_eq!(engine.calls(), 1);

    let next_version = intake::start_first_photo_warmup(&app_data, dyn_engine, "9.9.10");
    assert!(next_version);
    gate.release(1);
    assert!(wait_until(Duration::from_secs(60), || {
        engine.calls() == 2
            && fs::read_to_string(app_data.join(intake::WARMUP_MARKER_FILE))
                .map(|text| text.trim() == "9.9.10")
                .unwrap_or(false)
    }));
}

#[test]
fn startup_sees_new_files_and_rebuilds_missing_or_bad_index() {
    let temp = temp_dir("ligpit-slice-startup");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = engine("LOREM IPSUM 4711");
    let state = AppState::new(&app_data, engine.clone());
    choose_vault(&state, &vault_root);
    let first = temp.path().join("first.png");
    write_file(&first, &synthetic_png(71));
    state
        .import_paths(vec![first.to_string_lossy().into_owned()])
        .expect("import first");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    drop(state);

    let extra = vault_root.join("Inbox").join("extra.png");
    write_file(&extra, &synthetic_png(72));

    let reconciled = AppState::new(&app_data, engine.clone());
    assert_eq!(
        reconciled.list_inbox().expect("inbox").len(),
        2,
        "a new file added while closed is indexed on the next start"
    );
    drop(reconciled);

    let index = db::index_path(&app_data);
    fs::remove_file(&index).expect("index file should be removable after session close");
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", index.display()));
        if fs::symlink_metadata(&sidecar).is_ok() {
            fs::remove_file(&sidecar).expect("index sidecar should be removable after close");
        }
    }
    let rebuilt = AppState::new(&app_data, engine.clone());
    assert_eq!(rebuilt.list_inbox().expect("inbox").len(), 2);
    drop(rebuilt);

    write_file(&index, b"not a sqlite index");
    let corrupt = AppState::new(&app_data, engine);
    assert_eq!(corrupt.vault_status().state, VaultState::Ready);
    assert_eq!(
        corrupt.list_inbox().expect("inbox").len(),
        2,
        "an unusable index is set aside and rebuilt"
    );
}

#[test]
fn unavailable_heic_row_stays_queued_as_waiting_and_says_what_is_missing() {
    let temp = temp_dir("ligpit-slice-heic-waiting");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = Arc::new(MockEngine::unavailable("unused"));
    let progress: Arc<Mutex<Vec<OcrProgressPayload>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_progress = Arc::clone(&progress);
    let state = AppState::new_with_sink(
        &app_data,
        engine,
        Arc::new(move |payload| {
            sink_progress.lock().expect("progress lock").push(payload);
        }),
    );
    choose_vault(&state, &vault_root);
    let source = temp.path().join("photo.heic");
    write_file(&source, &read_file(&fixture("receipt.heic")));

    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("HEIC still imports");
    assert_eq!(imports[0].status, intake::ImportStatus::Imported);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].ocr_state, OcrState::Waiting);
    assert!(
        inbox[0]
            .ocr_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("HEIC")),
        "detail should say what is missing: {:?}",
        inbox[0].ocr_detail
    );
    let row = state.get_file(inbox[0].id).expect("get file");
    assert_eq!(row.ocr_state, OcrState::Waiting);
    let persisted = Db::open(&app_data).expect("db").files().expect("rows");
    assert_eq!(persisted[0].ocr_state, "queued");
    assert!(
        wait_until(Duration::from_secs(60), || {
            progress
                .lock()
                .expect("progress lock")
                .last()
                .is_some_and(|payload| {
                    payload
                        .files
                        .iter()
                        .any(|file| file.state == OcrState::Waiting)
                })
        }),
        "the waiting update should be emitted before a later batch"
    );

    let second = temp.path().join("another.png");
    write_file(&second, &synthetic_png(73));
    state
        .import_paths(vec![second.to_string_lossy().into_owned()])
        .expect("second import");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let inbox = state.list_inbox().expect("inbox after second drop");
    let heic_row = inbox
        .iter()
        .find(|file| file.filename == "photo.heic")
        .expect("HEIC row still listed");
    assert_eq!(heic_row.ocr_state, OcrState::Waiting);
    assert!(
        heic_row
            .ocr_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("HEIC")),
        "missing detail should survive a later batch: {:?}",
        heic_row.ocr_detail
    );
}

#[test]
fn search_over_ten_thousand_rows_reports_timing() {
    let temp = temp_dir("ligpit-slice-search-perf");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = engine("unused");
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_root);

    let db_handle = Db::open(&app_data).expect("second db handle");
    let mut rows = Vec::with_capacity(10_000);
    for index in 0..10_000u32 {
        let name = if index % 50 == 0 {
            format!("Inbox/needle-{index:05}.png")
        } else {
            format!("Inbox/paper-{index:05}.png")
        };
        let sha = format!("{index:064x}");
        rows.push(file_row_for(&name, &sha, "done"));
    }
    db_handle.insert_file_rows(&rows).expect("bulk insert");
    drop(db_handle);

    let started = Instant::now();
    let hits = state.search("needle").expect("search 10000 rows");
    let elapsed = started.elapsed();
    eprintln!("search over 10000 rows took {elapsed:?}");
    assert!(!hits.is_empty());
    assert!(hits.len() <= 30);
    assert!(hits.iter().all(|hit| hit.filename.contains("needle")));
    assert!(hits.len() <= 30);
}

#[test]
fn broken_settings_can_choose_vault_and_keep_file_aside() {
    let temp = temp_dir("ligpit-slice-broken-settings");
    let app_data = temp.path().join("app-data");
    fs::create_dir_all(&app_data).expect("app data dir");
    let broken = b"{broken settings";
    write_file(&settings::settings_path(&app_data), broken);
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine("LOREM IPSUM 4711"));
    assert_eq!(state.vault_status().state, VaultState::Error);

    let choice = state
        .vault_choose(&vault_root)
        .expect("choosing a Vault must work with broken settings");
    assert_eq!(PathBuf::from(choice.vault), vault_root);
    assert_eq!(state.vault_status().state, VaultState::Ready);
    let keys = entry_names(&app_data);
    let backup = keys
        .iter()
        .find(|name| name.as_str() != "settings.json" && !name.starts_with("index.sqlite3"))
        .expect("broken settings should be kept under a new name");
    assert_eq!(read_file(&app_data.join(backup)), broken);
    let fresh = settings::read_settings(&app_data).expect("fresh settings read");
    assert_eq!(fresh.vault_path.as_deref(), Some(vault_root.as_path()));
}

#[test]
fn broken_settings_set_mute_keeps_file_aside() {
    let temp = temp_dir("ligpit-slice-broken-mute");
    let app_data = temp.path().join("app-data");
    fs::create_dir_all(&app_data).expect("app data dir");
    let broken = b"{broken settings";
    write_file(&settings::settings_path(&app_data), broken);
    let state = AppState::new(&app_data, engine("LOREM IPSUM 4711"));
    assert_eq!(state.vault_status().state, VaultState::Error);

    let view = state
        .set_mute(true)
        .expect("setting mute must not dead-end on broken settings");
    assert!(view.mute);
    let keys = entry_names(&app_data);
    let backup = keys
        .iter()
        .find(|name| name.as_str() != "settings.json" && !name.starts_with("index.sqlite3"))
        .expect("broken settings should be kept under a new name");
    assert_eq!(read_file(&app_data.join(backup)), broken);
    let fresh = settings::read_settings(&app_data).expect("fresh settings read");
    assert!(fresh.mute);
    assert!(fresh.vault_path.is_none());
}

#[test]
fn broken_settings_are_left_alone_by_the_text_size() {
    let temp = temp_dir("ligpit-slice-broken-size");
    let app_data = temp.path().join("app-data");
    fs::create_dir_all(&app_data).expect("app data dir");
    let broken = b"{broken settings";
    write_file(&settings::settings_path(&app_data), broken);
    let state = AppState::new(&app_data, engine("LOREM IPSUM 4711"));

    let error = state.set_text_size(150).expect_err("nothing to save into");
    assert_eq!(error.code, "settingsWriteFailed");
    assert_eq!(read_file(&settings::settings_path(&app_data)), broken);
    let status = state.vault_status();
    assert_eq!(status.state, VaultState::Error);
    assert_eq!(status.code.as_deref(), Some("settingsUnreadable"));
}

#[test]
fn parallel_duplicate_drops_copy_once() {
    let temp = temp_dir("ligpit-slice-parallel-dupes");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = Arc::new(AppState::new(&app_data, engine("LOREM IPSUM 4711")));
    choose_vault(&state, &vault_root);
    let source = temp.path().join("same.png");
    let bytes = synthetic_png(44);
    write_file(&source, &bytes);

    let mut handles = Vec::new();
    for _ in 0..6 {
        let state = Arc::clone(&state);
        let source = source.clone();
        handles.push(std::thread::spawn(move || {
            state
                .import_paths(vec![source.to_string_lossy().into_owned()])
                .expect("import")
        }));
    }
    let mut imported = 0;
    let mut duplicates = 0;
    for handle in handles {
        let result = handle.join().expect("join").remove(0);
        match result.status {
            intake::ImportStatus::Imported => imported += 1,
            intake::ImportStatus::Duplicate => duplicates += 1,
            other => panic!("unexpected status: {other:?}"),
        }
    }
    assert_eq!(imported, 1);
    assert_eq!(duplicates, 5);
    assert_eq!(entry_names(&vault_root.join("Inbox")), vec!["same.png"]);
    assert_eq!(state.list_inbox().expect("inbox").len(), 1);
    assert_eq!(read_file(&source), bytes);

    let twice = state
        .import_paths(vec![
            source.to_string_lossy().into_owned(),
            source.to_string_lossy().into_owned(),
        ])
        .expect("same path twice in one drop");
    assert_eq!(twice[0].status, intake::ImportStatus::Duplicate);
    assert_eq!(twice[1].status, intake::ImportStatus::Duplicate);
    assert_eq!(entry_names(&vault_root.join("Inbox")), vec!["same.png"]);
}

#[test]
fn start_reconciles_finder_changes_and_keeps_renamed_id() {
    let temp = temp_dir("ligpit-slice-finder");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let source_dir = temp.path().join("source");
    let engine = engine("FINDER TOKEN 1234");
    let state = AppState::new(&app_data, engine.clone());
    choose_vault(&state, &vault_root);

    let filed_source = source_dir.join("filed.png");
    let filed_bytes = synthetic_png(51);
    write_file(&filed_source, &filed_bytes);
    let gone_source = source_dir.join("gone.png");
    write_file(&gone_source, &synthetic_png(52));
    let edit_source = source_dir.join("edit.png");
    write_file(&edit_source, &synthetic_png(53));
    let cloud_source = source_dir.join("cloud.png");
    write_file(&cloud_source, &synthetic_png(54));
    let imports = state
        .import_paths(vec![
            filed_source.to_string_lossy().into_owned(),
            gone_source.to_string_lossy().into_owned(),
            edit_source.to_string_lossy().into_owned(),
            cloud_source.to_string_lossy().into_owned(),
        ])
        .expect("import");
    let filed_id = imports[0].id.expect("filed id");
    let filed_sha = imports[0].sha256.clone().expect("sha");
    let gone_id = imports[1].id.expect("gone id");
    let edit_id = imports[2].id.expect("edit id");
    let edit_sha = imports[2].sha256.clone().expect("edit sha");
    let cloud_id = imports[3].id.expect("cloud id");
    let cloud_sha = imports[3].sha256.clone().expect("cloud sha");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));

    let filed = state
        .file_file(
            filed_id,
            FileEdits {
                shelf: Some("Bills".to_string()),
                date: Some("2026-01-02".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Electricity".to_string()),
                filename: Some("filed.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file filed paper");
    let old_filed_path = filed.file.path.clone();
    assert_eq!(old_filed_path, "Bills/2026/filed.png");
    drop(state);

    let bills_dir = vault_root.join("Bills").join("2026");
    let renamed_rel = "Bills/2026/renamed in finder.png";
    fs::rename(
        vault_root.join(&old_filed_path),
        vault_root.join(renamed_rel),
    )
    .expect("rename filed paper");
    assert!(entry_names(&bills_dir)
        .iter()
        .any(|name| name == "renamed in finder.png"));
    let gone_path = vault_root.join("Inbox").join("gone.png");
    fs::remove_file(&gone_path).expect("delete gone file");
    let edit_path = vault_root.join("Inbox").join("edit.png");
    let mut edited = synthetic_png(53);
    edited.extend_from_slice(b"changed while closed");
    write_file(&edit_path, &edited);
    let new_from_finder = vault_root.join("Inbox").join("new from finder.png");
    write_file(&new_from_finder, &synthetic_png(55));
    let cloud_path = vault_root.join("Inbox").join("cloud.png");
    #[cfg(debug_assertions)]
    vault::testing::mark_cloud_placeholder_for(&cloud_path);
    #[cfg(debug_assertions)]
    vault::testing::fail_hash_for(&cloud_path, std::io::ErrorKind::PermissionDenied);

    #[cfg(debug_assertions)]
    vault::testing::reset_hash_calls();
    let restarted = AppState::new(&app_data, engine);
    #[cfg(debug_assertions)]
    assert_eq!(
        vault::testing::hash_calls(),
        3,
        "only the renamed, edited and new files should be hashed"
    );
    #[cfg(debug_assertions)]
    vault::testing::clear();
    assert_eq!(restarted.vault_status().state, VaultState::Ready);
    assert!(
        restarted.wait_until_ocr_idle(Duration::from_secs(60)),
        "reconciled new and changed files should be read"
    );

    let bills = restarted.list_shelf("Bills").expect("bills shelf");
    assert_eq!(
        bills.len(),
        1,
        "renamed paper should replace old path: {bills:?}"
    );
    assert_eq!(bills[0].path, renamed_rel);
    assert_eq!(bills[0].id, filed_id, "renamed file keeps its id");
    assert_eq!(bills[0].sha256, filed_sha);
    assert_eq!(
        fsops::sha256_file(&vault_root.join(renamed_rel)).expect("hash"),
        filed_sha
    );
    let renamed_image = restarted
        .get_page_image(filed_id, 0, 64)
        .expect("old id still opens renamed file");
    assert!(renamed_image.width.max(renamed_image.height) <= 64);
    assert_eq!(
        restarted.search("FINDER").expect("search").len(),
        4,
        "renamed, edited, new and cloud rows should all be found"
    );

    assert_eq!(
        restarted
            .get_file(gone_id)
            .expect_err("deleted row removed")
            .code,
        "notFound"
    );
    let inbox = restarted.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 3, "inbox after reconcile: {inbox:?}");
    assert!(inbox.iter().all(|file| file.path != "Inbox/gone.png"));
    let edited_row = inbox
        .iter()
        .find(|file| file.filename == "edit.png")
        .expect("edited row");
    assert_eq!(edited_row.id, edit_id);
    assert_ne!(edited_row.sha256, edit_sha);
    assert_eq!(edited_row.ocr_state, OcrState::Done);
    let new_row = inbox
        .iter()
        .find(|file| file.filename == "new from finder.png")
        .expect("new file indexed");
    assert_eq!(new_row.ocr_state, OcrState::Done);
    let cloud_row = inbox
        .iter()
        .find(|file| file.filename == "cloud.png")
        .expect("cloud row stays indexed");
    assert_eq!(cloud_row.id, cloud_id);
    assert_eq!(cloud_row.sha256, cloud_sha);
}

#[test]
fn failed_vault_switch_keeps_open_vault_and_reading() {
    let temp = temp_dir("ligpit-slice-failed-switch");
    let app_data = temp.path().join("app-data");
    let vault_a = temp.path().join("A");
    let vault_b = temp.path().join("B");
    let gate = Gate::new();
    let engine = Arc::new(MockEngine::gated("SWITCH TOKEN 5555", Arc::clone(&gate)));
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_a);
    let source = temp.path().join("p.png");
    write_file(&source, &synthetic_png(61));
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import to A");
    assert_eq!(imports[0].status, intake::ImportStatus::Imported);
    assert!(gate.wait_started(Duration::from_secs(60)));
    commands_testing::fail_next_settings_write();
    let error = state
        .vault_choose(&vault_b)
        .expect_err("settings failure must fail the switch");
    assert_eq!(error.code, "settingsWriteFailed");
    let status = state.vault_status();
    assert_eq!(status.state, VaultState::Ready);
    assert_eq!(
        status.vault.as_deref(),
        Some(vault_a.to_string_lossy().as_ref())
    );
    assert_eq!(state.list_inbox().expect("A inbox still listed").len(), 1);

    gate.release(1_000);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let inbox = state.list_inbox().expect("A inbox");
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].ocr_state, OcrState::Done);
    assert_eq!(state.search("SWITCH").expect("A search").len(), 1);
    assert_eq!(
        settings::read_settings(&app_data)
            .expect("settings")
            .vault_path
            .as_deref(),
        Some(vault_a.as_path())
    );
}

#[test]
fn successful_vault_switch_closes_old_session_before_new_index() {
    struct SwitchEngine {
        calls: AtomicUsize,
        gate: Arc<Gate>,
    }
    impl OcrEngine for SwitchEngine {
        fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            let text = if call == 1 {
                self.gate.enter();
                self.gate.wait();
                "A OLD TOKEN 7777"
            } else {
                "B NEW TOKEN 6666"
            };
            Ok(OcrOutput {
                text: text.to_string(),
                lines: vec![OcrLine {
                    text: text.to_string(),
                    bbox: None,
                    confidence: Some(0.9),
                }],
                engine: "mock".to_string(),
                duration_ms: 1,
            })
        }
    }
    let temp = temp_dir("ligpit-slice-successful-switch");
    let app_data = temp.path().join("app-data");
    let vault_a = temp.path().join("A");
    let vault_b = temp.path().join("B");
    let gate = Gate::new();
    let engine: Arc<dyn OcrEngine + Send + Sync> = Arc::new(SwitchEngine {
        calls: AtomicUsize::new(0),
        gate: Arc::clone(&gate),
    });
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_a);
    let source = temp.path().join("p.png");
    let bytes = synthetic_png(62);
    write_file(&source, &bytes);
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import to A");
    assert_eq!(imports[0].status, intake::ImportStatus::Imported);
    assert!(gate.wait_started(Duration::from_secs(60)));
    let b_source = vault_b.join("Inbox").join("b.png");
    write_file(&b_source, &bytes);

    let choice = state.vault_choose(&vault_b).expect("switch to B");
    assert_eq!(PathBuf::from(&choice.vault), vault_b);
    assert_eq!(state.vault_status().state, VaultState::Ready);
    #[cfg(debug_assertions)]
    assert_eq!(
        db_testing::open_count_for(&db::index_path(&app_data)),
        1,
        "switching must close A's index connection before B starts"
    );
    let b_inbox = state.list_inbox().expect("B inbox");
    assert_eq!(b_inbox.len(), 1);
    assert_eq!(b_inbox[0].filename, "b.png");

    gate.release(1_000);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    assert_eq!(state.search("A OLD TOKEN 7777").expect("search").len(), 0);
    assert_eq!(state.search("B NEW TOKEN 6666").expect("search").len(), 1);
    let b_inbox = state.list_inbox().expect("B inbox");
    assert_eq!(b_inbox.len(), 1);
    assert_eq!(b_inbox[0].ocr_state, OcrState::Done);
}

#[test]
fn dropping_state_while_reading_closes_index_without_waiting() {
    let temp = temp_dir("ligpit-slice-close");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let gate = Gate::new();
    let engine = Arc::new(MockEngine::gated("CLOSE TOKEN 8888", Arc::clone(&gate)));
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_root);
    let source = temp.path().join("p.png");
    write_file(&source, &synthetic_png(63));
    state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    assert!(gate.wait_started(Duration::from_secs(60)));

    let index = db::index_path(&app_data);
    drop(state);
    #[cfg(debug_assertions)]
    assert_eq!(
        db_testing::open_count_for(&index),
        0,
        "closed session must release the index connection"
    );
    fs::remove_file(&index).expect("closed index file must be removable");
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", index.display()));
        if fs::symlink_metadata(&sidecar).is_ok() {
            fs::remove_file(&sidecar).expect("closed index sidecar must be removable");
        }
    }
    gate.release(1_000);
}

#[cfg(debug_assertions)]
#[test]
fn vault_switch_and_drop_do_not_wait_for_helper_timeout() {
    let temp = temp_dir("ligpit-slice-helper-switch");
    let app_data = temp.path().join("app-data");
    let vault_a = temp.path().join("A");
    let vault_b = temp.path().join("B");
    vault::create_vault(&vault_b).expect("vault B");
    let gate = Gate::new();
    let engine = Arc::new(MockEngine::gated("LOREM IPSUM 4711", Arc::clone(&gate)));
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_a);
    let source = temp.path().join("p.png");
    write_file(&source, &synthetic_png(64));
    state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    assert!(gate.wait_started(common::WAIT_TIMEOUT));

    let (sender, receiver) = mpsc::channel();
    let target = vault_b.clone();
    let handle = std::thread::spawn(move || {
        #[cfg(debug_assertions)]
        {
            queue_testing::reset_forbidden_idle_waits();
            queue_testing::forbid_idle_wait(true);
        }
        let choice = state.vault_choose(&target);
        drop(state);
        #[cfg(debug_assertions)]
        let waits = queue_testing::forbidden_idle_waits();
        #[cfg(not(debug_assertions))]
        let waits = 0;
        let _ = sender.send((choice, waits));
    });
    let (choice, waits) = match receiver.recv_timeout(common::WAIT_TIMEOUT) {
        Ok(result) => result,
        Err(error) => {
            gate.release(10);
            let _ = handle.join();
            panic!("switching or dropping the vault waited for the reading to finish: {error:?}");
        }
    };
    assert_eq!(
        waits, 0,
        "switching or dropping the vault waited on the queue"
    );
    assert_eq!(PathBuf::from(&choice.expect("switch to B").vault), vault_b);
    gate.release(10);
    handle.join().expect("switch thread");
}

#[cfg(debug_assertions)]
#[test]
fn filing_and_quitting_do_not_wait_for_cold_helper_timeout() {
    let temp = temp_dir("ligpit-slice-helper-cold");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let gate = Gate::new();
    let engine = Arc::new(MockEngine::gated("LOREM IPSUM 4711", Arc::clone(&gate)));
    let state = AppState::new(&app_data, engine);
    choose_vault(&state, &vault_root);
    let source = temp.path().join("photo.png");
    let bytes = synthetic_png(65);
    write_file(&source, &bytes);
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imports[0].id.expect("id");
    assert!(gate.wait_started(common::WAIT_TIMEOUT));

    let (sender, receiver) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        #[cfg(debug_assertions)]
        {
            queue_testing::reset_forbidden_idle_waits();
            queue_testing::forbid_idle_wait(true);
        }
        let filed = state.file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-05-01".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Claw Hammer".to_string()),
                ..FileEdits::default()
            },
        );
        drop(state);
        #[cfg(debug_assertions)]
        let waits = queue_testing::forbidden_idle_waits();
        #[cfg(not(debug_assertions))]
        let waits = 0;
        let _ = sender.send((filed, waits));
    });
    let (filed, waits) = match receiver.recv_timeout(common::WAIT_TIMEOUT) {
        Ok(result) => result,
        Err(error) => {
            gate.release(10);
            let _ = handle.join();
            panic!("filing or quitting waited for the reading to finish: {error:?}");
        }
    };
    assert_eq!(waits, 0, "filing or quitting waited on the queue");
    let filed = filed.expect("a file being read can still be filed by hand");
    assert!(filed.file.path.starts_with("Receipts/2026/"));
    assert_eq!(read_file(&vault_root.join(&filed.file.path)), bytes);
    gate.release(10);
    handle.join().expect("filing thread");
}

#[test]
fn start_with_bad_index_reports_error_not_missing_vault() {
    let temp = temp_dir("ligpit-slice-bad-index");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = engine("LOREM IPSUM 4711");
    let state = AppState::new(&app_data, engine.clone());
    choose_vault(&state, &vault_root);
    drop(state);
    let index = db::index_path(&app_data);
    let _ = fs::remove_file(&index);
    fs::create_dir(&index).expect("replace index with a directory");
    assert!(vault_root.is_dir());

    let restarted = AppState::new(&app_data, engine);
    let status = restarted.vault_status();
    assert_eq!(status.state, VaultState::Error);
    assert_eq!(status.code.as_deref(), Some("indexFailed"));
    assert!(
        !status
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("isn't available"),
        "must not claim the existing folder is gone: {status:?}"
    );
    assert!(vault_root.is_dir());
}

#[test]
fn import_insert_failure_reports_the_copy_on_disk() {
    let temp = temp_dir("ligpit-slice-import-index-fail");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine("LOREM IPSUM 4711"));
    choose_vault(&state, &vault_root);
    let source = temp.path().join("p.png");
    let bytes = synthetic_png(64);
    write_file(&source, &bytes);
    commands_testing::fail_next_import_index_insert();
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import returns per-path result");
    let result = &imports[0];
    assert_eq!(
        result.status,
        intake::ImportStatus::Imported,
        "the copy exists in Inbox, so the result must say it was copied: {result:?}"
    );
    let path = result.path.as_deref().expect("copied path reported");
    assert_eq!(read_file(&vault_root.join(path)), bytes);
    assert!(result.id.is_none(), "no index id when the insert failed");
    assert_eq!(entry_names(&vault_root.join("Inbox")), vec!["p.png"]);
}

#[test]
fn preview_text_detail_matches_stored_state() {
    let temp = temp_dir("ligpit-slice-preview-detail");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine("PREVIEW TOKEN 4444"));
    choose_vault(&state, &vault_root);
    let source = temp.path().join("p.png");
    write_file(&source, &synthetic_png(65));
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imports[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let connection = rusqlite::Connection::open(db::index_path(&app_data)).expect("index");
    connection
        .busy_timeout(Duration::from_secs(60))
        .expect("busy timeout");
    connection
        .execute(
            "UPDATE files SET ocr_state = 'needs_password' WHERE id = ?1",
            [id],
        )
        .expect("mismatch row state");
    drop(connection);
    let preview = state.get_preview_text(id).expect("preview");
    assert_eq!(preview.state, OcrState::Done);
    assert!(
        preview.detail.is_none(),
        "detail must belong to the stored state, got {:?}",
        preview.detail
    );
    assert!(preview.text.contains("PREVIEW TOKEN"));
}

#[test]
fn ocr_progress_payload_stays_small_for_4000_queued_files() {
    let temp = temp_dir("ligpit-slice-progress-4000");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let gate = Gate::new();
    let engine = Arc::new(MockEngine::gated("BATCH TOKEN 9000", Arc::clone(&gate)));
    let sizes: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_sizes = Arc::clone(&sizes);
    let state = AppState::new_with_sink(
        &app_data,
        engine,
        Arc::new(move |payload| {
            let bytes = serde_json::to_vec(&payload).expect("payload json").len();
            sink_sizes.lock().expect("sizes lock").push(bytes);
        }),
    );
    let papers_dir = vault_root.join("Bills").join("2026");
    fs::create_dir_all(&papers_dir).expect("papers dir");
    for index in 0..4000u32 {
        let path = papers_dir.join(format!("p{index:04}.png"));
        fs::write(&path, synthetic_png((index % 256) as u8)).expect("paper file");
    }
    choose_vault(&state, &vault_root);
    let extra = temp.path().join("extra.png");
    let mut extra_bytes = synthetic_png(201);
    extra_bytes.extend_from_slice(b"unique");
    write_file(&extra, &extra_bytes);
    state
        .import_paths(vec![extra.to_string_lossy().into_owned()])
        .expect("extra import triggers an event");
    assert!(wait_until(Duration::from_secs(60), || sizes
        .lock()
        .expect("sizes lock")
        .len()
        >= 2));
    let sizes = sizes.lock().expect("sizes lock").clone();
    eprintln!("progress payload sizes with 4000 queued files: {sizes:?}");
    assert!(
        sizes.iter().all(|size| *size < 50_000),
        "progress payload should carry totals and changed files only: {sizes:?}"
    );
    drop(state);
    gate.release(10);
}

#[test]
fn list_shelf_4000_queued_files_reports_timing() {
    let temp = temp_dir("ligpit-slice-list-4000");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let gate = Gate::new();
    let engine = Arc::new(MockEngine::gated("BATCH TOKEN 9001", Arc::clone(&gate)));
    let state = AppState::new(&app_data, engine);
    let papers_dir = vault_root.join("Bills").join("2026");
    fs::create_dir_all(&papers_dir).expect("papers dir");
    for index in 0..4000u32 {
        let path = papers_dir.join(format!("p{index:04}.png"));
        fs::write(&path, synthetic_png((index % 256) as u8)).expect("paper file");
    }
    choose_vault(&state, &vault_root);
    #[cfg(debug_assertions)]
    vault::testing::reset_hash_calls();
    let rows = state.list_shelf("Bills").expect("list shelf");
    assert_eq!(rows.len(), 4000);
    #[cfg(debug_assertions)]
    assert_eq!(
        vault::testing::hash_calls(),
        0,
        "listing a drawer must not read or hash its files"
    );
    drop(state);
    gate.release(10);
}

#[test]
fn the_heic_message_names_both_windows_extensions() {
    let message = DecodeError::HeicUnavailable.to_string();
    assert!(message.contains("HEIF Image Extensions"));
    assert!(message.contains("HEVC Video Extensions"));
}

#[test]
fn heic_unavailable_message_names_windows_addon() {
    let text = DecodeError::HeicUnavailable.to_string();
    assert!(
        text.contains("HEIF Image Extensions") && text.contains("Microsoft Store"),
        "HEIC error should name the missing Windows add-on: {text}"
    );
    let temp = temp_dir("ligpit-slice-heic-message");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(MockEngine::unavailable("unused")));
    choose_vault(&state, &vault_root);
    let source = temp.path().join("photo.heic");
    write_file(&source, &read_file(&fixture("receipt.heic")));
    state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import HEIC");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let inbox = state.list_inbox().expect("inbox");
    let detail = inbox[0].ocr_detail.as_deref().unwrap_or_default();
    assert!(
        detail.contains("HEIF Image Extensions") && detail.contains("Microsoft Store"),
        "waiting row should name the missing add-on: {detail}"
    );
}

#[test]
fn page_image_draws_small_pdf_sharp_to_requested_size() {
    let temp = temp_dir("ligpit-slice-small-pdf");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine("SMALL PDF 9182"));
    choose_vault(&state, &vault_root);
    write_file(&vault_root.join("Inbox").join("small.pdf"), &square_pdf(50));
    state.rebuild_index().expect("rebuild");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let id = state.list_inbox().expect("inbox")[0].id;
    let image = state.get_page_image(id, 0, 240).expect("small PDF page");
    assert_eq!((image.width, image.height), (240, 240));
}

#[test]
fn page_count_reads_pdf_pages_without_rendering() {
    let temp = temp_dir("ligpit-slice-page-count");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine("LOREM IPSUM 4711"));
    choose_vault(&state, &vault_root);
    let pdf_src = temp.path().join("two.pdf");
    write_file(&pdf_src, &two_page_pdf());
    let img_src = temp.path().join("one.png");
    write_file(&img_src, &synthetic_png(91));
    let locked_src = temp.path().join("locked.pdf");
    write_file(&locked_src, &read_file(&fixture("locked.pdf")));
    let imports = state
        .import_paths(vec![
            pdf_src.to_string_lossy().into_owned(),
            img_src.to_string_lossy().into_owned(),
            locked_src.to_string_lossy().into_owned(),
        ])
        .expect("import");
    assert_eq!(
        state
            .get_page_count(imports[0].id.expect("pdf id"))
            .expect("pdf page count"),
        2
    );
    assert_eq!(
        state
            .get_page_count(imports[1].id.expect("image id"))
            .expect("image page count"),
        1
    );
    let locked = state
        .get_page_count(imports[2].id.expect("locked id"))
        .expect_err("locked PDF has no page count");
    assert_eq!(locked.code, "needsPassword");
    assert_eq!(
        state
            .get_page_count(9_999_999)
            .expect_err("missing id")
            .code,
        "notFound"
    );
}

#[test]
fn start_with_4000_unchanged_files_reports_timing() {
    let temp = temp_dir("ligpit-slice-start-4000");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let first_gate = Gate::new();
    let first_engine = Arc::new(MockEngine::gated(
        "BATCH TOKEN 9100",
        Arc::clone(&first_gate),
    ));
    let first_state = AppState::new(&app_data, first_engine);
    let papers_dir = vault_root.join("Bills").join("2026");
    fs::create_dir_all(&papers_dir).expect("papers dir");
    for index in 0..4000u32 {
        let path = papers_dir.join(format!("p{index:04}.png"));
        fs::write(&path, synthetic_png((index % 256) as u8)).expect("paper file");
    }
    choose_vault(&first_state, &vault_root);
    drop(first_state);
    first_gate.release(10);

    let one_path = vault_root.join("Bills").join("2026").join("p0001.png");
    #[cfg(debug_assertions)]
    {
        vault::testing::reset_hash_calls();
        vault::testing::fail_hash_for(&one_path, std::io::ErrorKind::PermissionDenied);
    }
    let second_gate = Gate::new();
    let second_engine = Arc::new(MockEngine::gated(
        "BATCH TOKEN 9101",
        Arc::clone(&second_gate),
    ));
    let started = Instant::now();
    let state = AppState::new(&app_data, second_engine);
    let elapsed = started.elapsed();
    eprintln!("start with 4000 unchanged files took {elapsed:?}");
    #[cfg(debug_assertions)]
    assert_eq!(
        vault::testing::hash_calls(),
        0,
        "unchanged files must not be hashed or opened"
    );
    assert_eq!(state.vault_status().state, VaultState::Ready);
    let index = db::index_path(&app_data);
    assert_eq!(
        Db::open(&app_data)
            .expect("db")
            .files()
            .expect("rows")
            .len(),
        4000
    );
    assert_eq!(db_testing::open_count_for(&index), 1);
    #[cfg(debug_assertions)]
    vault::testing::clear();
    drop(state);
    second_gate.release(10);
    fs::remove_file(&index).expect("closed index removable");
}

#[test]
fn parallel_vault_choices_leave_one_consistent_vault() {
    let temp = temp_dir("ligpit-slice-parallel-choose");
    for round in 0..10u32 {
        let app_data = temp.path().join(format!("app-{round}"));
        let state = Arc::new(AppState::new(&app_data, engine("LOREM IPSUM 4711")));
        let vault_a = temp.path().join(format!("A-{round}"));
        let vault_b = temp.path().join(format!("B-{round}"));
        let a_name = format!("A-{round}");
        let b_name = format!("B-{round}");
        write_file(
            &vault_a.join("Inbox").join(format!("{a_name}-0.png")),
            &synthetic_png(1),
        );
        write_file(
            &vault_a.join("Inbox").join(format!("{a_name}-1.png")),
            &synthetic_png(2),
        );
        write_file(
            &vault_b.join("Inbox").join(format!("{b_name}-0.png")),
            &synthetic_png(3),
        );
        write_file(
            &vault_b.join("Inbox").join(format!("{b_name}-1.png")),
            &synthetic_png(4),
        );
        write_file(
            &vault_b.join("Inbox").join(format!("{b_name}-2.png")),
            &synthetic_png(5),
        );
        let barrier = Arc::new(Barrier::new(2));
        let mut handles = Vec::new();
        for vault in [vault_a.clone(), vault_b.clone()] {
            let state = Arc::clone(&state);
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                state.vault_choose(vault).map(|choice| choice.vault)
            }));
        }
        let results: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().expect("join"))
            .collect();
        for result in &results {
            result.as_ref().expect("both choices should succeed");
        }
        let status = state.vault_status();
        assert_eq!(status.state, VaultState::Ready);
        let status_vault = status.vault.expect("status vault");
        let settings_vault = state
            .get_settings()
            .expect("settings")
            .vault_path
            .expect("settings vault");
        assert_eq!(status_vault, settings_vault, "round {round}");
        let chosen = Path::new(&status_vault)
            .file_name()
            .expect("vault name")
            .to_string_lossy()
            .into_owned();
        let inbox = state.list_inbox().expect("inbox");
        assert!(!inbox.is_empty(), "round {round}");
        assert!(
            inbox.iter().all(|file| file.filename.starts_with(&chosen)),
            "round {round}: status vault {chosen} but inbox {:?}",
            inbox
                .iter()
                .map(|file| file.filename.clone())
                .collect::<Vec<_>>()
        );
        drop(state);
    }
}

#[test]
fn parallel_choose_use_existing_mute_and_rebuild_do_not_interleave() {
    let temp = temp_dir("ligpit-slice-parallel-mutations");
    for round in 0..4u32 {
        let app_data = temp.path().join(format!("app-{round}"));
        let state = Arc::new(AppState::new(&app_data, engine("LOREM IPSUM 4711")));
        let vault_a = temp.path().join(format!("A-{round}"));
        let vault_b = temp.path().join(format!("B-{round}"));
        let a_name = format!("A-{round}");
        let b_name = format!("B-{round}");
        write_file(
            &vault_a.join("Inbox").join(format!("{a_name}-0.png")),
            &synthetic_png(11),
        );
        write_file(
            &vault_b.join("Inbox").join(format!("{b_name}-0.png")),
            &synthetic_png(12),
        );
        write_file(
            &vault_b.join("Inbox").join(format!("{b_name}-1.png")),
            &synthetic_png(13),
        );
        state.vault_choose(&vault_a).expect("choose A");
        let barrier = Arc::new(Barrier::new(4));
        let handle_choose = {
            let state = Arc::clone(&state);
            let barrier = Arc::clone(&barrier);
            let vault = vault_a.clone();
            std::thread::spawn(move || {
                barrier.wait();
                state
                    .vault_choose(vault)
                    .map(|c| c.vault)
                    .map_err(|e| e.code)
            })
        };
        let handle_existing = {
            let state = Arc::clone(&state);
            let barrier = Arc::clone(&barrier);
            let vault = vault_b.clone();
            std::thread::spawn(move || {
                barrier.wait();
                state
                    .vault_use_existing(vault)
                    .map(|c| c.vault)
                    .map_err(|e| e.code)
            })
        };
        let handle_mute = {
            let state = Arc::clone(&state);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                state
                    .set_mute(true)
                    .map(|view| view.mute)
                    .map_err(|e| e.code)
            })
        };
        let handle_rebuild = {
            let state = Arc::clone(&state);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                state
                    .rebuild_index()
                    .map(|report| report.files_indexed)
                    .map_err(|e| e.code)
            })
        };
        handle_choose
            .join()
            .expect("choose join")
            .expect("choose ok");
        handle_existing
            .join()
            .expect("existing join")
            .expect("existing ok");
        assert!(handle_mute.join().expect("mute join").expect("mute ok"));
        handle_rebuild
            .join()
            .expect("rebuild join")
            .expect("rebuild ok");
        let status = state.vault_status();
        assert_eq!(status.state, VaultState::Ready);
        let status_vault = status.vault.expect("status vault");
        let settings = state.get_settings().expect("settings");
        assert_eq!(settings.vault_path.as_deref(), Some(status_vault.as_str()));
        assert!(settings.mute);
        let chosen = Path::new(&status_vault)
            .file_name()
            .expect("vault name")
            .to_string_lossy()
            .into_owned();
        let inbox = state.list_inbox().expect("inbox");
        assert!(!inbox.is_empty());
        assert!(inbox.iter().all(|file| file.filename.starts_with(&chosen)));
        assert!(!state.search("png").expect("search").is_empty());
        drop(state);
    }
}

#[test]
fn switch_during_page_image_releases_old_index() {
    let temp = temp_dir("ligpit-slice-switch-photo");
    let app_data = temp.path().join("app-data");
    let vault_a = temp.path().join("A");
    let vault_b = temp.path().join("B");
    let state = Arc::new(AppState::new(&app_data, engine("PHOTO TOKEN 1234")));
    choose_vault(&state, &vault_a);
    let source = temp.path().join("pause-photo.png");
    write_file(&source, &synthetic_png(31));
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imports[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));

    let pause = commands_testing::pause_next_page_image("pause-photo.png");
    let worker_state = Arc::clone(&state);
    let worker = std::thread::spawn(move || worker_state.get_page_image(id, 0, 64));
    assert!(pause.wait_started(Duration::from_secs(60)));
    let choice = state.vault_choose(&vault_b).expect("switch to B");
    assert_eq!(PathBuf::from(choice.vault), vault_b);
    #[cfg(debug_assertions)]
    assert_eq!(
        db_testing::open_count_for(&db::index_path(&app_data)),
        1,
        "the running photo call must not keep the old index open"
    );
    for name in entry_names(&app_data) {
        assert!(
            !name.starts_with("index.sqlite3.stage-")
                && !name.starts_with("index.sqlite3.previous-"),
            "old index files must be gone while the call is still running: {name}"
        );
    }
    pause.release();
    match worker.join().expect("photo thread") {
        Ok(image) => assert!(image.width.max(image.height) <= 64),
        Err(error) => assert_eq!(error.code, "vaultChanged"),
    }
    assert_eq!(state.vault_status().state, VaultState::Ready);
    assert!(state.list_inbox().expect("B inbox").is_empty());
}

#[test]
fn import_started_before_switch_reports_each_file_honestly() {
    let temp = temp_dir("ligpit-slice-switch-import");
    let app_data = temp.path().join("app-data");
    let vault_a = temp.path().join("A");
    let vault_b = temp.path().join("B");
    let state = Arc::new(AppState::new(&app_data, engine("LOREM IPSUM 4711")));
    choose_vault(&state, &vault_a);
    let mut paths = Vec::new();
    for index in 0..5u8 {
        let path = temp.path().join(format!("pause-import-{index}.png"));
        write_file(&path, &synthetic_png(index + 70));
        paths.push(path.to_string_lossy().into_owned());
    }
    let pause = commands_testing::pause_next_import("pause-import-");
    let worker_state = Arc::clone(&state);
    let worker = std::thread::spawn(move || worker_state.import_paths(paths));
    assert!(pause.wait_started(Duration::from_secs(60)));
    let choice = state.vault_choose(&vault_b).expect("switch to B");
    assert_eq!(PathBuf::from(choice.vault), vault_b);
    pause.release();
    let results = worker
        .join()
        .expect("import thread")
        .expect("import result");
    assert_eq!(results.len(), 5);
    for result in &results {
        assert_eq!(result.status, intake::ImportStatus::NotAdded, "{result:?}");
        assert_eq!(result.code.as_deref(), Some("vaultChanged"), "{result:?}");
        assert!(
            result
                .message
                .as_deref()
                .is_some_and(|message| message.contains("Vault changed")),
            "late call should get a plain vault changed error: {result:?}"
        );
        assert!(result.path.is_none());
    }
    assert!(entry_names(&vault_a.join("Inbox")).is_empty());
    assert!(state.list_inbox().expect("B inbox").is_empty());
}

#[test]
fn failed_live_index_move_keeps_existing_index() {
    let temp = temp_dir("ligpit-slice-failed-move");
    let app_data = temp.path().join("app-data");
    let vault_a = temp.path().join("A");
    let vault_b = temp.path().join("B");
    let state = AppState::new(&app_data, engine("LOREM IPSUM 4711"));
    choose_vault(&state, &vault_a);
    let source = temp.path().join("p.png");
    write_file(&source, &synthetic_png(32));
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imports[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let connection = rusqlite::Connection::open(db::index_path(&app_data)).expect("index");
    connection
        .busy_timeout(Duration::from_secs(60))
        .expect("busy timeout");
    connection
        .execute("UPDATE files SET rotated_deg = 90 WHERE id = ?1", [id])
        .expect("set rotation");
    drop(connection);
    commands_testing::fail_next_live_index_move();
    let error = state
        .vault_choose(&vault_b)
        .expect_err("failed index replace must fail the switch");
    assert_eq!(error.code, "indexFailed");
    let status = state.vault_status();
    assert_eq!(status.state, VaultState::Ready);
    assert_eq!(
        status.vault.as_deref(),
        Some(vault_a.to_string_lossy().as_ref())
    );
    assert_eq!(
        state
            .get_settings()
            .expect("settings")
            .vault_path
            .as_deref(),
        Some(vault_a.to_string_lossy().as_ref())
    );
    let inbox = state.list_inbox().expect("A inbox");
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].id, id);
    assert_eq!(
        inbox[0].rotated_deg, 90,
        "the old live index must be kept, not recreated"
    );
    assert_eq!(state.search("LOREM").expect("search").len(), 1);
    assert_eq!(db_testing::open_count_for(&db::index_path(&app_data)), 1);
    assert!(db::index_path(&app_data).is_file());
}

#[test]
fn reconcile_updates_metadata_and_ocr_changed_elsewhere() {
    let temp = temp_dir("ligpit-slice-other-computer");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine("OLD TOKEN 1111"));
    choose_vault(&state, &vault_root);
    let source = temp.path().join("m.png");
    write_file(&source, &synthetic_png(33));
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imports[0].id.expect("id");
    let sha = imports[0].sha256.clone().expect("sha");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Bills".to_string()),
                date: Some("2026-01-02".to_string()),
                store: Some("Acme".to_string()),
                filename: Some("m.png".to_string()),
                due_date: Some("2026-02-01".to_string()),
                reminder_note: Some("Old note".to_string()),
                ..FileEdits::default()
            },
        )
        .expect("file");
    drop(state);

    let metadata_path = metadata::metadata_path(&vault_root, &sha);
    let mut json: serde_json::Value =
        serde_json::from_slice(&read_file(&metadata_path)).expect("metadata json");
    json["store"] = "Changed Elsewhere".into();
    json["due_date"] = "2026-03-04".into();
    json["state"] = "pending".into();
    json["reminder_note"] = "Elsewhere note".into();
    write_file(
        &metadata_path,
        &serde_json::to_vec_pretty(&json).expect("json bytes"),
    );
    write_file(
        &metadata::ocr_path(&vault_root, &sha),
        b"engine: other
state: done

OTHER COMPUTER TOKEN 2222
",
    );

    #[cfg(debug_assertions)]
    vault::testing::reset_hash_calls();
    let restarted = AppState::new(&app_data, engine("unused"));
    #[cfg(debug_assertions)]
    assert_eq!(
        vault::testing::hash_calls(),
        0,
        "metadata and OCR changes must not open the unchanged file"
    );
    let file = restarted.get_file(id).expect("get file");
    assert_eq!(file.store.as_deref(), Some("Changed Elsewhere"));
    assert_eq!(file.due_date.as_deref(), Some("2026-03-04"));
    assert_eq!(file.state.as_deref(), Some("pending"));
    assert_eq!(file.reminder_note.as_deref(), Some("Elsewhere note"));
    assert_eq!(file.ocr_engine.as_deref(), Some("other"));
    assert_eq!(restarted.search("OTHER").expect("new text").len(), 1);
    assert!(restarted.search("OLD").expect("old text").is_empty());
    let db_handle = Db::open(&app_data).expect("db");
    let reminders = db_handle.reminders().expect("reminders");
    assert!(reminders.iter().any(|row| {
        row.sha256 == sha
            && row.due_date == "2026-03-04"
            && row.state == "pending"
            && row.note.as_deref() == Some("Elsewhere note")
    }));
}

#[test]
fn restart_after_interrupted_filing_fixes_index() {
    let temp = temp_dir("ligpit-slice-restart-filing");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let engine = engine("RESTART TOKEN 3333");
    let state = AppState::new(&app_data, engine.clone());
    choose_vault(&state, &vault_root);
    let source = temp.path().join("photo.png");
    write_file(&source, &synthetic_png(34));
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imports[0].id.expect("id");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    commands_testing::fail_next_index_update();
    let error = state
        .file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Claw Hammer".to_string()),
                filename: Some("filed.png".to_string()),
                ..FileEdits::default()
            },
        )
        .expect_err("index update fails");
    assert_eq!(error.code, "moveFailed");
    drop(state);

    let restarted = AppState::new(&app_data, engine);
    assert!(restarted.wait_until_ocr_idle(Duration::from_secs(60)));
    let receipts = restarted.list_shelf("Receipts").expect("shelf");
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].path, "Receipts/2026/filed.png");
    assert_eq!(receipts[0].id, id);
    assert_eq!(receipts[0].store.as_deref(), Some("Acme Hardware"));
    assert_eq!(receipts[0].item.as_deref(), Some("Claw Hammer"));
    assert_eq!(receipts[0].date.as_deref(), Some("2026-03-14"));
    assert_eq!(receipts[0].ocr_state, OcrState::Done);
    assert!(restarted.list_inbox().expect("inbox").is_empty());
    assert_eq!(restarted.search("RESTART").expect("search").len(), 1);
}

#[test]
fn unsupported_file_type_is_listed_and_not_read() {
    let temp = temp_dir("ligpit-slice-unsupported");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    write_file(
        &vault_root.join("Bills").join("2026").join("notes.txt"),
        b"plain text notes",
    );
    let engine = engine("SHOULD NOT RUN 1234");
    let state = AppState::new(&app_data, engine.clone());
    choose_vault(&state, &vault_root);
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    let bills = state.list_shelf("Bills").expect("bills");
    assert_eq!(bills.len(), 1);
    let row = &bills[0];
    assert_eq!(row.filename, "notes.txt");
    assert_eq!(
        row.ocr_detail.as_deref(),
        Some("Ligpit can't read this type of file.")
    );
    let value = serde_json::to_value(row).expect("row json");
    assert_eq!(value["ocrState"], "unsupported");
    assert_eq!(engine.calls(), 0, "unsupported type must not be read");
    let hits = state.search("notes").expect("search name");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].filename, "notes.txt");
    let db_handle = Db::open(&app_data).expect("db");
    let rows = db_handle.files().expect("rows");
    assert_eq!(rows[0].ocr_state, "unsupported");
}

#[test]
fn startup_removes_only_stale_switch_indexes() {
    let temp = temp_dir("ligpit-slice-stale-indexes");
    let app_data = temp.path().join("app-data");
    fs::create_dir_all(&app_data).expect("app data");
    let stale = [
        "index.sqlite3.stage-0123456789abcdef",
        "index.sqlite3.stage-0123456789abcdef-wal",
        "index.sqlite3.stage-0123456789abcdef-shm",
        "index.sqlite3.previous-fedcba9876543210",
        "index.sqlite3.previous-fedcba9876543210-wal",
        "index.sqlite3.previous-fedcba9876543210-shm",
    ];
    for name in stale {
        write_file(&app_data.join(name), b"private document text");
    }
    let keep = [
        ("index.sqlite3", b"live index bytes".as_slice()),
        (
            "index.sqlite3.corrupt-deadbeef",
            b"old corrupt index".as_slice(),
        ),
        ("notes.txt", b"unrelated notes".as_slice()),
        (
            "settings.json",
            b"{}
"
            .as_slice(),
        ),
    ];
    for (name, bytes) in keep {
        write_file(&app_data.join(name), bytes);
    }
    let state = AppState::new(&app_data, engine("LOREM IPSUM 4711"));
    assert_eq!(state.vault_status().state, VaultState::NoVault);
    for name in stale {
        assert!(
            fs::symlink_metadata(app_data.join(name)).is_err(),
            "stale switch file {name} should be removed"
        );
    }
    for (name, bytes) in keep {
        assert_eq!(
            read_file(&app_data.join(name)),
            bytes,
            "unrelated app-data file {name} must be kept"
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn real_vision_reads_an_imported_synthetic_receipt() {
    use ligpit_lib::ocr::vision::VisionEngine;
    if !VisionEngine::is_supported() {
        eprintln!("skipping: Apple Vision is not available on this machine");
        return;
    }
    let temp = temp_dir("ligpit-slice-real-vision");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let vision: Arc<dyn OcrEngine + Send + Sync> = Arc::new(VisionEngine::with_test_helper(
        env!("CARGO_BIN_EXE_ligpit"),
        None,
        Duration::from_secs(300),
        Duration::from_secs(45),
    ));
    let state = AppState::new(&app_data, vision);
    choose_vault(&state, &vault_root);
    let source = temp.path().join("receipt.png");
    write_file(&source, &read_file(&fixture("receipt.png")));

    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import receipt");
    assert_eq!(imports[0].status, intake::ImportStatus::Imported);
    assert!(
        state.wait_until_ocr_idle(Duration::from_secs(60)),
        "real Vision reading should finish"
    );
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].ocr_state, OcrState::Done);
    assert_eq!(inbox[0].ocr_engine.as_deref(), Some("vision"));
    let hits = state.search("coffee").expect("search coffee");
    assert_eq!(hits.len(), 1);
    let totals = state.search("total").expect("search total");
    assert_eq!(totals.len(), 1);
}

#[cfg(debug_assertions)]
#[test]
fn undo_record_from_old_vault_never_acts_on_new_vault() {
    let temp = temp_dir("ligpit-slice-switch-filing-undo");
    let app_data = temp.path().join("app-data");
    let vault_a = temp.path().join("A");
    let vault_b = temp.path().join("B");
    let state = Arc::new(AppState::new(&app_data, engine("LOREM IPSUM 4711")));
    choose_vault(&state, &vault_a);
    let bytes = synthetic_png(77);
    let source = temp.path().join("pause-filing-photo.png");
    write_file(&source, &bytes);
    let imports = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect("import");
    let id = imports[0].id.expect("id");
    let sha = imports[0].sha256.clone().expect("sha");
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));

    write_file(&vault_b.join("Receipts/2026/filed.png"), &bytes);
    let pause = commands_testing::pause_next_filing("pause-filing-photo.png");
    let worker_state = Arc::clone(&state);
    let worker = std::thread::spawn(move || {
        worker_state.file_file(
            id,
            FileEdits {
                shelf: Some("Receipts".to_string()),
                date: Some("2026-03-14".to_string()),
                store: Some("Acme Hardware".to_string()),
                item: Some("Claw Hammer".to_string()),
                filename: Some("filed.png".to_string()),
                ..FileEdits::default()
            },
        )
    });
    assert!(pause.wait_started(Duration::from_secs(60)));
    state
        .vault_choose(&vault_b)
        .expect("switch to B while filing");
    pause.release();
    let _ = worker.join().expect("filing thread");

    let b_row = state
        .list_shelf("Receipts")
        .expect("B receipts")
        .into_iter()
        .find(|row| row.sha256 == sha)
        .expect("B has its own paper with the same bytes");
    assert_eq!(
        b_row.id, id,
        "both Vaults number their first paper the same"
    );
    let error = state
        .undo_filing(id)
        .expect_err("an undo entry from A must not act on B's paper");
    assert_eq!(error.code, "undoUnavailable");
    assert_eq!(
        read_file(&vault_b.join("Receipts/2026/filed.png")),
        bytes,
        "B's paper stays where it is"
    );
    assert!(
        !vault_b.join("Inbox/pause-filing-photo.png").exists(),
        "B's paper must not be moved into B's Inbox"
    );
}

#[test]
fn import_after_the_vault_folder_was_renamed_creates_nothing() {
    let temp = temp_dir("ligpit-slice-renamed-vault");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine("RENAMED 1111"));
    choose_vault(&state, &vault_root);
    std::fs::rename(&vault_root, temp.path().join("Vault 2026")).expect("rename folder");
    let source = temp.path().join("lamp.png");
    write_file(&source, &synthetic_png(77));

    let error = state
        .import_paths(vec![source.to_string_lossy().into_owned()])
        .expect_err("a missing folder is not remade");
    assert_eq!(error.code, "vaultMissing");
    assert!(!vault_root.exists());
}

#[test]
fn import_mid_drop_after_the_vault_folder_was_renamed_creates_nothing() {
    let temp = temp_dir("ligpit-slice-renamed-mid-drop");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let renamed_root = temp.path().join("Vault 2026");
    let source_dir = temp.path().join("source");
    let state = Arc::new(AppState::new(&app_data, engine("RENAMED DROP 2222")));
    choose_vault(&state, &vault_root);

    let mut paths = Vec::new();
    for index in 0..3u8 {
        let path = source_dir.join(format!("drop-{index}.png"));
        write_file(&path, &synthetic_png(index.wrapping_add(240)));
        paths.push(path.to_string_lossy().into_owned());
    }
    let pause = commands_testing::pause_import_after("drop-", 1);
    let worker_state = Arc::clone(&state);
    let worker = std::thread::spawn(move || worker_state.import_paths(paths));
    assert!(pause.wait_started(Duration::from_secs(60)));
    assert!(wait_until(Duration::from_secs(60), || {
        state.list_inbox().expect("inbox").len() == 1
    }));
    // Windows refuses to rename a folder while a file in it is open, and the
    // first paper is read in the background; a virus scan may hold it as well.
    assert!(state.wait_until_ocr_idle(Duration::from_secs(60)));
    assert!(
        wait_until(Duration::from_secs(60), || {
            std::fs::rename(&vault_root, &renamed_root).is_ok()
        }),
        "rename folder"
    );
    pause.release();
    let imported = worker
        .join()
        .expect("import thread")
        .expect("import returns its per-file answers");
    assert_eq!(imported.len(), 3);
    assert_eq!(imported[0].status, intake::ImportStatus::Imported);
    assert!(imported[1..]
        .iter()
        .all(|result| result.status != intake::ImportStatus::Imported));
    assert!(
        !vault_root.exists(),
        "the old main folder is not made again"
    );
    assert_eq!(entry_names(&renamed_root.join("Inbox")), vec!["drop-0.png"]);
    assert_eq!(
        read_file(&renamed_root.join("Inbox").join("drop-0.png")),
        synthetic_png(240)
    );
    let inbox = state.list_inbox().expect("inbox");
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].path, "Inbox/drop-0.png");
}

#[test]
fn set_mute_keeps_the_chosen_vault_path_when_settings_break_mid_run() {
    let temp = temp_dir("ligpit-slice-broken-mute-running");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine("LOREM IPSUM 4711"));
    choose_vault(&state, &root);
    assert_eq!(state.vault_status().state, VaultState::Ready);
    write_file(&settings::settings_path(&app_data), b"{broken settings");

    let view = state.set_mute(true).expect("set mute repairs broken settings");
    assert!(view.mute);
    let fresh = settings::read_settings(&app_data).expect("fresh settings read");
    assert_eq!(
        fresh.vault_path.as_deref(),
        Some(root.as_path()),
        "repairing settings mid-run must not forget the open Vault"
    );
    let reopened = AppState::new(&app_data, engine("LOREM IPSUM 4711"));
    assert_eq!(reopened.vault_status().state, VaultState::Ready);
}

#[test]
fn failed_switch_with_broken_settings_keeps_the_open_vault_working() {
    let temp = temp_dir("ligpit-slice-failed-switch-broken-settings");
    let app_data = temp.path().join("app-data");
    let vault_a = temp.path().join("A");
    let vault_b = temp.path().join("B");
    let state = AppState::new(&app_data, engine("LOREM IPSUM 4711"));
    choose_vault(&state, &vault_a);
    write_file(
        &vault_a.join("Inbox").join("kept.png"),
        &synthetic_png(45),
    );
    state.rebuild_index().expect("index A");
    assert_eq!(state.list_inbox().expect("A inbox").len(), 1);
    write_file(&settings::settings_path(&app_data), b"{broken settings");
    commands_testing::fail_next_live_index_move();
    let error = state
        .vault_choose(&vault_b)
        .expect_err("switch should fail moving the live index");
    assert_eq!(error.code, "indexFailed");
    let status = state.vault_status();
    assert_eq!(status.state, VaultState::Ready, "{status:?}");
    assert_eq!(PathBuf::from(status.vault.expect("vault")), vault_a);
    assert_eq!(state.list_inbox().expect("still A inbox").len(), 1);
    let fresh = settings::read_settings(&app_data).expect("fresh settings readable");
    assert_eq!(
        fresh.vault_path.as_deref(),
        Some(vault_a.as_path()),
        "the previous vault path must be restored after a failed switch"
    );
}
