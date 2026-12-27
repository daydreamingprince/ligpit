//! Saving new PDF files from chosen pages. All files are invented in test code.

mod common;

use common::pdf_clean_fixtures_more::build_text_pages;
use common::{entry_names, make_dir_link, read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::commands::pdftools::{NewPdfFile, NewPdfPage};
use ligpit_lib::commands::{AppState, CommandError, PdfSaveProgressPayload, PdfSaveProgressSink};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use lopdf::{dictionary, Document, Object, Stream};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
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

fn quiet_state(temp: &tempfile::TempDir) -> (AppState, PathBuf) {
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, Arc::new(QuietEngine));
    state.vault_choose(&vault_root).expect("choose vault");
    (state, vault_root)
}

struct FaultCleanup;

impl Drop for FaultCleanup {
    fn drop(&mut self) {
        ligpit_lib::fsops::testing::clear();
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
    assert!(
        leftovers(&vault).is_empty(),
        "leftovers: {:?}",
        leftovers(&vault)
    );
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
