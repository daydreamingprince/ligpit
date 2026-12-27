//! Measures opening, drawing, saving, splitting, joining and undoing large PDFs.
//! Every page and name below is invented in test code. Run with:
//! `cargo test --locked --test measure_pdf_large -- --ignored --nocapture`

mod common;

use common::pdf_clean_fixtures::{add_helvetica, page_object, save, stream_text};
use common::{temp_dir, write_file, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::commands::pdftools::{NewPdfFile, NewPdfPage};
use ligpit_lib::commands::{AppState, CommandError};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::pdf;
use ligpit_lib::trash::{Trash, TrashError};
use lopdf::{dictionary, Document, Object, Stream};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PICTURE_EDGE_PX: u32 = 340;
const SAVE_FOLDER: &str = "Out";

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
}

impl Trash for FakeTrash {
    fn can_trash(&self, _path: &Path) -> bool {
        true
    }

    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or(TrashError::Unavailable)?;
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

#[derive(Clone, Copy)]
enum Shape {
    Text,
    Images { width: i64, height: i64 },
}

fn invented_pdf(pages: usize, shape: Shape, tag: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let mut kids = Vec::with_capacity(pages);
    match shape {
        Shape::Text => {
            let font = add_helvetica(&mut doc);
            let resources = doc.add_object(dictionary! {
                "Font" => dictionary! { "F1" => font },
            });
            for index in 0..pages {
                let content = doc.add_object(stream_text(&format!(
                    "BT /F1 18 Tf 72 720 Td (Invented {tag} page {index} of {pages}) Tj ET"
                )));
                let page = doc.add_object(page_object(
                    pages_id,
                    Some(Object::Reference(resources)),
                    Object::Reference(content),
                    None,
                ));
                kids.push(Object::Reference(page));
            }
        }
        Shape::Images { width, height } => {
            let pixel_len = width as usize * height as usize * 3;
            let tag_seed = tag.bytes().fold(0u64, |acc, byte| {
                acc.wrapping_mul(131).wrapping_add(byte as u64)
            });
            let font = add_helvetica(&mut doc);
            for index in 0..pages {
                let mut pixels = vec![0u8; pixel_len];
                let mut state =
                    tag_seed ^ (index as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
                for chunk in pixels.chunks_exact_mut(8) {
                    state = state
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    chunk.copy_from_slice(&state.to_le_bytes());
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
                let resources = doc.add_object(dictionary! {
                    "XObject" => dictionary! { "Im0" => image },
                    "Font" => dictionary! { "F1" => font },
                });
                // A short text layer and a small drawing rectangle keep the
                // background code reader from turning every page into an
                // image while these measurements run.
                let content = doc.add_object(stream_text(&format!(
                    "q 40 0 0 40 286 376 cm /Im0 Do Q BT /F1 4 Tf 6 6 Td (Invented text layer page {index} of {pages} alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec romeo sierra tango) Tj ET"
                )));
                let page = doc.add_object(page_object(
                    pages_id,
                    Some(Object::Reference(resources)),
                    Object::Reference(content),
                    None,
                ));
                kids.push(Object::Reference(page));
            }
        }
    }
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => pages as i64,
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

fn id_named(state: &AppState, name: &str) -> String {
    state
        .list_pdfs()
        .expect("list PDFs")
        .into_iter()
        .find(|paper| paper.name == name)
        .unwrap_or_else(|| panic!("no listed PDF named {name}"))
        .id
}

fn page(paper: &str, index: usize) -> NewPdfPage {
    NewPdfPage {
        paper: paper.to_string(),
        index,
        turn: 0,
    }
}

fn new_file(name: &str, pages: Vec<NewPdfPage>) -> NewPdfFile {
    NewPdfFile {
        name: name.to_string(),
        folder: SAVE_FOLDER.to_string(),
        pages,
    }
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

fn total_rss_kb() -> Option<u64> {
    let parent = rss_kb(std::process::id())?;
    let helper_pid = pdf::worker::testing::last_session_pid();
    let helper = if helper_pid == 0 {
        0
    } else {
        rss_kb(helper_pid).unwrap_or(0)
    };
    Some(parent + helper)
}

fn helper_rss_kb() -> u64 {
    let helper_pid = pdf::worker::testing::last_session_pid();
    if helper_pid == 0 {
        0
    } else {
        rss_kb(helper_pid).unwrap_or(0)
    }
}

struct RssSampler {
    stop: Arc<AtomicBool>,
    peak_kb: Arc<AtomicU64>,
    peak_parent_kb: Arc<AtomicU64>,
    peak_helper_kb: Arc<AtomicU64>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl RssSampler {
    fn start() -> Self {
        let parent = rss_kb(std::process::id()).unwrap_or(0);
        let helper = helper_rss_kb();
        let stop = Arc::new(AtomicBool::new(false));
        let peak_kb = Arc::new(AtomicU64::new(parent + helper));
        let peak_parent_kb = Arc::new(AtomicU64::new(parent));
        let peak_helper_kb = Arc::new(AtomicU64::new(helper));
        let thread_stop = Arc::clone(&stop);
        let thread_peak = Arc::clone(&peak_kb);
        let thread_parent = Arc::clone(&peak_parent_kb);
        let thread_helper = Arc::clone(&peak_helper_kb);
        let handle = std::thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                let parent = rss_kb(std::process::id()).unwrap_or(0);
                let helper = helper_rss_kb();
                thread_peak.fetch_max(parent + helper, Ordering::SeqCst);
                thread_parent.fetch_max(parent, Ordering::SeqCst);
                thread_helper.fetch_max(helper, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(15));
            }
        });
        Self {
            stop,
            peak_kb,
            peak_parent_kb,
            peak_helper_kb,
            handle: Some(handle),
        }
    }

    fn stop(mut self) -> (u64, u64, u64) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        (
            self.peak_kb.load(Ordering::SeqCst),
            self.peak_parent_kb.load(Ordering::SeqCst),
            self.peak_helper_kb.load(Ordering::SeqCst),
        )
    }
}

struct Measurement<T> {
    result: Result<T, CommandError>,
    ms: f64,
    before_kb: Option<u64>,
    after_kb: Option<u64>,
    peak_kb: u64,
    peak_parent_kb: u64,
    peak_helper_kb: u64,
}

fn measure<T>(work: impl FnOnce() -> Result<T, CommandError>) -> Measurement<T> {
    let before_kb = total_rss_kb();
    let sampler = RssSampler::start();
    let started = Instant::now();
    let result = work();
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    let (peak_kb, peak_parent_kb, peak_helper_kb) = sampler.stop();
    let after_kb = total_rss_kb();
    Measurement {
        result,
        ms,
        before_kb,
        after_kb,
        peak_kb,
        peak_parent_kb,
        peak_helper_kb,
    }
}

fn mb(kb: Option<u64>) -> f64 {
    kb.unwrap_or(0) as f64 / 1024.0
}

fn saved_bytes(vault: &Path, names: &[String]) -> u64 {
    names
        .iter()
        .filter_map(|name| fs::metadata(vault.join(SAVE_FOLDER).join(name)).ok())
        .map(|meta| meta.len())
        .sum()
}

fn print_step<T>(
    scenario: &str,
    op: &str,
    measured: &Measurement<T>,
    detail: impl FnOnce(&T) -> String,
    skipped: impl FnOnce(&CommandError) -> String,
) {
    let rss = format!(
        "rss_before_mb={:.1} rss_after_mb={:.1} peak_rss_mb={:.1} peak_parent_mb={:.1} peak_helper_mb={:.1}",
        mb(measured.before_kb),
        mb(measured.after_kb),
        measured.peak_kb as f64 / 1024.0,
        measured.peak_parent_kb as f64 / 1024.0,
        measured.peak_helper_kb as f64 / 1024.0,
    );
    match &measured.result {
        Ok(value) => println!(
            "scenario={scenario} op={op} ok=true code=ok ms={:.1} {rss} {}",
            measured.ms,
            detail(value),
        ),
        Err(error) => println!(
            "scenario={scenario} op={op} ok=false code={} ms={:.1} {rss} {}",
            error.code,
            measured.ms,
            skipped(error),
        ),
    }
}

fn clear_trash(root: &Path) {
    let _ = fs::remove_dir_all(root);
    let _ = fs::create_dir_all(root);
}

fn measure_undo(scenario: &str, op: &str, state: &AppState, trash: &Path, job_id: &str) -> bool {
    let measured = measure(|| state.undo_pdf_save(job_id));
    let ok = measured.result.is_ok();
    print_step(
        scenario,
        op,
        &measured,
        |names| format!("taken={}", names.len()),
        |_| String::new(),
    );
    if ok {
        clear_trash(trash);
    }
    ok
}

fn measure_save_and_undo(
    scenario: &str,
    op: &str,
    state: &AppState,
    vault: &Path,
    trash: &Path,
    files: &[NewPdfFile],
    job_id: &str,
) {
    let measured = measure(|| state.save_pdfs(files, job_id));
    let saved = match &measured.result {
        Ok(names) => Some(names.clone()),
        Err(_) => None,
    };
    print_step(
        scenario,
        op,
        &measured,
        |names| format!("files={} bytes={}", names.len(), saved_bytes(vault, names)),
        |_| String::new(),
    );
    if saved.is_some() {
        assert!(
            state.wait_until_ocr_idle(WAIT_TIMEOUT),
            "OCR queue idle after save"
        );
        measure_undo(scenario, &format!("undo_{op}"), state, trash, job_id);
    }
}

fn run_scenario(label: &str, pages: usize, shape: Shape) {
    let temp = temp_dir(&format!("ligpit-pdf-large-{label}"));
    let trash_dir = temp.path().join("fake-trash");
    fs::create_dir_all(&trash_dir).expect("fake Trash folder");
    let app_data = temp.path().join("app-data");
    let vault = temp.path().join("Vault");
    let state = AppState::new_with_trash(
        &app_data,
        Arc::new(QuietEngine),
        Arc::new(FakeTrash {
            root: trash_dir.clone(),
        }),
    );
    state.vault_choose(&vault).expect("choose vault");

    let main_name = format!("2026-12-28_Invented_{label}_paper.pdf");
    let companion_name = format!("2026-12-28_Invented_{label}_companion.pdf");
    let main_path = vault.join(format!("Inbox/{main_name}"));
    write_fixture_in_child(&main_path, label, pages, shape);
    let main_file_bytes = fs::metadata(&main_path).expect("fixture size").len() as usize;
    let companion_bytes = invented_pdf(2, Shape::Text, "companion");
    let companion_file_bytes = companion_bytes.len();
    write_file(
        &vault.join(format!("Inbox/{companion_name}")),
        &companion_bytes,
    );
    drop(companion_bytes);
    state.rebuild_index().expect("rebuild index");
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "OCR queue idle after index"
    );
    let main_id = id_named(&state, &main_name);
    let companion_id = id_named(&state, &companion_name);
    pdf::worker::testing::clear_cached_document();
    println!(
        "scenario={label} pages={pages} file_bytes={main_file_bytes} companion_pages=2 companion_bytes={companion_file_bytes}"
    );

    let opened = measure(|| state.open_pdf(&main_id, None));
    print_step(
        label,
        "open",
        &opened,
        |value| format!("pages={}", value.pages.len()),
        |error| format!("message={:?}", error.message),
    );
    let open_ok = match &opened.result {
        Ok(value) => {
            assert_eq!(value.pages.len(), pages);
            true
        }
        Err(_) => false,
    };
    let open_code = match &opened.result {
        Ok(_) => "ok".to_string(),
        Err(error) => error.code.clone(),
    };
    drop(opened);
    if !open_ok {
        for op in [
            "picture",
            "save_all_but_one",
            "save_split_five",
            "join_second",
            "undo",
        ] {
            println!("scenario={label} op={op} skipped=open_refused code={open_code}");
        }
        return;
    }

    let picture = measure(|| state.get_pdf_page_image(&main_id, 0, PICTURE_EDGE_PX));
    print_step(
        label,
        "picture",
        &picture,
        |image| format!("png_bytes={}", image.bytes.len()),
        |_| String::new(),
    );

    let all_but_one = vec![new_file(
        "invented-all-but-one.pdf",
        (0..pages - 1).map(|index| page(&main_id, index)).collect(),
    )];
    measure_save_and_undo(
        label,
        "save_all_but_one",
        &state,
        &vault,
        &trash_dir,
        &all_but_one,
        &format!("{label}-save-all-but-one"),
    );

    let mut split = Vec::with_capacity(5);
    for part in 0..5 {
        let start = part * pages / 5;
        let end = (part + 1) * pages / 5;
        split.push(new_file(
            &format!("invented-split-{}.pdf", part + 1),
            (start..end).map(|index| page(&main_id, index)).collect(),
        ));
    }
    measure_save_and_undo(
        label,
        "save_split_five",
        &state,
        &vault,
        &trash_dir,
        &split,
        &format!("{label}-split-five"),
    );

    state.open_pdf(&companion_id, None).expect("open companion");
    let mut join_pages: Vec<NewPdfPage> = (0..pages).map(|index| page(&main_id, index)).collect();
    join_pages.extend((0..2).map(|index| page(&companion_id, index)));
    let joined = vec![new_file("invented-joined.pdf", join_pages)];
    measure_save_and_undo(
        label,
        "join_second",
        &state,
        &vault,
        &trash_dir,
        &joined,
        &format!("{label}-join-second"),
    );

    let _ = state.close_pdfs(&[main_id, companion_id]);
}

fn shape_env(shape: Shape) -> String {
    match shape {
        Shape::Text => "text".to_string(),
        Shape::Images { width, height } => format!("images:{width}:{height}"),
    }
}

fn write_fixture_in_child(path: &Path, label: &str, pages: usize, shape: Shape) {
    let exe = std::env::current_exe().expect("test executable");
    let status = std::process::Command::new(exe)
        .args([
            "--exact",
            "write_invented_fixture",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("LIGPIT_MEASURE_FIXTURE_PATH", path)
        .env("LIGPIT_MEASURE_FIXTURE_TAG", label)
        .env("LIGPIT_MEASURE_FIXTURE_PAGES", pages.to_string())
        .env("LIGPIT_MEASURE_FIXTURE_SHAPE", shape_env(shape))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("fixture writer runs");
    assert!(status.success(), "fixture writer succeeds");
}

#[test]
#[ignore = "measurement fixture writer; started by the measuring tests"]
fn write_invented_fixture() {
    let Ok(path) = std::env::var("LIGPIT_MEASURE_FIXTURE_PATH") else {
        return;
    };
    let tag = std::env::var("LIGPIT_MEASURE_FIXTURE_TAG").expect("fixture tag");
    let pages: usize = std::env::var("LIGPIT_MEASURE_FIXTURE_PAGES")
        .expect("fixture pages")
        .parse()
        .expect("fixture pages number");
    let shape = match std::env::var("LIGPIT_MEASURE_FIXTURE_SHAPE").expect("fixture shape") {
        value if value == "text" => Shape::Text,
        value => {
            let parts: Vec<i64> = value
                .strip_prefix("images:")
                .expect("fixture shape prefix")
                .split(':')
                .map(|part| part.parse().expect("fixture image side"))
                .collect();
            Shape::Images {
                width: parts[0],
                height: parts[1],
            }
        }
    };
    let bytes = invented_pdf(pages, shape, &tag);
    write_file(Path::new(&path), &bytes);
}

#[test]
#[ignore = "measurement harness; run with --ignored --nocapture"]
fn measure_500_text_pages() {
    run_scenario("text-500", 500, Shape::Text);
}

#[test]
#[ignore = "measurement harness; run with --ignored --nocapture"]
fn measure_300_scanned_pages() {
    run_scenario(
        "scans-300",
        300,
        Shape::Images {
            width: 480,
            height: 480,
        },
    );
}

#[test]
#[ignore = "measurement harness; run with --ignored --nocapture"]
fn measure_40_large_picture_pages() {
    run_scenario(
        "photos-40",
        40,
        Shape::Images {
            width: 1300,
            height: 1300,
        },
    );
}

#[test]
#[ignore = "measurement harness; run with --ignored --nocapture"]
fn measure_180_scanned_pages_under_limit() {
    run_scenario(
        "scans-180",
        180,
        Shape::Images {
            width: 480,
            height: 480,
        },
    );
}

#[test]
#[ignore = "measurement harness; run with --ignored --nocapture"]
fn measure_cancel_180_scanned_pages() {
    use ligpit_lib::commands::testing::{
        clear_pdf_save_stages, pause_next_pdf_save_at, PdfSaveStage,
    };

    let pages = 180usize;
    let label = "scans-180";
    let temp = temp_dir("ligpit-pdf-large-cancel");
    let app_data = temp.path().join("app-data");
    let vault = temp.path().join("Vault");
    let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
    state.vault_choose(&vault).expect("choose vault");
    let main_name = format!("2026-12-28_Invented_{label}_paper.pdf");
    let main_path = vault.join(format!("Inbox/{main_name}"));
    write_fixture_in_child(
        &main_path,
        label,
        180,
        Shape::Images {
            width: 480,
            height: 480,
        },
    );
    let file_bytes = fs::metadata(&main_path).expect("fixture size").len();
    state.rebuild_index().expect("rebuild index");
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "OCR queue idle after index"
    );
    let main_id = id_named(&state, &main_name);
    pdf::worker::testing::clear_cached_document();
    let opened = measure(|| state.open_pdf(&main_id, None));
    print_step(
        label,
        "cancel_setup_open",
        &opened,
        |value| format!("pages={}", value.pages.len()),
        |error| format!("message={:?}", error.message),
    );
    assert!(opened.result.is_ok(), "fixture must open");
    drop(opened);
    println!("scenario={label} op=cancel_setup file_bytes={file_bytes}");

    for stage in [
        PdfSaveStage::Checking,
        PdfSaveStage::Writing,
        PdfSaveStage::Placing,
        PdfSaveStage::Rechecking,
        PdfSaveStage::Finishing,
    ] {
        let job = format!("measure-cancel-{stage:?}");
        let gate = pause_next_pdf_save_at(&job, stage);
        let files = vec![new_file(
            "invented-cancel.pdf",
            (0..pages).map(|index| page(&main_id, index)).collect(),
        )];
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
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let code = match &result {
            Ok(_) => "ok".to_string(),
            Err(error) => error.code.clone(),
        };
        let folder_gone = !vault.join(SAVE_FOLDER).exists();
        let journals: Vec<String> = fs::read_dir(vault.join(".ligpit"))
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.file_name().to_string_lossy().to_string())
                    .filter(|name| name.starts_with("save-") && name.ends_with(".json"))
                    .collect()
            })
            .unwrap_or_default();
        let indexed = state
            .list_pdfs()
            .expect("list PDFs")
            .iter()
            .any(|paper| paper.name == "invented-cancel.pdf");
        println!(
            "scenario={label} op=cancel_at_{stage:?} ok={} code={code} ms={ms:.1} cleanup_folder_gone={folder_gone} journals={} indexed={indexed}",
            result.is_err(),
            journals.len(),
        );
        assert!(result.is_err(), "{stage:?}: cancel must return an error");
        assert_eq!(code, "cancelled", "{stage:?}");
        assert!(folder_gone, "{stage:?}: saved file must be cleaned up");
        assert!(journals.is_empty(), "{stage:?}: journal must be removed");
        assert!(!indexed, "{stage:?}: cancelled file must not be indexed");
        clear_pdf_save_stages(&job);
    }
    let _ = state.close_pdfs(&[main_id]);
}
