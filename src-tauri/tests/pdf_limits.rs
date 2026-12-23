//! Slow PDF limits: one pathological paper must fail plainly and not hold up
//! another paper or leave a helper process behind.

mod common;

use common::{temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, GenericImageView, Rgb, RgbImage};
use ligpit_lib::commands::AppState;
use ligpit_lib::db::Db;
use ligpit_lib::metadata;
use ligpit_lib::ocr::queue::{OcrFileState, OcrQueue};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use ligpit_lib::pdf::{self, PdfError};
use ligpit_lib::vault;
use lopdf::{dictionary, Document, Object, Stream};
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

static PDF_TEST_LOCK: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    PDF_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct TestGuard;

impl Drop for TestGuard {
    fn drop(&mut self) {
        pdf::testing::reset_operation_timeout();
        pdf::testing::reset_ready_delay();
        pdf::testing::reset_cache_idle_timeout();
        pdf::testing::clear_cached_document();
    }
}

struct MockEngine {
    calls: AtomicUsize,
}

impl OcrEngine for MockEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(OcrOutput {
            text: "FASTPAPER 4321".to_string(),
            lines: vec![OcrLine {
                text: "FASTPAPER 4321".to_string(),
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

fn synthetic_png(seed: u8) -> Vec<u8> {
    let image = RgbImage::from_fn(24, 24, |x, y| Rgb([seed, (x * 7) as u8, (y * 5) as u8]));
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("synthetic PNG encodes");
    cursor.into_inner()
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

fn text_pdf(text: &str) -> Vec<u8> {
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
    let content = format!("BT /F1 18 Tf 72 720 Td ({escaped}) Tj ET");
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

fn max_render_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"0 0 0 rg 0 0 72 72 re f".to_vec(),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "MediaBox" => vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(100_000),
            Object::Integer(100_000),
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

/// A tiny compressed PDF whose page draws many long lines. PDFium renders it
/// extremely slowly at 250 dpi even though the file is only a few kilobytes.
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

fn queue_fixture(prefix: &str) -> (tempfile::TempDir, std::path::PathBuf, Arc<Db>) {
    let temp = temp_dir(prefix);
    let vault_root = temp.path().join("Vault");
    vault::create_vault(&vault_root).expect("vault");
    let db = Arc::new(Db::open(temp.path().join("app-data")).expect("db"));
    (temp, vault_root, db)
}

fn row_for(db: &Db, rel_path: &str) -> ligpit_lib::db::FileRow {
    db.files()
        .expect("files")
        .into_iter()
        .find(|row| row.vault_rel_path == rel_path)
        .expect("row")
}

#[test]
fn slow_pdf_fails_plainly_without_stopping_another_paper() {
    let _serial = serial();
    let _guard = TestGuard;
    let (_temp, vault_root, db) = queue_fixture("ligpit-slow-pdf");

    let slow_bytes = slow_page_pdf(12_000);
    assert!(
        slow_bytes.len() < 8 * 1024,
        "the slow test PDF should stay small, was {} bytes",
        slow_bytes.len()
    );
    let slow_path = vault_root.join("Inbox").join("slow.pdf");
    write_file(&slow_path, &slow_bytes);
    let fast_path = vault_root.join("Inbox").join("fast.png");
    write_file(&fast_path, &synthetic_png(7));
    vault::rebuild_index(&vault_root, &db).expect("rebuild");

    pdf::testing::set_operation_timeout(Duration::from_millis(500));
    let engine = Arc::new(MockEngine {
        calls: AtomicUsize::new(0),
    });
    let started = Instant::now();
    let queue = OcrQueue::with_engine(
        &vault_root,
        Arc::clone(&db),
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
    )
    .expect("queue");

    let mut fast_done = None;
    let mut slow_failed = None;
    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        let fast_state = row_for(&db, "Inbox/fast.png").ocr_state;
        let slow_state = row_for(&db, "Inbox/slow.pdf").ocr_state;
        if fast_done.is_none() && fast_state == "done" {
            fast_done = Some(started.elapsed());
        }
        if slow_state == "failed" {
            slow_failed = Some(started.elapsed());
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        queue.wait_until_idle(WAIT_TIMEOUT),
        "queue should become idle after the slow paper ends"
    );
    let fast_done = fast_done.expect("the fast paper finishes");
    let slow_failed = slow_failed.expect("the slow paper ends as failed");
    assert!(
        fast_done < slow_failed,
        "the fast paper finished at {fast_done:?}, only after the slow one failed at {slow_failed:?}"
    );
    assert_eq!(row_for(&db, "Inbox/fast.png").ocr_state, "done");
    let slow_row = row_for(&db, "Inbox/slow.pdf");
    assert_eq!(slow_row.ocr_state, "failed");
    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        1,
        "only the fast picture reached the OCR engine"
    );
    let record = metadata::read_ocr_record(&vault_root, &slow_row.sha256)
        .expect("read")
        .expect("failed record");
    assert_eq!(record.state, "failed");
    assert!(record.text.is_empty());
    let snapshot = queue.progress();
    assert_eq!(snapshot.running, 0);
    assert!(
        snapshot
            .files
            .iter()
            .any(|file| file.rel_path == "Inbox/slow.pdf" && file.state == OcrFileState::Failed),
        "{snapshot:?}"
    );
    assert_eq!(
        pdf::testing::active_sessions(),
        0,
        "timed-out PDF helper processes must be killed and reaped"
    );
    drop(queue);

    pdf::testing::set_operation_timeout(Duration::from_millis(500));
    let rendered = pdf::render_page(&slow_bytes, 0, ligpit_lib::ocr::PDF_RENDER_DPI);
    assert!(
        matches!(rendered, Err(PdfError::TimedOut)),
        "a slow page picture must end in a timeout, got {rendered:?}"
    );
    assert_eq!(
        pdf::testing::active_sessions(),
        0,
        "a timed-out page render must not leave a helper behind"
    );
    let extracted = pdf::extract_pages(&slow_bytes).expect("text layer is empty but readable");
    assert_eq!(extracted.len(), 1);
    assert!(extracted[0].trim().is_empty());
    assert_eq!(pdf::testing::active_sessions(), 0);
}

#[test]
fn slow_reading_paper_retries_once_with_a_new_helper_then_fails() {
    let _serial = serial();
    let _guard = TestGuard;
    let (_temp, vault_root, db) = queue_fixture("ligpit-slow-retry");
    let slow_path = vault_root.join("Inbox").join("slow.pdf");
    write_file(&slow_path, &slow_page_pdf(12_000));
    vault::rebuild_index(&vault_root, &db).expect("rebuild");

    pdf::testing::reset_sessions_started();
    pdf::testing::set_operation_timeout(Duration::from_millis(300));
    let engine = Arc::new(MockEngine {
        calls: AtomicUsize::new(0),
    });
    let started = Instant::now();
    let queue = OcrQueue::with_engine(
        &vault_root,
        Arc::clone(&db),
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
    )
    .expect("queue");
    assert!(queue.wait_until_idle(Duration::from_secs(10)));
    assert_eq!(row_for(&db, "Inbox/slow.pdf").ocr_state, "failed");
    assert_eq!(
        pdf::testing::sessions_started(),
        2,
        "a timed-out reading must be tried once more with a new helper"
    );
    assert!(
        started.elapsed() >= Duration::from_millis(500),
        "two attempts should each wait for the 300 ms limit: {:?}",
        started.elapsed()
    );
    assert_eq!(pdf::testing::active_sessions(), 0);
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn slow_helper_start_is_not_counted_against_the_pdf_limit() {
    let _serial = serial();
    let _guard = TestGuard;
    let (_temp, vault_root, db) = queue_fixture("ligpit-slow-start");
    let bytes = text_pdf("Slow start paper 5151");
    let path = vault_root.join("Inbox").join("start.pdf");
    write_file(&path, &bytes);
    vault::rebuild_index(&vault_root, &db).expect("rebuild");

    pdf::testing::set_operation_timeout(Duration::from_millis(250));
    pdf::testing::set_ready_delay(Duration::from_millis(500));
    let engine = Arc::new(MockEngine {
        calls: AtomicUsize::new(0),
    });
    let started = Instant::now();
    let queue = OcrQueue::with_engine(
        &vault_root,
        Arc::clone(&db),
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
    )
    .expect("queue");
    assert!(queue.wait_until_idle(Duration::from_secs(10)));
    let row = row_for(&db, "Inbox/start.pdf");
    assert_eq!(
        row.ocr_state, "done",
        "a slow helper start must not make a good PDF unreadable"
    );
    assert!(
        started.elapsed() >= Duration::from_millis(450),
        "the helper ready delay should really have happened: {:?}",
        started.elapsed()
    );
    drop(queue);

    pdf::testing::set_operation_timeout(Duration::from_millis(250));
    pdf::testing::set_ready_delay(Duration::from_millis(500));
    let image = pdf::render_page(&bytes, 0, 72).expect("slow start page render works");
    assert_eq!((image.width(), image.height()), (612, 792));
    assert_eq!(pdf::testing::active_sessions(), 1);
}

#[test]
fn large_page_picture_fits_the_response_limit() {
    let _serial = serial();
    let _guard = TestGuard;
    let bytes = max_render_pdf();
    let image = pdf::render_page(&bytes, 0, 250).expect("maximum allowed page renders");
    let pixels = u64::from(image.width()) * u64::from(image.height());
    assert!(pixels <= pdf::MAX_RENDER_PIXELS);
    assert_eq!(pixels, pdf::MAX_RENDER_PIXELS);
    assert_eq!(pixels * 4, 49_000_000);
    assert_eq!((image.width(), image.height()), (3500, 3500));
    drop(image);
    pdf::testing::clear_cached_document();
    assert_eq!(pdf::testing::active_sessions(), 0);
}

#[test]
fn page_pictures_reuse_last_document_helper_and_end_it() {
    let _serial = serial();
    let _guard = TestGuard;
    let first = text_pdf("First document 6161");
    let second = text_pdf("Second document 6262");

    pdf::testing::reset_sessions_started();
    let page0 = pdf::render_page(&first, 0, 72).expect("first render");
    let first_pid = pdf::testing::last_session_pid();
    let page1 = pdf::render_page(&first, 0, 72).expect("second render");
    assert_eq!(page0.dimensions(), page1.dimensions());
    assert_eq!(
        pdf::testing::sessions_started(),
        1,
        "the same open document reuses its live helper"
    );
    assert_eq!(pdf::testing::last_session_pid(), first_pid);
    assert_eq!(pdf::testing::active_sessions(), 1);
    let opened = pdf::open(&first).expect("open uses the cached document");
    assert_eq!(
        opened,
        ligpit_lib::pdf::PdfOpen::Ok(ligpit_lib::pdf::PdfDocumentInfo { pages: 1 })
    );
    assert_eq!(pdf::testing::sessions_started(), 1);

    let _other = pdf::render_page(&second, 0, 72).expect("other document render");
    assert_eq!(pdf::testing::sessions_started(), 2);
    assert_ne!(pdf::testing::last_session_pid(), first_pid);
    assert_eq!(
        pdf::testing::active_sessions(),
        1,
        "keeping the last document leaves at most one helper alive"
    );

    pdf::testing::set_cache_idle_timeout(Duration::from_millis(150));
    let deadline = Instant::now() + Duration::from_secs(3);
    while pdf::testing::active_sessions() != 0 {
        assert!(
            Instant::now() < deadline,
            "idle document helper should end by itself"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(pdf::testing::active_sessions(), 0);
}

#[test]
fn cache_watcher_sleeps_while_idle_and_wakes_once_at_the_timeout() {
    let _serial = serial();
    let _guard = TestGuard;
    let bytes = text_pdf("Watcher timing paper 6363");

    let _ = pdf::render_page(&bytes, 0, 72).expect("warm render");
    pdf::testing::clear_cached_document();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !pdf::testing::cache_watcher_is_empty() {
        assert!(
            Instant::now() < deadline,
            "cache watcher should settle with no document"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let idle_wakes = pdf::testing::cache_watcher_wakes();
    let idle_timeouts = pdf::testing::cache_watcher_timeouts();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        pdf::testing::cache_watcher_wakes(),
        idle_wakes,
        "cache watcher must not wake while there is no document"
    );
    assert_eq!(
        pdf::testing::cache_watcher_timeouts(),
        idle_timeouts,
        "cache watcher must not time out while there is no document"
    );

    pdf::testing::set_cache_idle_timeout(Duration::from_millis(120));
    let expiries = pdf::testing::cache_watcher_expiries();
    let _ = pdf::render_page(&bytes, 0, 72).expect("cached render");
    let deadline = Instant::now() + Duration::from_secs(3);
    while pdf::testing::active_sessions() != 0 || !pdf::testing::cache_watcher_is_empty() {
        assert!(
            Instant::now() < deadline,
            "idle cached document should end by itself"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        pdf::testing::cache_watcher_expiries(),
        expiries + 1,
        "the idle document should be ended once"
    );
    assert_eq!(
        pdf::testing::cache_watcher_timeouts(),
        idle_timeouts + 1,
        "one timeout wake-up should end the idle document"
    );
    let after = pdf::testing::cache_watcher_wakes();
    assert_eq!(
        after,
        idle_wakes + 2,
        "one wake to arm the timer and one for the timeout"
    );
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        pdf::testing::cache_watcher_wakes(),
        after,
        "cache watcher must not wake again after the document is ended"
    );
}

#[test]
fn vault_close_ends_cached_page_helper() {
    let _serial = serial();
    let _guard = TestGuard;
    let temp = temp_dir("ligpit-pdf-cache-close");
    let app_data = temp.path().join("app-data");
    let vault_root = temp.path().join("Vault");
    let state = AppState::new(
        &app_data,
        Arc::new(MockEngine {
            calls: AtomicUsize::new(0),
        }),
    );
    state.vault_choose(&vault_root).expect("choose vault");
    write_file(
        &vault_root.join("Inbox").join("paper.pdf"),
        &text_pdf("Cache close paper 7171"),
    );
    state.rebuild_index().expect("rebuild");
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));
    let id = state.list_inbox().expect("inbox")[0].id;
    pdf::testing::reset_sessions_started();
    assert_eq!(state.get_page_count(id).expect("page count"), 1);
    let image = state.get_page_image(id, 0, 1800).expect("page picture");
    assert!(image.width > 0);
    assert_eq!(
        pdf::testing::sessions_started(),
        1,
        "page count and page picture of the same PDF share one helper"
    );
    assert_eq!(pdf::testing::active_sessions(), 1);
    drop(state);
    assert_eq!(
        pdf::testing::active_sessions(),
        0,
        "closing the Vault ends its cached page helper"
    );
}

#[cfg(target_os = "macos")]
fn process_alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn wait_until_gone(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !process_alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    !process_alive(pid)
}

#[cfg(target_os = "macos")]
#[test]
#[ignore]
#[allow(clippy::zombie_processes)]
fn pdf_helper_middle_parent() {
    use std::io::Write;
    pdf::testing::set_operation_timeout(Duration::from_secs(60));
    let slow = slow_page_pdf(12_000);
    let _worker = std::thread::spawn(move || {
        let _ = pdf::render_page(&slow, 0, 250);
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut pid = 0u32;
    while Instant::now() < deadline {
        pid = pdf::testing::last_session_pid();
        if pid != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_ne!(pid, 0, "busy helper should start");
    println!("PDF_HELPER_PID {pid}");
    let _ = std::io::stdout().flush();
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn pdf_helper_exits_when_parent_is_force_killed() {
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().expect("test executable");
    let mut middle = Command::new(exe)
        .args([
            "--exact",
            "pdf_helper_middle_parent",
            "--ignored",
            "--nocapture",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn middle parent");
    let stdout = middle.stdout.take().expect("middle stdout");
    let mut reader = std::io::BufReader::new(stdout);
    let mut helper_pid = 0u32;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut line = String::new();
    while Instant::now() < deadline {
        line.clear();
        let read = reader.read_line(&mut line).expect("read middle stdout");
        if read == 0 {
            break;
        }
        if let Some(rest) = line.trim().strip_prefix("PDF_HELPER_PID ") {
            helper_pid = rest.parse().expect("helper pid number");
            break;
        }
    }
    assert_ne!(helper_pid, 0, "middle parent should report the helper pid");
    assert!(process_alive(helper_pid), "helper should be alive first");
    let status = Command::new("/bin/kill")
        .args(["-9", &middle.id().to_string()])
        .status()
        .expect("kill middle parent");
    assert!(status.success());
    let _ = middle.wait();
    assert!(
        wait_until_gone(helper_pid, Duration::from_secs(5)),
        "busy pdf helper {helper_pid} outlived its killed parent"
    );
}
