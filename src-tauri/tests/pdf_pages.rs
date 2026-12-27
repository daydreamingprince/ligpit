//! Reading PDFs for the PDF pages screen: list, open, render a page and close.
//! All files are invented in test code or copied from the synthetic fixtures.

mod common;

use common::{temp_dir, write_file, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::commands::pdftools::MAX_OPEN_PDFS;
use ligpit_lib::commands::{AppState, CommandError, PageImage};
use ligpit_lib::db::{Db, FileRow};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::pdf;
use lopdf::{dictionary, Document, Object, Stream};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::SystemTime;

static PDF_PAGES_LOCK: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    PDF_PAGES_LOCK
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

fn save_pdf(doc: &mut Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("PDF saves");
    bytes
}

fn set_parent(doc: &mut Document, page_id: lopdf::ObjectId, pages_id: lopdf::ObjectId) {
    doc.get_object_mut(page_id)
        .expect("page object")
        .as_dict_mut()
        .expect("page dict")
        .set("Parent", pages_id);
}

fn many_page_pdf(pages: usize) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 18 Tf 72 720 Td (Invented PDF pages test) Tj ET".to_vec(),
    ));
    let mut page_ids = Vec::with_capacity(pages);
    for _ in 0..pages {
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
        page_ids.push(page_id);
    }
    let kids: Vec<Object> = page_ids.iter().map(|id| Object::Reference(*id)).collect();
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => kids,
        "Count" => pages as i64,
    });
    for page_id in &page_ids {
        set_parent(&mut doc, *page_id, pages_id);
    }
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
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
    // PDFium still counts this slot as a page, but cannot load it as a page.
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
        set_parent(&mut doc, page_id, pages_id);
    }
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_pdf(&mut doc)
}

fn quiet_state(temp: &tempfile::TempDir) -> (AppState, PathBuf) {
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, std::sync::Arc::new(QuietEngine));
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

fn assert_png(image: &PageImage) {
    assert!(
        image.bytes.starts_with(&[0x89, b'P', b'N', b'G']),
        "page picture should be a PNG"
    );
    let decoded = image::load_from_memory(&image.bytes).expect("PNG decodes");
    assert_eq!(decoded.width(), image.width);
    assert_eq!(decoded.height(), image.height);
    assert!(image.width > 0 && image.height > 0);
}

fn mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn file_row(rel_path: &str, meta: &fs::Metadata, sha: &str) -> FileRow {
    FileRow {
        id: 0,
        vault_rel_path: rel_path.to_string(),
        sha256: sha.to_string(),
        bytes: meta.len() as i64,
        mtime_ms: mtime_ms(meta),
        ext: "pdf".to_string(),
        shelf: None,
        year: None,
        date_text: None,
        store_text: None,
        item_text: None,
        due_date: None,
        reminder_note: None,
        state: Some("none".to_string()),
        snoozed_until: None,
        ocr_state: "done".to_string(),
        ocr_engine: None,
        rotated_deg: 0,
        filed_at_us: None,
    }
}

#[test]
fn list_pdfs_lists_pdf_papers_with_names_folders_and_states() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-list");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(
        &vault,
        &[
            (
                "Important/2026/2026-10-01_Larkspur-Walk_tenancy-letter.pdf",
                many_page_pdf(3),
            ),
            (
                "Inbox/2026-11-02_Juniper-Home_kettle-warranty.pdf",
                many_page_pdf(1),
            ),
            (
                "Bills/2026/2026-12-01_Harbour-Credit_statement.pdf",
                include_bytes!("fixtures/locked.pdf").to_vec(),
            ),
            ("Warranties/2026/broken.pdf", b"not a pdf at all".to_vec()),
            ("Bills/2026/2026-01-02_Northlight_meter-log.pdf", many_page_pdf(5001)),
            ("Receipts/2026/notes.txt", b"not a PDF".to_vec()),
        ],
    );
    rebuild_and_wait(&state);

    let listed = state.list_pdfs().expect("list PDFs");
    assert_eq!(listed.len(), 5, "only PDFs are listed: {listed:?}");
    let by_name = |name: &str| {
        listed
            .iter()
            .find(|paper| paper.name == name)
            .unwrap_or_else(|| panic!("missing {name} in {listed:?}"))
    };

    let letter = by_name("2026-10-01_Larkspur-Walk_tenancy-letter.pdf");
    assert_eq!(letter.folder, "Important/2026");
    assert_eq!(letter.pages, Some(3));
    assert!(!letter.locked);
    assert!(letter.id.parse::<i64>().is_ok());

    let warranty = by_name("2026-11-02_Juniper-Home_kettle-warranty.pdf");
    assert_eq!(warranty.folder, "Inbox");
    assert_eq!(warranty.pages, Some(1));
    assert!(!warranty.locked);

    let locked = by_name("2026-12-01_Harbour-Credit_statement.pdf");
    assert_eq!(locked.folder, "Bills/2026");
    assert_eq!(locked.pages, None);
    assert!(locked.locked);

    let broken = by_name("broken.pdf");
    assert_eq!(broken.pages, None);
    assert!(!broken.locked);

    let huge = by_name("2026-01-02_Northlight_meter-log.pdf");
    assert_eq!(huge.pages, Some(5001));
    assert!(!huge.locked);

    // The same paper keeps one id while it is listed again.
    let again = state.list_pdfs().expect("list PDFs again");
    assert_eq!(
        again
            .iter()
            .find(|paper| paper.name == letter.name)
            .map(|paper| paper.id.clone()),
        Some(letter.id.clone())
    );
}

#[test]
fn open_pdf_returns_pages_and_page_images_work() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-open");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(
        &vault,
        &[(
            "Important/2026/2026-10-01_Larkspur-Walk_tenancy-letter.pdf",
            many_page_pdf(3),
        )],
    );
    rebuild_and_wait(&state);
    let id = id_named(&state, "2026-10-01_Larkspur-Walk_tenancy-letter.pdf");

    let opened = state.open_pdf(&id, None).expect("open plain PDF");
    assert_eq!(opened.pages.len(), 3);
    for (index, page) in opened.pages.iter().enumerate() {
        assert_eq!(page.paper, id);
        assert_eq!(page.index, index);
        assert!(!page.damaged);
    }
    assert!(opened.losses.is_empty());

    let first = state
        .get_pdf_page_image(&id, 0, 200)
        .expect("page picture");
    assert_png(&first);
    assert!(first.width <= 200 && first.height <= 200);

    let last = state
        .get_pdf_page_image(&id, 2, 120)
        .expect("last page picture");
    assert_png(&last);
    assert!(last.width <= 120 && last.height <= 120);

    assert_eq!(
        code_of(state.get_pdf_page_image(&id, 0, 0)),
        "invalidSize"
    );
    assert_eq!(
        code_of(state.get_pdf_page_image(&id, 3, 120)),
        "pageOutOfRange"
    );
    assert_eq!(
        code_of(state.get_pdf_page_image("not-an-id", 0, 120)),
        "notFound"
    );
    assert_eq!(
        code_of(state.get_pdf_page_image("999999", 0, 120)),
        "notFound"
    );

    // A request larger than the allowed edge is capped.
    let capped = state
        .get_pdf_page_image(&id, 0, pdf::MAX_RENDER_EDGE_PX + 500)
        .expect("capped page picture");
    assert_png(&capped);
    assert!(capped.width <= pdf::MAX_RENDER_EDGE_PX);
    assert!(capped.height <= pdf::MAX_RENDER_EDGE_PX);
    assert_eq!(
        capped.width.max(capped.height),
        pdf::MAX_RENDER_EDGE_PX,
        "the large request should reach the edge cap"
    );

    let closed = vec![id.clone()];
    state.close_pdfs(&closed).expect("close PDF");
    assert_eq!(
        code_of(state.get_pdf_page_image(&id, 0, 120)),
        "notFound"
    );
    state.close_pdfs(&closed).expect("closing again is quiet");
}

#[test]
fn locked_pdf_opens_only_with_its_password_and_close_forgets_it() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-locked");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(
        &vault,
        &[(
            "Bills/2026/2026-12-01_Harbour-Credit_statement.pdf",
            include_bytes!("fixtures/locked.pdf").to_vec(),
        )],
    );
    rebuild_and_wait(&state);
    let id = id_named(&state, "2026-12-01_Harbour-Credit_statement.pdf");

    assert_eq!(code_of(state.open_pdf(&id, None)), "wrongPassword");
    assert_eq!(
        code_of(state.open_pdf(&id, Some("not the password"))),
        "wrongPassword"
    );
    assert_eq!(
        code_of(state.open_pdf(&id, Some("bad\0password"))),
        "wrongPassword",
        "a NUL in the password must not panic PDFium"
    );
    let too_long = "a".repeat(1025);
    assert_eq!(
        code_of(state.open_pdf(&id, Some(&too_long))),
        "wrongPassword"
    );

    let opened = state
        .open_pdf(&id, Some("ligpit-open"))
        .expect("correct password opens");
    assert_eq!(opened.pages.len(), 1);
    assert_eq!(opened.pages[0].paper, id);
    assert_eq!(opened.pages[0].index, 0);
    assert!(!opened.pages[0].damaged);

    let picture = state
        .get_pdf_page_image(&id, 0, 80)
        .expect("locked page picture");
    assert_png(&picture);
    assert_eq!(pdf::testing::active_sessions(), 1);

    let ids = vec![id.clone()];
    state.close_pdfs(&ids).expect("close locked PDF");
    assert_eq!(
        pdf::testing::active_sessions(),
        0,
        "closing PDFs ends the cached reader"
    );
    assert_eq!(
        code_of(state.get_pdf_page_image(&id, 0, 80)),
        "notFound"
    );
    assert_eq!(
        code_of(state.open_pdf(&id, Some("not the password"))),
        "wrongPassword"
    );

    // After closing, opening again needs the password again.
    let reopened = state
        .open_pdf(&id, Some("ligpit-open"))
        .expect("correct password opens again");
    assert_eq!(reopened.pages.len(), 1);
}

#[test]
fn damaged_pages_are_marked_one_by_one() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-damaged");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(
        &vault,
        &[("Medical/2026/2026-08-20_Port-Ellery_clinic-scan.pdf", damaged_page_pdf())],
    );
    rebuild_and_wait(&state);
    let id = id_named(&state, "2026-08-20_Port-Ellery_clinic-scan.pdf");
    let opened = state.open_pdf(&id, None).expect("open damaged PDF");
    assert_eq!(opened.pages.len(), 3);
    let damaged: Vec<bool> = opened.pages.iter().map(|page| page.damaged).collect();
    assert_eq!(damaged, vec![false, true, false]);

    assert_png(&state.get_pdf_page_image(&id, 0, 80).expect("first page"));
}

#[test]
fn open_pdf_refuses_unreadable_too_large_and_over_the_open_limit() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-refusals");
    let (state, vault) = quiet_state(&temp);
    let mut files = vec![
        ("Warranties/2026/broken.pdf", b"not a pdf".to_vec()),
        ("Bills/2026/meter-log.pdf", many_page_pdf(5001)),
    ];
    for index in 0..(MAX_OPEN_PDFS + 1) {
        files.push((
            Box::leak(format!("Inbox/many-{index}.pdf").into_boxed_str()),
            many_page_pdf(1),
        ));
    }
    write_pdfs(&vault, &files);
    rebuild_and_wait(&state);
    // A sparse file above the input limit, indexed with its real size and time.
    let huge_rel = "Bills/2026/oversize.pdf";
    let huge_path = vault.join(huge_rel);
    fs::create_dir_all(huge_path.parent().expect("parent")).expect("dir");
    let huge = fs::File::create(&huge_path).expect("create sparse file");
    huge.set_len(ligpit_lib::ocr::MAX_INPUT_BYTES + 1)
        .expect("set sparse length");
    drop(huge);
    let huge_meta = fs::metadata(&huge_path).expect("metadata");
    {
        let other_db = Db::open(temp.path().join("app-data")).expect("second db handle");
        other_db
            .insert_file_row(&file_row(huge_rel, &huge_meta, &"c".repeat(64)))
            .expect("insert oversize row");
    }

    let broken = id_named(&state, "broken.pdf");
    assert_eq!(code_of(state.open_pdf(&broken, None)), "pdfUnreadable");
    let meter = id_named(&state, "meter-log.pdf");
    assert_eq!(code_of(state.open_pdf(&meter, None)), "pdfTooLarge");
    let oversize = id_named(&state, "oversize.pdf");
    assert_eq!(code_of(state.open_pdf(&oversize, None)), "pdfTooLarge");

    let mut opened_ids = Vec::new();
    for index in 0..MAX_OPEN_PDFS {
        let id = id_named(&state, &format!("many-{index}.pdf"));
        state.open_pdf(&id, None).expect("open within the limit");
        opened_ids.push(id);
    }
    let extra = id_named(&state, &format!("many-{MAX_OPEN_PDFS}.pdf"));
    assert_eq!(
        code_of(state.open_pdf(&extra, None)),
        "pdfTooLarge",
        "one paper past the open limit is refused"
    );
    let first = vec![opened_ids[0].clone()];
    state.close_pdfs(&first).expect("close one paper");
    state
        .open_pdf(&extra, None)
        .expect("a closed place can be used again");
}

#[test]
fn changed_or_linked_files_are_refused_as_moved() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-moved");
    let (state, vault) = quiet_state(&temp);
    let rel = "Important/2026/letter.pdf";
    let path = vault.join(rel);
    write_pdfs(&vault, &[(rel, many_page_pdf(2)), ("Inbox/stable.pdf", many_page_pdf(1))]);
    rebuild_and_wait(&state);
    let id = id_named(&state, "letter.pdf");
    state.open_pdf(&id, None).expect("open letter");

    // Changed size after opening: the next picture refuses.
    let mut changed = fs::read(&path).expect("read");
    changed.extend_from_slice(b"\n%changed\n");
    fs::write(&path, &changed).expect("write changed");
    assert_eq!(
        code_of(state.get_pdf_page_image(&id, 0, 80)),
        "fileMoved"
    );
    assert_eq!(code_of(state.open_pdf(&id, None)), "fileMoved");

    // Same size and changed time, but different bytes: the content hash catches it.
    let stable = id_named(&state, "stable.pdf");
    state.open_pdf(&stable, None).expect("open stable");
    let stable_path = vault.join("Inbox/stable.pdf");
    let original = fs::read(&stable_path).expect("read stable");
    let original_time = fs::metadata(&stable_path)
        .expect("metadata")
        .modified()
        .expect("modified time");
    let mut same_size = original.clone();
    same_size[0] ^= 0x01;
    fs::write(&stable_path, &same_size).expect("write same-size change");
    fs::OpenOptions::new()
        .write(true)
        .open(&stable_path)
        .expect("open for time")
        .set_modified(original_time)
        .expect("restore modified time");
    assert_eq!(
        code_of(state.get_pdf_page_image(&stable, 0, 80)),
        "fileMoved"
    );
    assert_eq!(code_of(state.open_pdf(&stable, None)), "fileMoved");

    #[cfg(unix)]
    {
        // A link in place of the opened file is refused too.
        let elsewhere = temp.path().join("outside.pdf");
        fs::write(&elsewhere, many_page_pdf(2)).expect("outside copy");
        // Rebuild so the link-free original can be opened again first.
        write_file(&path, &many_page_pdf(2));
        rebuild_and_wait(&state);
        let linked = id_named(&state, "letter.pdf");
        state.open_pdf(&linked, None).expect("open rebuilt letter");
        fs::remove_file(&path).expect("remove original");
        std::os::unix::fs::symlink(&elsewhere, &path).expect("symlink");
        assert_eq!(
            code_of(state.get_pdf_page_image(&linked, 0, 80)),
            "fileMoved"
        );
        assert_eq!(code_of(state.open_pdf(&linked, None)), "fileMoved");
    }
}
