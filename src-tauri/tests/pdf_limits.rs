//! Slow PDF limits: one pathological paper must fail plainly and not hold up
//! another paper or leave a helper process behind.

mod common;

use common::{temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, GenericImageView, Rgb, RgbImage};
use ligpit_lib::clock::{Clock, FakeClock};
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
use std::sync::{Arc, Barrier, Mutex, MutexGuard};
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
        pdf::testing::reset_startup_timeout();
        pdf::testing::reset_ready_delay();
        pdf::testing::reset_cache_idle_timeout();
        pdf::testing::reset_clock();
        pdf::testing::reset_last_session_pid();
        pdf::testing::clear_cached_document();
    }
}

struct WatcherClock {
    caller: std::thread::ThreadId,
    watcher_samples: AtomicUsize,
}

impl WatcherClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            caller: std::thread::current().id(),
            watcher_samples: AtomicUsize::new(0),
        })
    }

    fn reset_watcher_samples(&self) {
        self.watcher_samples.store(0, Ordering::SeqCst);
    }
}

impl Clock for WatcherClock {
    fn sample(&self) -> (Duration, Duration) {
        let awake = if std::thread::current().id() == self.caller
            || self.watcher_samples.fetch_add(1, Ordering::SeqCst) == 0
        {
            Duration::ZERO
        } else {
            Duration::from_millis(121)
        };
        (awake, awake)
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
fn pdf_helper_start_ignores_pretend_sleep_time() {
    let _serial = serial();
    let _guard = TestGuard;
    let (_temp, _vault_root, _db) = queue_fixture("ligpit-pdf-sleep-start");
    let bytes = text_pdf("Sleep start paper 4242");
    let clock = FakeClock::new();
    pdf::testing::set_clock(Arc::clone(&clock) as Arc<dyn Clock>);
    pdf::testing::set_startup_timeout(Duration::from_millis(150));
    pdf::testing::set_ready_delay(Duration::from_millis(500));
    pdf::testing::reset_sessions_started();
    let worker_clock = Arc::clone(&clock);
    let started = Instant::now();
    let handle = std::thread::spawn(move || pdf::render_page(&bytes, 0, 72));
    let deadline = Instant::now() + Duration::from_secs(5);
    while pdf::testing::last_session_pid() == 0 {
        assert!(Instant::now() < deadline, "pdf helper should start");
        std::thread::sleep(Duration::from_millis(2));
    }
    worker_clock.advance_asleep(Duration::from_secs(3600));
    let image = handle
        .join()
        .expect("render thread")
        .expect("sleep during helper start must not time out the PDF");
    assert_eq!((image.width(), image.height()), (612, 792));
    assert!(
        started.elapsed() >= Duration::from_millis(400),
        "the ready delay should still happen: {:?}",
        started.elapsed()
    );
    assert_eq!(pdf::testing::sessions_started(), 1);
}

#[test]
fn pdf_helper_start_still_times_out_on_awake_time() {
    let _serial = serial();
    let _guard = TestGuard;
    let bytes = text_pdf("Sleep awake paper 4343");
    let clock = FakeClock::new();
    pdf::testing::set_clock(Arc::clone(&clock) as Arc<dyn Clock>);
    pdf::testing::set_startup_timeout(Duration::from_millis(150));
    pdf::testing::set_ready_delay(Duration::from_millis(2000));
    let worker_clock = Arc::clone(&clock);
    let handle = std::thread::spawn(move || pdf::render_page(&bytes, 0, 72));
    let deadline = Instant::now() + Duration::from_secs(5);
    while pdf::testing::last_session_pid() == 0 {
        assert!(Instant::now() < deadline, "pdf helper should start");
        std::thread::sleep(Duration::from_millis(2));
    }
    thread_sleep_ms(80);
    worker_clock.advance_asleep(Duration::from_secs(3600));
    thread_sleep_ms(80);
    assert!(
        !handle.is_finished(),
        "sleep time must not expire the startup limit"
    );
    worker_clock.advance_awake(Duration::from_millis(151));
    let result = handle.join().expect("render thread");
    assert!(
        matches!(result, Err(PdfError::TimedOut)),
        "awake time over the limit must time out, got {result:?}"
    );
    assert_eq!(pdf::testing::active_sessions(), 0);
}

#[test]
fn pdf_reading_whose_helper_died_is_tried_again_by_itself() {
    let _serial = serial();
    let _guard = TestGuard;
    let (_temp, vault_root, db) = queue_fixture("ligpit-pdf-helper-died");
    let bytes = text_pdf("Sleep retry paper 7373");
    let path = vault_root.join("Inbox").join("retry.pdf");
    write_file(&path, &bytes);
    vault::rebuild_index(&vault_root, &db).expect("rebuild");
    pdf::testing::reset_sessions_started();
    pdf::testing::set_operation_timeout(Duration::from_secs(2));
    pdf::testing::set_ready_delay(Duration::from_millis(300));
    let engine = Arc::new(MockEngine {
        calls: AtomicUsize::new(0),
    });
    let queue = OcrQueue::with_engine(
        &vault_root,
        Arc::clone(&db),
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
    )
    .expect("queue");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut pid = 0u32;
    while pid == 0 {
        if pdf::testing::active_sessions() > 0 {
            pid = pdf::testing::last_session_pid();
        }
        assert!(Instant::now() < deadline, "pdf helper should start");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(kill_helper(pid), "kill pdf helper");
    assert!(queue.wait_until_idle(Duration::from_secs(10)));
    let row = row_for(&db, "Inbox/retry.pdf");
    assert_eq!(
        row.ocr_state, "done",
        "a reading cut off by a dead helper must be tried again by itself"
    );
    assert!(pdf::testing::sessions_started() >= 2);
    assert_eq!(pdf::testing::active_sessions(), 0);
}

struct KillsHelperOnce {
    calls: AtomicUsize,
}

impl OcrEngine for KillsHelperOnce {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call == 0 {
            assert!(
                kill_helper(pdf::testing::last_session_pid()),
                "kill pdf helper"
            );
            std::thread::sleep(Duration::from_millis(300));
        }
        let text = format!("PAGEREAD{call} 4545");
        Ok(OcrOutput {
            text: text.clone(),
            lines: vec![OcrLine {
                text,
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

fn two_blank_pages_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages: Vec<lopdf::ObjectId> = (0..2)
        .map(|_| {
            let content = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
            doc.add_object(dictionary! {
                "Type" => "Page",
                "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
                "Contents" => content,
            })
        })
        .collect();
    let pages_id = doc.add_object(dictionary! {
        "Type" => "Pages",
        "Kids" => pages.iter().map(|id| Object::Reference(*id)).collect::<Vec<_>>(),
        "Count" => 2,
    });
    for page in &pages {
        set_parent(&mut doc, *page, pages_id);
    }
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    save_pdf(&mut doc)
}

#[test]
fn a_helper_crash_partway_reads_every_page_again() {
    let _serial = serial();
    let _guard = TestGuard;
    let (_temp, vault_root, db) = queue_fixture("ligpit-pdf-crash-midway");
    let path = vault_root.join("Inbox").join("two.pdf");
    write_file(&path, &two_blank_pages_pdf());
    vault::rebuild_index(&vault_root, &db).expect("rebuild");
    let engine = Arc::new(KillsHelperOnce {
        calls: AtomicUsize::new(0),
    });
    let queue = OcrQueue::with_engine(
        &vault_root,
        Arc::clone(&db),
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
    )
    .expect("queue");
    assert!(queue.wait_until_idle(Duration::from_secs(30)));
    assert_eq!(row_for(&db, "Inbox/two.pdf").ocr_state, "done");
    assert_eq!(engine.calls.load(Ordering::SeqCst), 3);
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

#[test]
fn pdf_that_always_kills_its_helper_fails_plainly() {
    let _serial = serial();
    let _guard = TestGuard;
    let (_temp, vault_root, db) = queue_fixture("ligpit-pdf-helper-always-dies");
    let bytes = text_pdf("Always dies paper 8383");
    let path = vault_root.join("Inbox").join("dies.pdf");
    write_file(&path, &bytes);
    vault::rebuild_index(&vault_root, &db).expect("rebuild");
    pdf::testing::reset_sessions_started();
    pdf::testing::set_operation_timeout(Duration::from_secs(2));
    pdf::testing::set_ready_delay(Duration::from_millis(300));
    let engine = Arc::new(MockEngine {
        calls: AtomicUsize::new(0),
    });
    let queue = OcrQueue::with_engine(
        &vault_root,
        Arc::clone(&db),
        Arc::clone(&engine) as Arc<dyn OcrEngine + Send + Sync>,
    )
    .expect("queue");
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut killed = std::collections::HashSet::new();
    loop {
        if queue.wait_until_idle(Duration::from_millis(100)) {
            break;
        }
        if pdf::testing::active_sessions() > 0 {
            let pid = pdf::testing::last_session_pid();
            if pid != 0 && killed.insert(pid) {
                assert!(kill_helper(pid), "kill pdf helper {pid}");
            }
        }
        assert!(Instant::now() < deadline, "queue should finish trying");
    }
    let row = row_for(&db, "Inbox/dies.pdf");
    assert_eq!(
        row.ocr_state, "failed",
        "a PDF that keeps killing its helper is a failed reading, not waiting"
    );
    assert!(pdf::testing::sessions_started() >= 2);
    assert_eq!(pdf::testing::active_sessions(), 0);
}

#[test]
fn dead_cached_pdf_helper_is_replaced_on_next_render() {
    let _serial = serial();
    let _guard = TestGuard;
    let bytes = text_pdf("Dead cached helper 8484");
    let first = pdf::render_page(&bytes, 0, 72).expect("first render");
    assert_eq!((first.width(), first.height()), (612, 792));
    let dead_pid = pdf::testing::last_session_pid();
    assert_ne!(dead_pid, 0);
    pdf::testing::reset_sessions_started();
    assert!(kill_helper(dead_pid), "kill cached pdf helper");
    thread_sleep_ms(100);
    let second = pdf::render_page(&bytes, 0, 72).expect("replacement helper renders");
    assert_eq!((second.width(), second.height()), (612, 792));
    assert!(pdf::testing::sessions_started() >= 1);
    assert_ne!(pdf::testing::last_session_pid(), dead_pid);
    assert_eq!(pdf::testing::active_sessions(), 1);
}

fn thread_sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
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
    let clock = WatcherClock::new();
    pdf::testing::set_clock(Arc::clone(&clock) as Arc<dyn Clock>);
    let bytes = text_pdf("Watcher timing paper 6363");

    let _ = pdf::render_page(&bytes, 0, 72).expect("warm render");
    pdf::testing::clear_cached_document();
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while !pdf::testing::cache_watcher_is_empty() {
        assert!(
            Instant::now() < deadline,
            "cache watcher should settle with no document"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    pdf::testing::reset_cache_watcher_counts();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        pdf::testing::cache_watcher_wakes(),
        0,
        "cache watcher must not wake while there is no document"
    );
    assert_eq!(
        pdf::testing::cache_watcher_timeouts(),
        0,
        "cache watcher must not time out while there is no document"
    );

    clock.reset_watcher_samples();
    pdf::testing::set_cache_idle_timeout(Duration::from_millis(120));
    let _ = pdf::render_page(&bytes, 0, 72).expect("cached render");
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while pdf::testing::active_sessions() != 0 || !pdf::testing::cache_watcher_is_empty() {
        assert!(
            Instant::now() < deadline,
            "idle cached document should end by itself"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        pdf::testing::cache_watcher_expiries(),
        1,
        "the idle document should be ended once"
    );
    assert_eq!(
        pdf::testing::cache_watcher_timeouts(),
        1,
        "one timeout wake-up should end the idle document"
    );
    assert_eq!(
        pdf::testing::cache_watcher_wakes(),
        2,
        "one wake to arm the timer and one for the timeout"
    );
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        pdf::testing::cache_watcher_wakes(),
        2,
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

#[test]
fn ending_the_cached_document_does_not_wait_for_a_slow_open() {
    let _serial = serial();
    let _guard = TestGuard;
    let bytes = text_pdf("Slow open preview 9191");
    pdf::testing::set_ready_delay(Duration::from_millis(3000));
    pdf::testing::reset_last_session_pid();
    let opener = std::thread::spawn(move || pdf::open(&bytes));
    let deadline = Instant::now() + Duration::from_secs(5);
    while pdf::testing::last_session_pid() == 0 {
        assert!(Instant::now() < deadline, "pdf helper should start");
        std::thread::sleep(Duration::from_millis(2));
    }
    let started = Instant::now();
    pdf::testing::clear_cached_document();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(500),
        "ending the cached document waited {elapsed:?} for a slow open"
    );
    let opened = opener.join().expect("open thread");
    assert!(matches!(
        opened,
        Ok(ligpit_lib::pdf::PdfOpen::Ok(
            ligpit_lib::pdf::PdfDocumentInfo { pages: 1 }
        ))
    ));
    assert_eq!(
        pdf::testing::active_sessions(),
        0,
        "a helper opened during a folder change must not stay cached"
    );
}

#[test]
fn ending_the_cached_document_does_not_wait_for_a_stalled_render() {
    let _serial = serial();
    let _guard = TestGuard;
    let bytes = slow_page_pdf(12_000);
    pdf::testing::set_operation_timeout(Duration::from_millis(800));
    pdf::testing::reset_last_session_pid();
    let renderer = std::thread::spawn(move || pdf::render_page(&bytes, 0, 250));
    let deadline = Instant::now() + Duration::from_secs(5);
    while pdf::testing::last_session_pid() == 0 {
        assert!(Instant::now() < deadline, "pdf helper should start");
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(Duration::from_millis(100));
    let started = Instant::now();
    pdf::testing::clear_cached_document();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(300),
        "ending the cached document waited {elapsed:?} for a stalled render"
    );
    let rendered = renderer.join().expect("render thread");
    assert!(
        matches!(rendered, Err(PdfError::TimedOut)),
        "the slow render should end in a timeout, got {rendered:?}"
    );
    assert_eq!(
        pdf::testing::active_sessions(),
        0,
        "a helper that stalled during a folder change must not stay cached"
    );
}

#[test]
fn simultaneous_page_requests_for_one_pdf_start_one_helper() {
    let _serial = serial();
    let _guard = TestGuard;
    let bytes = text_pdf("Shared preview 8181");
    pdf::testing::set_ready_delay(Duration::from_millis(150));
    pdf::testing::reset_sessions_started();
    let barrier = Arc::new(Barrier::new(7));
    let mut handles = Vec::new();
    for _ in 0..6 {
        let bytes = bytes.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            let image = pdf::render_page(&bytes, 0, 72).expect("page renders");
            (image.width(), image.height())
        }));
    }
    barrier.wait();
    for handle in handles {
        let dimensions = handle.join().expect("request thread");
        assert_eq!(dimensions, (612, 792));
    }
    assert_eq!(
        pdf::testing::sessions_started(),
        1,
        "six requests for the same PDF should share one helper"
    );
}

#[test]
fn simultaneous_page_requests_for_different_pdfs_never_overlap_helpers() {
    let _serial = serial();
    let _guard = TestGuard;
    let documents: Vec<Vec<u8>> = (0..3)
        .map(|index| text_pdf(&format!("Preview document {index} 8282")))
        .collect();
    pdf::testing::set_ready_delay(Duration::from_millis(120));
    let barrier = Arc::new(Barrier::new(7));
    let mut handles = Vec::new();
    for index in 0..6 {
        let bytes = documents[index % documents.len()].clone();
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            let image = pdf::render_page(&bytes, 0, 72).expect("page renders");
            (image.width(), image.height())
        }));
    }
    let stop = Arc::new(AtomicUsize::new(0));
    let max_alive = Arc::new(AtomicUsize::new(0));
    let monitor = {
        let stop = Arc::clone(&stop);
        let max_alive = Arc::clone(&max_alive);
        std::thread::spawn(move || {
            while stop.load(Ordering::SeqCst) == 0 {
                let alive = pdf::testing::active_sessions();
                max_alive.fetch_max(alive, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
            }
        })
    };
    barrier.wait();
    for handle in handles {
        let dimensions = handle.join().expect("request thread");
        assert_eq!(dimensions, (612, 792));
    }
    stop.store(1, Ordering::SeqCst);
    monitor.join().expect("monitor thread");
    let peak = max_alive.load(Ordering::SeqCst);
    assert!(
        peak <= 1,
        "preview helpers overlapped: {peak} were alive at the same time"
    );
}

#[test]
fn waiting_request_after_folder_change_does_not_cache_old_document() {
    let _serial = serial();
    let _guard = TestGuard;
    let old_bytes = slow_page_pdf(12_000);
    let waiter_bytes = old_bytes.clone();
    pdf::testing::set_operation_timeout(Duration::from_millis(1500));
    pdf::testing::reset_last_session_pid();
    pdf::testing::reset_sessions_started();
    let old_render = std::thread::spawn(move || pdf::render_page(&old_bytes, 0, 250));
    let deadline = Instant::now() + Duration::from_secs(5);
    while pdf::testing::last_session_pid() == 0 {
        assert!(Instant::now() < deadline, "pdf helper should start");
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(Duration::from_millis(100));
    let (entered_sender, entered_receiver) = std::sync::mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let _ = entered_sender.send(());
        pdf::open(&waiter_bytes)
    });
    entered_receiver.recv().expect("waiter starts");
    let deadline = Instant::now() + Duration::from_secs(5);
    while pdf::testing::preview_waiters() == 0 {
        assert!(Instant::now() < deadline, "waiter should wait its turn");
        std::thread::sleep(Duration::from_millis(2));
    }
    pdf::testing::clear_cached_document();
    let waited = waiter.join().expect("waiter thread");
    assert!(
        matches!(
            waited,
            Ok(ligpit_lib::pdf::PdfOpen::Ok(
                ligpit_lib::pdf::PdfDocumentInfo { pages: 1 }
            ))
        ),
        "the waiting request should still answer, got {waited:?}"
    );
    let old_result = old_render.join().expect("old render thread");
    assert!(
        matches!(old_result, Err(PdfError::TimedOut)),
        "the stalled old render should end, got {old_result:?}"
    );
    assert_eq!(
        pdf::testing::active_sessions(),
        0,
        "a request waiting through a folder change must not put the old document back in the cache"
    );
}

#[test]
fn first_preview_in_a_new_folder_does_not_wait_for_a_stalled_old_render() {
    let _serial = serial();
    let _guard = TestGuard;
    let old_bytes = slow_page_pdf(12_000);
    let new_bytes = text_pdf("New folder preview 9292");
    pdf::testing::set_operation_timeout(Duration::from_millis(2000));
    pdf::testing::reset_last_session_pid();
    let old_render = std::thread::spawn(move || pdf::render_page(&old_bytes, 0, 250));
    let deadline = Instant::now() + Duration::from_secs(5);
    while pdf::testing::last_session_pid() == 0 {
        assert!(Instant::now() < deadline, "pdf helper should start");
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(Duration::from_millis(100));
    let sessions_before = pdf::testing::sessions_started();
    let new_preview = std::thread::spawn(move || pdf::render_page(&new_bytes, 0, 72));
    let deadline = Instant::now() + Duration::from_secs(5);
    while pdf::testing::preview_waiters() == 0 {
        assert!(
            Instant::now() < deadline,
            "new preview should wait its turn"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let clear_started = Instant::now();
    pdf::testing::clear_cached_document();
    let deadline = Instant::now() + Duration::from_secs(2);
    while pdf::testing::sessions_started() <= sessions_before {
        assert!(
            Instant::now() < deadline,
            "the new folder preview did not start its own helper"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let wait_for_helper = clear_started.elapsed();
    let result = new_preview.join().expect("new preview thread");
    let image = result.expect("new folder preview should render");
    assert_eq!(image.dimensions(), (612, 792));
    let old_result = old_render.join().expect("old render thread");
    assert!(
        matches!(old_result, Err(PdfError::TimedOut)),
        "the stalled old render should end, got {old_result:?}"
    );
    assert!(
        wait_for_helper < Duration::from_millis(500),
        "a new folder preview waited {wait_for_helper:?} for a stalled old render"
    );
}

#[test]
fn first_preview_in_a_new_folder_does_not_wait_for_a_slow_open() {
    let _serial = serial();
    let _guard = TestGuard;
    let old_bytes = text_pdf("Old slow open preview 9393");
    let new_bytes = text_pdf("New folder preview after slow open 9494");
    pdf::testing::set_ready_delay(Duration::from_millis(1500));
    pdf::testing::reset_last_session_pid();
    let old_open = std::thread::spawn(move || pdf::open(&old_bytes));
    let deadline = Instant::now() + Duration::from_secs(5);
    while pdf::testing::last_session_pid() == 0 {
        assert!(Instant::now() < deadline, "pdf helper should start");
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(Duration::from_millis(100));
    let sessions_before = pdf::testing::sessions_started();
    let new_preview = std::thread::spawn(move || pdf::render_page(&new_bytes, 0, 72));
    let deadline = Instant::now() + Duration::from_secs(5);
    while pdf::testing::preview_waiters() == 0 {
        assert!(
            Instant::now() < deadline,
            "new preview should wait its turn"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let clear_started = Instant::now();
    pdf::testing::clear_cached_document();
    let deadline = Instant::now() + Duration::from_secs(2);
    while pdf::testing::sessions_started() <= sessions_before {
        assert!(
            Instant::now() < deadline,
            "the new folder preview did not start its own helper"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let wait_for_helper = clear_started.elapsed();
    let result = new_preview.join().expect("new preview thread");
    let image = result.expect("new folder preview should render");
    assert_eq!(image.dimensions(), (612, 792));
    let old_result = old_open.join().expect("old open thread");
    assert!(
        matches!(old_result, Err(PdfError::TimedOut)),
        "the old open should end when a new folder preview is waiting, got {old_result:?}"
    );
    assert!(
        wait_for_helper < Duration::from_millis(500),
        "a new folder preview waited {wait_for_helper:?} for a slow old open"
    );
}

#[test]
fn closing_one_folder_does_not_cancel_another_folders_pdf_open() {
    let _serial = serial();
    let _guard = TestGuard;
    let temp_a = temp_dir("ligpit-pdf-folder-close-a");
    let state_a = Arc::new(AppState::new(
        temp_a.path().join("app-data"),
        Arc::new(MockEngine {
            calls: AtomicUsize::new(0),
        }),
    ));
    state_a
        .vault_choose(temp_a.path().join("Vault A"))
        .expect("choose vault A");

    let temp_b = temp_dir("ligpit-pdf-folder-close-b");
    let state_b = Arc::new(AppState::new(
        temp_b.path().join("app-data"),
        Arc::new(MockEngine {
            calls: AtomicUsize::new(0),
        }),
    ));
    let vault_b = temp_b.path().join("Vault B");
    state_b.vault_choose(&vault_b).expect("choose vault B");
    write_file(
        &vault_b.join("Inbox").join("paper.pdf"),
        &text_pdf("Other folder preview 9595"),
    );
    state_b.rebuild_index().expect("rebuild B");
    assert!(state_b.wait_until_ocr_idle(WAIT_TIMEOUT));
    let id = state_b.list_inbox().expect("inbox B")[0].id;

    pdf::testing::set_ready_delay(Duration::from_millis(400));
    pdf::testing::reset_last_session_pid();
    let first = {
        let state_b = Arc::clone(&state_b);
        std::thread::spawn(move || state_b.get_page_count(id))
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while pdf::testing::last_session_pid() == 0 {
        assert!(Instant::now() < deadline, "B helper should start");
        std::thread::sleep(Duration::from_millis(2));
    }
    let second = {
        let state_b = Arc::clone(&state_b);
        std::thread::spawn(move || state_b.get_page_count(id))
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while pdf::testing::preview_waiters() == 0 {
        assert!(Instant::now() < deadline, "second B preview should wait");
        std::thread::sleep(Duration::from_millis(2));
    }

    drop(state_a);

    let first_result = first.join().expect("first B thread");
    let second_result = second.join().expect("second B thread");
    assert_eq!(first_result.expect("first B page count"), 1);
    assert_eq!(second_result.expect("second B page count"), 1);
    drop(state_b);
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
