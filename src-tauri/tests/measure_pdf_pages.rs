//! Measures listing, opening and drawing the first pages of long PDFs.
//! Every page below is invented in test code. Run with:
//! `cargo test --locked --test measure_pdf_pages -- --ignored --nocapture`

mod common;

use common::{temp_dir, write_file, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::commands::AppState;
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::pdf;
use lopdf::{dictionary, Document, Object, Stream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PICTURES: usize = 48;
const PICTURE_EDGE_PX: u32 = 340;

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

fn many_page_doc(pages: usize) -> Document {
    let mut doc = Document::with_version("1.7");
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 18 Tf 72 720 Td (Invented PDF pages measurement) Tj ET".to_vec(),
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
    doc
}

fn many_page_pdf(pages: usize) -> Vec<u8> {
    let mut doc = many_page_doc(pages);
    save_pdf(&mut doc)
}

fn large_pdf(pages: usize, target_bytes: usize) -> Vec<u8> {
    let mut doc = many_page_doc(pages);
    let base_len = save_pdf(&mut doc.clone()).len();
    let pad_len = target_bytes.saturating_sub(base_len + 1024);
    doc.add_object(Stream::new(dictionary! {}, vec![b'x'; pad_len]));
    let bytes = save_pdf(&mut doc);
    assert!(
        bytes.len() + 4096 >= target_bytes && bytes.len() <= target_bytes + 4096,
        "invented large PDF is {} bytes, wanted about {target_bytes}",
        bytes.len()
    );
    bytes
}

fn quiet_state(temp: &tempfile::TempDir) -> (AppState, PathBuf) {
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(&app_data, std::sync::Arc::new(QuietEngine));
    state.vault_choose(&vault_root).expect("choose vault");
    (state, vault_root)
}

fn rebuild_and_wait(state: &AppState) {
    state.rebuild_index().expect("rebuild index");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT), "OCR queue idle");
}

#[cfg(unix)]
fn rss_kb(pid: u32) -> Option<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

#[cfg(not(unix))]
fn rss_kb(_pid: u32) -> Option<u64> {
    None
}

fn total_rss_kb(helper_pid: u32) -> Option<u64> {
    let parent = rss_kb(std::process::id())?;
    let helper = if helper_pid == 0 {
        0
    } else {
        rss_kb(helper_pid).unwrap_or(0)
    };
    Some(parent + helper)
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn measure(pages: usize) {
    let temp = temp_dir(&format!("ligpit-pdf-measure-{pages}"));
    let (state, vault) = quiet_state(&temp);
    let name = format!("2026-12-28_Invented_long-{pages}-page-paper.pdf");
    let rel = format!("Inbox/{name}");
    let bytes = many_page_pdf(pages);
    write_file(&vault.join(&rel), &bytes);
    rebuild_and_wait(&state);

    let listed_at = Instant::now();
    let listed = state.list_pdfs().expect("list PDFs");
    let list_time = listed_at.elapsed();
    let paper = listed
        .iter()
        .find(|paper| paper.name == name)
        .expect("measured paper is listed");
    assert_eq!(paper.pages, None, "first list comes from the index alone");
    let states = state
        .paper_states(std::slice::from_ref(&paper.id))
        .expect("probe shown row");
    assert_eq!(states[0].pages, Some(pages));

    // Measure opening without the helper the list probe left behind.
    pdf::worker::testing::clear_cached_document();
    let rss_before = total_rss_kb(0);
    let opened_at = Instant::now();
    let opened = state.open_pdf(&paper.id, None).expect("open PDF");
    let open_time = opened_at.elapsed();
    assert_eq!(opened.pages.len(), pages);
    let helper_pid = pdf::worker::testing::last_session_pid();
    let rss_after_open = total_rss_kb(helper_pid);

    let mut picture_time = Duration::ZERO;
    let mut slowest = Duration::ZERO;
    let mut decode_time = Duration::ZERO;
    let mut peak_rss = rss_after_open;
    let mut picture_bytes = 0usize;
    let first_pages = PICTURES.min(pages);
    for index in 0..first_pages {
        let started = Instant::now();
        let page = state
            .get_pdf_page_image(&paper.id, index, PICTURE_EDGE_PX)
            .expect("page picture");
        let elapsed = started.elapsed();
        picture_time += elapsed;
        slowest = slowest.max(elapsed);
        picture_bytes += page.bytes.len();
        let decoded_at = Instant::now();
        let decoded = image::load_from_memory(&page.bytes).expect("PNG decodes");
        decode_time += decoded_at.elapsed();
        assert!(decoded.width() <= PICTURE_EDGE_PX && decoded.height() <= PICTURE_EDGE_PX);
        drop(decoded);
        peak_rss = peak_rss.max(total_rss_kb(helper_pid));
    }
    drop(opened);

    let close_at = Instant::now();
    state
        .close_pdfs(std::slice::from_ref(&paper.id))
        .expect("close PDFs");
    let close_time = close_at.elapsed();
    let rss_after_close = total_rss_kb(0);

    println!(
        "pdf_pages={pages} file_bytes={} list_ms={:.2} cold_open_ms={:.2} pictures={first_pages} max_px={PICTURE_EDGE_PX} pictures_total_ms={:.2} pictures_mean_ms={:.2} pictures_slowest_ms={:.2} png_total_bytes={} decode_total_ms={:.2}",
        bytes.len(),
        ms(list_time),
        ms(open_time),
        ms(picture_time),
        ms(picture_time) / first_pages as f64,
        ms(slowest),
        picture_bytes,
        ms(decode_time),
    );
    println!(
        "pdf_pages={pages} rss_before_kb={:?} rss_after_open_kb={:?} rss_peak_pictures_kb={:?} rss_after_close_kb={:?} close_ms={:.2}",
        rss_before,
        rss_after_open,
        peak_rss,
        rss_after_close,
        ms(close_time),
    );
}

#[test]
#[ignore = "measurement harness; run with --ignored --nocapture"]
fn measure_opening_and_first_pictures_for_200_and_2000_pages() {
    for pages in [200, 2000] {
        measure(pages);
    }
}

#[test]
#[ignore = "measurement harness; run with --ignored --nocapture"]
fn measure_48_pages_of_a_100_mb_invented_pdf() {
    const PAGES: usize = 48;
    const TARGET_BYTES: usize = 100 * 1024 * 1024;
    let temp = temp_dir("ligpit-pdf-measure-100mb");
    let (state, vault) = quiet_state(&temp);
    let name = "2026-12-28_Invented_100mb-paper.pdf";
    let rel = format!("Inbox/{name}");
    let bytes = large_pdf(PAGES, TARGET_BYTES);
    write_file(&vault.join(&rel), &bytes);
    state.rebuild_index().expect("rebuild index");
    let listed = state.list_pdfs().expect("list PDFs");
    let paper = listed
        .iter()
        .find(|paper| paper.name == name)
        .expect("measured paper is listed");
    let states = state
        .paper_states(std::slice::from_ref(&paper.id))
        .expect("probe shown row");
    assert_eq!(states[0].pages, Some(PAGES));

    pdf::worker::testing::clear_cached_document();
    let opened_at = Instant::now();
    let opened = state.open_pdf(&paper.id, None).expect("open large PDF");
    let open_time = opened_at.elapsed();
    assert_eq!(opened.pages.len(), PAGES);

    let mut picture_time = Duration::ZERO;
    let mut slowest = Duration::ZERO;
    let mut picture_bytes = 0usize;
    for index in 0..PAGES {
        let started = Instant::now();
        let page = state
            .get_pdf_page_image(&paper.id, index, PICTURE_EDGE_PX)
            .expect("page picture");
        let elapsed = started.elapsed();
        picture_time += elapsed;
        slowest = slowest.max(elapsed);
        picture_bytes += page.bytes.len();
        assert!(page.bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    }
    state
        .close_pdfs(std::slice::from_ref(&paper.id))
        .expect("close PDFs");
    println!(
        "pdf_pages={PAGES} file_bytes={} open_ms={:.2} pictures={PAGES} max_px={PICTURE_EDGE_PX} pictures_total_ms={:.2} pictures_mean_ms={:.2} pictures_slowest_ms={:.2} png_total_bytes={}",
        bytes.len(),
        ms(open_time),
        ms(picture_time),
        ms(picture_time) / PAGES as f64,
        ms(slowest),
        picture_bytes,
    );
}

#[test]
#[ignore = "measurement harness; run with --ignored --nocapture"]
fn measure_time_to_first_list_for_5000_invented_pdfs() {
    const COUNT: usize = 5000;
    let temp = temp_dir("ligpit-pdf-measure-5000-list");
    let (state, vault) = quiet_state(&temp);
    let bytes = many_page_pdf(2);
    for index in 0..COUNT {
        let folder = format!("Inbox/Folder-{}", index % 50);
        let rel = format!("{folder}/2026-12-28_Invented-paper-{index:05}.pdf");
        write_file(&vault.join(&rel), &bytes);
    }
    // The index rows are written before background reading starts, just as
    // when the screen opens while readings are still queued.
    state.rebuild_index().expect("rebuild index");

    let listed_at = Instant::now();
    let listed = state.list_pdfs().expect("list PDFs");
    let list_time = listed_at.elapsed();
    assert_eq!(listed.len(), COUNT);
    assert!(listed
        .iter()
        .all(|paper| paper.pages.is_none() && !paper.locked));
    let shown = &listed[..8];
    let ids: Vec<String> = shown.iter().map(|paper| paper.id.clone()).collect();
    let probe_at = Instant::now();
    let states = state.paper_states(&ids).expect("probe shown rows");
    let probe_time = probe_at.elapsed();
    assert!(states.iter().all(|state| state.pages == Some(2)));
    println!(
        "pdf_count={COUNT} list_ms={:.2} first_shown_rows={} probe_ms={:.2}",
        ms(list_time),
        shown.len(),
        ms(probe_time)
    );
}
