//! Phone Snap and PDF saving sharing one Vault. All data is invented in test code.

mod common;

use common::pdf_clean_fixtures_more::build_text_pages;
use common::pdf_clean_fonts::build_shared_truetype_removed_encodings_fixture;
use common::{entry_names, read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::commands::pdftools::{NewPdfFile, NewPdfPage};
use ligpit_lib::commands::{AppState, CommandError};
use ligpit_lib::intake::{ImportStatus, ImportedFile};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::snap::addresses::AddressFinder;
use ligpit_lib::snap::{PhotoImporter, SnapError, UploadedSnap};
use ligpit_lib::trash::{Trash, TrashError};
use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;

static SNAP_PDF_LOCK: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SNAP_PDF_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct QuietEngine;

impl OcrEngine for QuietEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: String::new(),
            lines: Vec::new(),
            engine: "snap-pdf-test".to_string(),
            duration_ms: 0,
        })
    }
}

struct StateImporter {
    state: std::sync::Weak<AppState>,
    seen: Mutex<Vec<ImportedFile>>,
}

impl PhotoImporter for StateImporter {
    fn import(&self, source: &Path) -> Result<UploadedSnap, SnapError> {
        let state = self.state.upgrade().ok_or(SnapError::ImportFailed)?;
        let mut results = state
            .import_paths(vec![source.to_path_buf()])
            .map_err(|_| SnapError::ImportFailed)?;
        let result = results.pop().ok_or(SnapError::ImportFailed)?;
        let uploaded = if result.status == ImportStatus::NotAdded {
            Err(SnapError::ImportFailed)
        } else {
            let filename = result
                .path
                .as_deref()
                .and_then(|path| Path::new(path).file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| result.source_name.clone());
            Ok(UploadedSnap {
                filename,
                bytes: result.bytes.unwrap_or(0),
                reply: Vec::new(),
            })
        };
        self.seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(result);
        uploaded
    }
}

struct TrashHold {
    reached: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

struct FakeTrash {
    root: PathBuf,
    hold: Mutex<Option<TrashHold>>,
}

impl FakeTrash {
    fn new(root: PathBuf) -> Arc<Self> {
        fs::create_dir_all(&root).expect("fake Trash folder");
        Arc::new(Self {
            root,
            hold: Mutex::new(None),
        })
    }

    fn hold_next(&self) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (reached_tx, reached_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *self
            .hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(TrashHold {
            reached: reached_tx,
            release: release_rx,
        });
        (reached_rx, release_tx)
    }
}

impl Trash for FakeTrash {
    fn can_trash(&self, _path: &Path) -> bool {
        true
    }

    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
        if let Some(hold) = self
            .hold
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            let _ = hold.reached.send(());
            let _ = hold.release.recv();
        }
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or(TrashError::Unavailable)?;
        let candidate = self.root.join(name);
        fs::rename(path, &candidate).map_err(|_| TrashError::Failed)?;
        Ok(Some(candidate))
    }
}

fn state_with_trash(temp: &tempfile::TempDir) -> (Arc<AppState>, PathBuf, Arc<FakeTrash>) {
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let trash = FakeTrash::new(temp.path().join("fake-trash"));
    let state = Arc::new(AppState::new_with_trash(
        &app_data,
        Arc::new(QuietEngine),
        trash.clone(),
    ));
    state.vault_choose(&vault_root).expect("choose vault");
    (state, vault_root, trash)
}

fn write_pdfs(vault: &Path, files: &[(&str, Vec<u8>)]) {
    for (rel, bytes) in files {
        write_file(&vault.join(rel), bytes);
    }
}

fn rebuild_and_wait(state: &AppState) {
    state.rebuild_index().expect("rebuild index");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
}

fn code_of<T: std::fmt::Debug>(result: Result<T, CommandError>) -> String {
    match result {
        Ok(value) => panic!("expected a refusal, got {value:?}"),
        Err(error) => error.code,
    }
}

fn id_named(state: &AppState, name: &str) -> String {
    state
        .list_pdfs()
        .expect("list PDFs")
        .into_iter()
        .find(|paper| paper.name == name)
        .unwrap_or_else(|| panic!("no listed PDF named {name}"))
        .id
}

fn open_id(state: &AppState, id: &str) -> Vec<bool> {
    state
        .open_pdf(id, None)
        .expect("open PDF")
        .pages
        .into_iter()
        .map(|page| page.damaged)
        .collect()
}

fn page(paper: &str, index: usize, turn: u16) -> NewPdfPage {
    NewPdfPage {
        paper: paper.to_string(),
        index,
        turn,
    }
}

fn file(name: &str, folder: &str, pages: Vec<NewPdfPage>) -> NewPdfFile {
    NewPdfFile {
        name: name.to_string(),
        folder: folder.to_string(),
        pages,
    }
}

fn leftovers(vault: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![vault.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if name.starts_with(".ligpit-tmp-") || name.contains(".ligpit-partial-") {
                found.push(name);
            }
        }
    }
    found
}

fn journal_names(vault: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(vault.join(".ligpit"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with("save-") && name.ends_with(".json"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn temp_pdf_contents(vault: &Path) -> Vec<Vec<u8>> {
    let mut contents: Vec<Vec<u8>> = fs::read_dir(vault.join(".ligpit"))
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".ligpit-tmp-")
                })
                .map(|entry| read_file(&entry.path()))
                .collect()
        })
        .unwrap_or_default();
    contents.sort();
    contents
}

fn jpeg_fake(width: u16, height: u16, payload: usize) -> Vec<u8> {
    let mut out = vec![0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 0x08];
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01]);
    out.extend_from_slice(b"invented-photo-");
    while out.len() < payload.max(32) {
        out.push(0x5a);
    }
    out.extend_from_slice(&[0xff, 0xd9]);
    out
}

struct ReleasePauseOnDrop(Arc<ligpit_lib::commands::testing::PauseGate>);

impl Drop for ReleasePauseOnDrop {
    fn drop(&mut self) {
        self.0.release();
    }
}

fn import_snap_photo(
    state: &Arc<AppState>,
    source: &Path,
) -> (Result<UploadedSnap, SnapError>, Vec<ImportedFile>) {
    let importer = Arc::new(StateImporter {
        state: Arc::downgrade(state),
        seen: Mutex::new(Vec::new()),
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let worker_importer = Arc::clone(&importer);
    let worker_source = source.to_path_buf();
    std::thread::spawn(move || {
        let outcome = worker_importer.import(&worker_source);
        let _ = tx.send(outcome);
    });
    let outcome = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("a Phone Snap photo must import while the storage lock is held");
    let seen = importer
        .seen
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    (outcome, seen)
}

fn prepare_font_warning(state: &AppState, vault: &Path, job: &str) -> String {
    let shared = build_shared_truetype_removed_encodings_fixture();
    write_pdfs(vault, &[("Inbox/shared.pdf", shared.source)]);
    rebuild_and_wait(state);
    let shared_id = id_named(state, "shared.pdf");
    assert_eq!(open_id(state, &shared_id).len(), 3);
    let files = vec![file("warned", "Pending/Deep", vec![page(&shared_id, 0, 0)])];
    assert_eq!(code_of(state.save_pdfs(&files, job)), "needsFontWarning");
    assert!(!vault.join("Pending").exists());
    assert_eq!(leftovers(vault).len(), 1);
    assert_eq!(journal_names(vault).len(), 1);
    shared_id
}

struct FakeFinder(Vec<Ipv4Addr>);

impl AddressFinder for FakeFinder {
    fn lan_ipv4(&self) -> Vec<Ipv4Addr> {
        self.0.clone()
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn a_phone_snap_photo_imports_while_a_pdf_save_waits_after_its_first_file() {
    let _serial = serial();
    let temp = temp_dir("ligpit-snap-pdf-save");
    let (state, vault, _trash) = state_with_trash(&temp);
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["ONE", "TWO"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    assert_eq!(open_id(&state, &source_id), vec![false, false]);

    let gate = ligpit_lib::commands::testing::pause_next_pdf_save_after_publish("job-save-photo");
    let _release = ReleasePauseOnDrop(Arc::clone(&gate));
    let files = vec![
        file("first.pdf", "Saved/Deep", vec![page(&source_id, 0, 0)]),
        file("second.pdf", "Saved/Deep", vec![page(&source_id, 1, 0)]),
    ];
    let worker_state = Arc::clone(&state);
    let worker = std::thread::spawn(move || worker_state.save_pdfs(&files, "job-save-photo"));
    assert!(
        gate.wait_started(WAIT_TIMEOUT),
        "save did not pause after its first file"
    );
    assert!(vault.join("Saved/Deep/first.pdf").is_file());
    assert!(!vault.join("Saved/Deep/second.pdf").exists());
    assert_eq!(journal_names(&vault).len(), 1);

    let photo_data = jpeg_fake(30, 20, 300);
    let photo = temp.path().join("phone-photo.jpg");
    fs::write(&photo, &photo_data).expect("write invented photo");
    let (outcome, seen) = import_snap_photo(&state, &photo);
    let uploaded = outcome.expect("a photo imports while the save waits");
    assert_eq!(uploaded.filename, "phone-photo.jpg");
    assert_eq!(uploaded.bytes, photo_data.len() as u64);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].status, ImportStatus::Imported);
    let rel = seen[0].path.clone().expect("imported photo path");
    assert_eq!(rel, "Inbox/phone-photo.jpg");
    assert_eq!(read_file(&vault.join(&rel)), photo_data);
    assert!(
        !vault.join("Saved/Deep/second.pdf").exists(),
        "the save still waits after the photo arrives"
    );
    assert_eq!(
        journal_names(&vault).len(),
        1,
        "the save still waits with its journal"
    );

    gate.release();
    let saved = worker
        .join()
        .expect("save thread finishes")
        .expect("save succeeds");
    assert_eq!(saved, vec!["first.pdf", "second.pdf"]);
    assert_eq!(open_id(&state, &id_named(&state, "first.pdf")), vec![false]);
    assert_eq!(
        open_id(&state, &id_named(&state, "second.pdf")),
        vec![false]
    );
    assert_eq!(read_file(&vault.join(&rel)), photo_data);
    let mut names: Vec<String> = state
        .list_pdfs()
        .expect("list PDFs")
        .into_iter()
        .map(|paper| paper.name)
        .collect();
    names.sort();
    assert_eq!(names, vec!["first.pdf", "second.pdf", "source.pdf"]);
    assert!(state
        .list_inbox()
        .expect("list Inbox")
        .iter()
        .any(|paper| paper.filename == "phone-photo.jpg"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(journal_names(&vault).is_empty());
    assert!(temp_pdf_contents(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn a_phone_snap_photo_imports_while_undo_waits_inside_the_trash() {
    let _serial = serial();
    let temp = temp_dir("ligpit-snap-pdf-undo");
    let (state, vault, trash) = state_with_trash(&temp);
    write_pdfs(&vault, &[("Inbox/source.pdf", build_text_pages(&["KEEP"]))]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    assert_eq!(open_id(&state, &source_id), vec![false]);
    let files = vec![file(
        "undo-target.pdf",
        "Saved",
        vec![page(&source_id, 0, 0)],
    )];
    assert_eq!(
        state
            .save_pdfs(&files, "job-undo-photo")
            .expect("save PDFs"),
        vec!["undo-target.pdf"]
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let saved_path = vault.join("Saved/undo-target.pdf");
    let saved_bytes = read_file(&saved_path);

    let (reached_rx, release_tx) = trash.hold_next();
    let worker_state = Arc::clone(&state);
    let worker = std::thread::spawn(move || worker_state.undo_pdf_save("job-undo-photo"));
    reached_rx
        .recv_timeout(WAIT_TIMEOUT)
        .expect("undo did not reach the fake Trash");
    assert!(
        saved_path.is_file(),
        "undo waits before moving the saved file"
    );
    assert_eq!(entry_names(&trash.root), Vec::<String>::new());

    let photo_data = jpeg_fake(30, 20, 300);
    let photo = temp.path().join("phone-photo.jpg");
    fs::write(&photo, &photo_data).expect("write invented photo");
    let (outcome, seen) = import_snap_photo(&state, &photo);
    let uploaded = outcome.expect("a photo imports while undo waits in the Trash");
    assert_eq!(uploaded.filename, "phone-photo.jpg");
    assert_eq!(uploaded.bytes, photo_data.len() as u64);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].status, ImportStatus::Imported);
    let rel = seen[0].path.clone().expect("imported photo path");
    assert_eq!(rel, "Inbox/phone-photo.jpg");
    assert_eq!(read_file(&vault.join(&rel)), photo_data);
    assert!(saved_path.is_file(), "undo still waits inside the Trash");
    assert_eq!(entry_names(&trash.root), Vec::<String>::new());

    release_tx.send(()).expect("let undo enter the Trash");
    let undone = worker
        .join()
        .expect("undo thread finishes")
        .expect("undo succeeds");
    assert_eq!(undone, vec!["undo-target.pdf"]);
    assert!(!saved_path.exists());
    assert!(!vault.join("Saved").exists());
    assert_eq!(read_file(&trash.root.join("undo-target.pdf")), saved_bytes);
    assert_eq!(read_file(&vault.join(&rel)), photo_data);
    assert!(!state
        .list_pdfs()
        .expect("list PDFs")
        .iter()
        .any(|paper| paper.name == "undo-target.pdf"));
    assert!(state
        .list_inbox()
        .expect("list Inbox")
        .iter()
        .any(|paper| paper.filename == "phone-photo.jpg"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(journal_names(&vault).is_empty());
    assert!(temp_pdf_contents(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn exit_closes_phone_snap_and_clears_a_save_waiting_for_a_font_warning() {
    let _serial = serial();
    let temp = temp_dir("ligpit-snap-pdf-exit");
    let (state, vault, _trash) = state_with_trash(&temp);
    let rt = runtime();
    rt.block_on(async {
        let importer = Arc::new(StateImporter {
            state: Arc::downgrade(&state),
            seen: Mutex::new(Vec::new()),
        });
        let finder = FakeFinder(vec![Ipv4Addr::new(127, 0, 0, 1)]);
        let view = state
            .snap_start_core(&finder, importer, Some(Ipv4Addr::new(127, 0, 0, 1)))
            .await
            .expect("start Phone Snap");
        let addr = SocketAddr::from((Ipv4Addr::new(127, 0, 0, 1), view.port));
        assert!(
            TcpStream::connect(addr).await.is_ok(),
            "Phone Snap listens before exit"
        );
        assert!(state.snap_status().active);

        prepare_font_warning(&state, &vault, "job-font-exit");
        assert!(
            TcpStream::connect(addr).await.is_ok(),
            "Phone Snap still listens before exit"
        );
        assert!(state.snap_status().active);

        state.close_for_exit();
        assert!(!state.snap_status().active, "Phone Snap session is gone");
        let started = Instant::now();
        while TcpStream::connect(addr).await.is_ok() && started.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            TcpStream::connect(addr).await.is_err(),
            "Phone Snap listener is closed after exit"
        );
        assert!(
            temp_pdf_contents(&vault).is_empty(),
            "temporary PDF files cleaned: {:?}",
            temp_pdf_contents(&vault)
        );
        assert!(
            leftovers(&vault).is_empty(),
            "leftovers: {:?}",
            leftovers(&vault)
        );
        assert!(
            journal_names(&vault).is_empty(),
            "save journal cleaned: {:?}",
            journal_names(&vault)
        );
        let snap_temp = temp.path().join("app-data/snap-tmp");
        assert!(
            fs::read_dir(&snap_temp)
                .map(|mut entries| entries.next().is_none())
                .unwrap_or(true),
            "Phone Snap temporary folder is empty"
        );
    });
}
