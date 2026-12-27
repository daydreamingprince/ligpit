//! Saving new PDF files from chosen pages. All files are invented in test code.

mod common;

use common::pdf_clean_fixtures_more::build_text_pages;
use common::{entry_names, make_dir_link, read_file, temp_dir, write_file, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::commands::pdftools::{NewPdfFile, NewPdfPage};
use ligpit_lib::commands::{AppState, CommandError};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use lopdf::{dictionary, Document, Object, Stream};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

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
