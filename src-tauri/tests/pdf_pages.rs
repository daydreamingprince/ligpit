//! Reading PDFs for the PDF pages screen: list, open, render a page and close.
//! All files are invented in test code or copied from the synthetic fixtures.

mod common;

use common::{temp_dir, write_file, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::commands::pdftools::{PdfLoss, MAX_OPEN_PDFS};
use ligpit_lib::commands::{AppState, CommandError, PageImage};
use ligpit_lib::db::{Db, FileRow};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::pdf;
use ligpit_lib::pdf::clean::{pdf_losses, PdfLoss as CleanLoss, PdfSource};
use lopdf::{
    dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream,
    StringFormat,
};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::{Duration, Instant, SystemTime};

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

/// A tiny compressed PDF whose page draws many long lines. PDFium renders it
/// very slowly even though the file is only a few kilobytes.
fn slow_page_pdf(lines: usize) -> Vec<u8> {
    let mut content = Vec::with_capacity(lines * 16);
    content.extend_from_slice(b"0 0 0 RG 1 w\n");
    for _ in 0..lines {
        content.extend_from_slice(b"0 0 m 600 700 l S\n");
    }
    let mut stream = Stream::new(dictionary! {}, content);
    stream.compress().expect("slow content stream compresses");
    let mut doc = Document::with_version("1.7");
    let content_id = doc.add_object(stream);
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(612),
            Object::Integer(792),
        ],
        "Resources" => dictionary! {},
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

struct PdfTestGuard;

impl Drop for PdfTestGuard {
    fn drop(&mut self) {
        pdf::testing::reset_operation_timeout();
        pdf::testing::reset_startup_timeout();
        pdf::testing::reset_ready_delay();
        pdf::testing::reset_cache_idle_timeout();
        pdf::testing::reset_clock();
        pdf::testing::reset_sessions_started();
        pdf::testing::reset_last_session_pid();
        pdf::testing::clear_cached_document();
    }
}

fn kill_helper(pid: u32) -> bool {
    #[cfg(windows)]
    let status = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .status();
    #[cfg(not(windows))]
    let status = std::process::Command::new("/bin/kill")
        .args(["-9", &pid.to_string()])
        .status();
    status.map(|status| status.success()).unwrap_or(false)
}

fn open_pdf_killing_helpers(
    state: &AppState,
    id: &str,
    password: Option<&str>,
    kills: usize,
) -> (Result<usize, CommandError>, usize) {
    let (result, killed) = std::thread::scope(|scope| {
        let id = id.to_string();
        let password = password.map(str::to_string);
        let handle = scope.spawn(move || {
            state
                .open_pdf(&id, password.as_deref())
                .map(|opened| opened.pages.len())
        });
        let mut killed = HashSet::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !handle.is_finished() {
            if killed.len() < kills && pdf::testing::active_sessions() > 0 {
                let pid = pdf::testing::last_session_pid();
                if pid != 0 && killed.insert(pid) {
                    assert!(kill_helper(pid), "kill pdf helper {pid}");
                }
            }
            assert!(Instant::now() < deadline, "PDF open should finish");
            std::thread::sleep(Duration::from_millis(2));
        }
        (handle.join().expect("open thread"), killed.len())
    });
    (result, killed)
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

fn num_array(values: &[i64]) -> Object {
    Object::Array(values.iter().map(|value| Object::Integer(*value)).collect())
}

fn one_page_shell() -> (
    Document,
    lopdf::ObjectId,
    lopdf::ObjectId,
    lopdf::ObjectId,
    lopdf::ObjectId,
) {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 18 Tf 72 720 Td (Invented PDF loss test) Tj ET".to_vec(),
    ));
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
        "Annots" => Vec::<Object>::new(),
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
    (doc, page_id, pages_id, catalog_id, font_id)
}

fn set_annots(doc: &mut Document, page_id: lopdf::ObjectId, annots: &[lopdf::ObjectId]) {
    doc.get_object_mut(page_id)
        .expect("page object")
        .as_dict_mut()
        .expect("page dict")
        .set(
            "Annots",
            annots
                .iter()
                .map(|id| Object::Reference(*id))
                .collect::<Vec<_>>(),
        );
}

fn all_losses_pdf() -> Vec<u8> {
    let (mut doc, page_id, _pages_id, catalog_id, font_id) = one_page_shell();
    let signature_id = doc.add_object(dictionary! {
        "Type" => "Sig",
        "Filter" => "Adobe.PPKLite",
        "SubFilter" => "adbe.pkcs7.detached",
        "ByteRange" => num_array(&[0, 0, 0, 0]),
        "Contents" => Object::String(vec![0; 32], StringFormat::Hexadecimal),
        "Name" => Object::string_literal("Invented Signer"),
        "Reason" => Object::string_literal("Invented test signature"),
    });
    let text_field = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::string_literal("Applicant"),
        "V" => Object::string_literal("Ada Larkspur"),
        "Rect" => num_array(&[40, 700, 240, 724]),
        "P" => page_id,
        "F" => 4,
    });
    let signature_field = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Sig",
        "T" => Object::string_literal("Signer"),
        "V" => signature_id,
        "Rect" => num_array(&[40, 650, 200, 690]),
        "P" => page_id,
        "F" => 4,
    });
    let note = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Contents" => Object::string_literal("Invented note"),
        "Rect" => num_array(&[300, 600, 320, 620]),
        "P" => page_id,
    });
    let jump = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => num_array(&[40, 620, 140, 635]),
        "Border" => num_array(&[0, 0, 0]),
        "P" => page_id,
        "A" => dictionary! {
            "S" => "GoTo",
            "D" => vec![Object::Reference(page_id), "Fit".into()],
        },
    });
    let attachment_stream = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "EmbeddedFile",
            "Subtype" => "text",
        },
        b"Invented attachment contents".to_vec(),
    ));
    let filespec = doc.add_object(dictionary! {
        "Type" => "Filespec",
        "F" => Object::string_literal("invented.txt"),
        "UF" => Object::string_literal("invented.txt"),
        "Desc" => Object::string_literal("Invented attachment"),
        "EF" => dictionary! { "F" => attachment_stream },
    });
    let names = doc.add_object(dictionary! {
        "EmbeddedFiles" => dictionary! {
            "Names" => vec![
                Object::string_literal("invented.txt"),
                Object::Reference(filespec),
            ],
        },
    });
    let outlines = doc.add_object(dictionary! { "Type" => "Outlines" });
    let outline_item = doc.add_object(dictionary! {
        "Title" => Object::string_literal("Start"),
        "Parent" => outlines,
        "Dest" => vec![Object::Reference(page_id), "Fit".into()],
    });
    doc.get_object_mut(outlines)
        .expect("outlines")
        .as_dict_mut()
        .expect("outlines dict")
        .set("First", outline_item);
    doc.get_object_mut(outlines)
        .expect("outlines")
        .as_dict_mut()
        .expect("outlines dict")
        .set("Last", outline_item);
    doc.get_object_mut(outlines)
        .expect("outlines")
        .as_dict_mut()
        .expect("outlines dict")
        .set("Count", 1);
    let struct_root = doc.add_object(dictionary! { "Type" => "StructTreeRoot" });
    let struct_elem = doc.add_object(dictionary! {
        "Type" => "StructElem",
        "S" => "Document",
        "P" => struct_root,
        "K" => Vec::<Object>::new(),
    });
    doc.get_object_mut(struct_root)
        .expect("struct root")
        .as_dict_mut()
        .expect("struct root dict")
        .set("K", vec![Object::Reference(struct_elem)]);
    let acro_form = doc.add_object(dictionary! {
        "Fields" => vec![
            Object::Reference(text_field),
            Object::Reference(signature_field),
        ],
        "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
        "DR" => dictionary! { "Font" => dictionary! { "Helv" => font_id } },
        "NeedAppearances" => true,
    });
    {
        let catalog = doc
            .get_object_mut(catalog_id)
            .expect("catalog")
            .as_dict_mut()
            .expect("catalog dict");
        catalog.set("AcroForm", acro_form);
        catalog.set("Outlines", outlines);
        catalog.set("Names", names);
        catalog.set("MarkInfo", dictionary! { "Marked" => true });
        catalog.set("StructTreeRoot", struct_root);
    }
    set_annots(
        &mut doc,
        page_id,
        &[text_field, signature_field, note, jump],
    );
    save_pdf(&mut doc)
}

fn blank_form_pdf() -> Vec<u8> {
    let (mut doc, page_id, _pages_id, catalog_id, font_id) = one_page_shell();
    let text_field = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::string_literal("Applicant"),
        "Rect" => num_array(&[40, 700, 240, 724]),
        "P" => page_id,
        "F" => 4,
    });
    let signature_field = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Sig",
        "T" => Object::string_literal("Signer"),
        "Rect" => num_array(&[40, 650, 200, 690]),
        "P" => page_id,
        "F" => 4,
    });
    let acro_form = doc.add_object(dictionary! {
        "Fields" => vec![
            Object::Reference(text_field),
            Object::Reference(signature_field),
        ],
        "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
        "DR" => dictionary! { "Font" => dictionary! { "Helv" => font_id } },
        "NeedAppearances" => true,
    });
    doc.get_object_mut(catalog_id)
        .expect("catalog")
        .as_dict_mut()
        .expect("catalog dict")
        .set("AcroForm", acro_form);
    set_annots(&mut doc, page_id, &[text_field, signature_field]);
    save_pdf(&mut doc)
}

fn link_pdf(annotation: lopdf::Dictionary) -> Vec<u8> {
    let (mut doc, page_id, _pages_id, _catalog_id, _font_id) = one_page_shell();
    let mut annotation = annotation;
    annotation.set("Type", "Annot");
    annotation.set("Subtype", "Link");
    annotation.set("Rect", num_array(&[40, 620, 140, 635]));
    annotation.set("P", page_id);
    let link = doc.add_object(annotation);
    set_annots(&mut doc, page_id, &[link]);
    save_pdf(&mut doc)
}

fn write_one_and_open(
    label: &str,
    name: &str,
    bytes: Vec<u8>,
    password: Option<&str>,
) -> Vec<PdfLoss> {
    let temp = temp_dir(label);
    let (state, vault) = quiet_state(&temp);
    write_pdfs(&vault, &[(name, bytes)]);
    rebuild_and_wait(&state);
    let id = id_named(&state, name.rsplit('/').next().unwrap_or(name));
    state.open_pdf(&id, password).expect("open PDF").losses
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
            (
                "Bills/2026/2026-01-02_Northlight_meter-log.pdf",
                many_page_pdf(5001),
            ),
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
    assert!(letter.id.parse::<i64>().is_ok());
    for paper in &listed {
        assert_eq!(paper.pages, None, "list is from the index: {paper:?}");
        assert!(!paper.locked, "list does not inspect files: {paper:?}");
    }
    let ids: Vec<String> = listed.iter().map(|paper| paper.id.clone()).collect();
    let states = state.paper_states(&ids).expect("states for listed rows");
    let state_of = |name: &str| {
        let id = &by_name(name).id;
        states
            .iter()
            .find(|state| &state.id == id)
            .unwrap_or_else(|| panic!("missing state for {name}"))
    };

    let letter_state = state_of("2026-10-01_Larkspur-Walk_tenancy-letter.pdf");
    assert_eq!(letter_state.pages, Some(3));
    assert!(!letter_state.locked);

    let warranty_state = state_of("2026-11-02_Juniper-Home_kettle-warranty.pdf");
    assert_eq!(warranty_state.pages, Some(1));
    assert!(!warranty_state.locked);

    let locked_state = state_of("2026-12-01_Harbour-Credit_statement.pdf");
    assert_eq!(
        by_name("2026-12-01_Harbour-Credit_statement.pdf").folder,
        "Bills/2026"
    );
    assert_eq!(locked_state.pages, None);
    assert!(locked_state.locked);

    let broken_state = state_of("broken.pdf");
    assert_eq!(broken_state.pages, None);
    assert!(!broken_state.locked);

    let huge_state = state_of("2026-01-02_Northlight_meter-log.pdf");
    assert_eq!(huge_state.pages, Some(5001));
    assert!(!huge_state.locked);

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

    let first = state.get_pdf_page_image(&id, 0, 200).expect("page picture");
    assert_png(&first);
    assert!(first.width <= 200 && first.height <= 200);

    let last = state
        .get_pdf_page_image(&id, 2, 120)
        .expect("last page picture");
    assert_png(&last);
    assert!(last.width <= 120 && last.height <= 120);

    assert_eq!(code_of(state.get_pdf_page_image(&id, 0, 0)), "invalidSize");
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
    assert_eq!(code_of(state.get_pdf_page_image(&id, 0, 120)), "notFound");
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
    assert_eq!(opened.losses, vec![PdfLoss::Password]);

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
    assert_eq!(code_of(state.get_pdf_page_image(&id, 0, 80)), "notFound");
    assert_eq!(
        code_of(state.open_pdf(&id, Some("not the password"))),
        "wrongPassword"
    );

    // After closing, opening again needs the password again.
    let reopened = state
        .open_pdf(&id, Some("ligpit-open"))
        .expect("correct password opens again");
    assert_eq!(reopened.pages.len(), 1);
    assert_eq!(reopened.losses, vec![PdfLoss::Password]);
}

#[test]
fn pdfium_reports_only_signatures_with_contents() {
    let signed = pdf::in_process::read_info(&all_losses_pdf(), &[]).expect("signed PDF reads");
    assert!(signed.losses.signature, "a signed PDF is reported");

    let blank = pdf::in_process::read_info(&blank_form_pdf(), &[]).expect("blank form reads");
    assert!(
        !blank.losses.signature,
        "a blank signature field is not reported as signed"
    );

    let (mut plain, _page_id, _pages_id, _catalog_id, _font_id) = one_page_shell();
    let plain_bytes = save_pdf(&mut plain);
    let plain = pdf::in_process::read_info(&plain_bytes, &[]).expect("plain PDF reads");
    assert!(
        !plain.losses.signature,
        "an unsigned PDF is not reported as signed"
    );
}

#[test]
fn losses_are_reported_for_a_pdf_that_really_has_them() {
    let _serial = serial();
    let losses = write_one_and_open(
        "ligpit-pdf-pages-all-losses",
        "Important/2026/all-losses.pdf",
        all_losses_pdf(),
        None,
    );
    assert_eq!(
        losses,
        vec![
            PdfLoss::Signature,
            PdfLoss::FilledFields,
            PdfLoss::FormFields,
            PdfLoss::Attachments,
            PdfLoss::Notes,
            PdfLoss::Bookmarks,
            PdfLoss::JumpLinks,
            PdfLoss::Tags,
        ]
    );
}

#[test]
fn a_blank_form_reports_form_fields_and_its_signature() {
    let _serial = serial();
    let losses = write_one_and_open(
        "ligpit-pdf-pages-blank-form",
        "Important/2026/blank-form.pdf",
        blank_form_pdf(),
        None,
    );
    assert_eq!(losses, vec![PdfLoss::Signature, PdfLoss::FormFields]);
}

#[test]
fn web_links_are_not_reported_as_lost() {
    let _serial = serial();
    let losses = write_one_and_open(
        "ligpit-pdf-pages-web-link",
        "Important/2026/web-link.pdf",
        link_pdf(dictionary! {
            "A" => dictionary! {
                "S" => "URI",
                "URI" => Object::string_literal("https://example.invalid/invented"),
            },
        }),
        None,
    );
    assert!(losses.is_empty(), "web links are kept, got {losses:?}");
}

#[test]
fn jump_links_with_a_direct_destination_are_reported() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-direct-jump");
    let (state, vault) = quiet_state(&temp);
    let (mut doc, page_id, _pages_id, _catalog_id, _font_id) = one_page_shell();
    let link = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => num_array(&[40, 620, 140, 635]),
        "P" => page_id,
        "Dest" => vec![Object::Reference(page_id), "Fit".into()],
    });
    set_annots(&mut doc, page_id, &[link]);
    write_pdfs(
        &vault,
        &[("Important/2026/direct-jump.pdf", save_pdf(&mut doc))],
    );
    rebuild_and_wait(&state);
    let id = id_named(&state, "direct-jump.pdf");
    assert_eq!(
        state.open_pdf(&id, None).expect("open PDF").losses,
        vec![PdfLoss::JumpLinks]
    );
}

struct LossCase {
    name: &'static str,
    bytes: Vec<u8>,
    pdfium: Vec<PdfLoss>,
    engine: Vec<CleanLoss>,
}

fn clean_loss(loss: CleanLoss) -> PdfLoss {
    match loss {
        CleanLoss::Signature => PdfLoss::Signature,
        CleanLoss::FilledFields => PdfLoss::FilledFields,
        CleanLoss::FormFields => PdfLoss::FormFields,
        CleanLoss::Attachments => PdfLoss::Attachments,
        CleanLoss::Notes => PdfLoss::Notes,
        CleanLoss::Bookmarks => PdfLoss::Bookmarks,
        CleanLoss::JumpLinks => PdfLoss::JumpLinks,
        CleanLoss::Tags => PdfLoss::Tags,
        CleanLoss::Password => PdfLoss::Password,
    }
}

fn cautious_union(pdfium: &[PdfLoss], engine: &[PdfLoss]) -> Vec<PdfLoss> {
    [
        PdfLoss::Signature,
        PdfLoss::FilledFields,
        PdfLoss::FormFields,
        PdfLoss::Attachments,
        PdfLoss::Notes,
        PdfLoss::Bookmarks,
        PdfLoss::JumpLinks,
        PdfLoss::Tags,
        PdfLoss::Password,
    ]
    .into_iter()
    .filter(|loss| pdfium.contains(loss) || engine.contains(loss))
    .collect()
}

fn loss_cases() -> Vec<LossCase> {
    let mut cases = Vec::new();

    let mut signature = one_page_shell();
    let sig = signature.0.add_object(dictionary! {
        "Type" => "Sig",
        "ByteRange" => num_array(&[0, 0, 0, 0]),
        "Contents" => Object::String(vec![1, 2, 3, 4], StringFormat::Hexadecimal),
    });
    signature
        .0
        .get_object_mut(signature.3)
        .expect("catalog")
        .as_dict_mut()
        .expect("catalog dict")
        .set("MadeUpSignatureRecord", Object::Reference(sig));
    cases.push(LossCase {
        name: "signature",
        bytes: save_pdf(&mut signature.0),
        pdfium: vec![],
        engine: vec![CleanLoss::Signature],
    });

    let mut filled = one_page_shell();
    let field = filled.0.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::string_literal("MadeUpField"),
        "V" => Object::string_literal("MadeUpAnswer"),
        "Rect" => num_array(&[40, 700, 240, 724]),
    });
    let acro = filled.0.add_object(dictionary! {
        "Fields" => vec![Object::Reference(field)],
    });
    filled
        .0
        .get_object_mut(filled.3)
        .expect("catalog")
        .as_dict_mut()
        .expect("catalog dict")
        .set("AcroForm", Object::Reference(acro));
    cases.push(LossCase {
        name: "filled-fields",
        bytes: save_pdf(&mut filled.0),
        pdfium: vec![PdfLoss::FormFields],
        engine: vec![CleanLoss::FilledFields, CleanLoss::FormFields],
    });

    let mut form = one_page_shell();
    let empty_acro = form
        .0
        .add_object(dictionary! { "Fields" => Vec::<Object>::new() });
    form.0
        .get_object_mut(form.3)
        .expect("catalog")
        .as_dict_mut()
        .expect("catalog dict")
        .set("AcroForm", Object::Reference(empty_acro));
    cases.push(LossCase {
        name: "form-fields",
        bytes: save_pdf(&mut form.0),
        pdfium: vec![PdfLoss::FormFields],
        engine: vec![],
    });

    let mut attachment = one_page_shell();
    let body = attachment.0.add_object(Stream::new(
        dictionary! { "Type" => "EmbeddedFile" },
        b"Made-up attachment body".to_vec(),
    ));
    let filespec = attachment.0.add_object(dictionary! {
        "Type" => "Filespec",
        "F" => Object::string_literal("made-up-paperclip.txt"),
        "EF" => dictionary! { "F" => body },
    });
    attachment
        .0
        .get_object_mut(attachment.3)
        .expect("catalog")
        .as_dict_mut()
        .expect("catalog dict")
        .set("AF", vec![Object::Reference(filespec)]);
    cases.push(LossCase {
        name: "attachments",
        bytes: save_pdf(&mut attachment.0),
        pdfium: vec![],
        engine: vec![CleanLoss::Attachments],
    });

    let mut note = one_page_shell();
    let sound = note.0.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Sound",
        "Rect" => num_array(&[72, 540, 96, 564]),
        "Contents" => Object::string_literal("Made-up note on a sound annotation"),
    });
    set_annots(&mut note.0, note.1, &[sound]);
    cases.push(LossCase {
        name: "notes",
        bytes: save_pdf(&mut note.0),
        pdfium: vec![],
        engine: vec![CleanLoss::Notes],
    });

    let mut bookmark = one_page_shell();
    let outlines = bookmark.0.new_object_id();
    let item = bookmark.0.add_object(dictionary! {
        "Title" => Object::string_literal("Made-up bookmark"),
        "Parent" => Object::Reference(outlines),
        "Dest" => vec![Object::Reference(bookmark.1), "Fit".into()],
    });
    bookmark.0.objects.insert(
        outlines,
        dictionary! {
            "Type" => "Outlines",
            "First" => Object::Reference(item),
            "Last" => Object::Reference(item),
            "Count" => 1,
        }
        .into(),
    );
    bookmark
        .0
        .get_object_mut(bookmark.3)
        .expect("catalog")
        .as_dict_mut()
        .expect("catalog dict")
        .set("Outlines", Object::Reference(outlines));
    cases.push(LossCase {
        name: "bookmarks",
        bytes: save_pdf(&mut bookmark.0),
        pdfium: vec![PdfLoss::Bookmarks],
        engine: vec![CleanLoss::Bookmarks],
    });

    cases.push(LossCase {
        name: "jump-links",
        bytes: link_pdf(dictionary! {
            "A" => dictionary! {
                "S" => "GoToR",
                "D" => vec![Object::string_literal("other-made-up.pdf"), "Fit".into()],
            },
        }),
        pdfium: vec![],
        engine: vec![CleanLoss::JumpLinks],
    });

    let mut tags = one_page_shell();
    let struct_root = tags
        .0
        .add_object(dictionary! { "Type" => "StructTreeRoot" });
    tags.0
        .get_object_mut(tags.3)
        .expect("catalog")
        .as_dict_mut()
        .expect("catalog dict")
        .set("StructTreeRoot", Object::Reference(struct_root));
    cases.push(LossCase {
        name: "tags",
        bytes: save_pdf(&mut tags.0),
        pdfium: vec![],
        engine: vec![CleanLoss::Tags],
    });

    let mut password = one_page_shell();
    password.0.trailer.set(
        "ID",
        Object::Array(vec![
            Object::string_literal("0123456789abcdef"),
            Object::string_literal("0123456789abcdef"),
        ]),
    );
    let encryption = {
        let version = EncryptionVersion::V2 {
            document: &password.0,
            owner_password: "made-up-owner",
            user_password: "",
            key_length: 128,
            permissions: Permissions::all(),
        };
        EncryptionState::try_from(version).expect("made-up encryption state")
    };
    password
        .0
        .encrypt(&encryption)
        .expect("made-up paper encrypts");
    password.0.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceTable;
    cases.push(LossCase {
        name: "password",
        bytes: save_pdf(&mut password.0),
        pdfium: vec![PdfLoss::Password],
        engine: vec![CleanLoss::Password],
    });

    cases
}

#[test]
fn open_pdf_losses_match_the_engine_and_the_more_cautious_wins() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-loss-union");
    let (state, vault) = quiet_state(&temp);
    let cases = loss_cases();
    for case in &cases {
        write_file(
            &vault.join(format!("Important/2026/{}.pdf", case.name)),
            &case.bytes,
        );
    }
    rebuild_and_wait(&state);

    let mut seen = Vec::new();
    for case in &cases {
        let engine = pdf_losses(&PdfSource::new(&case.bytes)).expect("engine reads its own losses");
        assert_eq!(
            engine, case.engine,
            "{}: the engine's own losses",
            case.name
        );
        let engine_as_screen: Vec<PdfLoss> = engine.into_iter().map(clean_loss).collect();
        let expected = cautious_union(&case.pdfium, &engine_as_screen);
        let id = id_named(&state, &format!("{}.pdf", case.name));
        let opened = state.open_pdf(&id, None).expect("open PDF");
        assert_eq!(
            opened.losses, expected,
            "{}: open_pdf reports the cautious union of both readers",
            case.name
        );
        for loss in case.pdfium.iter().chain(engine_as_screen.iter()) {
            if !seen.contains(loss) {
                seen.push(*loss);
            }
        }
    }

    assert_eq!(
        cautious_union(&seen, &[]),
        [
            PdfLoss::Signature,
            PdfLoss::FilledFields,
            PdfLoss::FormFields,
            PdfLoss::Attachments,
            PdfLoss::Notes,
            PdfLoss::Bookmarks,
            PdfLoss::JumpLinks,
            PdfLoss::Tags,
            PdfLoss::Password,
        ],
        "every kind of loss is covered"
    );
    assert!(
        cases
            .iter()
            .any(|case| case.pdfium.is_empty() && !case.engine.is_empty()),
        "a loss only the engine reports is still shown"
    );
    assert!(
        cases
            .iter()
            .any(|case| !case.pdfium.is_empty() && case.engine.is_empty()),
        "a loss only the reading helper reports is still shown"
    );
}

#[test]
fn damaged_pages_are_marked_one_by_one() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-damaged");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(
        &vault,
        &[(
            "Medical/2026/2026-08-20_Port-Ellery_clinic-scan.pdf",
            damaged_page_pdf(),
        )],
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
    let meter_error = state.open_pdf(&meter, None).expect_err("too many pages");
    assert_eq!(meter_error.code, "pdfTooManyPages");
    assert_eq!(
        meter_error.message,
        "This PDF has more than 5,000 pages, so it cannot be opened here. The file has not changed."
    );
    let oversize = id_named(&state, "oversize.pdf");
    let oversize_error = state.open_pdf(&oversize, None).expect_err("too big");
    assert_eq!(oversize_error.code, "pdfTooLarge");
    assert_eq!(
        oversize_error.message,
        "This PDF is bigger than 128 MB, so it cannot be opened here. The file has not changed."
    );

    let mut opened_ids = Vec::new();
    for index in 0..MAX_OPEN_PDFS {
        let id = id_named(&state, &format!("many-{index}.pdf"));
        state.open_pdf(&id, None).expect("open within the limit");
        opened_ids.push(id);
    }
    let extra = id_named(&state, &format!("many-{MAX_OPEN_PDFS}.pdf"));
    let extra_error = state
        .open_pdf(&extra, None)
        .expect_err("one paper past the open limit is refused");
    assert_eq!(extra_error.code, "tooManyPdfsOpen");
    assert_eq!(
        extra_error.message,
        "Too many PDFs are open here. Go back, choose fewer, and try again."
    );
    let first = vec![opened_ids[0].clone()];
    state.close_pdfs(&first).expect("close one paper");
    state
        .open_pdf(&extra, None)
        .expect("a closed place can be used again");
}

#[test]
fn open_pdf_retries_once_when_helper_dies_during_startup() {
    let _serial = serial();
    let _guard = PdfTestGuard;
    let temp = temp_dir("ligpit-pdf-pages-helper-dies-once");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(&vault, &[("Bills/2026/bill.pdf", many_page_pdf(2))]);
    rebuild_and_wait(&state);
    let id = id_named(&state, "bill.pdf");
    pdf::testing::clear_cached_document();
    pdf::testing::reset_sessions_started();
    pdf::testing::reset_last_session_pid();
    pdf::testing::set_ready_delay(Duration::from_millis(500));

    let (result, killed) = open_pdf_killing_helpers(&state, &id, None, 1);
    assert_eq!(killed, 1);
    assert_eq!(result.expect("a fresh helper retries the open once"), 2);
    assert_eq!(
        pdf::testing::sessions_started(),
        2,
        "exactly one fresh helper is started for the retry"
    );
    assert_eq!(pdf::testing::active_sessions(), 1);
}

#[test]
fn open_pdf_reopens_with_its_password_when_cached_helper_died() {
    let _serial = serial();
    let _guard = PdfTestGuard;
    let temp = temp_dir("ligpit-pdf-pages-cached-helper-dies");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(
        &vault,
        &[(
            "Bills/2026/locked.pdf",
            include_bytes!("fixtures/locked.pdf").to_vec(),
        )],
    );
    rebuild_and_wait(&state);
    let id = id_named(&state, "locked.pdf");
    pdf::testing::clear_cached_document();
    pdf::testing::reset_sessions_started();

    let first = state
        .open_pdf(&id, Some("ligpit-open"))
        .expect("first open caches a helper");
    assert_eq!(first.pages.len(), 1);
    assert_eq!(pdf::testing::sessions_started(), 1);
    let dead_pid = pdf::testing::last_session_pid();
    assert_ne!(dead_pid, 0);
    assert!(kill_helper(dead_pid), "kill cached pdf helper");
    std::thread::sleep(Duration::from_millis(100));

    let reopened = state
        .open_pdf(&id, Some("ligpit-open"))
        .expect("a fresh helper retries the open with the same password");
    assert_eq!(reopened.pages.len(), 1);
    assert_eq!(reopened.losses, vec![PdfLoss::Password]);
    assert_eq!(
        pdf::testing::sessions_started(),
        2,
        "the dead cached helper is replaced once"
    );
    assert_ne!(pdf::testing::last_session_pid(), dead_pid);
    assert_eq!(pdf::testing::active_sessions(), 1);
}

#[test]
fn open_pdf_answers_not_opened_when_two_helpers_die() {
    let _serial = serial();
    let _guard = PdfTestGuard;
    let temp = temp_dir("ligpit-pdf-pages-helper-dies-twice");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(&vault, &[("Bills/2026/bill.pdf", many_page_pdf(1))]);
    rebuild_and_wait(&state);
    let id = id_named(&state, "bill.pdf");
    pdf::testing::clear_cached_document();
    pdf::testing::reset_sessions_started();
    pdf::testing::reset_last_session_pid();
    pdf::testing::set_ready_delay(Duration::from_millis(500));

    let (result, killed) = open_pdf_killing_helpers(&state, &id, None, 2);
    let error = result.expect_err("open must fail after the one retry also loses its helper");
    assert_eq!(error.code, "pdfNotOpened");
    assert_eq!(
        error.message,
        "Ligpit could not open this PDF just now. Try again. The file has not changed."
    );
    assert_eq!(
        killed, 2,
        "the first try and its one retry both lost a helper"
    );
    assert_eq!(
        pdf::testing::sessions_started(),
        2,
        "no third helper starts after the one retry"
    );
    assert_eq!(pdf::testing::active_sessions(), 0);
}

#[test]
fn open_pdf_timeout_answers_not_opened_without_retry() {
    let _serial = serial();
    let _guard = PdfTestGuard;
    let temp = temp_dir("ligpit-pdf-pages-open-timeout");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(&vault, &[("Bills/2026/bill.pdf", many_page_pdf(1))]);
    rebuild_and_wait(&state);
    let id = id_named(&state, "bill.pdf");
    pdf::testing::clear_cached_document();
    pdf::testing::reset_sessions_started();
    pdf::testing::reset_last_session_pid();
    pdf::testing::set_startup_timeout(Duration::from_millis(200));
    pdf::testing::set_ready_delay(Duration::from_millis(800));

    let error = state
        .open_pdf(&id, None)
        .expect_err("a helper that never becomes ready must not open the PDF");
    assert_eq!(error.code, "pdfNotOpened");
    assert_eq!(
        error.message,
        "Ligpit could not open this PDF just now. Try again. The file has not changed."
    );
    assert_eq!(
        pdf::testing::sessions_started(),
        1,
        "a timeout is not retried"
    );
    assert_eq!(pdf::testing::active_sessions(), 0);
}

#[test]
fn damaged_pdf_stays_unreadable_and_starts_one_helper() {
    let _serial = serial();
    let _guard = PdfTestGuard;
    let temp = temp_dir("ligpit-pdf-pages-damaged-helper-count");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(
        &vault,
        &[("Warranties/2026/broken.pdf", b"not a pdf".to_vec())],
    );
    rebuild_and_wait(&state);
    let id = id_named(&state, "broken.pdf");
    pdf::testing::clear_cached_document();
    pdf::testing::reset_sessions_started();
    pdf::testing::reset_last_session_pid();

    let error = state
        .open_pdf(&id, None)
        .expect_err("a damaged PDF stays unreadable");
    assert_eq!(error.code, "pdfUnreadable");
    assert_eq!(error.message, "This PDF couldn't be read.");
    assert_eq!(
        pdf::testing::sessions_started(),
        1,
        "a genuinely damaged PDF must not start a second helper"
    );
    assert_eq!(pdf::testing::active_sessions(), 0);
}

#[test]
fn changed_or_linked_files_are_refused_as_moved() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-moved");
    let (state, vault) = quiet_state(&temp);
    let rel = "Important/2026/letter.pdf";
    let path = vault.join(rel);
    write_pdfs(
        &vault,
        &[
            (rel, many_page_pdf(2)),
            ("Inbox/stable.pdf", many_page_pdf(1)),
        ],
    );
    rebuild_and_wait(&state);
    let id = id_named(&state, "letter.pdf");
    state.open_pdf(&id, None).expect("open letter");

    // Changed size after opening: the next picture refuses.
    let mut changed = fs::read(&path).expect("read");
    changed.extend_from_slice(b"\n%changed\n");
    fs::write(&path, &changed).expect("write changed");
    assert_eq!(code_of(state.get_pdf_page_image(&id, 0, 80)), "fileMoved");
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

#[test]
fn list_pdfs_uses_index_only_and_probes_rows_on_demand() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-lazy-list");
    let (state, vault) = quiet_state(&temp);
    let cloud_rel = "Bills/2026/cloud-only.pdf";
    write_pdfs(
        &vault,
        &[
            ("Inbox/plain.pdf", many_page_pdf(3)),
            (
                "Bills/2026/locked.pdf",
                include_bytes!("fixtures/locked.pdf").to_vec(),
            ),
            (cloud_rel, many_page_pdf(4)),
        ],
    );
    rebuild_and_wait(&state);
    let listed = state.list_pdfs().expect("list PDFs from the index");
    assert_eq!(listed.len(), 3);
    for paper in &listed {
        assert_eq!(
            paper.pages, None,
            "list_pdfs must not open files: {paper:?}"
        );
        assert!(!paper.locked, "list_pdfs must not open files: {paper:?}");
    }
    let id_of = |name: &str| {
        listed
            .iter()
            .find(|paper| paper.name == name)
            .unwrap_or_else(|| panic!("missing {name}"))
            .id
            .clone()
    };
    let plain = id_of("plain.pdf");
    let locked = id_of("locked.pdf");
    let cloud = id_of("cloud-only.pdf");

    // An online-only file is not opened for the list.
    let cloud_path = vault.join(cloud_rel);
    ligpit_lib::fsops::testing::mark_cloud_placeholder_for(&cloud_path);
    let states = state
        .paper_states(&[plain.clone(), locked.clone(), cloud.clone()])
        .expect("probe visible rows");
    assert_eq!(states.len(), 3);
    assert_eq!(states[0].pages, Some(3));
    assert!(!states[0].locked);
    assert_eq!(states[1].pages, None);
    assert!(states[1].locked);
    assert_eq!(states[2].pages, None);
    assert!(!states[2].locked);
    ligpit_lib::fsops::testing::clear_cloud_placeholder_for(&cloud_path);

    // Probing only the cloud row never starts the PDF helper.
    ligpit_lib::fsops::testing::mark_cloud_placeholder_for(&cloud_path);
    pdf::testing::clear_cached_document();
    pdf::testing::reset_sessions_started();
    let skipped = state.paper_states(&[cloud]).expect("probe cloud row");
    assert_eq!(skipped[0].pages, None);
    assert!(!skipped[0].locked);
    assert_eq!(
        pdf::testing::sessions_started(),
        0,
        "a cloud placeholder must not start the PDF helper"
    );
    ligpit_lib::fsops::testing::clear_cloud_placeholder_for(&cloud_path);
}

#[test]
fn page_pictures_hash_only_when_opened_or_changed_and_reuse_the_held_document() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-hash-once");
    let (state, vault) = quiet_state(&temp);
    let rel = "Important/2026/2026-12-01_Larkspur-Walk_letter.pdf";
    let path = vault.join(rel);
    let bytes = many_page_pdf(3);
    write_pdfs(&vault, &[(rel, bytes.clone())]);
    rebuild_and_wait(&state);
    let id = id_named(&state, "2026-12-01_Larkspur-Walk_letter.pdf");

    pdf::testing::clear_cached_document();
    pdf::testing::reset_sessions_started();
    ligpit_lib::fsops::testing::reset_hash_file_calls();
    state.open_pdf(&id, None).expect("open PDF");
    assert_eq!(
        ligpit_lib::fsops::testing::hash_file_calls(),
        1,
        "opening hashes the file once"
    );
    let opened_sessions = pdf::testing::sessions_started();
    assert_eq!(opened_sessions, 1);

    ligpit_lib::fsops::testing::reset_hash_file_calls();
    pdf::testing::reset_payload_bytes_sent();
    for page in 0..3 {
        assert_png(&state.get_pdf_page_image(&id, page, 80).expect("page"));
    }
    assert_eq!(
        ligpit_lib::fsops::testing::hash_file_calls(),
        0,
        "unchanged pages must not be read and hashed again"
    );
    assert_eq!(
        pdf::testing::payload_bytes_sent(),
        0,
        "pages must use the document the helper already holds"
    );
    assert_eq!(
        pdf::testing::sessions_started(),
        opened_sessions,
        "pages must reuse the helper opened for the paper"
    );

    // Opening the same paper again asks the held helper without resending the file.
    pdf::testing::reset_payload_bytes_sent();
    ligpit_lib::fsops::testing::reset_hash_file_calls();
    state.open_pdf(&id, None).expect("open again");
    assert_eq!(
        ligpit_lib::fsops::testing::hash_file_calls(),
        1,
        "opening hashes the file again"
    );
    assert_eq!(
        pdf::testing::payload_bytes_sent(),
        0,
        "opening again must not resend bytes the helper already holds"
    );
    assert_eq!(pdf::testing::sessions_started(), opened_sessions);

    // Same size and same modified time, different bytes: changed time reveals
    // the edit and one hash confirms it.
    let original_time = fs::metadata(&path)
        .expect("metadata")
        .modified()
        .expect("modified time");
    let mut tampered = bytes.clone();
    tampered[10] ^= 0x40;
    fs::write(&path, &tampered).expect("rewrite same size");
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open for time")
        .set_modified(original_time)
        .expect("restore modified time");
    ligpit_lib::fsops::testing::reset_hash_file_calls();
    pdf::testing::reset_payload_bytes_sent();
    assert_eq!(code_of(state.get_pdf_page_image(&id, 0, 80)), "fileMoved");
    assert_eq!(
        ligpit_lib::fsops::testing::hash_file_calls(),
        1,
        "a changed file is hashed once to check its content"
    );
    assert_eq!(
        pdf::testing::payload_bytes_sent(),
        0,
        "a changed file must be refused before drawing"
    );
}

#[test]
fn page_pictures_refuse_a_file_replaced_by_a_new_file() {
    let _serial = serial();
    let temp = temp_dir("ligpit-pdf-pages-new-identity");
    let (state, vault) = quiet_state(&temp);
    let rel = "Important/2026/2026-12-01_Larkspur-Walk_letter.pdf";
    let path = vault.join(rel);
    let bytes = many_page_pdf(2);
    write_pdfs(&vault, &[(rel, bytes.clone())]);
    rebuild_and_wait(&state);
    let id = id_named(&state, "2026-12-01_Larkspur-Walk_letter.pdf");
    state.open_pdf(&id, None).expect("open PDF");

    // A new file with the same bytes and modified time still has a new identity.
    let original_time = fs::metadata(&path)
        .expect("metadata")
        .modified()
        .expect("modified time");
    let replacement = vault.join("Inbox").join("replacement.tmp");
    write_file(&replacement, &bytes);
    fs::OpenOptions::new()
        .write(true)
        .open(&replacement)
        .expect("open replacement")
        .set_modified(original_time)
        .expect("same modified time");
    fs::rename(&replacement, &path).expect("replace file");

    ligpit_lib::fsops::testing::reset_hash_file_calls();
    assert_eq!(code_of(state.get_pdf_page_image(&id, 0, 80)), "fileMoved");
    assert_eq!(
        ligpit_lib::fsops::testing::hash_file_calls(),
        1,
        "a replaced file is hashed once before refusal"
    );
}

#[test]
fn closing_while_a_page_is_drawn_returns_at_once_and_ends_the_draw() {
    let _serial = serial();
    let _guard = PdfTestGuard;
    let temp = temp_dir("ligpit-pdf-pages-close-during-draw");
    let (state, vault) = quiet_state(&temp);
    write_pdfs(
        &vault,
        &[
            ("Inbox/slow.pdf", slow_page_pdf(12_000)),
            ("Inbox/other.pdf", many_page_pdf(1)),
        ],
    );
    rebuild_and_wait(&state);
    let slow = id_named(&state, "slow.pdf");
    let other = id_named(&state, "other.pdf");
    pdf::testing::clear_cached_document();
    pdf::testing::set_operation_timeout(Duration::from_millis(3000));
    state.open_pdf(&slow, None).expect("open slow PDF");
    state.open_pdf(&other, None).expect("open other PDF");

    let draws_before = pdf::testing::render_requests_started();
    let draw_started = Instant::now();
    let state_ref = &state;
    let other_ref = &other;
    let (draw_result, close_elapsed) = std::thread::scope(|scope| {
        let slow_id = slow.clone();
        let drawing = scope.spawn(move || state_ref.get_pdf_page_image(&slow_id, 0, 250));
        let deadline = Instant::now() + Duration::from_secs(5);
        while pdf::testing::render_requests_started() <= draws_before {
            assert!(Instant::now() < deadline, "slow page draw should start");
            std::thread::sleep(Duration::from_millis(2));
        }
        let closed_at = Instant::now();
        state_ref
            .close_pdfs(std::slice::from_ref(other_ref))
            .expect("close other PDF");
        let close_elapsed = closed_at.elapsed();
        let result = drawing.join().expect("draw thread");
        (result, close_elapsed)
    });
    assert!(
        close_elapsed < Duration::from_millis(500),
        "closing while another paper draws waited {close_elapsed:?}"
    );
    assert!(
        draw_result.is_err(),
        "a draw cut off by closing must not report a picture"
    );
    assert!(
        draw_started.elapsed() < Duration::from_millis(2000),
        "a draw cut off by closing should end well before the 3 s timeout: {:?}",
        draw_started.elapsed()
    );
    let closed_at = Instant::now();
    state
        .close_pdfs(std::slice::from_ref(&slow))
        .expect("close slow PDF");
    assert!(
        closed_at.elapsed() < Duration::from_millis(500),
        "closing the drawing paper should return at once"
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while pdf::testing::active_sessions() != 0 {
        assert!(Instant::now() < deadline, "helper should end after closing");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(code_of(state.get_pdf_page_image(&slow, 0, 80)), "notFound");
}
