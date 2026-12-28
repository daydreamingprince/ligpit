//! Saving new PDF files from chosen pages. All files are invented in test code.

mod common;

use common::pdf_clean_fixtures::{add_helvetica, marker_image, page_object, save, stream_text};
use common::pdf_clean_fixtures_more::build_text_pages;
use common::pdf_clean_fixtures_ui::build_shared_embedded_font_fixture;
use common::pdf_clean_fonts::build_shared_truetype_removed_encodings_fixture;
use common::{entry_names, make_dir_link, read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::commands::pdftools::{NewPdfFile, NewPdfPage};
use ligpit_lib::commands::{AppState, CommandError, PdfSaveProgressPayload, PdfSaveProgressSink};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::trash::{Trash, TrashError};
use lopdf::{dictionary, Document, Object, Stream};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

static SAVE_LOCK: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SAVE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct QuietEngine;

impl OcrEngine for QuietEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: String::new(),
            lines: Vec::new(),
            engine: "mock".to_string(),
            duration_ms: 0,
        })
    }
}

struct FakeTrash {
    root: PathBuf,
    available: AtomicBool,
    fail_once: Mutex<Option<(String, TrashError)>>,
}

impl FakeTrash {
    fn new(root: PathBuf) -> Arc<Self> {
        fs::create_dir_all(&root).expect("fake Trash folder");
        Arc::new(Self {
            root,
            available: AtomicBool::new(true),
            fail_once: Mutex::new(None),
        })
    }

    fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::SeqCst);
    }

    fn fail_next(&self, name: &str, error: TrashError) {
        *self
            .fail_once
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((name.to_string(), error));
    }

    fn names(&self) -> Vec<String> {
        entry_names(&self.root)
    }
}

impl Trash for FakeTrash {
    fn can_trash(&self, _path: &Path) -> bool {
        self.available.load(Ordering::SeqCst)
    }

    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
        if !self.available.load(Ordering::SeqCst) {
            return Err(TrashError::Unavailable);
        }
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or(TrashError::Unavailable)?;
        {
            let mut fail = self
                .fail_once
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if fail.as_ref().is_some_and(|(target, _)| target == name) {
                let (_, error) = fail.take().expect("matching failure");
                return Err(error);
            }
        }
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

fn quiet_state_with_trash(temp: &tempfile::TempDir) -> (AppState, PathBuf, Arc<FakeTrash>) {
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let trash = FakeTrash::new(temp.path().join("fake-trash"));
    let state = AppState::new_with_trash(&app_data, Arc::new(QuietEngine), trash.clone());
    state.vault_choose(&vault_root).expect("choose vault");
    (state, vault_root, trash)
}

fn quiet_state(temp: &tempfile::TempDir) -> (AppState, PathBuf) {
    let (state, vault, _trash) = quiet_state_with_trash(temp);
    (state, vault)
}

struct FaultCleanup;

impl Drop for FaultCleanup {
    fn drop(&mut self) {
        ligpit_lib::fsops::testing::clear();
    }
}

struct SaveCancelCleanup {
    markers: Vec<String>,
}

impl SaveCancelCleanup {
    fn new() -> Self {
        Self {
            markers: Vec::new(),
        }
    }

    fn add(&mut self, marker: &str) {
        self.markers.push(marker.to_string());
    }
}

impl Drop for SaveCancelCleanup {
    fn drop(&mut self) {
        for marker in &self.markers {
            ligpit_lib::commands::testing::clear_pdf_save_stages(marker);
        }
        ligpit_lib::commands::testing::clear_fail_next_pdf_save_index_insert();
    }
}

struct ReplaceHookCleanup;

impl Drop for ReplaceHookCleanup {
    fn drop(&mut self) {
        ligpit_lib::metadata::testing::clear_replace_hook();
    }
}

struct PdfSaveRemoveDirHookCleanup;

impl PdfSaveRemoveDirHookCleanup {
    fn new<F>(hook: F) -> Self
    where
        F: Fn(&Path) -> Option<io::Error> + Send + Sync + 'static,
    {
        ligpit_lib::commands::testing::set_pdf_save_remove_dir_hook(hook);
        Self
    }
}

impl Drop for PdfSaveRemoveDirHookCleanup {
    fn drop(&mut self) {
        ligpit_lib::commands::testing::clear_pdf_save_remove_dir_hook();
    }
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

fn page_texts(bytes: &[u8]) -> Vec<String> {
    ligpit_lib::pdf::extract_pages(bytes).expect("saved PDF pages read")
}

fn page_count(bytes: &[u8]) -> usize {
    Document::load_mem(bytes)
        .expect("saved PDF loads")
        .get_pages()
        .len()
}

fn page_rotation(bytes: &[u8], index: usize) -> Option<i64> {
    let doc = Document::load_mem(bytes).expect("saved PDF loads");
    let pages: Vec<_> = doc.get_pages().into_values().collect();
    let page_id = *pages.get(index)?;
    let dict = doc.get_object(page_id).ok()?.as_dict().ok()?;
    dict.get(b"Rotate").ok()?.as_i64().ok()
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

fn warned_font_setup(temp: &tempfile::TempDir, job: &str) -> (AppState, PathBuf, String) {
    let (state, vault) = quiet_state(temp);
    let shared = build_shared_truetype_removed_encodings_fixture();
    write_pdfs(&vault, &[("Inbox/shared.pdf", shared.source)]);
    rebuild_and_wait(&state);
    let shared_id = id_named(&state, "shared.pdf");
    assert_eq!(open_id(&state, &shared_id).len(), 3);
    let files = vec![file("warned", "Pending/Deep", vec![page(&shared_id, 0, 0)])];
    assert_eq!(code_of(state.save_pdfs(&files, job)), "needsFontWarning");
    assert!(!vault.join("Pending").exists());
    assert_eq!(leftovers(&vault).len(), 1);
    assert_eq!(journal_names(&vault).len(), 1);
    (state, vault, shared_id)
}

fn large_image_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let width = 256;
    let height = 256;
    let mut state = 0x1234_5678u32;
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for _ in 0..width * height * 3 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        pixels.push((state >> 24) as u8);
    }
    let image = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => width,
            "Height" => height,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
        },
        pixels,
    ));
    let content = doc.add_object(stream_text(
        "q 20 0 0 20 48 700 cm /Im1 Do Q BT /F1 12 Tf 48 40 Td (INVENTED LARGE COPY) Tj ET",
    ));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "Im1" => image },
    });
    let page = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page)],
            "Count" => 1,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

fn damaged_page_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 18 Tf 72 720 Td (Invented page) Tj ET".to_vec(),
    ));
    let good = |doc: &mut Document| {
        doc.add_object(dictionary! {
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
        })
    };
    let first = good(&mut doc);
    // PDFium counts this slot as a page but cannot load it as a page.
    let second = doc.add_object(Object::Integer(0));
    let third = good(&mut doc);
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => vec![
            Object::Reference(first),
            Object::Reference(second),
            Object::Reference(third),
        ],
        "Count" => 3,
    });
    for page_id in [first, third] {
        doc.get_object_mut(page_id)
            .expect("page object")
            .as_dict_mut()
            .expect("page dict")
            .set("Parent", pages_id);
    }
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("damaged PDF saves");
    bytes
}

fn split_scan_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let picture = doc.add_object(marker_image("SHARED-SPLIT-PICTURE", 20, 20));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "Im0" => picture },
    });
    let content = doc.add_object(stream_text("q 612 0 0 792 0 0 cm /Im0 Do Q"));
    let mut kids = Vec::new();
    for crop in [[0, 0, 306, 792], [306, 0, 612, 792]] {
        let mut page = page_object(
            pages_id,
            Some(Object::Reference(resources)),
            Object::Reference(content),
            None,
        );
        page.set(
            "CropBox",
            crop.iter().map(|&v| Object::Integer(v)).collect::<Vec<_>>(),
        );
        kids.push(Object::Reference(doc.add_object(page)));
    }
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

fn disk_full_error() -> io::Error {
    #[cfg(windows)]
    {
        io::Error::from_raw_os_error(112)
    }
    #[cfg(not(windows))]
    {
        io::Error::from_raw_os_error(28)
    }
}

#[test]
fn save_pdfs_maps_engine_refusals_without_leaving_files() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-refusals");
    let (state, vault) = quiet_state(&temp);
    let split = split_scan_pdf();
    let type3 = build_shared_embedded_font_fixture(true);
    write_pdfs(
        &vault,
        &[
            ("Inbox/split.pdf", split.clone()),
            ("Inbox/type3.pdf", type3.clone()),
        ],
    );
    rebuild_and_wait(&state);
    let split_id = id_named(&state, "split.pdf");
    let type3_id = id_named(&state, "type3.pdf");
    assert_eq!(open_id(&state, &split_id), vec![false, false]);
    assert_eq!(open_id(&state, &type3_id), vec![false, false]);
    let names_before: Vec<String> = state
        .list_pdfs()
        .expect("list PDFs")
        .into_iter()
        .map(|paper| paper.name)
        .collect();

    let check_unchanged = |label: &str| {
        assert!(!vault.join("Refused").exists(), "{label}: folder removed");
        assert!(
            journal_names(&vault).is_empty(),
            "{label}: save journal removed"
        );
        assert!(
            leftovers(&vault).is_empty(),
            "{label}: leftovers {:?}",
            leftovers(&vault)
        );
        assert_eq!(read_file(&vault.join("Inbox/split.pdf")), split);
        assert_eq!(read_file(&vault.join("Inbox/type3.pdf")), type3);
        let names_after: Vec<String> = state
            .list_pdfs()
            .expect("list PDFs")
            .into_iter()
            .map(|paper| paper.name)
            .collect();
        assert_eq!(names_after, names_before, "{label}: index unchanged");
    };

    let hidden = vec![file("hidden", "Refused/Deep", vec![page(&split_id, 0, 0)])];
    let error = state
        .save_pdfs(&hidden, "job-hidden")
        .expect_err("hidden shared content is refused");
    assert_eq!(error.code, "removedContentRemains");
    assert_eq!(
        error.message,
        "Part of a page you left out may still be inside the new file, so Ligpit did not hand it over."
    );
    check_unchanged("hidden");

    let unsafe_font = vec![file("unsafe", "Refused", vec![page(&type3_id, 0, 0)])];
    let error = state
        .save_pdfs(&unsafe_font, "job-type3")
        .expect_err("shared Type 3 font is refused");
    assert_eq!(error.code, "cannotRemoveSafely");
    assert_eq!(
        error.message,
        "Ligpit cannot remove pages from this PDF safely. Nothing was saved. Your PDF has not changed."
    );
    check_unchanged("type3");
}

#[test]
fn save_pdfs_maps_disk_full_and_rolls_back_all_files() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-disk-full");
    let (state, vault) = quiet_state(&temp);
    let source = build_text_pages(&["FULL-DISK"]);
    write_pdfs(&vault, &[("Inbox/source.pdf", source.clone())]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let files = vec![
        file("one.pdf", "Full/Deep", vec![page(&source_id, 0, 0)]),
        file("two.pdf", "Full/Deep", vec![page(&source_id, 0, 0)]),
    ];
    let check_clean = |label: &str| {
        assert!(!vault.join("Full").exists(), "{label}: folder removed");
        assert!(!vault.join("one.pdf").exists(), "{label}: one.pdf absent");
        assert!(!vault.join("two.pdf").exists(), "{label}: two.pdf absent");
        assert!(
            journal_names(&vault).is_empty(),
            "{label}: save journal removed"
        );
        assert!(
            leftovers(&vault).is_empty(),
            "{label}: leftovers {:?}",
            leftovers(&vault)
        );
        assert_eq!(read_file(&vault.join("Inbox/source.pdf")), source);
        let papers = state.list_pdfs().expect("list PDFs");
        assert!(!papers.iter().any(|paper| paper.name == "one.pdf"));
        assert!(!papers.iter().any(|paper| paper.name == "two.pdf"));
    };

    {
        let _cleanup = FaultCleanup;
        let mut seen = 0;
        ligpit_lib::fsops::testing::set_fault(move |point| {
            if point == ligpit_lib::fsops::testing::FaultPoint::MidCopyRead {
                seen += 1;
                if seen == 2 {
                    return Some(disk_full_error());
                }
            }
            None
        });
        assert_eq!(
            code_of(state.save_pdfs(&files, "job-full-mid-copy")),
            "diskFull"
        );
    }
    check_clean("mid-copy");

    {
        let _cleanup = FaultCleanup;
        let mut seen = 0;
        ligpit_lib::fsops::testing::set_fault(move |point| {
            if point == ligpit_lib::fsops::testing::FaultPoint::BeforePublish {
                seen += 1;
                if seen == 2 {
                    return Some(disk_full_error());
                }
            }
            None
        });
        assert_eq!(
            code_of(state.save_pdfs(&files, "job-full-before-publish")),
            "diskFull"
        );
    }
    check_clean("before-publish");

    {
        let _cleanup = FaultCleanup;
        ligpit_lib::fsops::testing::set_publish_strategy(
            ligpit_lib::fsops::testing::PublishStrategy::ForceReserveFallback,
        );
        let mut seen = 0;
        ligpit_lib::fsops::testing::set_fault(move |point| {
            if point == ligpit_lib::fsops::testing::FaultPoint::AfterReserveCreate {
                seen += 1;
                if seen == 2 {
                    return Some(disk_full_error());
                }
            }
            None
        });
        assert_eq!(
            code_of(state.save_pdfs(&files, "job-full-reserve")),
            "diskFull"
        );
    }
    check_clean("reserve");

    {
        let _cleanup = FaultCleanup;
        let mut seen = 0;
        ligpit_lib::fsops::testing::set_fault(move |point| {
            if point == ligpit_lib::fsops::testing::FaultPoint::BeforeVerify {
                seen += 1;
                if seen == 1 {
                    return Some(io::Error::other("verify stopped"));
                }
            }
            None
        });
        assert_eq!(
            code_of(state.save_pdfs(&files, "job-verify-fail")),
            "saveFailed"
        );
    }
    check_clean("verify-fail");
}

#[test]
fn save_pdfs_journal_write_failures_clean_up_every_step() {
    let _serial = serial();
    let _hook_cleanup = ReplaceHookCleanup;
    let _faults = FaultCleanup;
    let temp = temp_dir("ligpit-pdf-save-journal-writes");
    let (state, vault, trash) = quiet_state_with_trash(&temp);
    let source = build_text_pages(&["JOURNAL-ONE", "JOURNAL-TWO"]);
    write_pdfs(&vault, &[("Inbox/source.pdf", source.clone())]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);
    let files = vec![
        file("one.pdf", "Writes/Deep", vec![page(&source_id, 0, 0)]),
        file("two.pdf", "Writes/Deep", vec![page(&source_id, 1, 0)]),
    ];

    let check_clean = |label: &str| {
        assert!(
            !vault.join("Writes").exists(),
            "{label}: created folder removed"
        );
        assert!(
            !vault.join("Writes/Deep/one.pdf").exists(),
            "{label}: one.pdf absent"
        );
        assert!(
            !vault.join("Writes/Deep/two.pdf").exists(),
            "{label}: two.pdf absent"
        );
        assert!(
            journal_names(&vault).is_empty(),
            "{label}: save journal removed"
        );
        assert!(
            leftovers(&vault).is_empty(),
            "{label}: leftovers {:?}",
            leftovers(&vault)
        );
        assert_eq!(
            read_file(&vault.join("Inbox/source.pdf")),
            source,
            "{label}: source unchanged"
        );
        let papers = state.list_pdfs().expect("list PDFs");
        assert!(
            !papers
                .iter()
                .any(|paper| paper.name == "one.pdf" || paper.name == "two.pdf"),
            "{label}: no new file indexed"
        );
    };

    let mut cases = Vec::new();
    for fail_at in 1..=7 {
        cases.push((
            ligpit_lib::fsops::testing::PublishStrategy::Auto,
            fail_at,
            true,
        ));
        cases.push((
            ligpit_lib::fsops::testing::PublishStrategy::Auto,
            fail_at,
            false,
        ));
    }
    for fail_at in 1..=9 {
        cases.push((
            ligpit_lib::fsops::testing::PublishStrategy::ForceReserveFallback,
            fail_at,
            true,
        ));
        cases.push((
            ligpit_lib::fsops::testing::PublishStrategy::ForceReserveFallback,
            fail_at,
            false,
        ));
    }
    for (case_index, (strategy, fail_at, disk_full)) in cases.into_iter().enumerate() {
        ligpit_lib::fsops::testing::set_publish_strategy(strategy);
        let calls = Arc::new(AtomicUsize::new(0));
        let hook_calls = Arc::clone(&calls);
        ligpit_lib::metadata::testing::set_replace_hook(move |path| {
            let is_journal = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("save-") && name.ends_with(".json"));
            if !is_journal {
                return None;
            }
            let count = hook_calls.fetch_add(1, Ordering::SeqCst) + 1;
            if count == fail_at {
                return Some(if disk_full {
                    disk_full_error()
                } else {
                    io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "injected journal permission failure",
                    )
                });
            }
            None
        });
        let job = format!("job-journal-write-{case_index}");
        let label = format!("{strategy:?} write {fail_at} full={disk_full}");
        let error = state
            .save_pdfs(&files, &job)
            .expect_err("journal write failure must stop the save");
        assert_eq!(
            error.code,
            if disk_full { "diskFull" } else { "saveFailed" },
            "{label}: right error code"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            fail_at,
            "{label}: no journal write after the failure"
        );
        check_clean(&label);
    }

    ligpit_lib::metadata::testing::clear_replace_hook();
    ligpit_lib::fsops::testing::set_publish_strategy(
        ligpit_lib::fsops::testing::PublishStrategy::Auto,
    );
    assert_eq!(
        state
            .save_pdfs(&files, "job-journal-write-final")
            .expect("save after journal failures"),
        vec!["one.pdf", "two.pdf"]
    );
    assert_eq!(
        state
            .undo_pdf_save("job-journal-write-final")
            .expect("undo final save"),
        vec!["one.pdf", "two.pdf"]
    );
    assert_eq!(trash.names(), vec!["one.pdf", "two.pdf"]);
    assert!(!vault.join("Writes").exists());
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn save_pdfs_copy_stage_faults_map_errors_and_clean_up() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-copy-faults");
    let (state, vault) = quiet_state(&temp);
    let source = build_text_pages(&["FAULT-ONE", "FAULT-TWO"]);
    write_pdfs(&vault, &[("Inbox/source.pdf", source.clone())]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);
    let files = vec![
        file("one.pdf", "Faults/Deep", vec![page(&source_id, 0, 0)]),
        file("two.pdf", "Faults/Deep", vec![page(&source_id, 1, 0)]),
    ];

    let check_clean = |label: &str| {
        assert!(
            !vault.join("Faults").exists(),
            "{label}: created folder removed"
        );
        assert!(
            !vault.join("Faults/Deep/one.pdf").exists(),
            "{label}: one.pdf absent"
        );
        assert!(
            !vault.join("Faults/Deep/two.pdf").exists(),
            "{label}: two.pdf absent"
        );
        assert!(
            journal_names(&vault).is_empty(),
            "{label}: save journal removed"
        );
        assert!(
            leftovers(&vault).is_empty(),
            "{label}: leftovers {:?}",
            leftovers(&vault)
        );
        assert_eq!(read_file(&vault.join("Inbox/source.pdf")), source);
        let papers = state.list_pdfs().expect("list PDFs");
        assert!(
            !papers
                .iter()
                .any(|paper| paper.name == "one.pdf" || paper.name == "two.pdf"),
            "{label}: no new file indexed"
        );
    };

    let points = [
        (
            ligpit_lib::fsops::testing::PublishStrategy::Auto,
            ligpit_lib::fsops::testing::FaultPoint::MidCopyRead,
        ),
        (
            ligpit_lib::fsops::testing::PublishStrategy::Auto,
            ligpit_lib::fsops::testing::FaultPoint::BeforeVerify,
        ),
        (
            ligpit_lib::fsops::testing::PublishStrategy::Auto,
            ligpit_lib::fsops::testing::FaultPoint::BeforePublish,
        ),
        (
            ligpit_lib::fsops::testing::PublishStrategy::ForceReserveFallback,
            ligpit_lib::fsops::testing::FaultPoint::AfterReserveCreate,
        ),
    ];
    for (point_index, (strategy, point)) in points.into_iter().enumerate() {
        for disk_full in [true, false] {
            let _cleanup = FaultCleanup;
            ligpit_lib::fsops::testing::set_publish_strategy(strategy);
            let mut seen = 0;
            ligpit_lib::fsops::testing::set_fault(move |candidate| {
                if candidate == point {
                    seen += 1;
                    if seen == 2 {
                        return Some(if disk_full {
                            disk_full_error()
                        } else {
                            io::Error::new(io::ErrorKind::PermissionDenied, "injected copy fault")
                        });
                    }
                }
                None
            });
            let job = format!("job-copy-fault-{point_index}-{disk_full}");
            let label = format!("{point:?} full={disk_full}");
            assert_eq!(
                code_of(state.save_pdfs(&files, &job)),
                if disk_full { "diskFull" } else { "saveFailed" },
                "{label}: right error code"
            );
            check_clean(&label);
        }
    }

    assert_eq!(
        state
            .save_pdfs(&files, "job-copy-fault-final")
            .expect("save after copy faults"),
        vec!["one.pdf", "two.pdf"]
    );
    assert_eq!(
        state
            .undo_pdf_save("job-copy-fault-final")
            .expect("undo final save"),
        vec!["one.pdf", "two.pdf"]
    );
    assert!(!vault.join("Faults").exists());
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn save_pdfs_retries_when_an_outside_file_claims_the_name_before_copy() {
    let _serial = serial();
    let _hook_cleanup = ReplaceHookCleanup;
    let temp = temp_dir("ligpit-pdf-save-collision-race");
    let (state, vault, trash) = quiet_state_with_trash(&temp);
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["COLLISION-RACE"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let writes = Arc::new(AtomicUsize::new(0));
    let hook_writes = Arc::clone(&writes);
    let hook_vault = vault.clone();
    ligpit_lib::metadata::testing::set_replace_hook(move |path| {
        let is_journal = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("save-") && name.ends_with(".json"));
        if !is_journal {
            return None;
        }
        let count = hook_writes.fetch_add(1, Ordering::SeqCst) + 1;
        if count == 4 {
            fs::write(hook_vault.join("Collision/out.pdf"), b"outside file")
                .expect("outside file claims the name");
        }
        None
    });

    let request = vec![file("out.pdf", "Collision", vec![page(&source_id, 0, 0)])];
    assert_eq!(
        state
            .save_pdfs(&request, "job-collision-race")
            .expect("save retries under a free name"),
        vec!["out (2).pdf"]
    );
    assert_eq!(writes.load(Ordering::SeqCst), 7, "one retry journal round");
    assert_eq!(
        read_file(&vault.join("Collision/out.pdf")),
        b"outside file",
        "the outside file is not overwritten"
    );
    let saved_bytes = read_file(&vault.join("Collision/out (2).pdf"));
    assert!(page_texts(&saved_bytes)
        .join("\n")
        .contains("COLLISION-RACE"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    let papers = state.list_pdfs().expect("list PDFs");
    assert_eq!(
        papers
            .iter()
            .filter(|paper| paper.name == "out (2).pdf")
            .count(),
        1
    );
    assert!(!papers.iter().any(|paper| paper.name == "out.pdf"));

    assert_eq!(
        state
            .undo_pdf_save("job-collision-race")
            .expect("undo numbered file"),
        vec!["out (2).pdf"]
    );
    assert_eq!(
        read_file(&vault.join("Collision/out.pdf")),
        b"outside file",
        "the outside file survives undo"
    );
    assert!(vault.join("Collision").is_dir());
    assert!(!vault.join("Collision/out (2).pdf").exists());
    assert_eq!(trash.names(), vec!["out (2).pdf"]);
    assert!(journal_names(&vault).is_empty());
}

#[test]
fn save_pdfs_writes_one_new_file_from_chosen_pages() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-one");
    let (state, vault) = quiet_state(&temp);
    let a_bytes = build_text_pages(&["ALPHA", "BETA", "GAMMA"]);
    let b_bytes = build_text_pages(&["DELTA"]);
    write_pdfs(
        &vault,
        &[
            ("Inbox/a.pdf", a_bytes.clone()),
            ("Inbox/b.pdf", b_bytes.clone()),
        ],
    );
    rebuild_and_wait(&state);
    let a_id = id_named(&state, "a.pdf");
    let b_id = id_named(&state, "b.pdf");
    open_id(&state, &a_id);
    open_id(&state, &b_id);

    let request = vec![file(
        "new",
        "Saved/Sub",
        vec![page(&a_id, 2, 0), page(&b_id, 0, 0)],
    )];
    let names = state.save_pdfs(&request, "job-one").expect("save one PDF");
    assert_eq!(names, vec!["new.pdf"]);

    let new_path = vault.join("Saved/Sub/new.pdf");
    assert!(new_path.is_file());
    assert_eq!(read_file(&vault.join("Inbox/a.pdf")), a_bytes);
    assert_eq!(read_file(&vault.join("Inbox/b.pdf")), b_bytes);

    let new_bytes = read_file(&new_path);
    assert_eq!(page_count(&new_bytes), 2);
    let joined = page_texts(&new_bytes).join("\n");
    assert!(joined.contains("GAMMA"), "kept page text: {joined}");
    assert!(joined.contains("DELTA"), "kept page text: {joined}");
    assert!(!joined.contains("ALPHA"), "left-out page text: {joined}");
    assert_eq!(page_rotation(&new_bytes, 0), None);

    // PDFium does not extract text from a page turned by 90 or 270 degrees,
    // so check the turn itself and the unturned page's text.
    let turned = vec![file(
        "turned",
        "Saved/Sub",
        vec![page(&a_id, 2, 90), page(&b_id, 0, 0)],
    )];
    assert_eq!(
        state
            .save_pdfs(&turned, "job-turned")
            .expect("save turned PDF"),
        vec!["turned.pdf"]
    );
    let turned_bytes = read_file(&vault.join("Saved/Sub/turned.pdf"));
    assert_eq!(page_count(&turned_bytes), 2);
    assert_eq!(page_rotation(&turned_bytes, 0), Some(90));
    let turned_text = page_texts(&turned_bytes).join("\n");
    assert!(
        turned_text.contains("DELTA"),
        "kept page text: {turned_text}"
    );
    assert!(
        !turned_text.contains("ALPHA"),
        "left-out page text: {turned_text}"
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn save_pdfs_undo_trashes_the_whole_job_and_removes_created_folders() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-undo-basic");
    let (state, vault, trash) = quiet_state_with_trash(&temp);
    let a_bytes = build_text_pages(&["ALPHA", "BETA", "GAMMA"]);
    let b_bytes = build_text_pages(&["DELTA"]);
    write_pdfs(
        &vault,
        &[
            ("Inbox/a.pdf", a_bytes.clone()),
            ("Inbox/b.pdf", b_bytes.clone()),
        ],
    );
    rebuild_and_wait(&state);
    let a_id = id_named(&state, "a.pdf");
    let b_id = id_named(&state, "b.pdf");
    open_id(&state, &a_id);
    open_id(&state, &b_id);

    let files = vec![
        file(
            "new",
            "Saved/Sub",
            vec![page(&a_id, 2, 90), page(&b_id, 0, 0)],
        ),
        file("second.pdf", "", vec![page(&a_id, 0, 270)]),
    ];
    let names = state.save_pdfs(&files, "job-basic").expect("save PDFs");
    assert_eq!(names, vec!["new.pdf", "second.pdf"]);
    let new_path = vault.join("Saved/Sub/new.pdf");
    let second_path = vault.join("second.pdf");
    let new_bytes = read_file(&new_path);
    let second_bytes = read_file(&second_path);
    let papers = state.list_pdfs().expect("list PDFs");
    assert!(papers.iter().any(|paper| paper.name == "new.pdf"));
    assert!(papers.iter().any(|paper| paper.name == "second.pdf"));

    let undone = state.undo_pdf_save("job-basic").expect("undo saved PDFs");
    assert_eq!(undone, names);
    assert!(!new_path.exists());
    assert!(!second_path.exists());
    assert!(!vault.join("Saved/Sub").exists());
    assert!(!vault.join("Saved").exists());
    assert_eq!(read_file(&vault.join("Inbox/a.pdf")), a_bytes);
    assert_eq!(read_file(&vault.join("Inbox/b.pdf")), b_bytes);
    assert_eq!(read_file(&trash.root.join("new.pdf")), new_bytes);
    assert_eq!(read_file(&trash.root.join("second.pdf")), second_bytes);
    assert_eq!(trash.names(), vec!["new.pdf", "second.pdf"]);
    let papers = state.list_pdfs().expect("list PDFs after undo");
    assert!(!papers.iter().any(|paper| paper.name == "new.pdf"));
    assert!(!papers.iter().any(|paper| paper.name == "second.pdf"));
    assert_eq!(code_of(state.undo_pdf_save("job-basic")), "undoUnavailable");
}

#[test]
fn save_pdfs_numbers_taken_names() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-numbers");
    let (state, vault) = quiet_state(&temp);
    let source = build_text_pages(&["NUMBERED"]);
    write_pdfs(&vault, &[("Inbox/source.pdf", source)]);
    write_file(&vault.join("Inbox/Already.pdf"), b"old already");
    write_file(&vault.join("Inbox/caf\u{e9}.pdf"), b"old cafe");
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let save = |name: &str, job: &str| {
        let request = vec![file(name, "Inbox", vec![page(&source_id, 0, 0)])];
        state.save_pdfs(&request, job)
    };
    assert_eq!(
        save("already", "job-1").expect("save"),
        vec!["already (2).pdf"]
    );
    assert_eq!(
        save("cafe\u{301}.pdf", "job-2").expect("save"),
        vec!["caf\u{e9} (2).pdf"]
    );
    assert_eq!(save("same.pdf", "job-3").expect("save"), vec!["same.pdf"]);
    assert_eq!(
        save("same.pdf", "job-4").expect("save"),
        vec!["same (2).pdf"]
    );

    let names_on_disk = entry_names(&vault.join("Inbox"));
    for expected in [
        "already (2).pdf",
        "caf\u{e9} (2).pdf",
        "same.pdf",
        "same (2).pdf",
    ] {
        assert!(
            names_on_disk.iter().any(|name| name == expected),
            "expected {expected} in {names_on_disk:?}"
        );
    }
    assert_eq!(read_file(&vault.join("Inbox/Already.pdf")), b"old already");
    assert_eq!(read_file(&vault.join("Inbox/caf\u{e9}.pdf")), b"old cafe");

    for (job, expected) in [
        ("job-4", "same (2).pdf"),
        ("job-3", "same.pdf"),
        ("job-2", "caf\u{e9} (2).pdf"),
        ("job-1", "already (2).pdf"),
    ] {
        assert_eq!(
            state.undo_pdf_save(job).expect("undo numbered PDF"),
            vec![expected]
        );
    }
    let remaining = entry_names(&vault.join("Inbox"));
    for gone in [
        "already (2).pdf",
        "caf\u{e9} (2).pdf",
        "same.pdf",
        "same (2).pdf",
    ] {
        assert!(
            !remaining.iter().any(|name| name == gone),
            "undone {gone} still in {remaining:?}"
        );
    }
    assert_eq!(read_file(&vault.join("Inbox/Already.pdf")), b"old already");
    assert_eq!(read_file(&vault.join("Inbox/caf\u{e9}.pdf")), b"old cafe");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn save_pdfs_strips_trailing_dots_and_spaces_from_names() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-trailing-names");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["TRAILING-NAMES"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let files = vec![
        file("report.pdf. . ", "Trailing", vec![page(&source_id, 0, 0)]),
        file("mixed.pdf.", "Trailing", vec![page(&source_id, 0, 0)]),
        file("dots... ", "Trailing", vec![page(&source_id, 0, 0)]),
        file("CON . ", "Trailing", vec![page(&source_id, 0, 0)]),
    ];
    assert_eq!(
        state
            .save_pdfs(&files, "job-trailing-names")
            .expect("save trailing-dot names"),
        vec!["report.pdf", "mixed.pdf", "dots.pdf", "_CON.pdf"]
    );
    for name in ["report.pdf", "mixed.pdf", "dots.pdf", "_CON.pdf"] {
        assert!(vault.join("Trailing").join(name).is_file(), "{name} saved");
        assert!(
            !name.ends_with([' ', '.']),
            "{name} has no trailing dot or space"
        );
    }
    assert_eq!(
        state
            .undo_pdf_save("job-trailing-names")
            .expect("undo trailing names"),
        vec!["report.pdf", "mixed.pdf", "dots.pdf", "_CON.pdf"]
    );
    assert!(!vault.join("Trailing").exists());
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn save_pdfs_handles_long_case_unicode_and_reserved_names() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-edge-names");
    let (state, vault, _trash) = quiet_state_with_trash(&temp);
    let existing_upper = build_text_pages(&["EXISTING-UPPER"]);
    let existing_cafe = build_text_pages(&["EXISTING-CAFE"]);
    write_pdfs(
        &vault,
        &[
            ("Inbox/source.pdf", build_text_pages(&["EDGE-NAME-SOURCE"])),
            ("Inbox/REPORT.PDF", existing_upper.clone()),
            ("Inbox/CAF\u{c9}.pdf", existing_cafe.clone()),
        ],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let long_ascii = format!("{}.pdf", "a".repeat(300));
    let first = state
        .save_pdfs(
            &[file(&long_ascii, "Long", vec![page(&source_id, 0, 0)])],
            "job-long-1",
        )
        .expect("save long ASCII name");
    assert_eq!(first.len(), 1);
    let first_name = &first[0];
    assert!(first_name.ends_with(".pdf"), "{first_name}");
    assert!(first_name.chars().count() <= 120, "{first_name}");
    assert!(first_name.encode_utf16().count() <= 120, "{first_name}");
    assert!(first_name.len() <= 255, "{first_name}");
    assert!(vault.join("Long").join(first_name).is_file());
    assert!(page_texts(&read_file(&vault.join("Long").join(first_name)))
        .join("\n")
        .contains("EDGE-NAME-SOURCE"));
    let second = state
        .save_pdfs(
            &[file(&long_ascii, "Long", vec![page(&source_id, 0, 0)])],
            "job-long-2",
        )
        .expect("save second long ASCII name");
    assert_eq!(second.len(), 1);
    let second_name = &second[0];
    assert!(second_name.ends_with(" (2).pdf"), "{second_name}");
    assert_ne!(second_name, first_name);
    assert!(second_name.chars().count() <= 120, "{second_name}");
    assert!(second_name.encode_utf16().count() <= 120, "{second_name}");
    assert!(second_name.len() <= 255, "{second_name}");
    assert_eq!(
        state.undo_pdf_save("job-long-2").expect("undo second long"),
        vec![second_name.clone()]
    );
    assert_eq!(
        state.undo_pdf_save("job-long-1").expect("undo first long"),
        vec![first_name.clone()]
    );
    assert!(!vault.join("Long").exists());

    let long_emoji = format!("{}.pdf", "\u{1f600}".repeat(120));
    let first = state
        .save_pdfs(
            &[file(&long_emoji, "Emoji", vec![page(&source_id, 0, 0)])],
            "job-emoji-1",
        )
        .expect("save long emoji name");
    assert_eq!(first.len(), 1);
    let first_name = &first[0];
    assert!(first_name.ends_with(".pdf"), "{first_name}");
    assert!(first_name.encode_utf16().count() <= 120, "{first_name}");
    assert!(first_name.len() <= 255, "{first_name}");
    assert!(first_name.starts_with('\u{1f600}'));
    let second = state
        .save_pdfs(
            &[file(&long_emoji, "Emoji", vec![page(&source_id, 0, 0)])],
            "job-emoji-2",
        )
        .expect("save second long emoji name");
    assert_eq!(second.len(), 1);
    let second_name = &second[0];
    assert!(second_name.ends_with(" (2).pdf"), "{second_name}");
    assert!(second_name.encode_utf16().count() <= 120, "{second_name}");
    assert!(second_name.len() <= 255, "{second_name}");
    assert!(vault.join("Emoji").join(first_name).is_file());
    assert!(vault.join("Emoji").join(second_name).is_file());
    assert_eq!(
        state
            .undo_pdf_save("job-emoji-2")
            .expect("undo second emoji"),
        vec![second_name.clone()]
    );
    assert_eq!(
        state
            .undo_pdf_save("job-emoji-1")
            .expect("undo first emoji"),
        vec![first_name.clone()]
    );
    assert!(!vault.join("Emoji").exists());

    assert_eq!(
        state
            .save_pdfs(
                &[file("report.pdf", "Inbox", vec![page(&source_id, 0, 0)])],
                "job-case-report",
            )
            .expect("save case-colliding report"),
        vec!["report (2).pdf"]
    );
    assert_eq!(
        state
            .save_pdfs(
                &[file(
                    "cafe\u{301}.pdf",
                    "Inbox",
                    vec![page(&source_id, 0, 0)],
                )],
                "job-case-cafe",
            )
            .expect("save normalization-colliding cafe"),
        vec!["caf\u{e9} (2).pdf"]
    );
    assert_eq!(
        state
            .save_pdfs(
                &[file("Caf\u{e9}.pdf", "Inbox", vec![page(&source_id, 0, 0)],)],
                "job-case-upper-cafe",
            )
            .expect("save uppercase colliding cafe"),
        vec!["Caf\u{e9} (3).pdf"]
    );
    assert_eq!(
        read_file(&vault.join("Inbox/REPORT.PDF")),
        existing_upper,
        "existing uppercase report is unchanged"
    );
    assert_eq!(
        read_file(&vault.join("Inbox/CAF\u{c9}.pdf")),
        existing_cafe,
        "existing uppercase cafe is unchanged"
    );
    for job in ["job-case-upper-cafe", "job-case-cafe", "job-case-report"] {
        state.undo_pdf_save(job).expect("undo collision save");
    }
    assert!(!vault.join("Inbox/report (2).pdf").exists());
    assert!(!vault.join("Inbox/caf\u{e9} (2).pdf").exists());
    assert!(!vault.join("Inbox/Caf\u{e9} (3).pdf").exists());
    assert_eq!(read_file(&vault.join("Inbox/REPORT.PDF")), existing_upper);
    assert_eq!(read_file(&vault.join("Inbox/CAF\u{c9}.pdf")), existing_cafe);

    let reserved_requests = [
        "CON",
        "nul.pdf",
        "COM1.txt",
        "LPT9.pdf",
        "COM\u{b9}.pdf",
        "CONOUT$",
    ];
    let reserved_files: Vec<_> = reserved_requests
        .iter()
        .map(|name| file(name, "Reserved", vec![page(&source_id, 0, 0)]))
        .collect();
    let reserved_names = state
        .save_pdfs(&reserved_files, "job-reserved-names")
        .expect("save Windows reserved names");
    assert_eq!(
        reserved_names,
        vec![
            "_CON.pdf",
            "_nul.pdf",
            "_COM1.txt.pdf",
            "_LPT9.pdf",
            "_COM\u{b9}.pdf",
            "_CONOUT$.pdf"
        ]
    );
    for name in &reserved_names {
        assert!(vault.join("Reserved").join(name).is_file(), "{name} saved");
    }
    assert_eq!(
        state
            .undo_pdf_save("job-reserved-names")
            .expect("undo reserved names"),
        reserved_names
    );
    assert!(!vault.join("Reserved").exists());
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn save_pdfs_keeps_names_and_folders_inside_the_vault() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-safety");
    let (state, vault) = quiet_state(&temp);
    let source = build_text_pages(&["SAFE"]);
    write_pdfs(&vault, &[("Inbox/source.pdf", source)]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let outside = temp.path().join("Outside");
    fs::create_dir_all(&outside).expect("outside folder");
    make_dir_link(&outside, &vault.join("Linked")).expect("linked folder");
    write_file(&vault.join("PlainFile"), b"not a folder");

    for (index, folder) in [
        "../Outside",
        "/Outside",
        ".ligpit",
        ".ligpit/Saved",
        "Linked",
        "PlainFile",
    ]
    .iter()
    .enumerate()
    {
        let request = vec![file("escape.pdf", folder, vec![page(&source_id, 0, 0)])];
        let job = format!("job-bad-{index}");
        assert_eq!(
            code_of(state.save_pdfs(&request, &job)),
            "saveFailed",
            "folder {folder} must be refused"
        );
        assert!(entry_names(&outside).is_empty());
        assert!(!vault.join("escape.pdf").exists());
    }

    let request = vec![file("../../evil.pdf", "", vec![page(&source_id, 0, 0)])];
    let names = state
        .save_pdfs(&request, "job-clean-name")
        .expect("save PDF");
    assert_eq!(names, vec!["evil.pdf"]);
    assert!(vault.join("evil.pdf").is_file());
    assert!(!temp.path().join("evil.pdf").exists());
    assert!(entry_names(&outside).is_empty());
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn save_pdfs_refuses_moved_changed_and_damaged_sources() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-sources");
    let (state, vault) = quiet_state(&temp);
    let source = build_text_pages(&["ORIGINAL"]);
    let damaged = damaged_page_pdf();
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", source), ("Inbox/damaged.pdf", damaged)],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    let damaged_id = id_named(&state, "damaged.pdf");
    open_id(&state, &source_id);
    let damaged_pages = open_id(&state, &damaged_id);
    assert!(damaged_pages[1], "second page should be marked damaged");

    let request = vec![file("out.pdf", "", vec![page(&source_id, 0, 0)])];
    // Content changed after opening.
    write_file(
        &vault.join("Inbox/source.pdf"),
        &build_text_pages(&["CHANGED"]),
    );
    assert_eq!(
        code_of(state.save_pdfs(&request, "job-changed")),
        "fileMoved"
    );
    assert!(!vault.join("out.pdf").exists());

    // Source missing after opening.
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["ORIGINAL"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);
    fs::remove_file(vault.join("Inbox/source.pdf")).expect("remove source");
    assert_eq!(
        code_of(state.save_pdfs(&request, "job-missing")),
        "fileMoved"
    );
    assert!(!vault.join("out.pdf").exists());

    // Selected damaged page.
    let damaged_request = vec![file(
        "damaged-out.pdf",
        "Out",
        vec![page(&damaged_id, 1, 0)],
    )];
    assert_eq!(
        code_of(state.save_pdfs(&damaged_request, "job-damaged")),
        "pageDamaged"
    );
    assert!(!vault.join("Out").exists());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn save_pdfs_indexes_new_files() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-index");
    let (state, vault) = quiet_state(&temp);
    let source = build_text_pages(&["INDEX-A", "INDEX-B"]);
    write_pdfs(&vault, &[("Inbox/source.pdf", source.clone())]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let files = vec![
        file("indexed", "Saved/Sub", vec![page(&source_id, 0, 0)]),
        file("second.pdf", "", vec![page(&source_id, 1, 0)]),
    ];
    let names = state.save_pdfs(&files, "job-index").expect("save PDFs");
    assert_eq!(names, vec!["indexed.pdf", "second.pdf"]);
    let papers = state.list_pdfs().expect("list PDFs");
    let indexed = papers
        .iter()
        .find(|paper| paper.name == "indexed.pdf")
        .expect("saved file is indexed");
    assert_eq!(indexed.folder, "Saved/Sub");
    let second = papers
        .iter()
        .find(|paper| paper.name == "second.pdf")
        .expect("root saved file is indexed");
    assert_eq!(second.folder, "");
    assert_eq!(open_id(&state, &indexed.id).len(), 1);
    assert_eq!(open_id(&state, &second.id).len(), 1);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    {
        let _cleanup = FaultCleanup;
        ligpit_lib::commands::testing::fail_next_pdf_save_index_insert();
        let request = vec![file("never.pdf", "Fail/Deep", vec![page(&source_id, 0, 0)])];
        assert_eq!(
            code_of(state.save_pdfs(&request, "job-index-fail")),
            "saveFailed"
        );
    }
    assert!(!vault.join("Fail").exists());
    assert!(!vault.join("never.pdf").exists());
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    let papers = state.list_pdfs().expect("list PDFs after failure");
    assert!(!papers.iter().any(|paper| paper.name == "never.pdf"));
    assert_eq!(read_file(&vault.join("Inbox/source.pdf")), source);
}

#[test]
fn save_pdfs_waits_for_confirmation_when_a_shared_font_stays() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-font-warning");
    let (state, vault) = quiet_state(&temp);
    let shared = build_shared_truetype_removed_encodings_fixture();
    let plain = build_text_pages(&["PLAIN-WARNING-PAGE"]);
    write_pdfs(
        &vault,
        &[
            ("Inbox/shared.pdf", shared.source),
            ("Inbox/plain-source.pdf", plain),
        ],
    );
    rebuild_and_wait(&state);
    let shared_id = id_named(&state, "shared.pdf");
    let plain_id = id_named(&state, "plain-source.pdf");
    assert_eq!(open_id(&state, &shared_id).len(), 3);
    open_id(&state, &plain_id);

    let files = vec![
        file("kept", "Warned/Deep", vec![page(&shared_id, 0, 0)]),
        file("plain", "Warned", vec![page(&plain_id, 0, 0)]),
    ];
    assert_eq!(
        code_of(state.save_pdfs(&files, "job-font")),
        "needsFontWarning"
    );
    assert!(!vault.join("Warned").exists());
    let papers = state.list_pdfs().expect("list PDFs");
    assert!(!papers
        .iter()
        .any(|paper| paper.name == "kept.pdf" || paper.name == "plain.pdf"));
    assert_eq!(leftovers(&vault).len(), 2);
    assert_eq!(journal_names(&vault).len(), 1);
    let expected = temp_pdf_contents(&vault);
    assert_eq!(expected.len(), 2);

    let names = state
        .place_pdf_save("job-font")
        .expect("place checked files");
    assert_eq!(names, vec!["kept.pdf", "plain.pdf"]);
    let mut saved = vec![
        read_file(&vault.join("Warned/Deep/kept.pdf")),
        read_file(&vault.join("Warned/plain.pdf")),
    ];
    saved.sort();
    assert_eq!(saved, expected, "confirmation places the checked files");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    assert!(journal_names(&vault).is_empty());
    let papers = state.list_pdfs().expect("list PDFs after confirmation");
    assert!(papers.iter().any(|paper| paper.name == "kept.pdf"));
    assert!(papers.iter().any(|paper| paper.name == "plain.pdf"));
    assert_eq!(code_of(state.place_pdf_save("job-font")), "saveFailed");
}

#[test]
fn confirmed_font_warning_save_refuses_if_source_changed() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-font-changed");
    let (state, vault, _shared_id) = warned_font_setup(&temp, "job-font-changed");
    write_file(
        &vault.join("Inbox/shared.pdf"),
        &build_text_pages(&["CHANGED"]),
    );
    assert_eq!(
        code_of(state.place_pdf_save("job-font-changed")),
        "fileMoved"
    );
    assert!(!vault.join("Pending").exists());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    assert!(journal_names(&vault).is_empty());
}

#[test]
fn pending_font_warning_files_are_removed_when_cancelled_or_closed() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-font-cancel");
    let (state, vault, _shared_id) = warned_font_setup(&temp, "job-font-cancel");
    state.cancel_pdf_job("job-font-cancel");
    assert!(!vault.join("Pending").exists());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    assert!(journal_names(&vault).is_empty());
    assert_eq!(
        code_of(state.place_pdf_save("job-font-cancel")),
        "cancelled"
    );

    let temp = temp_dir("ligpit-pdf-save-font-close");
    let (state, vault, shared_id) = warned_font_setup(&temp, "job-font-close");
    state.close_pdfs(&[shared_id]).expect("closing the screen");
    assert!(!vault.join("Pending").exists());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    assert!(journal_names(&vault).is_empty());
    assert_eq!(
        code_of(state.place_pdf_save("job-font-close")),
        "saveFailed"
    );
}

#[test]
fn pending_font_warning_files_are_removed_on_folder_switch_and_exit() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-font-switch");
    let (state, vault, _shared_id) = warned_font_setup(&temp, "job-font-switch");
    state
        .vault_choose(temp.path().join("OtherVault"))
        .expect("switch folder");
    assert!(!vault.join("Pending").exists());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    assert!(journal_names(&vault).is_empty());
    assert_eq!(
        code_of(state.place_pdf_save("job-font-switch")),
        "saveFailed"
    );

    let temp = temp_dir("ligpit-pdf-save-font-exit");
    let (state, vault, _shared_id) = warned_font_setup(&temp, "job-font-exit");
    state.close_for_exit();
    assert!(!vault.join("Pending").exists());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    assert!(journal_names(&vault).is_empty());
}

#[test]
fn confirmed_font_warning_save_refuses_when_source_is_missing() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-font-missing");
    let (state, vault, _shared_id) = warned_font_setup(&temp, "job-font-missing");
    fs::remove_file(vault.join("Inbox/shared.pdf")).expect("remove source");
    assert_eq!(
        code_of(state.place_pdf_save("job-font-missing")),
        "fileMoved"
    );
    assert!(!vault.join("Pending").exists());
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    let papers = state.list_pdfs().expect("list PDFs");
    assert!(!papers.iter().any(|paper| paper.name == "warned.pdf"));
}

#[test]
fn cancelling_a_font_warning_place_after_publish_rolls_back() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-font-place-cancel");
    let (state, vault, _shared_id) = warned_font_setup(&temp, "job-font-place-cancel");
    let state = Arc::new(state);
    let gate =
        ligpit_lib::commands::testing::pause_next_pdf_save_after_publish("job-font-place-cancel");
    let worker_state = Arc::clone(&state);
    let worker = std::thread::spawn(move || worker_state.place_pdf_save("job-font-place-cancel"));
    if !gate.wait_started(WAIT_TIMEOUT) {
        gate.release();
        let _ = worker.join();
        panic!("place did not pause after publish");
    }
    state.cancel_pdf_job("job-font-place-cancel");
    gate.release();
    let result = worker.join().expect("place thread finishes");
    assert_eq!(code_of(result), "cancelled");
    assert!(!vault.join("Pending").exists());
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    let papers = state.list_pdfs().expect("list PDFs");
    assert!(!papers.iter().any(|paper| paper.name == "warned.pdf"));
}

#[test]
fn font_warning_place_refuses_a_duplicate_concurrent_call() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-font-place-duplicate");
    let (state, vault, _shared_id) = warned_font_setup(&temp, "job-font-place-duplicate");
    let state = Arc::new(state);
    let gate = ligpit_lib::commands::testing::pause_next_pdf_save_before_source_check(
        "job-font-place-duplicate",
    );
    let worker_state = Arc::clone(&state);
    let worker =
        std::thread::spawn(move || worker_state.place_pdf_save("job-font-place-duplicate"));
    if !gate.wait_started(WAIT_TIMEOUT) {
        gate.release();
        let _ = worker.join();
        panic!("place did not reach the source check");
    }
    assert_eq!(
        code_of(state.place_pdf_save("job-font-place-duplicate")),
        "saveFailed",
        "a second place must not run while the first is active"
    );
    gate.release();
    let names = worker
        .join()
        .expect("place thread finishes")
        .expect("first place saves");
    assert_eq!(names, vec!["warned.pdf"]);
    assert!(vault.join("Pending/Deep/warned.pdf").is_file());
    assert_eq!(
        code_of(state.place_pdf_save("job-font-place-duplicate")),
        "saveFailed",
        "a finished job cannot be placed twice"
    );
    let papers = state.list_pdfs().expect("list PDFs");
    assert_eq!(
        papers
            .iter()
            .filter(|paper| paper.name == "warned.pdf")
            .count(),
        1
    );
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn a_new_font_warning_save_for_the_same_job_removes_the_old_one() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-font-replace-pending");
    let (state, vault, shared_id) = warned_font_setup(&temp, "job-font-replace");
    assert_eq!(leftovers(&vault).len(), 1);
    let files = vec![file("fresh", "New/Deep", vec![page(&shared_id, 0, 0)])];
    assert_eq!(
        code_of(state.save_pdfs(&files, "job-font-replace")),
        "needsFontWarning"
    );
    assert_eq!(
        leftovers(&vault).len(),
        1,
        "only the new pending file stays"
    );
    assert_eq!(
        journal_names(&vault).len(),
        1,
        "only the new pending journal stays"
    );
    assert_eq!(
        state
            .place_pdf_save("job-font-replace")
            .expect("place the new pending save"),
        vec!["fresh.pdf"]
    );
    assert!(vault.join("New/Deep/fresh.pdf").is_file());
    assert!(!vault.join("Pending").exists());
    let papers = state.list_pdfs().expect("list PDFs");
    assert!(papers.iter().any(|paper| paper.name == "fresh.pdf"));
    assert!(!papers.iter().any(|paper| paper.name == "warned.pdf"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn concurrent_saves_pick_separate_names_and_undo_independently() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-concurrent");
    let (state, vault, trash) = quiet_state_with_trash(&temp);
    write_pdfs(
        &vault,
        &[(
            "Inbox/source.pdf",
            build_text_pages(&["CONCURRENT-ONE", "CONCURRENT-TWO"]),
        )],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);
    let state = Arc::new(state);
    let barrier = Arc::new(std::sync::Barrier::new(3));

    let mut workers = Vec::new();
    for (job, page_index) in [("job-concurrent-a", 0usize), ("job-concurrent-b", 1usize)] {
        let state = Arc::clone(&state);
        let barrier = Arc::clone(&barrier);
        let source_id = source_id.clone();
        workers.push(std::thread::spawn(move || {
            barrier.wait();
            let files = vec![file(
                "shared.pdf",
                "Concurrent",
                vec![page(&source_id, page_index, 0)],
            )];
            let names = state
                .save_pdfs(&files, job)
                .expect("concurrent save succeeds");
            (job, page_index, names)
        }));
    }
    barrier.wait();
    let mut saved = Vec::new();
    for worker in workers {
        saved.push(worker.join().expect("save thread finishes"));
    }
    saved.sort_by_key(|(_, _, names)| names[0].clone());
    assert_eq!(saved.len(), 2);
    let mut names: Vec<String> = saved
        .iter()
        .flat_map(|(_, _, names)| names.iter().cloned())
        .collect();
    names.sort();
    assert_eq!(names, vec!["shared (2).pdf", "shared.pdf"]);
    for (_, page_index, names) in &saved {
        let text = page_texts(&read_file(&vault.join("Concurrent").join(&names[0]))).join("\n");
        assert!(
            text.contains(if *page_index == 0 {
                "CONCURRENT-ONE"
            } else {
                "CONCURRENT-TWO"
            }),
            "saved file matches its source page: {text}"
        );
    }
    let papers = state.list_pdfs().expect("list PDFs");
    assert_eq!(
        papers
            .iter()
            .filter(|paper| paper.name == "shared.pdf" || paper.name == "shared (2).pdf")
            .count(),
        2
    );

    let first_job = saved[0].0;
    let second_job = saved[1].0;
    let first_name = saved[0].2[0].clone();
    let second_name = saved[1].2[0].clone();
    assert_eq!(
        state.undo_pdf_save(first_job).expect("undo first save"),
        vec![first_name.clone()]
    );
    assert!(!vault.join("Concurrent").join(&first_name).exists());
    assert!(vault.join("Concurrent").join(&second_name).is_file());
    assert_eq!(
        state.undo_pdf_save(second_job).expect("undo second save"),
        vec![second_name.clone()]
    );
    assert!(!vault.join("Concurrent").exists());
    let mut trashed = trash.names();
    trashed.sort();
    names.sort();
    assert_eq!(trashed, names);
    let papers = state.list_pdfs().expect("list PDFs after undo");
    assert!(!papers.iter().any(|paper| paper.name == "shared.pdf"));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn save_pdfs_reports_cumulative_progress_without_duplicates() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-progress");
    let app_data = temp.path().join("app-data");
    let vault = temp.path().join("Vault");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&seen);
    let sink: PdfSaveProgressSink = Arc::new(move |payload: PdfSaveProgressPayload| {
        captured.lock().unwrap_or_else(|p| p.into_inner()).push((
            payload.job_id,
            payload.done,
            payload.total,
        ));
    });
    let state = AppState::new_with_pdf_save_sink(&app_data, Arc::new(QuietEngine), sink);
    state.vault_choose(&vault).expect("choose vault");
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["P1", "P2", "P3"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let files = vec![
        file(
            "first.pdf",
            "Out",
            vec![page(&source_id, 0, 0), page(&source_id, 1, 0)],
        ),
        file("second.pdf", "Out", vec![page(&source_id, 2, 0)]),
    ];
    state
        .save_pdfs(&files, "job-progress")
        .expect("save with progress");
    let events = seen.lock().unwrap_or_else(|p| p.into_inner()).clone();
    assert_eq!(
        events,
        vec![
            ("job-progress".to_string(), 0, 3),
            ("job-progress".to_string(), 1, 3),
            ("job-progress".to_string(), 2, 3),
            ("job-progress".to_string(), 3, 3),
        ]
    );
}

#[test]
fn save_pdfs_stops_when_cancelled_and_rejects_busy_or_empty_jobs() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-cancel");
    let app_data = temp.path().join("app-data");
    let vault = temp.path().join("Vault");
    let reached = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let sink = {
        let reached = Arc::clone(&reached);
        let release = Arc::clone(&release);
        Arc::new(move |payload: PdfSaveProgressPayload| {
            if payload.job_id == "job-cancel" && payload.done == 1 {
                let (lock, cv) = &*reached;
                *lock.lock().unwrap_or_else(|p| p.into_inner()) = true;
                cv.notify_all();
                let (lock, cv) = &*release;
                let mut go = lock.lock().unwrap_or_else(|p| p.into_inner());
                while !*go {
                    go = cv.wait(go).unwrap_or_else(|p| p.into_inner());
                }
            }
        }) as PdfSaveProgressSink
    };
    let state = Arc::new(AppState::new_with_pdf_save_sink(
        &app_data,
        Arc::new(QuietEngine),
        sink,
    ));
    state.vault_choose(&vault).expect("choose vault");
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["ONE", "TWO"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let empty_job = vec![file("empty.pdf", "Out", vec![page(&source_id, 0, 0)])];
    assert_eq!(code_of(state.save_pdfs(&empty_job, "")), "saveFailed");

    let files = vec![file(
        "cancel.pdf",
        "Out",
        vec![page(&source_id, 0, 0), page(&source_id, 1, 0)],
    )];
    let worker_state = Arc::clone(&state);
    let worker_files = files.clone();
    let worker = std::thread::spawn(move || worker_state.save_pdfs(&worker_files, "job-cancel"));

    let (lock, cv) = &*reached;
    let mut started = lock.lock().unwrap_or_else(|p| p.into_inner());
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while !*started {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "save never reached progress 1");
        let (next, _) = cv
            .wait_timeout(started, left)
            .unwrap_or_else(|p| p.into_inner());
        started = next;
    }
    drop(started);

    let busy = vec![file("busy.pdf", "Out", vec![page(&source_id, 0, 0)])];
    assert_eq!(code_of(state.save_pdfs(&busy, "job-cancel")), "saveFailed");

    state.cancel_pdf_job("job-cancel");
    state.cancel_pdf_job("never-started");
    {
        let (lock, cv) = &*release;
        *lock.lock().unwrap_or_else(|p| p.into_inner()) = true;
        cv.notify_all();
    }
    let result = worker.join().expect("save thread finishes");
    assert_eq!(code_of(result), "cancelled");
    assert!(!vault.join("Out").exists());
    assert!(!vault.join("cancel.pdf").exists());
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    let papers = state.list_pdfs().expect("list PDFs");
    assert!(!papers.iter().any(|paper| paper.name == "cancel.pdf"));
}

#[test]
fn save_pdfs_cancel_stops_large_file_copy_midway() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-cancel-large-copy");
    let (state, vault) = quiet_state(&temp);
    let state = Arc::new(state);
    let source = large_image_pdf();
    write_pdfs(&vault, &[("Inbox/source.pdf", source.clone())]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    assert_eq!(open_id(&state, &source_id), vec![false]);

    let job = "job-cancel-large-copy";
    let files = vec![file("large.pdf", "StageOut", vec![page(&source_id, 0, 0)])];
    let _fault_cleanup = FaultCleanup;
    let mut stage_cleanup = SaveCancelCleanup::new();
    stage_cleanup.add(job);
    let reads = Arc::new(AtomicUsize::new(0));
    let hook_reads = Arc::clone(&reads);
    let hook_state = Arc::clone(&state);
    ligpit_lib::fsops::testing::set_fault(move |point| {
        if point == ligpit_lib::fsops::testing::FaultPoint::MidCopyRead {
            hook_reads.fetch_add(1, Ordering::SeqCst);
            hook_state.cancel_pdf_job(job);
        }
        None
    });
    let result = state.save_pdfs(&files, job);
    assert_eq!(code_of(result), "cancelled");
    assert_eq!(
        reads.load(Ordering::SeqCst),
        1,
        "cancel should stop after the first copy chunk"
    );
    assert!(!vault.join("StageOut").exists());
    assert!(!vault.join("StageOut/large.pdf").exists());
    assert!(journal_names(&vault).is_empty());
    assert!(temp_pdf_contents(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    assert_eq!(read_file(&vault.join("Inbox/source.pdf")), source);
    assert!(!state
        .list_pdfs()
        .expect("list PDFs")
        .iter()
        .any(|paper| paper.name == "large.pdf"));
    assert_eq!(code_of(state.undo_pdf_save(job)), "undoUnavailable");
}

#[test]
fn save_pdfs_cancels_promptly_at_each_save_stage() {
    use ligpit_lib::commands::testing::{pause_next_pdf_save_at, pdf_save_stages, PdfSaveStage};

    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-cancel-stages");
    let (state, vault) = quiet_state(&temp);
    let state = Arc::new(state);
    let source = build_text_pages(&["STAGE-PAGE"]);
    write_pdfs(&vault, &[("Inbox/source.pdf", source.clone())]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let cases: [(PdfSaveStage, Vec<PdfSaveStage>); 5] = [
        (PdfSaveStage::Checking, vec![PdfSaveStage::Checking]),
        (
            PdfSaveStage::Writing,
            vec![PdfSaveStage::Checking, PdfSaveStage::Writing],
        ),
        (
            PdfSaveStage::Placing,
            vec![
                PdfSaveStage::Checking,
                PdfSaveStage::Writing,
                PdfSaveStage::Placing,
            ],
        ),
        (
            PdfSaveStage::Rechecking,
            vec![
                PdfSaveStage::Checking,
                PdfSaveStage::Writing,
                PdfSaveStage::Placing,
                PdfSaveStage::Rechecking,
            ],
        ),
        (
            PdfSaveStage::Finishing,
            vec![
                PdfSaveStage::Checking,
                PdfSaveStage::Writing,
                PdfSaveStage::Placing,
                PdfSaveStage::Rechecking,
                PdfSaveStage::Finishing,
            ],
        ),
    ];
    let mut cleanup = SaveCancelCleanup::new();
    for (index, (stage, expected_stages)) in cases.into_iter().enumerate() {
        let job = format!("job-stage-{index}");
        cleanup.add(&job);
        let folder = format!("Stage-{index}");
        let name = format!("out-{index}.pdf");
        let gate = pause_next_pdf_save_at(&job, stage);
        let files = vec![file(&name, &folder, vec![page(&source_id, 0, 0)])];
        let worker_state = Arc::clone(&state);
        let worker_job = job.clone();
        let worker = std::thread::spawn(move || worker_state.save_pdfs(&files, &worker_job));
        assert!(
            gate.wait_started(WAIT_TIMEOUT),
            "save never reached {stage:?}"
        );
        let started = Instant::now();
        state.cancel_pdf_job(&job);
        gate.release();
        let result = worker.join().expect("save worker finishes");
        let elapsed = started.elapsed();
        assert_eq!(code_of(result), "cancelled", "{stage:?}");
        assert!(
            elapsed < Duration::from_secs(1),
            "{stage:?}: cancel took {elapsed:?}"
        );
        assert_eq!(
            pdf_save_stages(&job),
            expected_stages,
            "{stage:?}: stage log"
        );
        assert!(!vault.join(&folder).exists(), "{stage:?}: folder removed");
        assert!(
            !vault.join(&folder).join(&name).exists(),
            "{stage:?}: file absent"
        );
        assert!(
            journal_names(&vault).is_empty(),
            "{stage:?}: save journal removed"
        );
        assert!(
            temp_pdf_contents(&vault).is_empty(),
            "{stage:?}: temp file removed"
        );
        assert!(
            leftovers(&vault).is_empty(),
            "{stage:?}: leftovers {:?}",
            leftovers(&vault)
        );
        assert_eq!(read_file(&vault.join("Inbox/source.pdf")), source);
        assert!(
            !state
                .list_pdfs()
                .expect("list PDFs")
                .iter()
                .any(|paper| paper.name == name),
            "{stage:?}: no new file indexed"
        );
        assert_eq!(
            code_of(state.undo_pdf_save(&job)),
            "undoUnavailable",
            "{stage:?}: no undo record"
        );
        ligpit_lib::commands::testing::clear_pdf_save_stages(&job);
    }
}

#[test]
fn save_pdfs_cancel_at_recheck_skips_source_hash_before_rollback() {
    use ligpit_lib::commands::testing::{pause_next_pdf_save_at, pdf_save_stages, PdfSaveStage};

    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-cancel-recheck-hash");
    let (state, vault) = quiet_state(&temp);
    let state = Arc::new(state);
    let source = build_text_pages(&["RECHECK-HASH"]);
    write_pdfs(&vault, &[("Inbox/source.pdf", source.clone())]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let job = "job-cancel-recheck-hash";
    let folder = "StageRecheck";
    let name = "rechecked.pdf";
    let gate = pause_next_pdf_save_at(job, PdfSaveStage::Rechecking);
    let helper_gate = Arc::clone(&gate);
    let helper_state = Arc::clone(&state);
    let helper = std::thread::spawn(move || {
        assert!(
            helper_gate.wait_started(WAIT_TIMEOUT),
            "save never reached rechecking"
        );
        helper_state.cancel_pdf_job("job-cancel-recheck-hash");
        helper_gate.release();
    });
    let mut cleanup = SaveCancelCleanup::new();
    cleanup.add(job);
    let files = vec![file(name, folder, vec![page(&source_id, 0, 0)])];
    ligpit_lib::fsops::testing::reset_hash_file_calls();
    let result = state.save_pdfs(&files, job);
    let hash_calls = ligpit_lib::fsops::testing::hash_file_calls();
    helper.join().expect("cancel helper finishes");
    assert_eq!(code_of(result), "cancelled");
    assert_eq!(
        hash_calls, 3,
        "source recheck must not hash after cancel; only source load, temp file, and rollback remain"
    );
    assert_eq!(
        pdf_save_stages(job),
        vec![
            PdfSaveStage::Checking,
            PdfSaveStage::Writing,
            PdfSaveStage::Placing,
            PdfSaveStage::Rechecking,
        ]
    );
    assert!(!vault.join(folder).exists());
    assert!(journal_names(&vault).is_empty());
    assert!(temp_pdf_contents(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    assert_eq!(read_file(&vault.join("Inbox/source.pdf")), source);
    assert!(!state
        .list_pdfs()
        .expect("list PDFs")
        .iter()
        .any(|paper| paper.name == name));
}

#[test]
fn save_pdfs_cancel_at_finishing_happens_before_indexing() {
    use ligpit_lib::commands::testing::{pause_next_pdf_save_at, pdf_save_stages, PdfSaveStage};

    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-cancel-finishing");
    let (state, vault) = quiet_state(&temp);
    let state = Arc::new(state);
    let source = build_text_pages(&["FINISHING-HOOK"]);
    write_pdfs(&vault, &[("Inbox/source.pdf", source.clone())]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let job = "job-cancel-finishing-hook";
    let folder = "StageFinishing";
    let name = "finishing.pdf";
    let gate = pause_next_pdf_save_at(job, PdfSaveStage::Finishing);
    let helper_gate = Arc::clone(&gate);
    let helper_state = Arc::clone(&state);
    let helper = std::thread::spawn(move || {
        assert!(
            helper_gate.wait_started(WAIT_TIMEOUT),
            "save never reached finishing"
        );
        helper_state.cancel_pdf_job("job-cancel-finishing-hook");
        helper_gate.release();
    });
    let mut cleanup = SaveCancelCleanup::new();
    cleanup.add(job);
    let files = vec![file(name, folder, vec![page(&source_id, 0, 0)])];
    ligpit_lib::commands::testing::fail_next_pdf_save_index_insert();
    let result = state.save_pdfs(&files, job);
    helper.join().expect("cancel helper finishes");
    assert_eq!(
        code_of(result),
        "cancelled",
        "cancel must stop before the index hook runs"
    );
    assert_eq!(
        pdf_save_stages(job),
        vec![
            PdfSaveStage::Checking,
            PdfSaveStage::Writing,
            PdfSaveStage::Placing,
            PdfSaveStage::Rechecking,
            PdfSaveStage::Finishing,
        ]
    );
    assert!(!vault.join(folder).exists());
    assert!(journal_names(&vault).is_empty());
    assert!(temp_pdf_contents(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    assert_eq!(read_file(&vault.join("Inbox/source.pdf")), source);
    assert!(!state
        .list_pdfs()
        .expect("list PDFs")
        .iter()
        .any(|paper| paper.name == name));
    assert_eq!(code_of(state.undo_pdf_save(job)), "undoUnavailable");
}

#[test]
fn save_pdfs_writes_every_file_or_none() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-many");
    let (state, vault) = quiet_state(&temp);
    let source = build_text_pages(&["MANY-ONE", "MANY-TWO"]);
    write_pdfs(&vault, &[("Inbox/source.pdf", source.clone())]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let files = vec![
        file("one", "Saved/Deep", vec![page(&source_id, 0, 0)]),
        file("two", "Saved/Deep", vec![page(&source_id, 1, 0)]),
        file("two", "Saved/Deep", vec![page(&source_id, 0, 0)]),
    ];
    let names = state
        .save_pdfs(&files, "job-many")
        .expect("save several PDFs");
    assert_eq!(names, vec!["one.pdf", "two.pdf", "two (2).pdf"]);
    for name in &names {
        assert!(vault.join("Saved/Deep").join(name).is_file());
    }
    let first_text = page_texts(&read_file(&vault.join("Saved/Deep/one.pdf"))).join("\n");
    let second_text = page_texts(&read_file(&vault.join("Saved/Deep/two.pdf"))).join("\n");
    let copy_text = page_texts(&read_file(&vault.join("Saved/Deep/two (2).pdf"))).join("\n");
    assert!(first_text.contains("MANY-ONE"), "first text: {first_text}");
    assert!(
        second_text.contains("MANY-TWO"),
        "second text: {second_text}"
    );
    assert!(copy_text.contains("MANY-ONE"), "copy text: {copy_text}");
    assert_eq!(read_file(&vault.join("Inbox/source.pdf")), source);
    assert!(journal_names(&vault).is_empty());
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );

    write_file(&vault.join("Keep/unrelated.txt"), b"keep me");
    let failing = vec![
        file("rolled-one.pdf", "Keep", vec![page(&source_id, 0, 0)]),
        file(
            "rolled-two.pdf",
            "Atomic/Deep",
            vec![page(&source_id, 1, 0)],
        ),
    ];
    {
        let _cleanup = FaultCleanup;
        let mut seen = 0;
        ligpit_lib::fsops::testing::set_fault(move |point| {
            if point == ligpit_lib::fsops::testing::FaultPoint::BeforePublish {
                seen += 1;
                if seen == 2 {
                    return Some(io::Error::other("injected failure"));
                }
            }
            None
        });
        assert_eq!(
            code_of(state.save_pdfs(&failing, "job-many-fail")),
            "saveFailed"
        );
    }
    assert!(!vault.join("Keep/rolled-one.pdf").exists());
    assert!(vault.join("Keep").is_dir());
    assert_eq!(read_file(&vault.join("Keep/unrelated.txt")), b"keep me");
    assert!(!vault.join("Atomic").exists());
    assert!(!vault.join("rolled-two.pdf").exists());
    assert_eq!(read_file(&vault.join("Inbox/source.pdf")), source);
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );

    {
        let _cleanup = FaultCleanup;
        ligpit_lib::fsops::testing::set_publish_strategy(
            ligpit_lib::fsops::testing::PublishStrategy::ForceReserveFallback,
        );
        let reserve = vec![
            file(
                "reserve-one.pdf",
                "Atomic/Deep",
                vec![page(&source_id, 0, 0)],
            ),
            file(
                "reserve-two.pdf",
                "Atomic/Deep",
                vec![page(&source_id, 1, 0)],
            ),
        ];
        let names = state
            .save_pdfs(&reserve, "job-reserve-ok")
            .expect("reserve fallback saves");
        assert_eq!(names, vec!["reserve-one.pdf", "reserve-two.pdf"]);
        assert!(vault.join("Atomic/Deep/reserve-one.pdf").is_file());
        assert!(vault.join("Atomic/Deep/reserve-two.pdf").is_file());
        let undone = state
            .undo_pdf_save("job-reserve-ok")
            .expect("undo reserve save");
        assert_eq!(undone, names);
        assert!(!vault.join("Atomic").exists());
    }
}

#[test]
fn undo_pdf_save_refuses_if_any_file_changed_or_missing() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-undo-refuse");
    let (state, vault, trash) = quiet_state_with_trash(&temp);
    write_pdfs(&vault, &[("Inbox/source.pdf", build_text_pages(&["UNDO"]))]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    // Missing file: neither file is removed from the folder or the Trash.
    let files = vec![
        file("missing-a.pdf", "Undo", vec![page(&source_id, 0, 0)]),
        file("missing-b.pdf", "Undo", vec![page(&source_id, 0, 0)]),
    ];
    state.save_pdfs(&files, "job-missing").expect("save PDFs");
    fs::remove_file(vault.join("Undo/missing-a.pdf")).expect("remove one");
    assert_eq!(
        code_of(state.undo_pdf_save("job-missing")),
        "undoUnavailable"
    );
    assert!(vault.join("Undo/missing-b.pdf").is_file());
    assert!(trash.names().is_empty());
    let papers = state.list_pdfs().expect("list PDFs");
    assert!(papers.iter().any(|paper| paper.name == "missing-b.pdf"));

    // Changed file: neither file is removed from the folder or the Trash.
    let files = vec![
        file("changed-a.pdf", "Undo", vec![page(&source_id, 0, 0)]),
        file("changed-b.pdf", "Undo", vec![page(&source_id, 0, 0)]),
    ];
    state
        .save_pdfs(&files, "job-changed-file")
        .expect("save PDFs");
    let mut changed = read_file(&vault.join("Undo/changed-a.pdf"));
    changed.extend_from_slice(b"tampered");
    write_file(&vault.join("Undo/changed-a.pdf"), &changed);
    assert_eq!(
        code_of(state.undo_pdf_save("job-changed-file")),
        "undoUnavailable"
    );
    assert_eq!(read_file(&vault.join("Undo/changed-a.pdf")), changed);
    assert!(vault.join("Undo/changed-b.pdf").is_file());
    assert!(trash.names().is_empty());

    // A good job removes only its own files and keeps unrelated ones.
    write_file(&vault.join("Undo/unrelated.txt"), b"keep me");
    let files = vec![file("good.pdf", "Undo", vec![page(&source_id, 0, 0)])];
    state.save_pdfs(&files, "job-good").expect("save PDF");
    let good_bytes = read_file(&vault.join("Undo/good.pdf"));
    let undone = state.undo_pdf_save("job-good").expect("undo good save");
    assert_eq!(undone, vec!["good.pdf"]);
    assert!(!vault.join("Undo/good.pdf").exists());
    assert_eq!(read_file(&trash.root.join("good.pdf")), good_bytes);
    assert_eq!(trash.names(), vec!["good.pdf"]);
    assert_eq!(read_file(&vault.join("Undo/unrelated.txt")), b"keep me");
    assert!(vault.join("Undo/changed-b.pdf").is_file());
    assert!(vault.join("Undo").is_dir());
    assert_eq!(code_of(state.undo_pdf_save("job-good")), "undoUnavailable");
    assert_eq!(
        code_of(state.undo_pdf_save("job-unknown")),
        "undoUnavailable"
    );
}

#[test]
fn undo_pdf_save_refuses_without_trash_and_keeps_the_job_undoable() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-undo-no-trash");
    let (state, vault, trash) = quiet_state_with_trash(&temp);
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["TRASH"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);
    let files = vec![file("out.pdf", "Out", vec![page(&source_id, 0, 0)])];
    state.save_pdfs(&files, "job-no-trash").expect("save PDF");

    trash.set_available(false);
    assert_eq!(code_of(state.undo_pdf_save("job-no-trash")), "noTrash");
    assert!(vault.join("Out/out.pdf").is_file());
    assert!(trash.names().is_empty());
    let papers = state.list_pdfs().expect("list PDFs");
    assert!(papers.iter().any(|paper| paper.name == "out.pdf"));

    trash.set_available(true);
    assert_eq!(
        state
            .undo_pdf_save("job-no-trash")
            .expect("undo after Trash returns"),
        vec!["out.pdf"]
    );
    assert!(!vault.join("Out").exists());
    assert_eq!(trash.names(), vec!["out.pdf"]);
}

#[test]
fn undo_pdf_save_finishes_remaining_files_after_a_trash_failure() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-undo-partial");
    let (state, vault, trash) = quiet_state_with_trash(&temp);
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["PARTIAL"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let files = vec![
        file("one.pdf", "Done/Deep", vec![page(&source_id, 0, 0)]),
        file("two.pdf", "Stay", vec![page(&source_id, 0, 0)]),
        file("three.pdf", "Stay", vec![page(&source_id, 0, 0)]),
    ];
    let names = state.save_pdfs(&files, "job-partial").expect("save PDFs");
    assert_eq!(names, vec!["one.pdf", "two.pdf", "three.pdf"]);
    let one_bytes = read_file(&vault.join("Done/Deep/one.pdf"));
    let two_bytes = read_file(&vault.join("Stay/two.pdf"));
    let three_bytes = read_file(&vault.join("Stay/three.pdf"));

    trash.fail_next("two.pdf", TrashError::Failed);
    let error = state
        .undo_pdf_save("job-partial")
        .expect_err("partial undo is not finished");
    assert_eq!(error.code, "undoPartial");
    assert!(
        !error.message.contains("unchanged"),
        "message: {}",
        error.message
    );
    assert!(
        error.message.contains("Trash") && error.message.contains("Try Undo again"),
        "message: {}",
        error.message
    );

    assert!(!vault.join("Done/Deep/one.pdf").exists());
    assert_eq!(read_file(&trash.root.join("one.pdf")), one_bytes);
    assert_eq!(read_file(&vault.join("Stay/two.pdf")), two_bytes);
    assert_eq!(read_file(&vault.join("Stay/three.pdf")), three_bytes);
    assert!(!vault.join("Done/Deep").exists());
    assert!(!vault.join("Done").exists());
    assert!(vault.join("Stay").is_dir());
    let papers = state.list_pdfs().expect("list PDFs after partial undo");
    assert!(!papers.iter().any(|paper| paper.name == "one.pdf"));
    assert!(papers.iter().any(|paper| paper.name == "two.pdf"));
    assert!(papers.iter().any(|paper| paper.name == "three.pdf"));

    let undone = state.undo_pdf_save("job-partial").expect("finish the undo");
    assert_eq!(undone, vec!["two.pdf", "three.pdf"]);
    assert_eq!(read_file(&trash.root.join("two.pdf")), two_bytes);
    assert_eq!(read_file(&trash.root.join("three.pdf")), three_bytes);
    assert!(!vault.join("Stay").exists());
    let papers = state.list_pdfs().expect("list PDFs after undo");
    assert!(!papers
        .iter()
        .any(|paper| paper.name == "two.pdf" || paper.name == "three.pdf"));
    assert_eq!(
        code_of(state.undo_pdf_save("job-partial")),
        "undoUnavailable"
    );
    assert_eq!(trash.names(), vec!["one.pdf", "three.pdf", "two.pdf"]);
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn save_pdfs_rolls_back_when_source_changes_after_publish() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-post-check");
    let app_data = temp.path().join("app-data");
    let vault = temp.path().join("Vault");
    let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
    state.vault_choose(&vault).expect("choose vault");
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["BEFORE"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let gate =
        ligpit_lib::commands::testing::pause_next_pdf_save_before_source_check("job-post-check");
    let files = vec![file(
        "rolled.pdf",
        "PostRollback",
        vec![page(&source_id, 0, 0)],
    )];
    let worker_state = Arc::clone(&state);
    let worker = std::thread::spawn(move || worker_state.save_pdfs(&files, "job-post-check"));
    assert!(
        gate.wait_started(WAIT_TIMEOUT),
        "save did not reach source check"
    );
    assert!(vault.join("PostRollback/rolled.pdf").is_file());
    assert_eq!(journal_names(&vault).len(), 1);
    write_file(
        &vault.join("Inbox/source.pdf"),
        &build_text_pages(&["AFTER"]),
    );
    gate.release();
    let result = worker.join().expect("save thread finishes");
    assert_eq!(code_of(result), "fileMoved");
    assert!(!vault.join("PostRollback").exists());
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    let papers = state.list_pdfs().expect("list PDFs");
    assert!(!papers.iter().any(|paper| paper.name == "rolled.pdf"));
}

fn exited_pid() -> u32 {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().expect("test executable");
    let mut child = Command::new(exe)
        .arg("--list")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("short test child starts");
    let pid = child.id();
    child.wait().expect("short test child exits");
    pid
}

#[test]
fn incomplete_rollback_keeps_journal_and_spares_changed_files() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-incomplete-rollback");
    let app_data = temp.path().join("app-data");
    let vault = temp.path().join("Vault");
    let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
    state.vault_choose(&vault).expect("choose vault");
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["BEFORE"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let gate = ligpit_lib::commands::testing::pause_next_pdf_save_before_source_check(
        "job-incomplete-rollback",
    );
    let files = vec![
        file("one.pdf", "Rolled/Deep", vec![page(&source_id, 0, 0)]),
        file("two.pdf", "Rolled/Deep", vec![page(&source_id, 0, 0)]),
    ];
    let worker_state = Arc::clone(&state);
    let worker =
        std::thread::spawn(move || worker_state.save_pdfs(&files, "job-incomplete-rollback"));
    assert!(
        gate.wait_started(WAIT_TIMEOUT),
        "save did not reach source check"
    );

    let person_bytes = build_text_pages(&["PERSONS OWN"]);
    write_file(&vault.join("Rolled/Deep/one.pdf"), &person_bytes);
    write_file(&vault.join("Rolled/Deep/notes.txt"), b"person's notes");
    write_file(
        &vault.join("Inbox/source.pdf"),
        &build_text_pages(&["AFTER"]),
    );
    gate.release();
    let result = worker.join().expect("save thread finishes");
    assert_eq!(code_of(result), "fileMoved");
    assert_eq!(
        read_file(&vault.join("Rolled/Deep/one.pdf")),
        person_bytes,
        "a changed file survives rollback"
    );
    assert_eq!(
        read_file(&vault.join("Rolled/Deep/notes.txt")),
        b"person's notes"
    );
    assert!(
        !vault.join("Rolled/Deep/two.pdf").exists(),
        "the untouched file is rolled back"
    );
    assert_eq!(
        journal_names(&vault).len(),
        1,
        "an incomplete rollback keeps the journal for the next start"
    );

    let journal_name = journal_names(&vault)[0].clone();
    let journal_path = vault.join(".ligpit").join(&journal_name);
    let mut record: serde_json::Value =
        serde_json::from_slice(&read_file(&journal_path)).expect("journal reads");
    let dead_pid = exited_pid();
    record["pid"] = serde_json::json!(dead_pid);
    let temps = record["temps"].as_array().cloned().unwrap_or_default();
    let mut renamed_temps = Vec::with_capacity(temps.len());
    for temp in &temps {
        let rel = temp.as_str().expect("temp path string");
        let nonce = rel
            .rsplit_once(".ligpit-tmp-")
            .and_then(|(_, rest)| rest.split_once('-'))
            .map(|(_, nonce)| nonce)
            .expect("temp name parts");
        let new_rel = format!(".ligpit/.ligpit-tmp-{dead_pid}-{nonce}");
        fs::rename(vault.join(rel), vault.join(&new_rel)).expect("rename temp for dead process");
        renamed_temps.push(serde_json::json!(new_rel));
    }
    record["temps"] = serde_json::json!(renamed_temps);
    fs::write(
        &journal_path,
        serde_json::to_vec(&record).expect("journal writes"),
    )
    .expect("rewrite journal");
    let nonce = journal_name
        .strip_prefix("save-")
        .and_then(|rest| rest.split_once('-'))
        .map(|(_, nonce)| nonce.strip_suffix(".json").unwrap_or(nonce))
        .expect("journal name parts");
    fs::rename(
        &journal_path,
        vault
            .join(".ligpit")
            .join(format!("save-{dead_pid}-{nonce}.json")),
    )
    .expect("rename journal for dead process");

    drop(state);
    let fresh = AppState::new(&app_data, Arc::new(QuietEngine));
    assert!(fresh.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert_eq!(
        read_file(&vault.join("Rolled/Deep/one.pdf")),
        person_bytes,
        "recovery never removes a file a person changed"
    );
    assert_eq!(
        read_file(&vault.join("Rolled/Deep/notes.txt")),
        b"person's notes"
    );
    assert!(
        journal_names(&vault).is_empty(),
        "recovery finishes once a created folder only holds a person's files"
    );
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    drop(fresh);
    fs::remove_file(vault.join("Rolled/Deep/one.pdf")).expect("remove person file");
    fs::remove_file(vault.join("Rolled/Deep/notes.txt")).expect("remove person notes");
    let fresh = AppState::new(&app_data, Arc::new(QuietEngine));
    assert!(fresh.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        vault.join("Rolled/Deep").is_dir(),
        "a folder that held a person's files stays after the journal is finished"
    );
    assert!(
        journal_names(&vault).is_empty(),
        "recovery finishes and removes the journal"
    );
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[cfg(unix)]
#[test]
fn pdf_save_crash_child_entry() {
    let Ok(vault_text) = std::env::var("LIGPIT_PDF_SAVE_CRASH_VAULT") else {
        return;
    };
    let app_data =
        PathBuf::from(std::env::var("LIGPIT_PDF_SAVE_CRASH_APP_DATA").expect("app data"));
    let vault = PathBuf::from(vault_text);
    let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
    assert_eq!(
        state.vault_status().vault.as_deref(),
        Some(vault.to_string_lossy().as_ref())
    );
    let source_id = id_named(&state, "crash-source.pdf");
    open_id(&state, &source_id);
    let gate = ligpit_lib::commands::testing::pause_next_pdf_save_after_publish("crash-job");
    let files = vec![
        file("first.pdf", "CrashSave/Sub", vec![page(&source_id, 0, 0)]),
        file("second.pdf", "CrashSave/Sub", vec![page(&source_id, 1, 0)]),
    ];
    let worker_state = Arc::clone(&state);
    let _worker = std::thread::spawn(move || worker_state.save_pdfs(&files, "crash-job"));
    assert!(
        gate.wait_started(WAIT_TIMEOUT),
        "child save did not reach after first publish"
    );
    println!("GO");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

#[cfg(unix)]
#[test]
fn pdf_save_journal_crash_child_entry() {
    let Ok(vault_text) = std::env::var("LIGPIT_PDF_SAVE_JOURNAL_CRASH_VAULT") else {
        return;
    };
    let app_data =
        PathBuf::from(std::env::var("LIGPIT_PDF_SAVE_JOURNAL_CRASH_APP_DATA").expect("app data"));
    let vault = PathBuf::from(vault_text);
    let crash_at: usize = std::env::var("LIGPIT_PDF_SAVE_JOURNAL_CRASH_AT")
        .expect("crash write count")
        .parse()
        .expect("crash write count");
    let reserve = std::env::var("LIGPIT_PDF_SAVE_JOURNAL_CRASH_RESERVE").as_deref() == Ok("1");
    let _cleanup = FaultCleanup;
    if reserve {
        ligpit_lib::fsops::testing::set_publish_strategy(
            ligpit_lib::fsops::testing::PublishStrategy::ForceReserveFallback,
        );
    }
    let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
    assert_eq!(
        state.vault_status().vault.as_deref(),
        Some(vault.to_string_lossy().as_ref())
    );
    let source_id = id_named(&state, "crash-source.pdf");
    open_id(&state, &source_id);
    let files = vec![
        file(
            "first.pdf",
            "CrashMatrix/Deep",
            vec![page(&source_id, 0, 0)],
        ),
        file(
            "second.pdf",
            "CrashMatrix/Deep",
            vec![page(&source_id, 1, 0)],
        ),
    ];
    ligpit_lib::commands::testing::crash_after_pdf_save_journal_write(crash_at);
    let result = state.save_pdfs(&files, "job-journal-crash");
    panic!("journal crash at write {crash_at} did not stop the process: {result:?}");
}

#[cfg(unix)]
#[test]
fn save_pdfs_crash_after_every_journal_write_recovers_cleanly() {
    let _serial = serial();
    use std::process::Command;
    let temp = temp_dir("ligpit-pdf-save-journal-crash");
    let app_data = temp.path().join("app-data");
    let vault = temp.path().join("Vault");
    let source = build_text_pages(&["CRASH-WRITE-ONE", "CRASH-WRITE-TWO"]);
    write_pdfs(&vault, &[("Inbox/crash-source.pdf", source.clone())]);
    {
        let state = AppState::new(&app_data, Arc::new(QuietEngine));
        state.vault_choose(&vault).expect("choose vault");
        rebuild_and_wait(&state);
    }

    let cases = (1..=7)
        .map(|crash_at| (false, crash_at))
        .chain((1..=9).map(|crash_at| (true, crash_at)));
    for (reserve, crash_at) in cases {
        let exe = std::env::current_exe().expect("test executable");
        let output = Command::new(exe)
            .args([
                "--exact",
                "pdf_save_journal_crash_child_entry",
                "--nocapture",
            ])
            .env("LIGPIT_PDF_SAVE_JOURNAL_CRASH_APP_DATA", &app_data)
            .env("LIGPIT_PDF_SAVE_JOURNAL_CRASH_VAULT", &vault)
            .env("LIGPIT_PDF_SAVE_JOURNAL_CRASH_AT", crash_at.to_string())
            .env(
                "LIGPIT_PDF_SAVE_JOURNAL_CRASH_RESERVE",
                if reserve { "1" } else { "0" },
            )
            .stdin(std::process::Stdio::null())
            .output()
            .expect("journal crash child starts");
        let label = format!("reserve={reserve} crash_at={crash_at}");
        assert_eq!(
            output.status.code(),
            Some(86),
            "{label}: child stops on journal write; stdout: {} stderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            journal_names(&vault).len(),
            1,
            "{label}: journal was saved before the crash"
        );

        let fresh = AppState::new(&app_data, Arc::new(QuietEngine));
        assert!(fresh.wait_until_ocr_idle(WAIT_TIMEOUT), "{label}: OCR idle");
        assert!(
            !vault.join("CrashMatrix").exists(),
            "{label}: created folder removed after restart"
        );
        assert!(
            journal_names(&vault).is_empty(),
            "{label}: journal removed after recovery"
        );
        assert!(
            leftovers(&vault).is_empty(),
            "{label}: leftovers {:?}",
            leftovers(&vault)
        );
        assert_eq!(
            read_file(&vault.join("Inbox/crash-source.pdf")),
            source,
            "{label}: source unchanged"
        );
        let papers = fresh.list_pdfs().expect("list PDFs after recovery");
        assert!(
            !papers
                .iter()
                .any(|paper| paper.name == "first.pdf" || paper.name == "second.pdf"),
            "{label}: no new file indexed"
        );
        assert_eq!(
            papers
                .iter()
                .filter(|paper| paper.name == "crash-source.pdf")
                .count(),
            1,
            "{label}: source indexed once"
        );
        drop(fresh);
    }

    let state = AppState::new(&app_data, Arc::new(QuietEngine));
    let source_id = id_named(&state, "crash-source.pdf");
    open_id(&state, &source_id);
    let files = vec![
        file(
            "first.pdf",
            "CrashMatrix/Deep",
            vec![page(&source_id, 0, 0)],
        ),
        file(
            "second.pdf",
            "CrashMatrix/Deep",
            vec![page(&source_id, 1, 0)],
        ),
    ];
    assert_eq!(
        state
            .save_pdfs(&files, "job-after-journal-crashes")
            .expect("save after all crashes"),
        vec!["first.pdf", "second.pdf"]
    );
    assert_eq!(
        state
            .undo_pdf_save("job-after-journal-crashes")
            .expect("undo after crashes"),
        vec!["first.pdf", "second.pdf"]
    );
    assert!(!vault.join("CrashMatrix").exists());
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[cfg(unix)]
#[test]
fn save_pdfs_crash_after_first_publish_leaves_nothing_after_restart() {
    let _serial = serial();
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let temp = temp_dir("ligpit-pdf-save-crash");
    let app_data = temp.path().join("app-data");
    let vault = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(QuietEngine));
    state.vault_choose(&vault).expect("choose vault");
    let source_bytes = build_text_pages(&["CRASH-ONE", "CRASH-TWO"]);
    write_pdfs(&vault, &[("Inbox/crash-source.pdf", source_bytes.clone())]);
    rebuild_and_wait(&state);

    let exe = std::env::current_exe().expect("test executable");
    let mut child = Command::new(exe)
        .args(["--exact", "pdf_save_crash_child_entry", "--nocapture"])
        .env("LIGPIT_PDF_SAVE_CRASH_APP_DATA", &app_data)
        .env("LIGPIT_PDF_SAVE_CRASH_VAULT", &vault)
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
    assert!(
        vault.join("CrashSave/Sub/first.pdf").is_file(),
        "first file is published before the crash"
    );
    assert_eq!(
        journal_names(&vault).len(),
        1,
        "save journal is present before the crash"
    );
    child.kill().expect("kill child");
    let _ = child.wait();
    drop(reader);
    drop(state);

    let fresh = AppState::new(&app_data, Arc::new(QuietEngine));
    assert!(fresh.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(!vault.join("CrashSave/Sub/first.pdf").exists());
    assert!(!vault.join("CrashSave/Sub/second.pdf").exists());
    assert!(!vault.join("CrashSave/Sub").exists());
    assert!(!vault.join("CrashSave").exists());
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    assert_eq!(
        read_file(&vault.join("Inbox/crash-source.pdf")),
        source_bytes
    );
    let papers = fresh.list_pdfs().expect("list PDFs after recovery");
    assert!(!papers.iter().any(|paper| paper.name == "first.pdf"));
    assert!(!papers.iter().any(|paper| paper.name == "second.pdf"));
    assert_eq!(
        papers
            .iter()
            .filter(|paper| paper.name == "crash-source.pdf")
            .count(),
        1
    );
}

fn journal_paths(vault: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = fs::read_dir(vault.join(".ligpit"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("save-") && name.ends_with(".json"))
                })
                .collect()
        })
        .unwrap_or_default();
    paths.sort();
    paths
}

fn write_save_journal(vault: &Path, name: &str, record: &serde_json::Value) {
    let dir = vault.join(".ligpit");
    fs::create_dir_all(&dir).expect("journal folder");
    fs::write(
        dir.join(name),
        serde_json::to_vec(record).expect("journal json"),
    )
    .expect("journal write");
}

fn retire_journal_for_recovery(vault: &Path) {
    let journal_path = journal_paths(vault)
        .into_iter()
        .next()
        .expect("save journal exists");
    let journal_name = journal_path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("journal name")
        .to_string();
    let mut record: serde_json::Value =
        serde_json::from_slice(&read_file(&journal_path)).expect("journal reads");
    let dead_pid = exited_pid();
    record["pid"] = serde_json::json!(dead_pid);
    let temps = record["temps"].as_array().cloned().unwrap_or_default();
    let mut renamed_temps = Vec::with_capacity(temps.len());
    let mut renames: Vec<(String, String)> = Vec::with_capacity(temps.len());
    for temp in &temps {
        let rel = temp.as_str().expect("temp path string").to_string();
        let nonce = rel
            .rsplit_once(".ligpit-tmp-")
            .and_then(|(_, rest)| rest.split_once('-'))
            .map(|(_, nonce)| nonce)
            .expect("temp name parts");
        let new_rel = format!(".ligpit/.ligpit-tmp-{dead_pid}-{nonce}");
        fs::rename(vault.join(&rel), vault.join(&new_rel)).expect("rename temp for dead process");
        renames.push((rel, new_rel.clone()));
        renamed_temps.push(serde_json::json!(new_rel));
    }
    record["temps"] = serde_json::json!(renamed_temps);
    if let Some(files) = record["files"].as_array_mut() {
        for file in files {
            if let Some(temp) = file["temp"].as_str() {
                if let Some((_, new_rel)) = renames.iter().find(|(old, _)| old == temp) {
                    file["temp"] = serde_json::json!(new_rel);
                }
            }
        }
    }
    fs::write(
        &journal_path,
        serde_json::to_vec(&record).expect("journal writes"),
    )
    .expect("rewrite journal");
    let nonce = journal_name
        .strip_prefix("save-")
        .and_then(|rest| rest.split_once('-'))
        .map(|(_, nonce)| nonce.strip_suffix(".json").unwrap_or(nonce))
        .expect("journal name parts");
    fs::rename(
        &journal_path,
        vault
            .join(".ligpit")
            .join(format!("save-{dead_pid}-{nonce}.json")),
    )
    .expect("rename journal for dead process");
}

fn prepare_empty_vault(temp: &tempfile::TempDir) -> (PathBuf, PathBuf) {
    let app_data = temp.path().join("app-data");
    let vault = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(QuietEngine));
    state.vault_choose(&vault).expect("choose vault");
    drop(state);
    (app_data, vault)
}

fn reopen_recovered(app_data: &Path) -> AppState {
    let fresh = AppState::new(app_data, Arc::new(QuietEngine));
    assert!(fresh.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
    fresh
}

fn current_host() -> String {
    ligpit_lib::fsops::testing::current_host_name().to_string()
}

#[test]
fn recover_pdf_save_keeps_a_foreign_file_that_is_only_a_prefix_of_a_temp() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-recover-prefix");
    let (app_data, vault) = prepare_empty_vault(&temp);
    let pid = exited_pid();
    let temp_rel = format!(".ligpit/.ligpit-tmp-{pid}-0123456789abcdef");
    let full = b"INVENTED-FULL-TEMP-BYTES-0123456789".to_vec();
    let foreign = full[..12].to_vec();
    write_file(&vault.join(&temp_rel), &full);
    write_file(&vault.join("Saved/foreign.pdf"), &foreign);
    let sha = ligpit_lib::fsops::sha256_file(&vault.join(&temp_rel)).expect("temp sha");
    let record = serde_json::json!({
        "version": 1,
        "host": current_host(),
        "pid": pid,
        "job_id": "forged-prefix",
        "temps": [temp_rel],
        "folders": [],
        "files": [{
            "path": "Saved/foreign.pdf",
            "sha256": sha,
            "identity": null,
            "temp": temp_rel,
        }],
    });
    write_save_journal(
        &vault,
        &format!("save-{pid}-0123456789abcdef.json"),
        &record,
    );

    let fresh = reopen_recovered(&app_data);
    assert!(
        vault.join("Saved/foreign.pdf").is_file(),
        "recovery must preserve a foreign file that only shares a prefix with a temp"
    );
    assert_eq!(read_file(&vault.join("Saved/foreign.pdf")), foreign);
    assert!(!vault.join(&temp_rel).exists(), "listed temp is removed");
    assert!(journal_names(&vault).is_empty(), "journal is finished");
    drop(fresh);
}

#[test]
fn recover_pdf_save_skips_a_journal_named_for_another_process() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-recover-name-pid");
    let (app_data, vault) = prepare_empty_vault(&temp);
    let pid = exited_pid();
    let wrong_pid = if pid == u32::MAX { 1 } else { pid + 1 };
    let nonce = "1123456789abcdef";
    let temp_rel = format!(".ligpit/.ligpit-tmp-{pid}-{nonce}");
    let bytes = b"INVENTED-JOURNAL-NAME-BYTES".to_vec();
    write_file(&vault.join(&temp_rel), &bytes);
    write_file(&vault.join("Saved/keep.pdf"), &bytes);
    let sha = ligpit_lib::fsops::sha256_file(&vault.join(&temp_rel)).expect("temp sha");
    let record = serde_json::json!({
        "version": 1,
        "host": current_host(),
        "pid": pid,
        "job_id": "forged-name-pid",
        "temps": [temp_rel],
        "folders": [],
        "files": [{
            "path": "Saved/keep.pdf",
            "sha256": sha,
            "identity": null,
            "temp": temp_rel,
        }],
    });
    let journal_name = format!("save-{wrong_pid}-{nonce}.json");
    write_save_journal(&vault, &journal_name, &record);

    let fresh = reopen_recovered(&app_data);
    assert_eq!(read_file(&vault.join("Saved/keep.pdf")), bytes);
    assert_eq!(read_file(&vault.join(&temp_rel)), bytes);
    assert_eq!(
        journal_names(&vault),
        vec![journal_name],
        "a journal whose file name does not match its pid is left alone"
    );
    drop(fresh);
}

#[test]
fn recover_pdf_save_keeps_a_temp_that_belongs_to_another_process() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-recover-temp-pid");
    let (app_data, vault) = prepare_empty_vault(&temp);
    let pid = exited_pid();
    let other_pid = if pid.is_multiple_of(2) {
        pid - 1
    } else {
        pid + 1
    };
    let temp_rel = format!(".ligpit/.ligpit-tmp-{other_pid}-0123456789abcdef");
    let bytes = b"INVENTED-OTHER-PROCESS-TEMP".to_vec();
    write_file(&vault.join(&temp_rel), &bytes);
    let record = serde_json::json!({
        "version": 1,
        "host": current_host(),
        "pid": pid,
        "job_id": "forged-temp-pid",
        "temps": [temp_rel],
        "folders": [],
        "files": [],
    });
    write_save_journal(
        &vault,
        &format!("save-{pid}-0123456789abcdef.json"),
        &record,
    );

    let fresh = reopen_recovered(&app_data);
    assert_eq!(
        read_file(&vault.join(&temp_rel)),
        bytes,
        "a temp named for another process is not ours to remove"
    );
    assert!(journal_names(&vault).is_empty(), "journal is finished");
    drop(fresh);
}

#[test]
fn recover_pdf_save_removes_only_partial_files_with_its_own_pid_and_hex() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-recover-partials");
    let (app_data, vault) = prepare_empty_vault(&temp);
    let pid = exited_pid();
    let nonce = "0123456789abcdef";
    let foreign_names = [
        format!(".notes.ligpit-partial-{pid}-nothex"),
        format!(".other.ligpit-partial-{pid}-abc"),
        format!(".upper.ligpit-partial-{pid}-ABCD"),
    ];
    for name in &foreign_names {
        write_file(&vault.join("Saved").join(name), name.as_bytes());
    }
    let owned = format!(".ours.ligpit-partial-{pid}-a1b2");
    write_file(&vault.join("Saved").join(&owned), b"ours");
    let temp_rel = format!(".ligpit/.ligpit-tmp-{pid}-{nonce}");
    let record = serde_json::json!({
        "version": 1,
        "host": current_host(),
        "pid": pid,
        "job_id": "forged-partials",
        "temps": [],
        "folders": [],
        "files": [{
            "path": "Saved/missing.pdf",
            "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "identity": null,
            "temp": temp_rel,
        }],
    });
    write_save_journal(&vault, &format!("save-{pid}-{nonce}.json"), &record);

    let fresh = reopen_recovered(&app_data);
    for name in &foreign_names {
        assert_eq!(
            read_file(&vault.join("Saved").join(name)),
            name.as_bytes(),
            "foreign file {name} must survive recovery"
        );
    }
    assert!(
        !vault.join("Saved").join(&owned).exists(),
        "the save's own partial is removed"
    );
    assert!(journal_names(&vault).is_empty(), "journal is finished");
    drop(fresh);
}

#[test]
fn recover_pdf_save_finishes_when_a_created_folder_holds_a_persons_file() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-recover-folder-person");
    let (app_data, vault) = prepare_empty_vault(&temp);
    let pid = exited_pid();
    let nonce = "0123456789abcdef";
    write_file(&vault.join("Created/keep.txt"), b"person's file");
    let record = serde_json::json!({
        "version": 1,
        "host": current_host(),
        "pid": pid,
        "job_id": "forged-folder",
        "temps": [],
        "folders": ["Created"],
        "files": [],
    });
    let journal_name = format!("save-{pid}-{nonce}.json");
    write_save_journal(&vault, &journal_name, &record);

    let fresh = reopen_recovered(&app_data);
    assert_eq!(read_file(&vault.join("Created/keep.txt")), b"person's file");
    assert!(vault.join("Created").is_dir());
    assert!(
        journal_names(&vault).is_empty(),
        "a non-empty created folder finishes recovery"
    );
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    drop(fresh);
}

#[test]
fn recover_pdf_save_keeps_the_journal_when_a_created_folder_cannot_be_removed() {
    let _serial = serial();
    for (label, kind) in [
        ("permission", io::ErrorKind::PermissionDenied),
        ("in-use", io::ErrorKind::ResourceBusy),
    ] {
        let temp = temp_dir(&format!("ligpit-pdf-save-recover-folder-{label}"));
        let (app_data, vault) = prepare_empty_vault(&temp);
        let pid = exited_pid();
        let nonce = "0123456789abcdef";
        fs::create_dir(vault.join("Created")).expect("created folder");
        let record = serde_json::json!({
            "version": 1,
            "host": current_host(),
            "pid": pid,
            "job_id": "forged-folder-error",
            "temps": [],
            "folders": ["Created"],
            "files": [],
        });
        let journal_name = format!("save-{pid}-{nonce}.json");
        write_save_journal(&vault, &journal_name, &record);
        {
            let _hook = PdfSaveRemoveDirHookCleanup::new(move |path| {
                if path.file_name().and_then(|name| name.to_str()) == Some("Created") {
                    Some(io::Error::new(kind, "injected folder removal failure"))
                } else {
                    None
                }
            });
            let fresh = reopen_recovered(&app_data);
            assert!(
                vault.join("Created").is_dir(),
                "{label}: created folder remains for a retry"
            );
            assert_eq!(
                journal_names(&vault),
                vec![journal_name],
                "{label}: folder removal failure keeps the journal"
            );
            drop(fresh);
        }

        let fresh = reopen_recovered(&app_data);
        assert!(
            !vault.join("Created").exists(),
            "{label}: recovery removes the created folder after the failure clears"
        );
        assert!(
            journal_names(&vault).is_empty(),
            "{label}: recovery finishes and removes the journal"
        );
        drop(fresh);
    }
}

#[test]
fn recover_pdf_save_ignores_untrusted_journals_and_bad_entries() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-recover-untrusted");
    let (app_data, vault) = prepare_empty_vault(&temp);
    let pid = exited_pid();
    let live_pid = std::process::id();
    let expected_host = current_host();
    let make_record = |pid: u32,
                       host: &str,
                       version: u32,
                       target: &str,
                       bytes: &[u8],
                       temp_rel: &str|
     -> serde_json::Value {
        let sha = {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(bytes);
            digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        serde_json::json!({
            "version": version,
            "host": host,
            "pid": pid,
            "job_id": "forged-untrusted",
            "temps": [temp_rel],
            "folders": [],
            "files": [{
                "path": target,
                "sha256": sha,
                "identity": null,
                "temp": temp_rel,
            }],
        })
    };
    let mut kept_journals: Vec<String> = Vec::new();
    let mut add_invalid = |nonce: &str, record: &serde_json::Value, expected_kept: bool| {
        let name = format!("save-{pid}-{nonce}.json");
        write_save_journal(&vault, &name, record);
        if expected_kept {
            kept_journals.push(name);
        }
    };

    let bytes = b"INVENTED-UNTRUSTED-BYTES".to_vec();
    let temp_rel = format!(".ligpit/.ligpit-tmp-{pid}-1000000000000001");
    write_file(&vault.join("Saved/version.pdf"), &bytes);
    add_invalid(
        "1000000000000001",
        &make_record(
            pid,
            &expected_host,
            2,
            "Saved/version.pdf",
            &bytes,
            &temp_rel,
        ),
        true,
    );
    write_file(&vault.join("Saved/host.pdf"), &bytes);
    add_invalid(
        "2000000000000002",
        &make_record(
            pid,
            "some-other-host",
            1,
            "Saved/host.pdf",
            &bytes,
            &temp_rel,
        ),
        true,
    );
    write_file(&vault.join("Saved/live.pdf"), &bytes);
    let live_name = format!("save-{live_pid}-3000000000000003.json");
    write_save_journal(
        &vault,
        &live_name,
        &make_record(
            live_pid,
            &expected_host,
            1,
            "Saved/live.pdf",
            &bytes,
            &temp_rel,
        ),
    );
    kept_journals.push(live_name);
    write_file(&vault.join("Saved/zero.pdf"), &bytes);
    let zero_name = "save-0-4000000000000004.json".to_string();
    write_save_journal(
        &vault,
        &zero_name,
        &make_record(0, &expected_host, 1, "Saved/zero.pdf", &bytes, &temp_rel),
    );
    kept_journals.push(zero_name);
    let malformed_name = format!("save-{pid}-5000000000000005.json");
    write_file(&vault.join(".ligpit").join(&malformed_name), b"{not json");
    kept_journals.push(malformed_name);
    let oversized_name = format!("save-{pid}-6000000000000006.json");
    write_file(
        &vault.join(".ligpit").join(&oversized_name),
        &vec![b' '; 300 * 1024],
    );
    kept_journals.push(oversized_name);

    #[cfg(unix)]
    {
        let symlink_name = format!("save-{pid}-7000000000000007.json");
        write_file(&vault.join("Saved/symlink.pdf"), &bytes);
        let real = temp.path().join("real-journal.json");
        write_file(
            &real,
            &serde_json::to_vec(&make_record(
                pid,
                &expected_host,
                1,
                "Saved/symlink.pdf",
                &bytes,
                &temp_rel,
            ))
            .expect("real journal json"),
        );
        std::os::unix::fs::symlink(&real, vault.join(".ligpit").join(&symlink_name))
            .expect("symlink journal");
        kept_journals.push(symlink_name);
    }

    let outside = temp.path().join("outside.pdf");
    write_file(&outside, &bytes);
    write_file(&vault.join("Saved/bad-sha.pdf"), &bytes);
    let bad_entries_name = format!("save-{pid}-8000000000000008.json");
    let bad_entries = serde_json::json!({
        "version": 1,
        "host": expected_host,
        "pid": pid,
        "job_id": "forged-bad-entries",
        "temps": [],
        "folders": [],
        "files": [
            {
                "path": "../outside.pdf",
                "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "identity": null,
                "temp": temp_rel,
            },
            {
                "path": "Saved/bad-sha.pdf",
                "sha256": "not-a-sha",
                "identity": null,
                "temp": temp_rel,
            },
        ],
    });
    write_save_journal(&vault, &bad_entries_name, &bad_entries);

    let fresh = reopen_recovered(&app_data);
    for target in [
        "Saved/version.pdf",
        "Saved/host.pdf",
        "Saved/live.pdf",
        "Saved/zero.pdf",
        "Saved/bad-sha.pdf",
    ] {
        assert_eq!(read_file(&vault.join(target)), bytes, "{target} survives");
    }
    assert_eq!(read_file(&outside), bytes);
    #[cfg(unix)]
    assert_eq!(read_file(&vault.join("Saved/symlink.pdf")), bytes);
    let mut journals = journal_names(&vault);
    kept_journals.sort();
    assert_eq!(journals, kept_journals, "untrusted journals are left alone");
    assert!(
        !journals.iter().any(|name| name == &bad_entries_name),
        "a finished journal with only invalid entries is removed"
    );
    journals.clear();
    drop(fresh);
}

#[test]
fn save_pdfs_rollback_keeps_an_outside_folder_created_after_planning() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-outside-folder-race");
    let (state, vault) = quiet_state(&temp);
    let source = build_text_pages(&["RACE-FOLDER"]);
    write_pdfs(&vault, &[("Inbox/source.pdf", source)]);
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let writes = Arc::new(AtomicUsize::new(0));
    let hook_writes = Arc::clone(&writes);
    let hook_vault = vault.clone();
    let _replace_hook = {
        struct HookGuard;
        impl Drop for HookGuard {
            fn drop(&mut self) {
                ligpit_lib::metadata::testing::clear_replace_hook();
            }
        }
        ligpit_lib::metadata::testing::set_replace_hook(move |path| {
            let is_journal = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("save-") && name.ends_with(".json"));
            if !is_journal {
                return None;
            }
            let count = hook_writes.fetch_add(1, Ordering::SeqCst) + 1;
            if count == 2 {
                fs::create_dir_all(hook_vault.join("Outside")).expect("outside folder");
            }
            if count == 4 {
                return Some(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected journal permission failure",
                ));
            }
            None
        });
        HookGuard
    };

    let request = vec![file("out.pdf", "Outside", vec![page(&source_id, 0, 0)])];
    assert_eq!(
        code_of(state.save_pdfs(&request, "job-outside-folder")),
        "saveFailed"
    );
    assert!(
        vault.join("Outside").is_dir(),
        "a folder created by someone else after planning must survive rollback"
    );
    assert!(!vault.join("Outside/out.pdf").exists());
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    let papers = state.list_pdfs().expect("list PDFs");
    assert!(!papers.iter().any(|paper| paper.name == "out.pdf"));
}

#[test]
fn save_pdfs_rollback_finishes_when_a_created_folder_holds_a_persons_file() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-rollback-folder-person");
    let (state, vault) = quiet_state(&temp);
    let state = Arc::new(state);
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["BEFORE"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let gate = ligpit_lib::commands::testing::pause_next_pdf_save_before_source_check(
        "job-rollback-folder-person",
    );
    let files = vec![file(
        "saved.pdf",
        "Rolled/WithPerson",
        vec![page(&source_id, 0, 0)],
    )];
    let worker_state = Arc::clone(&state);
    let worker =
        std::thread::spawn(move || worker_state.save_pdfs(&files, "job-rollback-folder-person"));
    assert!(
        gate.wait_started(WAIT_TIMEOUT),
        "save did not reach source check"
    );
    write_file(&vault.join("Rolled/WithPerson/keep.txt"), b"person's file");
    write_file(
        &vault.join("Inbox/source.pdf"),
        &build_text_pages(&["AFTER"]),
    );
    gate.release();
    let result = worker.join().expect("save thread finishes");
    assert_eq!(code_of(result), "fileMoved");
    assert!(!vault.join("Rolled/WithPerson/saved.pdf").exists());
    assert_eq!(
        read_file(&vault.join("Rolled/WithPerson/keep.txt")),
        b"person's file"
    );
    assert!(vault.join("Rolled/WithPerson").is_dir());
    assert!(
        journal_names(&vault).is_empty(),
        "a created folder left with a person's file finishes the rollback"
    );
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn save_pdfs_rollback_keeps_the_journal_when_a_created_folder_cannot_be_removed() {
    let _serial = serial();
    for (label, kind) in [
        ("permission", io::ErrorKind::PermissionDenied),
        ("in-use", io::ErrorKind::ResourceBusy),
    ] {
        let temp = temp_dir(&format!("ligpit-pdf-save-rollback-folder-{label}"));
        let (state, vault) = quiet_state(&temp);
        let state = Arc::new(state);
        write_pdfs(
            &vault,
            &[("Inbox/source.pdf", build_text_pages(&["BEFORE"]))],
        );
        rebuild_and_wait(&state);
        let source_id = id_named(&state, "source.pdf");
        open_id(&state, &source_id);

        let gate = ligpit_lib::commands::testing::pause_next_pdf_save_before_source_check(
            "job-rollback-folder-error",
        );
        let files = vec![file("saved.pdf", "Blocked", vec![page(&source_id, 0, 0)])];
        let worker_state = Arc::clone(&state);
        let worker =
            std::thread::spawn(move || worker_state.save_pdfs(&files, "job-rollback-folder-error"));
        assert!(
            gate.wait_started(WAIT_TIMEOUT),
            "{label}: save did not reach source check"
        );
        let _hook = PdfSaveRemoveDirHookCleanup::new(move |path| {
            if path.file_name().and_then(|name| name.to_str()) == Some("Blocked") {
                Some(io::Error::new(kind, "injected folder removal failure"))
            } else {
                None
            }
        });
        write_file(
            &vault.join("Inbox/source.pdf"),
            &build_text_pages(&["AFTER"]),
        );
        gate.release();
        let result = worker.join().expect("save thread finishes");
        assert_eq!(code_of(result), "fileMoved");
        assert!(!vault.join("Blocked/saved.pdf").exists());
        assert_eq!(
            journal_names(&vault).len(),
            1,
            "{label}: folder removal failure keeps the journal"
        );
        assert!(
            !leftovers(&vault).is_empty(),
            "{label}: kept temp for a later cleanup"
        );
    }
}

#[test]
fn rebuild_index_waits_for_a_paused_pdf_save() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-rebuild-wait");
    let app_data = temp.path().join("app-data");
    let vault = temp.path().join("Vault");
    let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
    state.vault_choose(&vault).expect("choose vault");
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["REBUILD-WAIT"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let gate =
        ligpit_lib::commands::testing::pause_next_pdf_save_before_source_check("job-rebuild-wait");
    let files = vec![file("saved.pdf", "Race", vec![page(&source_id, 0, 0)])];
    let save_state = Arc::clone(&state);
    let saver = std::thread::spawn(move || save_state.save_pdfs(&files, "job-rebuild-wait"));
    if !gate.wait_started(WAIT_TIMEOUT) {
        gate.release();
        let _ = saver.join();
        panic!("save did not pause while holding the storage lock");
    }

    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let rebuild_state = Arc::clone(&state);
    let rebuilder = std::thread::spawn(move || {
        let result = rebuild_state.rebuild_index().map(|_| ()).map_err(|_| ());
        let _ = done_tx.send(result);
    });
    let early = done_rx.recv_timeout(Duration::from_millis(750));
    gate.release();
    let save_result = saver.join().expect("save finishes");
    rebuilder.join().expect("rebuild finishes");
    let rebuild_result = match early {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            done_rx.recv().expect("rebuild result after save releases")
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            panic!("rebuild thread ended without a result")
        }
    };
    assert!(
        matches!(early, Err(std::sync::mpsc::RecvTimeoutError::Timeout)),
        "rebuild must wait while a save holds the storage lock"
    );
    assert_eq!(save_result.expect("save succeeds"), vec!["saved.pdf"]);
    assert!(rebuild_result.is_ok(), "rebuild succeeds");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let papers = state.list_pdfs().expect("list PDFs");
    assert_eq!(
        papers
            .iter()
            .filter(|paper| paper.name == "saved.pdf")
            .count(),
        1,
        "the saved file is indexed once"
    );
    assert_eq!(
        papers
            .iter()
            .filter(|paper| paper.name == "source.pdf")
            .count(),
        1
    );
    assert!(vault.join("Race/saved.pdf").is_file());
    assert!(journal_names(&vault).is_empty());
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
}

#[test]
fn reserve_fallback_records_the_destination_identity_before_writing() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-reserve-journal");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["RESERVE-JOURNAL"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let _cleanup = FaultCleanup;
    ligpit_lib::fsops::testing::set_publish_strategy(
        ligpit_lib::fsops::testing::PublishStrategy::ForceReserveFallback,
    );
    let seen = Arc::new(Mutex::new((false, false, false, 0u64)));
    let seen_hook = Arc::clone(&seen);
    let hook_vault = vault.clone();
    ligpit_lib::fsops::testing::set_fault(move |point| {
        if point == ligpit_lib::fsops::testing::FaultPoint::AfterReserveCreate {
            let journal_path = journal_paths(&hook_vault)
                .into_iter()
                .next()
                .expect("save journal exists while reserving");
            let record: serde_json::Value =
                serde_json::from_slice(&read_file(&journal_path)).expect("journal json");
            let entry = &record["files"][0];
            let placeholder = hook_vault.join("Saved/reserved.pdf");
            let len = fs::symlink_metadata(&placeholder)
                .map(|meta| meta.len())
                .unwrap_or(0);
            *seen_hook.lock().unwrap_or_else(|p| p.into_inner()) = (
                !entry["identity"].is_null(),
                entry["reserved"].as_bool().unwrap_or(false),
                placeholder.is_file(),
                len,
            );
        }
        None
    });

    let request = vec![file("reserved.pdf", "Saved", vec![page(&source_id, 0, 0)])];
    assert_eq!(
        state
            .save_pdfs(&request, "job-reserve-journal")
            .expect("reserve fallback saves"),
        vec!["reserved.pdf"]
    );
    let (identity_seen, reserved_seen, placeholder_seen, placeholder_len) =
        *seen.lock().unwrap_or_else(|p| p.into_inner());
    assert!(
        identity_seen,
        "the journal records the reserved file's identity before writing bytes"
    );
    assert!(reserved_seen, "the journal marks the file as reserved");
    assert!(placeholder_seen);
    assert_eq!(placeholder_len, 0, "the placeholder has no bytes yet");
    assert_eq!(
        state.undo_pdf_save("job-reserve-journal").expect("undo"),
        vec!["reserved.pdf"]
    );
    assert!(!vault.join("Saved").exists());
}

#[test]
fn reserve_rollback_retries_an_unfinished_file_that_could_not_be_removed() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-reserve-rollback-retry");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["BEFORE"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let _cleanup = FaultCleanup;
    ligpit_lib::fsops::testing::set_publish_strategy(
        ligpit_lib::fsops::testing::PublishStrategy::ForceReserveFallback,
    );
    ligpit_lib::fsops::testing::set_fault(|point| {
        if point == ligpit_lib::fsops::testing::FaultPoint::AfterReserveCreate {
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "injected reserve failure",
            ))
        } else {
            None
        }
    });
    let target = vault.join("Saved/unfinished.pdf");
    let attempts = Arc::new(AtomicUsize::new(0));
    let hook_attempts = Arc::clone(&attempts);
    let hook_target = target.clone();
    ligpit_lib::fsops::testing::set_remove_file_hook(move |path| {
        if path == hook_target {
            let attempt = hook_attempts.fetch_add(1, Ordering::SeqCst) + 1;
            if attempt <= 2 {
                return Some(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected sharing failure",
                ));
            }
        }
        None
    });

    let request = vec![file(
        "unfinished.pdf",
        "Saved",
        vec![page(&source_id, 0, 0)],
    )];
    let error = state
        .save_pdfs(&request, "job-reserve-retry")
        .expect_err("reserve failure stops the save");
    assert_eq!(error.code, "saveFailed");
    assert!(
        !target.exists(),
        "rollback retries removing the unfinished reserved file"
    );
    assert!(!vault.join("Saved").exists(), "created folder is removed");
    assert!(
        journal_names(&vault).is_empty(),
        "finished rollback removes journal"
    );
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    assert!(
        attempts.load(Ordering::SeqCst) >= 3,
        "rollback made another removal attempt"
    );
}

#[test]
fn reserve_rollback_keeps_journal_and_temps_when_unfinished_file_stays() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-reserve-rollback-kept");
    let (state, vault) = quiet_state(&temp);
    let app_data = temp.path().join("app-data");
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["BEFORE"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let _cleanup = FaultCleanup;
    ligpit_lib::fsops::testing::set_publish_strategy(
        ligpit_lib::fsops::testing::PublishStrategy::ForceReserveFallback,
    );
    ligpit_lib::fsops::testing::set_fault(|point| {
        if point == ligpit_lib::fsops::testing::FaultPoint::AfterReserveCreate {
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "injected reserve failure",
            ))
        } else {
            None
        }
    });
    let target = vault.join("Saved/unfinished.pdf");
    let attempts = Arc::new(AtomicUsize::new(0));
    let hook_attempts = Arc::clone(&attempts);
    let hook_target = target.clone();
    ligpit_lib::fsops::testing::set_remove_file_hook(move |path| {
        if path == hook_target {
            let attempt = hook_attempts.fetch_add(1, Ordering::SeqCst) + 1;
            if attempt <= 3 {
                return Some(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "injected sharing failure",
                ));
            }
        }
        None
    });

    let request = vec![file(
        "unfinished.pdf",
        "Saved",
        vec![page(&source_id, 0, 0)],
    )];
    let error = state
        .save_pdfs(&request, "job-reserve-kept")
        .expect_err("reserve failure stops the save");
    assert_eq!(error.code, "saveFailed");
    assert!(
        attempts.load(Ordering::SeqCst) >= 3,
        "rollback tried to remove the unfinished file again"
    );
    assert!(target.is_file(), "the unfinished file remains");
    assert_eq!(
        journal_names(&vault).len(),
        1,
        "an incomplete rollback keeps the journal"
    );
    assert!(
        !leftovers(&vault).is_empty(),
        "an incomplete rollback keeps its temps"
    );

    retire_journal_for_recovery(&vault);
    ligpit_lib::fsops::testing::clear();
    drop(state);
    let fresh = AppState::new(&app_data, Arc::new(QuietEngine));
    assert!(fresh.wait_until_ocr_idle(WAIT_TIMEOUT));
    assert!(
        !target.exists(),
        "recovery removes the unfinished reserved file"
    );
    assert!(!vault.join("Saved").exists(), "recovery removes the folder");
    assert!(
        journal_names(&vault).is_empty(),
        "recovery finishes the kept journal"
    );
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
    drop(fresh);
}

#[test]
fn reserve_rollback_never_touches_another_file_with_the_same_name() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-save-reserve-rollback-other");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(
        &vault,
        &[("Inbox/source.pdf", build_text_pages(&["BEFORE"]))],
    );
    rebuild_and_wait(&state);
    let source_id = id_named(&state, "source.pdf");
    open_id(&state, &source_id);

    let _cleanup = FaultCleanup;
    ligpit_lib::fsops::testing::set_publish_strategy(
        ligpit_lib::fsops::testing::PublishStrategy::ForceReserveFallback,
    );
    ligpit_lib::fsops::testing::set_fault(|point| {
        if point == ligpit_lib::fsops::testing::FaultPoint::AfterReserveCreate {
            Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "injected reserve failure",
            ))
        } else {
            None
        }
    });
    let target = vault.join("Saved/unfinished.pdf");
    let moved_aside = vault.join("Saved/moved-aside.pdf");
    let hook_target = target.clone();
    let hook_moved = moved_aside.clone();
    let replacement_bytes = b"INVENTED PERSON FILE".to_vec();
    let hook_bytes = replacement_bytes.clone();
    let replaced = Arc::new(AtomicBool::new(false));
    let hook_replaced = Arc::clone(&replaced);
    ligpit_lib::fsops::testing::set_remove_file_hook(move |path| {
        if path == hook_target && !hook_replaced.swap(true, Ordering::SeqCst) {
            fs::rename(&hook_target, &hook_moved).expect("move reserved file aside");
            fs::write(&hook_target, &hook_bytes).expect("write person's file");
            return Some(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "injected failure after replacement",
            ));
        }
        None
    });

    let request = vec![file(
        "unfinished.pdf",
        "Saved",
        vec![page(&source_id, 0, 0)],
    )];
    let error = state
        .save_pdfs(&request, "job-reserve-other")
        .expect_err("reserve failure stops the save");
    assert_eq!(error.code, "saveFailed");
    assert!(
        replaced.load(Ordering::SeqCst),
        "the test replaced the file"
    );
    assert_eq!(
        read_file(&target),
        replacement_bytes,
        "rollback must not touch a file with another identity"
    );
    let _ = fs::remove_file(&moved_aside);
}
