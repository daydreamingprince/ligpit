//! Separate process for PDFium text extraction and page rendering.
//!
//! PDFium is a C library that can spend unlimited time on a pathological PDF
//! and cannot be cancelled from the calling thread. Each PDF session talks to
//! a child process of this same executable over pipes. The child reports ready
//! after starting PDFium, so a slow computer or first-run check is not counted
//! against an operation. A request that takes longer than its limit kills and
//! reaps the child, leaves no worker thread busy, and another paper's session
//! runs in its own process.

use super::{
    direct_extract_pages, direct_extract_text, direct_open_reading, direct_open_with_password,
    direct_page_image_coverage, direct_page_picture_rects, direct_render_page,
    direct_render_page_fitted_with_password, direct_render_picture_rect, wipe_secret, PdfError,
    PdfOpen, PdfPictureRect, PdfReadInfo, PdfText, MAX_EXTRACTED_PAGES, MAX_PICTURE_RECTS,
};
use crate::clock::{self, Clock, WaitError};
use image::{DynamicImage, RgbaImage};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
#[cfg(debug_assertions)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, Once, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// Private argument that starts the PDF helper instead of the app.
pub const HELPER_ARG: &str = "--ligpit-pdf-helper";
const PARENT_PID_ARG: &str = "--pdf-helper-parent-pid=";
#[cfg(debug_assertions)]
const READY_DELAY_ARG: &str = "--pdf-helper-ready-delay-ms=";
const REQUEST_MAGIC: [u8; 4] = *b"LGPQ";
const RESPONSE_MAGIC: [u8; 4] = *b"LGPR";
const REQUEST_HEADER_LEN: usize = 4 + 1 + 4 + 4 + 8 + 4;
const RESPONSE_HEADER_LEN: usize = 4 + 8;
const MAX_INPUT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SECRET_BYTES: usize = 4096;
// Main caps a rendered page at 12,250,000 pixels (49,000,000 raw bytes).
// Keep ample room above that so no page that main can render is refused.
const MAX_RESPONSE_BYTES: usize = 128 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const PICTURE_TIMEOUT: Duration = Duration::from_secs(30);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(300);
const CACHE_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

const KIND_OPEN: u8 = 0;
const KIND_EXTRACT_TEXT: u8 = 1;
const KIND_EXTRACT_PAGES: u8 = 2;
const KIND_COVERAGE: u8 = 3;
const KIND_RENDER: u8 = 4;
const KIND_RENDER_FIT: u8 = 5;
const KIND_PICTURES: u8 = 6;
const KIND_RENDER_RECT: u8 = 7;
const KIND_READ_OPEN: u8 = 8;

const CODE_OK: u8 = 0;
const CODE_NEEDS_PASSWORD: u8 = 1;
const CODE_INVALID: u8 = 2;
const CODE_PAGE_OUT_OF_RANGE: u8 = 3;
const CODE_INVALID_DPI: u8 = 4;
const CODE_DOCUMENT_TOO_LARGE: u8 = 5;
const CODE_RENDER_FAILED: u8 = 6;
const CODE_LIBRARY_NOT_FOUND: u8 = 7;
const CODE_LIBRARY_UNAVAILABLE: u8 = 8;
const CODE_READY: u8 = 9;

static TIMEOUT_OVERRIDE_MS: AtomicU64 = AtomicU64::new(0);
static STARTUP_TIMEOUT_OVERRIDE_MS: AtomicU64 = AtomicU64::new(0);
static CLOCK_OVERRIDE: Mutex<Option<std::sync::Arc<dyn Clock>>> = Mutex::new(None);
#[cfg(debug_assertions)]
static READY_DELAY_MS: AtomicU64 = AtomicU64::new(0);
static CACHE_IDLE_MS: AtomicU64 = AtomicU64::new(CACHE_IDLE_TIMEOUT.as_millis() as u64);
#[cfg(debug_assertions)]
static CACHE_WATCHER_WAKES: AtomicUsize = AtomicUsize::new(0);
#[cfg(debug_assertions)]
static CACHE_WATCHER_EXPIRIES: AtomicUsize = AtomicUsize::new(0);
#[cfg(debug_assertions)]
static CACHE_WATCHER_TIMEOUTS: AtomicUsize = AtomicUsize::new(0);
#[cfg(debug_assertions)]
static CACHE_WATCHER_EMPTY: AtomicBool = AtomicBool::new(false);
#[cfg(debug_assertions)]
static PAYLOAD_BYTES_SENT: AtomicUsize = AtomicUsize::new(0);
#[cfg(debug_assertions)]
static RENDER_REQUESTS_STARTED: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_SESSIONS: AtomicUsize = AtomicUsize::new(0);
static SESSIONS_STARTED: AtomicUsize = AtomicUsize::new(0);
static LAST_PID: AtomicU32 = AtomicU32::new(0);

fn current_timeout(reading: bool) -> Duration {
    let override_ms = TIMEOUT_OVERRIDE_MS.load(Ordering::SeqCst);
    if override_ms > 0 {
        return Duration::from_millis(override_ms);
    }
    if reading {
        READ_TIMEOUT
    } else {
        PICTURE_TIMEOUT
    }
}

fn cache_idle_timeout() -> Duration {
    Duration::from_millis(CACHE_IDLE_MS.load(Ordering::SeqCst).max(1))
}

fn startup_timeout() -> Duration {
    let override_ms = STARTUP_TIMEOUT_OVERRIDE_MS.load(Ordering::SeqCst);
    if override_ms > 0 {
        Duration::from_millis(override_ms)
    } else {
        STARTUP_TIMEOUT
    }
}

fn current_clock() -> std::sync::Arc<dyn Clock> {
    CLOCK_OVERRIDE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .unwrap_or_else(clock::system)
}

#[cfg(debug_assertions)]
#[doc(hidden)]
pub mod testing {
    use super::{
        ACTIVE_SESSIONS, CACHE_IDLE_MS, CLOCK_OVERRIDE, LAST_PID, READY_DELAY_MS,
        RENDER_REQUESTS_STARTED, SESSIONS_STARTED, STARTUP_TIMEOUT_OVERRIDE_MS,
        TIMEOUT_OVERRIDE_MS,
    };
    #[cfg(debug_assertions)]
    use super::{
        CACHE_WATCHER_EMPTY, CACHE_WATCHER_EXPIRIES, CACHE_WATCHER_TIMEOUTS, CACHE_WATCHER_WAKES,
    };
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    pub fn set_operation_timeout(timeout: Duration) {
        TIMEOUT_OVERRIDE_MS.store(timeout.as_millis().max(1) as u64, Ordering::SeqCst);
    }

    pub fn reset_operation_timeout() {
        TIMEOUT_OVERRIDE_MS.store(0, Ordering::SeqCst);
    }

    pub fn set_startup_timeout(timeout: Duration) {
        STARTUP_TIMEOUT_OVERRIDE_MS.store(timeout.as_millis().max(1) as u64, Ordering::SeqCst);
    }

    pub fn reset_startup_timeout() {
        STARTUP_TIMEOUT_OVERRIDE_MS.store(0, Ordering::SeqCst);
    }

    pub fn set_clock(clock: std::sync::Arc<dyn crate::clock::Clock>) {
        *CLOCK_OVERRIDE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(clock);
    }

    pub fn reset_clock() {
        *CLOCK_OVERRIDE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub fn set_ready_delay(delay: Duration) {
        READY_DELAY_MS.store(delay.as_millis() as u64, Ordering::SeqCst);
    }

    pub fn reset_ready_delay() {
        READY_DELAY_MS.store(0, Ordering::SeqCst);
    }

    pub fn set_cache_idle_timeout(timeout: Duration) {
        CACHE_IDLE_MS.store(timeout.as_millis().max(1) as u64, Ordering::SeqCst);
        let has_document = { super::lock_cache().is_some() };
        if has_document {
            super::signal_cache_watcher();
        }
    }

    pub fn reset_cache_idle_timeout() {
        CACHE_IDLE_MS.store(
            super::CACHE_IDLE_TIMEOUT.as_millis() as u64,
            Ordering::SeqCst,
        );
        let has_document = { super::lock_cache().is_some() };
        if has_document {
            super::signal_cache_watcher();
        }
    }

    pub fn clear_cached_document() {
        super::end_all_cached_documents();
    }

    pub fn cache_watcher_wakes() -> usize {
        CACHE_WATCHER_WAKES.load(Ordering::SeqCst)
    }

    pub fn cache_watcher_expiries() -> usize {
        CACHE_WATCHER_EXPIRIES.load(Ordering::SeqCst)
    }

    pub fn cache_watcher_timeouts() -> usize {
        CACHE_WATCHER_TIMEOUTS.load(Ordering::SeqCst)
    }

    pub fn cache_watcher_is_empty() -> bool {
        CACHE_WATCHER_EMPTY.load(Ordering::SeqCst)
    }

    pub fn reset_cache_watcher_counts() {
        CACHE_WATCHER_WAKES.store(0, Ordering::SeqCst);
        CACHE_WATCHER_EXPIRIES.store(0, Ordering::SeqCst);
        CACHE_WATCHER_TIMEOUTS.store(0, Ordering::SeqCst);
    }

    pub fn active_sessions() -> usize {
        ACTIVE_SESSIONS.load(Ordering::SeqCst)
    }

    pub fn preview_waiters() -> usize {
        super::PREVIEW_WAITING.load(Ordering::SeqCst)
    }

    pub fn sessions_started() -> usize {
        SESSIONS_STARTED.load(Ordering::SeqCst)
    }

    pub fn reset_sessions_started() {
        SESSIONS_STARTED.store(0, Ordering::SeqCst);
    }

    pub fn last_session_pid() -> u32 {
        LAST_PID.load(Ordering::SeqCst)
    }

    pub fn reset_last_session_pid() {
        LAST_PID.store(0, Ordering::SeqCst);
    }

    pub fn payload_bytes_sent() -> usize {
        super::PAYLOAD_BYTES_SENT.load(Ordering::SeqCst)
    }

    pub fn reset_payload_bytes_sent() {
        super::PAYLOAD_BYTES_SENT.store(0, Ordering::SeqCst);
    }

    /// How many page draw requests have reached the point where closing the
    /// folder can interrupt them.
    pub fn render_requests_started() -> usize {
        RENDER_REQUESTS_STARTED.load(Ordering::SeqCst)
    }
}

struct Request {
    kind: u8,
    arg1: u32,
    arg2: u32,
    payload: Vec<u8>,
    secret: Vec<u8>,
}

struct BodyReader<'a> {
    bytes: &'a [u8],
    cursor: usize,
}

impl<'a> BodyReader<'a> {
    fn new(bytes: &'a [u8], code: u8) -> Option<Self> {
        (bytes.first().copied()? == code).then_some(Self { bytes, cursor: 1 })
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.cursor.checked_add(len)?;
        if end > self.bytes.len() {
            return None;
        }
        let slice = &self.bytes[self.cursor..end];
        self.cursor = end;
        Some(slice)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn finished(&self) -> bool {
        self.cursor == self.bytes.len()
    }
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_f32(out: &mut Vec<u8>, value: f32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn error_body(error: PdfError) -> Vec<u8> {
    match error {
        PdfError::NeedsPassword => vec![CODE_NEEDS_PASSWORD],
        PdfError::Invalid => vec![CODE_INVALID],
        PdfError::PageOutOfRange { page, pages } => {
            let mut body = vec![CODE_PAGE_OUT_OF_RANGE];
            push_u64(&mut body, page as u64);
            push_u64(&mut body, pages as u64);
            body
        }
        PdfError::InvalidDpi => vec![CODE_INVALID_DPI],
        PdfError::DocumentTooLarge => vec![CODE_DOCUMENT_TOO_LARGE],
        PdfError::RenderFailed => vec![CODE_RENDER_FAILED],
        PdfError::LibraryNotFound(_) => vec![CODE_LIBRARY_NOT_FOUND],
        PdfError::LibraryUnavailable(_) => vec![CODE_LIBRARY_UNAVAILABLE],
        PdfError::TimedOut => vec![CODE_RENDER_FAILED],
        PdfError::HelperLost => vec![CODE_RENDER_FAILED],
    }
}

fn render_body(result: Result<DynamicImage, PdfError>) -> Vec<u8> {
    match result {
        Ok(image) => {
            let rgba = image.to_rgba8();
            let Some(raw_len) = (rgba.width() as usize)
                .checked_mul(rgba.height() as usize)
                .and_then(|pixels| pixels.checked_mul(4))
            else {
                return vec![CODE_RENDER_FAILED];
            };
            if raw_len + 9 > MAX_RESPONSE_BYTES {
                return vec![CODE_DOCUMENT_TOO_LARGE];
            }
            let mut body = Vec::with_capacity(raw_len + 9);
            body.push(CODE_OK);
            push_u32(&mut body, rgba.width());
            push_u32(&mut body, rgba.height());
            body.extend_from_slice(rgba.as_raw());
            body
        }
        Err(error) => error_body(error),
    }
}

fn handle_request(cached: &mut Option<Vec<u8>>, request: &mut Request) -> Vec<u8> {
    if request.kind == KIND_OPEN {
        *cached = Some(std::mem::take(&mut request.payload));
        let Some(bytes) = cached.as_deref() else {
            return vec![CODE_INVALID];
        };
        return match direct_open_with_password(bytes, &request.secret) {
            Ok(PdfOpen::Ok(info)) => {
                let mut body = vec![CODE_OK];
                push_u32(&mut body, u32::try_from(info.pages).unwrap_or(u32::MAX));
                body
            }
            Ok(PdfOpen::NeedsPassword) => vec![CODE_NEEDS_PASSWORD],
            Ok(PdfOpen::Invalid) => vec![CODE_INVALID],
            Err(error) => error_body(error),
        };
    }
    if request.kind == KIND_READ_OPEN {
        // arg1 == 1 asks to reuse the document the helper already holds, so
        // the file's bytes are not sent again for every open or page picture.
        if request.arg1 == 0 {
            *cached = Some(std::mem::take(&mut request.payload));
        }
        let Some(bytes) = cached.as_deref() else {
            return vec![CODE_INVALID];
        };
        return match direct_open_reading(bytes, &request.secret) {
            Ok(info) => {
                let Ok(pages) = u32::try_from(info.pages) else {
                    return vec![CODE_DOCUMENT_TOO_LARGE];
                };
                if info.damaged.len() != info.pages {
                    return vec![CODE_INVALID];
                }
                let mut body = Vec::with_capacity(1 + 4 + 2 + info.damaged.len());
                body.push(CODE_OK);
                push_u32(&mut body, pages);
                push_u16(&mut body, info.losses.to_bits());
                body.extend(info.damaged.iter().map(|damaged| u8::from(*damaged)));
                body
            }
            Err(error) => error_body(error),
        };
    }
    let Some(bytes) = cached.as_deref() else {
        return vec![CODE_INVALID];
    };
    match request.kind {
        KIND_EXTRACT_TEXT => match direct_extract_text(bytes) {
            Ok(text) => {
                let mut body = vec![CODE_OK];
                push_u32(&mut body, u32::try_from(text.pages).unwrap_or(u32::MAX));
                let Ok(text_len) = u32::try_from(text.text.len()) else {
                    return vec![CODE_DOCUMENT_TOO_LARGE];
                };
                push_u32(&mut body, text_len);
                body.extend_from_slice(text.text.as_bytes());
                body
            }
            Err(error) => error_body(error),
        },
        KIND_EXTRACT_PAGES => match direct_extract_pages(bytes) {
            Ok(pages) => {
                let mut body = vec![CODE_OK];
                push_u32(&mut body, u32::try_from(pages.len()).unwrap_or(u32::MAX));
                for page in pages {
                    let Ok(len) = u32::try_from(page.len()) else {
                        return vec![CODE_DOCUMENT_TOO_LARGE];
                    };
                    push_u32(&mut body, len);
                    body.extend_from_slice(page.as_bytes());
                    if body.len() > MAX_RESPONSE_BYTES {
                        return vec![CODE_DOCUMENT_TOO_LARGE];
                    }
                }
                body
            }
            Err(error) => error_body(error),
        },
        KIND_COVERAGE => match direct_page_image_coverage(bytes, request.arg1 as usize) {
            Ok(coverage) => {
                let mut body = vec![CODE_OK];
                body.extend_from_slice(&coverage.to_le_bytes());
                body
            }
            Err(error) => error_body(error),
        },
        KIND_RENDER => render_body(direct_render_page(
            bytes,
            request.arg1 as usize,
            request.arg2,
        )),
        KIND_RENDER_FIT => render_body(direct_render_page_fitted_with_password(
            bytes,
            request.arg1 as usize,
            request.arg2,
            &request.secret,
        )),
        KIND_PICTURES => match direct_page_picture_rects(bytes, request.arg1 as usize) {
            Ok(rects) => {
                if rects.len() > MAX_PICTURE_RECTS {
                    return vec![CODE_DOCUMENT_TOO_LARGE];
                }
                let mut body = vec![CODE_OK];
                push_u32(&mut body, rects.len() as u32);
                for rect in rects {
                    push_f32(&mut body, rect.left);
                    push_f32(&mut body, rect.top);
                    push_f32(&mut body, rect.right);
                    push_f32(&mut body, rect.bottom);
                }
                body
            }
            Err(error) => error_body(error),
        },
        KIND_RENDER_RECT => {
            let Ok(raw): Result<[u8; 16], _> = request.payload.as_slice().try_into() else {
                return vec![CODE_INVALID];
            };
            let rect = PdfPictureRect {
                left: f32::from_le_bytes(raw[0..4].try_into().expect("left")),
                top: f32::from_le_bytes(raw[4..8].try_into().expect("top")),
                right: f32::from_le_bytes(raw[8..12].try_into().expect("right")),
                bottom: f32::from_le_bytes(raw[12..16].try_into().expect("bottom")),
            };
            render_body(direct_render_picture_rect(
                bytes,
                request.arg1 as usize,
                rect,
                request.arg2,
            ))
        }
        _ => vec![CODE_INVALID],
    }
}

fn read_request(reader: &mut impl Read) -> io::Result<Request> {
    let mut header = [0u8; REQUEST_HEADER_LEN];
    reader.read_exact(&mut header)?;
    if header[..4] != REQUEST_MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad request"));
    }
    let kind = header[4];
    let arg1 = u32::from_le_bytes(header[5..9].try_into().expect("header arg1"));
    let arg2 = u32::from_le_bytes(header[9..13].try_into().expect("header arg2"));
    let payload_len = u64::from_le_bytes(header[13..21].try_into().expect("header length"));
    if payload_len > MAX_INPUT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "request too large",
        ));
    }
    let secret_len = u32::from_le_bytes(header[21..25].try_into().expect("header secret length"));
    if secret_len as usize > MAX_SECRET_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "secret too large",
        ));
    }
    let mut payload = vec![0u8; payload_len as usize];
    reader.read_exact(&mut payload)?;
    let mut secret = vec![0u8; secret_len as usize];
    reader.read_exact(&mut secret)?;
    Ok(Request {
        kind,
        arg1,
        arg2,
        payload,
        secret,
    })
}

fn write_request(
    writer: &mut impl Write,
    kind: u8,
    arg1: u32,
    arg2: u32,
    payload: &[u8],
    secret: &[u8],
) -> io::Result<()> {
    if secret.len() > MAX_SECRET_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "secret too large",
        ));
    }
    #[cfg(debug_assertions)]
    PAYLOAD_BYTES_SENT.fetch_add(payload.len(), Ordering::SeqCst);
    let mut header = [0u8; REQUEST_HEADER_LEN];
    header[..4].copy_from_slice(&REQUEST_MAGIC);
    header[4] = kind;
    header[5..9].copy_from_slice(&arg1.to_le_bytes());
    header[9..13].copy_from_slice(&arg2.to_le_bytes());
    header[13..21].copy_from_slice(&(payload.len() as u64).to_le_bytes());
    header[21..25].copy_from_slice(&(secret.len() as u32).to_le_bytes());
    writer.write_all(&header)?;
    writer.write_all(payload)?;
    writer.write_all(secret)?;
    writer.flush()
}

fn write_response(writer: &mut impl Write, body: &[u8]) -> io::Result<()> {
    if body.len() > MAX_RESPONSE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "response too large",
        ));
    }
    let mut header = [0u8; RESPONSE_HEADER_LEN];
    header[..4].copy_from_slice(&RESPONSE_MAGIC);
    header[4..12].copy_from_slice(&(body.len() as u64).to_le_bytes());
    writer.write_all(&header)?;
    writer.write_all(body)?;
    writer.flush()
}

fn read_response(reader: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut header = [0u8; RESPONSE_HEADER_LEN];
    reader.read_exact(&mut header)?;
    if header[..4] != RESPONSE_MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad response"));
    }
    let len = u64::from_le_bytes(header[4..12].try_into().expect("response length"));
    if len > MAX_RESPONSE_BYTES as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "response too large",
        ));
    }
    let mut body = vec![0u8; len as usize];
    reader.read_exact(&mut body)?;
    Ok(body)
}

/// Runs the PDF helper server when the private helper argument is present.
/// Returns immediately in the normal app process.
pub fn run_if_requested() {
    let mut args = std::env::args_os().skip(1);
    let Some(first) = args.next() else {
        return;
    };
    if first != OsStr::new(HELPER_ARG) {
        return;
    }
    #[cfg(debug_assertions)]
    let mut ready_delay_ms = 0u64;
    #[cfg(not(debug_assertions))]
    let ready_delay_ms = 0u64;
    let mut parent_pid = None;
    for arg in args {
        let Some(arg) = arg.to_str() else {
            continue;
        };
        if let Some(value) = arg.strip_prefix(PARENT_PID_ARG) {
            parent_pid = value.parse::<u32>().ok();
        }
        #[cfg(debug_assertions)]
        if let Some(value) = arg.strip_prefix(READY_DELAY_ARG) {
            ready_delay_ms = value.parse::<u64>().unwrap_or(0);
        }
    }
    if let Some(parent) = parent_pid {
        start_parent_watchdog(parent);
    }
    run_server(ready_delay_ms);
}

fn start_parent_watchdog(parent_pid: u32) {
    let _ = thread::Builder::new()
        .name("ligpit-pdf-parent".to_string())
        .spawn(move || loop {
            thread::sleep(Duration::from_millis(100));
            #[cfg(unix)]
            if std::os::unix::process::parent_id() != parent_pid {
                std::process::exit(0);
            }
            if !crate::fsops::process_is_alive(parent_pid) {
                std::process::exit(0);
            }
        });
}

fn run_server(ready_delay_ms: u64) -> ! {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    super::warm_up_pdfium();
    if ready_delay_ms > 0 {
        thread::sleep(Duration::from_millis(ready_delay_ms));
    }
    if write_response(&mut output, &[CODE_READY]).is_err() {
        std::process::exit(0);
    }
    let mut cached = None;
    loop {
        let Ok(mut request) = read_request(&mut input) else {
            std::process::exit(0);
        };
        let body = handle_request(&mut cached, &mut request);
        wipe_secret(&mut request.secret);
        if write_response(&mut output, &body).is_err() {
            std::process::exit(0);
        }
    }
}

fn helper_program() -> Result<PathBuf, PdfError> {
    let current = std::env::current_exe().map_err(|_| {
        PdfError::LibraryUnavailable("the PDF reader could not be started".to_string())
    })?;
    let file_name = current
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let app_name = if cfg!(windows) {
        "ligpit.exe"
    } else {
        "ligpit"
    };
    if file_name.eq_ignore_ascii_case(app_name) {
        return Ok(current);
    }
    for ancestor in current.ancestors().skip(1) {
        let candidate = ancestor.join(app_name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Ok(current)
}

struct ChildPipes {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
}

#[derive(Clone, PartialEq, Eq)]
enum DocumentKey {
    Bytes(Vec<u8>),
    Hash(String),
}

enum KeyRef<'a> {
    Bytes(&'a [u8]),
    Hash(&'a str),
}

impl DocumentKey {
    fn matches(&self, key: &KeyRef<'_>) -> bool {
        match (self, key) {
            (DocumentKey::Bytes(stored), KeyRef::Bytes(wanted)) => stored.as_slice() == *wanted,
            (DocumentKey::Hash(stored), KeyRef::Hash(wanted)) => stored == wanted,
            _ => false,
        }
    }

    fn from_ref(key: &KeyRef<'_>) -> Self {
        match key {
            KeyRef::Bytes(bytes) => DocumentKey::Bytes(bytes.to_vec()),
            KeyRef::Hash(hash) => DocumentKey::Hash((*hash).to_string()),
        }
    }
}

struct CachedDocument {
    key: DocumentKey,
    pages: usize,
    session: PdfSession,
    folder: Option<PathBuf>,
    last_used: Duration,
}

struct CacheWake {
    generation: Mutex<u64>,
    changed: Condvar,
}

impl CacheWake {
    const fn new() -> Self {
        Self {
            generation: Mutex::new(0),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, u64> {
        self.generation
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn signal(&self) {
        let mut generation = self.lock();
        *generation = generation.wrapping_add(1);
        self.changed.notify_all();
    }

    fn wait<'a>(&self, generation: MutexGuard<'a, u64>) -> MutexGuard<'a, u64> {
        self.changed
            .wait(generation)
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn wait_timeout<'a>(
        &self,
        generation: MutexGuard<'a, u64>,
        duration: Duration,
    ) -> MutexGuard<'a, u64> {
        self.changed
            .wait_timeout(generation, duration)
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .0
    }
}

static PREVIEW_LOCK: Mutex<()> = Mutex::new(());
static PREVIEW_WAITING: AtomicUsize = AtomicUsize::new(0);
static CACHED_DOCUMENT: Mutex<Option<CachedDocument>> = Mutex::new(None);
static DEFAULT_FOLDER_EPOCH: OnceLock<Arc<AtomicU64>> = OnceLock::new();
static FOLDER_EPOCHS: OnceLock<Mutex<HashMap<PathBuf, Arc<AtomicU64>>>> = OnceLock::new();
static CACHE_WAKE: CacheWake = CacheWake::new();
static CACHE_WATCHER: Once = Once::new();

fn folder_epoch(folder: Option<&Path>) -> Arc<AtomicU64> {
    let Some(folder) = folder else {
        return Arc::clone(DEFAULT_FOLDER_EPOCH.get_or_init(|| Arc::new(AtomicU64::new(0))));
    };
    let mut epochs = FOLDER_EPOCHS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Arc::clone(
        epochs
            .entry(folder.to_path_buf())
            .or_insert_with(|| Arc::new(AtomicU64::new(0))),
    )
}

// Lock order: a preview request takes PREVIEW_LOCK first, then briefly
// CACHED_DOCUMENT while looking up or storing the cached document. The cache
// lock is never held while starting, drawing with, or dropping a preview
// helper. A folder change bumps only that folder's epoch, takes the cached
// document only when it belongs to that folder (taking CACHED_DOCUMENT never
// PREVIEW_LOCK), and drops the old document outside the lock, so it does not
// wait for a helper and cannot deadlock with a preview request. The raw
// PREVIEW_WAITING count is used only as a hint that some preview is queued on
// the process-wide lock; a folder's own epoch decides whether its request
// yields.
fn lock_preview() -> MutexGuard<'static, ()> {
    PREVIEW_WAITING.fetch_add(1, Ordering::SeqCst);
    let guard = PREVIEW_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    PREVIEW_WAITING.fetch_sub(1, Ordering::SeqCst);
    guard
}

fn lock_cache() -> MutexGuard<'static, Option<CachedDocument>> {
    CACHED_DOCUMENT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn signal_cache_watcher() {
    #[cfg(debug_assertions)]
    CACHE_WATCHER_EMPTY.store(false, Ordering::SeqCst);
    CACHE_WAKE.signal();
}

fn cache_watcher_loop() {
    loop {
        let generation = CACHE_WAKE.lock();
        #[cfg(debug_assertions)]
        CACHE_WATCHER_WAKES.fetch_add(1, Ordering::SeqCst);
        let (wait_for, expired) = {
            let mut cache = lock_cache();
            match cache.as_ref() {
                Some(entry) => {
                    let elapsed = current_clock().now().saturating_sub(entry.last_used);
                    let timeout = cache_idle_timeout();
                    if elapsed >= timeout {
                        let old = cache.take();
                        #[cfg(debug_assertions)]
                        CACHE_WATCHER_EXPIRIES.fetch_add(1, Ordering::SeqCst);
                        (None, old)
                    } else {
                        (Some(timeout - elapsed), None)
                    }
                }
                None => (None, None),
            }
        };
        let observed = *generation;
        drop(generation);
        drop(expired);
        let mut generation = CACHE_WAKE.lock();
        if *generation != observed {
            continue;
        }
        if let Some(duration) = wait_for {
            #[cfg(debug_assertions)]
            CACHE_WATCHER_EMPTY.store(false, Ordering::SeqCst);
            let deadline = Instant::now() + duration;
            loop {
                let now = Instant::now();
                if now >= deadline {
                    #[cfg(debug_assertions)]
                    CACHE_WATCHER_TIMEOUTS.fetch_add(1, Ordering::SeqCst);
                    break;
                }
                generation = CACHE_WAKE.wait_timeout(generation, deadline - now);
                if *generation != observed {
                    break;
                }
            }
        } else {
            #[cfg(debug_assertions)]
            CACHE_WATCHER_EMPTY.store(true, Ordering::SeqCst);
            while *generation == observed {
                generation = CACHE_WAKE.wait(generation);
            }
        }
    }
}

fn ensure_cache_watcher() {
    CACHE_WATCHER.call_once(|| {
        let _ = thread::Builder::new()
            .name("ligpit-pdf-cache".to_string())
            .spawn(cache_watcher_loop);
    });
}

pub(crate) fn end_cached_document_for_folder(folder: &Path) {
    folder_epoch(Some(folder)).fetch_add(1, Ordering::SeqCst);
    let old = {
        let mut cache = lock_cache();
        if cache
            .as_ref()
            .is_some_and(|entry| entry.folder.as_deref() == Some(folder))
        {
            cache.take()
        } else {
            None
        }
    };
    let had_document = old.is_some();
    drop(old);
    if had_document {
        signal_cache_watcher();
    }
}

#[cfg(debug_assertions)]
fn end_all_cached_documents() {
    if let Some(default) = DEFAULT_FOLDER_EPOCH.get() {
        default.fetch_add(1, Ordering::SeqCst);
    }
    if let Some(folders) = FOLDER_EPOCHS.get() {
        for epoch in folders
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
        {
            epoch.fetch_add(1, Ordering::SeqCst);
        }
    }
    let old = lock_cache().take();
    let had_document = old.is_some();
    drop(old);
    if had_document {
        signal_cache_watcher();
    }
}

pub(crate) fn open_cached(bytes: &[u8]) -> Result<PdfOpen, PdfError> {
    open_cached_in_folder_or_default(bytes, None)
}

pub(crate) fn open_cached_in_folder(bytes: &[u8], folder: &Path) -> Result<PdfOpen, PdfError> {
    open_cached_in_folder_or_default(bytes, Some(folder))
}

fn open_cached_in_folder_or_default(
    bytes: &[u8],
    folder: Option<&Path>,
) -> Result<PdfOpen, PdfError> {
    ensure_cache_watcher();
    let epoch = folder_epoch(folder);
    let request_epoch = epoch.load(Ordering::SeqCst);
    let folder_key = folder.map(Path::to_path_buf);
    let preview = lock_preview();
    let mut discarded: Vec<CachedDocument> = Vec::new();
    let mut stray = None;
    let outcome = (|| {
        let old = {
            let mut cache = lock_cache();
            if let Some(entry) = cache.as_mut() {
                if entry.folder == folder_key && entry.key.matches(&KeyRef::Bytes(bytes)) {
                    entry.last_used = current_clock().now();
                    let pages = entry.pages;
                    return Ok(PdfOpen::Ok(super::PdfDocumentInfo { pages }));
                }
            }
            cache.take()
        };
        drop(old);
        let mut session = match PdfSession::start_for_picture(folder) {
            Ok(session) => session,
            Err(error) => return Err(error),
        };
        match session.open(bytes) {
            Ok(state) => {
                match state {
                    PdfOpen::Ok(info) => {
                        let mut cache = lock_cache();
                        if epoch.load(Ordering::SeqCst) == request_epoch {
                            if let Some(other) = cache.take() {
                                discarded.push(other);
                            }
                            *cache = Some(CachedDocument {
                                key: DocumentKey::Bytes(bytes.to_vec()),
                                pages: info.pages,
                                session,
                                folder: folder_key,
                                last_used: current_clock().now(),
                            });
                        } else {
                            stray = Some(session);
                        }
                    }
                    PdfOpen::NeedsPassword | PdfOpen::Invalid => stray = Some(session),
                }
                Ok(state)
            }
            Err(error) => {
                stray = Some(session);
                Err(error)
            }
        }
    })();
    drop(discarded);
    drop(stray);
    drop(preview);
    signal_cache_watcher();
    outcome
}

pub(crate) fn read_open_cached_in_folder(
    key: &str,
    bytes: &[u8],
    secret: &[u8],
    folder: &Path,
) -> Result<PdfReadInfo, PdfError> {
    ensure_cache_watcher();
    let epoch = folder_epoch(Some(folder));
    let request_epoch = epoch.load(Ordering::SeqCst);
    let folder_key = Some(folder.to_path_buf());
    let preview = lock_preview();
    let mut discarded: Vec<CachedDocument> = Vec::new();
    let outcome = (|| {
        let cached = {
            let mut cache = lock_cache();
            let same = cache.as_ref().is_some_and(|entry| {
                entry.folder == folder_key && entry.key.matches(&KeyRef::Hash(key))
            });
            if same {
                cache.take()
            } else {
                if let Some(old) = cache.take() {
                    discarded.push(old);
                }
                None
            }
        };
        let first = if let Some(mut entry) = cached {
            entry.last_used = current_clock().now();
            match entry.session.read_open_cached(secret) {
                Ok(info) => {
                    entry.pages = info.pages;
                    store_cached_document(entry, epoch.as_ref(), request_epoch, &mut discarded);
                    return Ok(info);
                }
                Err(PdfError::NeedsPassword) => {
                    store_cached_document(entry, epoch.as_ref(), request_epoch, &mut discarded);
                    return Err(PdfError::NeedsPassword);
                }
                Err(error) => {
                    discarded.push(entry);
                    Err(error)
                }
            }
        } else {
            read_open_in_new_session(
                key,
                bytes,
                secret,
                folder,
                epoch.as_ref(),
                request_epoch,
                &mut discarded,
            )
        };
        match first {
            Err(PdfError::HelperLost) if epoch.load(Ordering::SeqCst) == request_epoch => {
                read_open_in_new_session(
                    key,
                    bytes,
                    secret,
                    folder,
                    epoch.as_ref(),
                    request_epoch,
                    &mut discarded,
                )
            }
            Err(PdfError::HelperLost) => Err(PdfError::TimedOut),
            result => result,
        }
    })();
    drop(discarded);
    drop(preview);
    signal_cache_watcher();
    outcome
}

fn read_open_in_new_session(
    key: &str,
    bytes: &[u8],
    secret: &[u8],
    folder: &Path,
    epoch: &AtomicU64,
    request_epoch: u64,
    discarded: &mut Vec<CachedDocument>,
) -> Result<PdfReadInfo, PdfError> {
    let mut session = PdfSession::start_for_picture(Some(folder))?;
    let info = match session.read_open(bytes, secret) {
        Ok(info) => info,
        Err(error) => {
            drop(session);
            return Err(error);
        }
    };
    let entry = CachedDocument {
        key: DocumentKey::Hash(key.to_string()),
        pages: info.pages,
        session,
        folder: Some(folder.to_path_buf()),
        last_used: current_clock().now(),
    };
    store_cached_document(entry, epoch, request_epoch, discarded);
    Ok(info)
}

fn store_cached_document(
    entry: CachedDocument,
    epoch: &AtomicU64,
    request_epoch: u64,
    discarded: &mut Vec<CachedDocument>,
) {
    let mut cache = lock_cache();
    if epoch.load(Ordering::SeqCst) == request_epoch {
        if let Some(other) = cache.take() {
            discarded.push(other);
        }
        *cache = Some(entry);
    } else {
        discarded.push(entry);
        return;
    }
    drop(cache);
}

pub(crate) fn render_page_cached(
    bytes: &[u8],
    page: usize,
    dpi: u32,
) -> Result<DynamicImage, PdfError> {
    if dpi == 0 {
        return Err(PdfError::InvalidDpi);
    }
    render_cached(bytes, page, RenderRequest::Dpi(dpi), None, &[])
}

pub(crate) fn render_page_fitted_cached(
    bytes: &[u8],
    page: usize,
    max_px: u32,
) -> Result<DynamicImage, PdfError> {
    if max_px == 0 {
        return Err(PdfError::InvalidDpi);
    }
    render_cached(bytes, page, RenderRequest::Fit(max_px), None, &[])
}

pub(crate) fn render_page_fitted_cached_in_folder(
    bytes: &[u8],
    page: usize,
    max_px: u32,
    folder: &Path,
) -> Result<DynamicImage, PdfError> {
    if max_px == 0 {
        return Err(PdfError::InvalidDpi);
    }
    render_cached(bytes, page, RenderRequest::Fit(max_px), Some(folder), &[])
}

pub(crate) fn render_page_fitted_if_held_in_folder_with_password(
    key: &str,
    page: usize,
    max_px: u32,
    secret: &[u8],
    folder: &Path,
) -> Result<Option<DynamicImage>, PdfError> {
    if max_px == 0 {
        return Err(PdfError::InvalidDpi);
    }
    render_cached_keyed(
        KeyRef::Hash(key),
        None,
        page,
        RenderRequest::Fit(max_px),
        Some(folder),
        secret,
    )
}

pub(crate) fn render_page_fitted_cached_in_folder_with_password(
    key: &str,
    bytes: &[u8],
    page: usize,
    max_px: u32,
    secret: &[u8],
    folder: &Path,
) -> Result<DynamicImage, PdfError> {
    if max_px == 0 {
        return Err(PdfError::InvalidDpi);
    }
    render_cached_keyed(
        KeyRef::Hash(key),
        Some(bytes),
        page,
        RenderRequest::Fit(max_px),
        Some(folder),
        secret,
    )?
    .ok_or(PdfError::Invalid)
}

#[derive(Clone, Copy)]
enum RenderRequest {
    Dpi(u32),
    Fit(u32),
}

fn render_cached(
    bytes: &[u8],
    page: usize,
    request: RenderRequest,
    folder: Option<&Path>,
    secret: &[u8],
) -> Result<DynamicImage, PdfError> {
    render_cached_keyed(
        KeyRef::Bytes(bytes),
        Some(bytes),
        page,
        request,
        folder,
        secret,
    )?
    .ok_or(PdfError::Invalid)
}

enum KeyedRender {
    Done(Result<DynamicImage, PdfError>),
    NeedBytes,
}

fn render_cached_keyed(
    key: KeyRef<'_>,
    bytes_for_new: Option<&[u8]>,
    page: usize,
    request: RenderRequest,
    folder: Option<&Path>,
    secret: &[u8],
) -> Result<Option<DynamicImage>, PdfError> {
    ensure_cache_watcher();
    let epoch = folder_epoch(folder);
    let request_epoch = epoch.load(Ordering::SeqCst);
    match render_keyed_once(
        &key,
        bytes_for_new,
        page,
        request,
        request_epoch,
        folder,
        &epoch,
        secret,
    ) {
        KeyedRender::NeedBytes => Ok(None),
        KeyedRender::Done(Err(PdfError::HelperLost))
            if epoch.load(Ordering::SeqCst) == request_epoch =>
        {
            if bytes_for_new.is_some() {
                match render_keyed_once(
                    &key,
                    bytes_for_new,
                    page,
                    request,
                    request_epoch,
                    folder,
                    &epoch,
                    secret,
                ) {
                    KeyedRender::Done(result) => result.map(Some),
                    KeyedRender::NeedBytes => Ok(None),
                }
            } else {
                Ok(None)
            }
        }
        KeyedRender::Done(Err(PdfError::HelperLost)) => Err(PdfError::TimedOut),
        KeyedRender::Done(result) => result.map(Some),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_keyed_once(
    key: &KeyRef<'_>,
    bytes_for_new: Option<&[u8]>,
    page: usize,
    request: RenderRequest,
    request_epoch: u64,
    folder: Option<&Path>,
    epoch: &Arc<AtomicU64>,
    secret: &[u8],
) -> KeyedRender {
    let preview = lock_preview();
    let folder_key = folder.map(Path::to_path_buf);
    let mut discarded: Vec<CachedDocument> = Vec::new();
    let mut stray = None;
    let outcome = (|| {
        let (cached, old) = {
            let mut cache = lock_cache();
            let same = cache
                .as_ref()
                .is_some_and(|entry| entry.folder == folder_key && entry.key.matches(key));
            if same {
                (cache.take(), None)
            } else if bytes_for_new.is_some() {
                (None, cache.take())
            } else {
                return KeyedRender::NeedBytes;
            }
        };
        // Finish the previous helper before starting another so two preview
        // helpers are never alive for different documents.
        drop(old);
        let mut entry = match cached {
            Some(entry) => entry,
            None => {
                let bytes = bytes_for_new.expect("bytes needed for a new helper document");
                let mut session = match PdfSession::start_for_picture(folder) {
                    Ok(session) => session,
                    Err(error) => return KeyedRender::Done(Err(error)),
                };
                let pages = match session.open_with_password(bytes, secret) {
                    Ok(PdfOpen::Ok(info)) => info.pages,
                    Ok(PdfOpen::NeedsPassword) => {
                        stray = Some(session);
                        return KeyedRender::Done(Err(PdfError::NeedsPassword));
                    }
                    Ok(PdfOpen::Invalid) => {
                        stray = Some(session);
                        return KeyedRender::Done(Err(PdfError::Invalid));
                    }
                    Err(error) => {
                        stray = Some(session);
                        return KeyedRender::Done(Err(error));
                    }
                };
                CachedDocument {
                    key: DocumentKey::from_ref(key),
                    pages,
                    session,
                    folder: folder_key.clone(),
                    last_used: current_clock().now(),
                }
            }
        };
        entry.last_used = current_clock().now();
        let result = match request {
            RenderRequest::Dpi(dpi) => entry.session.render_page(page, dpi),
            RenderRequest::Fit(max_px) => entry
                .session
                .render_page_fitted_with_password(page, max_px, secret),
        };
        let helper_lost = matches!(result, Err(PdfError::HelperLost));
        if matches!(
            result,
            Err(PdfError::TimedOut) | Err(PdfError::Invalid) | Err(PdfError::HelperLost)
        ) {
            discarded.push(entry);
            if helper_lost && bytes_for_new.is_none() {
                return KeyedRender::NeedBytes;
            }
            return KeyedRender::Done(result);
        }
        let mut cache = lock_cache();
        if epoch.load(Ordering::SeqCst) == request_epoch {
            if let Some(other) = cache.take() {
                discarded.push(other);
            }
            *cache = Some(entry);
        } else {
            discarded.push(entry);
        }
        drop(cache);
        KeyedRender::Done(result)
    })();
    drop(discarded);
    drop(stray);
    drop(preview);
    signal_cache_watcher();
    outcome
}

pub(crate) struct PdfSession {
    pipes: Option<ChildPipes>,
    timeout: Duration,
    clock: std::sync::Arc<dyn Clock>,
    epoch: Arc<AtomicU64>,
    dead: Option<PdfError>,
    counted: bool,
    preview: bool,
}

impl PdfSession {
    fn start(reading: bool, folder: Option<&Path>) -> Result<Self, PdfError> {
        let epoch = folder_epoch(folder);
        let startup_epoch = epoch.load(Ordering::SeqCst);
        let program = helper_program()?;
        let mut command = Command::new(program);
        command
            .arg(HELPER_ARG)
            .arg(format!("{PARENT_PID_ARG}{}", std::process::id()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(debug_assertions)]
        {
            let ready_delay_ms = READY_DELAY_MS.load(Ordering::SeqCst);
            if ready_delay_ms > 0 {
                command.arg(format!("{READY_DELAY_ARG}{ready_delay_ms}"));
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let reader_start_error =
            || PdfError::LibraryUnavailable("the PDF reader could not be started".to_string());
        let mut child = command.spawn().map_err(|_| reader_start_error())?;
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(reader_start_error());
        };
        let Some(stdout) = child.stdout.take() else {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            return Err(reader_start_error());
        };
        ACTIVE_SESSIONS.fetch_add(1, Ordering::SeqCst);
        SESSIONS_STARTED.fetch_add(1, Ordering::SeqCst);
        LAST_PID.store(child.id(), Ordering::SeqCst);
        let mut session = Self {
            pipes: Some(ChildPipes {
                child,
                stdin,
                stdout,
            }),
            timeout: current_timeout(reading),
            clock: current_clock(),
            epoch,
            dead: None,
            counted: true,
            preview: !reading,
        };
        if let Err(error) = session.wait_ready(startup_epoch) {
            session.terminate();
            session.dead = Some(error.clone());
            return Err(error);
        }
        Ok(session)
    }

    pub(crate) fn start_for_reading() -> Result<Self, PdfError> {
        Self::start(true, None)
    }

    pub(crate) fn start_for_picture(folder: Option<&Path>) -> Result<Self, PdfError> {
        Self::start(false, folder)
    }

    fn terminate(&mut self) {
        if let Some(mut pipes) = self.pipes.take() {
            let _ = pipes.child.kill();
            let _ = pipes.child.wait();
            drop(pipes.stdin);
            drop(pipes.stdout);
        }
        if self.counted {
            self.counted = false;
            ACTIVE_SESSIONS.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn wait_ready(&mut self, startup_epoch: u64) -> Result<(), PdfError> {
        let Some(pipes) = self.pipes.as_mut() else {
            return Err(PdfError::Invalid);
        };
        let ChildPipes {
            child,
            stdin: _,
            stdout,
        } = pipes;
        let (sender, receiver) = mpsc::channel();
        let outcome = thread::scope(|scope| {
            let worker = scope.spawn(move || {
                let result = read_response(stdout);
                let _ = sender.send(result);
            });
            let outcome = if self.preview {
                let deadline = self.clock.now().saturating_add(startup_timeout());
                loop {
                    if self.epoch.load(Ordering::SeqCst) != startup_epoch
                        && PREVIEW_WAITING.load(Ordering::SeqCst) > 0
                    {
                        break Err(PdfError::TimedOut);
                    }
                    let now = self.clock.now();
                    if now >= deadline {
                        break Err(PdfError::TimedOut);
                    }
                    let wait = deadline.saturating_sub(now).min(Duration::from_millis(25));
                    match receiver.recv_timeout(wait) {
                        Ok(Ok(body)) if body == [CODE_READY] => break Ok(()),
                        Ok(Ok(_)) => break Err(PdfError::Invalid),
                        Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                            break Err(PdfError::HelperLost)
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    }
                }
            } else {
                match clock::wait_for(&receiver, self.clock.as_ref(), startup_timeout()) {
                    Ok(Ok(body)) if body == [CODE_READY] => Ok(()),
                    Ok(Ok(_)) => Err(PdfError::Invalid),
                    Ok(Err(_)) | Err(WaitError::Disconnected) => Err(PdfError::HelperLost),
                    Err(WaitError::Timeout) => Err(PdfError::TimedOut),
                }
            };
            if outcome.is_err() {
                let _ = child.kill();
            }
            let _ = worker.join();
            outcome
        });
        outcome
    }

    fn request(
        &mut self,
        kind: u8,
        arg1: u32,
        arg2: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, PdfError> {
        self.request_with_secret(kind, arg1, arg2, payload, &[])
    }

    fn request_with_secret(
        &mut self,
        kind: u8,
        arg1: u32,
        arg2: u32,
        payload: &[u8],
        secret: &[u8],
    ) -> Result<Vec<u8>, PdfError> {
        if let Some(error) = &self.dead {
            return Err(error.clone());
        }
        let timeout = self.timeout;
        let Some(pipes) = self.pipes.as_mut() else {
            return Err(PdfError::Invalid);
        };
        let ChildPipes {
            child,
            stdin,
            stdout,
        } = pipes;
        let (sender, receiver) = mpsc::channel();
        let outcome = thread::scope(|scope| {
            let worker = scope.spawn(move || {
                let result = write_request(stdin, kind, arg1, arg2, payload, secret)
                    .and_then(|()| read_response(stdout))
                    .map_err(|_| PdfError::HelperLost);
                let _ = sender.send(result);
            });
            let abort_on_epoch = matches!(kind, KIND_RENDER | KIND_RENDER_FIT | KIND_RENDER_RECT);
            let outcome =
                if self.preview && (abort_on_epoch || matches!(kind, KIND_OPEN | KIND_READ_OPEN)) {
                    let request_epoch = self.epoch.load(Ordering::SeqCst);
                    #[cfg(debug_assertions)]
                    if abort_on_epoch {
                        RENDER_REQUESTS_STARTED.fetch_add(1, Ordering::SeqCst);
                    }
                    let deadline = self.clock.now().saturating_add(timeout);
                    loop {
                        if self.epoch.load(Ordering::SeqCst) != request_epoch
                            && (abort_on_epoch || PREVIEW_WAITING.load(Ordering::SeqCst) > 0)
                        {
                            break Err(PdfError::TimedOut);
                        }
                        let now = self.clock.now();
                        if now >= deadline {
                            break Err(PdfError::TimedOut);
                        }
                        let wait = deadline.saturating_sub(now).min(Duration::from_millis(25));
                        match receiver.recv_timeout(wait) {
                            Ok(Ok(body)) => break Ok(body),
                            Ok(Err(error)) => break Err(error),
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => {
                                break Err(PdfError::HelperLost)
                            }
                        }
                    }
                } else {
                    match clock::wait_for(&receiver, self.clock.as_ref(), timeout) {
                        Ok(outcome) => outcome,
                        Err(WaitError::Timeout) => Err(PdfError::TimedOut),
                        Err(WaitError::Disconnected) => Err(PdfError::HelperLost),
                    }
                };
            if outcome.is_err() {
                let _ = child.kill();
            }
            let _ = worker.join();
            outcome
        });
        match outcome {
            Ok(body) => Ok(body),
            Err(error) => {
                self.terminate();
                self.dead = Some(error.clone());
                Err(error)
            }
        }
    }

    fn response_error(&self, body: &[u8]) -> PdfError {
        match body.first().copied().unwrap_or(CODE_INVALID) {
            CODE_NEEDS_PASSWORD => PdfError::NeedsPassword,
            CODE_PAGE_OUT_OF_RANGE => {
                let mut reader = BodyReader {
                    bytes: body,
                    cursor: 1,
                };
                let page = reader.u64().unwrap_or(0) as usize;
                let pages = reader.u64().unwrap_or(0) as usize;
                PdfError::PageOutOfRange { page, pages }
            }
            CODE_INVALID_DPI => PdfError::InvalidDpi,
            CODE_DOCUMENT_TOO_LARGE => PdfError::DocumentTooLarge,
            CODE_RENDER_FAILED => PdfError::RenderFailed,
            CODE_LIBRARY_NOT_FOUND => PdfError::LibraryNotFound(
                "the bundled PDFium library was not found inside the app bundle".to_string(),
            ),
            CODE_LIBRARY_UNAVAILABLE => PdfError::LibraryUnavailable(
                "could not load the bundled PDFium library".to_string(),
            ),
            _ => PdfError::Invalid,
        }
    }

    pub(crate) fn open(&mut self, bytes: &[u8]) -> Result<PdfOpen, PdfError> {
        self.open_with_password(bytes, &[])
    }

    pub(crate) fn open_with_password(
        &mut self,
        bytes: &[u8],
        secret: &[u8],
    ) -> Result<PdfOpen, PdfError> {
        let body = self.request_with_secret(KIND_OPEN, 0, 0, bytes, secret)?;
        match body.first().copied().unwrap_or(CODE_INVALID) {
            CODE_OK => {
                let mut reader = BodyReader::new(&body, CODE_OK).ok_or(PdfError::Invalid)?;
                let pages = reader.u32().ok_or(PdfError::Invalid)? as usize;
                Ok(PdfOpen::Ok(super::PdfDocumentInfo { pages }))
            }
            CODE_NEEDS_PASSWORD => Ok(PdfOpen::NeedsPassword),
            CODE_INVALID => Ok(PdfOpen::Invalid),
            _ => Err(self.response_error(&body)),
        }
    }

    pub(crate) fn read_open(
        &mut self,
        bytes: &[u8],
        secret: &[u8],
    ) -> Result<PdfReadInfo, PdfError> {
        let body = self.request_with_secret(KIND_READ_OPEN, 0, 0, bytes, secret)?;
        self.parse_read_open_body(&body)
    }

    pub(crate) fn read_open_cached(&mut self, secret: &[u8]) -> Result<PdfReadInfo, PdfError> {
        let body = self.request_with_secret(KIND_READ_OPEN, 1, 0, &[], secret)?;
        self.parse_read_open_body(&body)
    }

    fn parse_read_open_body(&self, body: &[u8]) -> Result<PdfReadInfo, PdfError> {
        if body.first().copied() != Some(CODE_OK) {
            return Err(self.response_error(body));
        }
        let mut reader = BodyReader::new(body, CODE_OK).ok_or(PdfError::Invalid)?;
        let pages = reader.u32().ok_or(PdfError::Invalid)? as usize;
        if pages > MAX_EXTRACTED_PAGES {
            return Err(PdfError::DocumentTooLarge);
        }
        let losses = super::PdfLosses::from_bits(reader.u16().ok_or(PdfError::Invalid)?)
            .ok_or(PdfError::Invalid)?;
        let flags = reader.take(pages).ok_or(PdfError::Invalid)?;
        if !reader.finished() || flags.iter().any(|flag| *flag > 1) {
            return Err(PdfError::Invalid);
        }
        let damaged = flags.iter().map(|flag| *flag == 1).collect();
        Ok(PdfReadInfo {
            pages,
            damaged,
            losses,
        })
    }

    pub(crate) fn extract_text(&mut self) -> Result<PdfText, PdfError> {
        let body = self.request(KIND_EXTRACT_TEXT, 0, 0, &[])?;
        if body.first().copied() != Some(CODE_OK) {
            return Err(self.response_error(&body));
        }
        let mut reader = BodyReader::new(&body, CODE_OK).ok_or(PdfError::Invalid)?;
        let pages = reader.u32().ok_or(PdfError::Invalid)? as usize;
        let len = reader.u32().ok_or(PdfError::Invalid)? as usize;
        let bytes = reader.take(len).ok_or(PdfError::Invalid)?;
        if !reader.finished() {
            return Err(PdfError::Invalid);
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|_| PdfError::Invalid)?
            .to_string();
        Ok(PdfText { pages, text })
    }

    pub(crate) fn extract_pages(&mut self) -> Result<Vec<String>, PdfError> {
        let body = self.request(KIND_EXTRACT_PAGES, 0, 0, &[])?;
        if body.first().copied() != Some(CODE_OK) {
            return Err(self.response_error(&body));
        }
        let mut reader = BodyReader::new(&body, CODE_OK).ok_or(PdfError::Invalid)?;
        let count = reader.u32().ok_or(PdfError::Invalid)? as usize;
        if count > super::MAX_EXTRACTED_PAGES {
            return Err(PdfError::DocumentTooLarge);
        }
        let mut pages = Vec::with_capacity(count);
        for _ in 0..count {
            let len = reader.u32().ok_or(PdfError::Invalid)? as usize;
            let bytes = reader.take(len).ok_or(PdfError::Invalid)?;
            let text = std::str::from_utf8(bytes)
                .map_err(|_| PdfError::Invalid)?
                .to_string();
            pages.push(text);
        }
        if !reader.finished() {
            return Err(PdfError::Invalid);
        }
        Ok(pages)
    }

    pub(crate) fn page_image_coverage(&mut self, page: usize) -> Result<f64, PdfError> {
        let page_u32 =
            u32::try_from(page).map_err(|_| PdfError::PageOutOfRange { page, pages: 0 })?;
        let body = self.request(KIND_COVERAGE, page_u32, 0, &[])?;
        if body.first().copied() != Some(CODE_OK) {
            return Err(self.response_error(&body));
        }
        let mut reader = BodyReader::new(&body, CODE_OK).ok_or(PdfError::Invalid)?;
        let bytes = reader.take(8).ok_or(PdfError::Invalid)?;
        let value = f64::from_le_bytes(bytes.try_into().map_err(|_| PdfError::Invalid)?);
        if !reader.finished() || !value.is_finite() {
            return Err(PdfError::Invalid);
        }
        Ok(value)
    }

    pub(crate) fn render_page(&mut self, page: usize, dpi: u32) -> Result<DynamicImage, PdfError> {
        if dpi == 0 {
            return Err(PdfError::InvalidDpi);
        }
        self.render_request(KIND_RENDER, page, dpi)
    }

    pub(crate) fn render_page_fitted_with_password(
        &mut self,
        page: usize,
        max_px: u32,
        secret: &[u8],
    ) -> Result<DynamicImage, PdfError> {
        if max_px == 0 {
            return Err(PdfError::InvalidDpi);
        }
        self.render_request_with_secret(KIND_RENDER_FIT, page, max_px, secret)
    }

    pub(crate) fn page_picture_rects(
        &mut self,
        page: usize,
    ) -> Result<Vec<PdfPictureRect>, PdfError> {
        let page_u32 =
            u32::try_from(page).map_err(|_| PdfError::PageOutOfRange { page, pages: 0 })?;
        let body = self.request(KIND_PICTURES, page_u32, 0, &[])?;
        if body.first().copied() != Some(CODE_OK) {
            return Err(self.response_error(&body));
        }
        let mut reader = BodyReader::new(&body, CODE_OK).ok_or(PdfError::Invalid)?;
        let count = reader.u32().ok_or(PdfError::Invalid)? as usize;
        if count > MAX_PICTURE_RECTS {
            return Err(PdfError::DocumentTooLarge);
        }
        let mut rects = Vec::with_capacity(count);
        for _ in 0..count {
            let raw = reader.take(16).ok_or(PdfError::Invalid)?;
            let left = f32::from_le_bytes(raw[0..4].try_into().expect("left"));
            let top = f32::from_le_bytes(raw[4..8].try_into().expect("top"));
            let right = f32::from_le_bytes(raw[8..12].try_into().expect("right"));
            let bottom = f32::from_le_bytes(raw[12..16].try_into().expect("bottom"));
            if !left.is_finite()
                || !top.is_finite()
                || !right.is_finite()
                || !bottom.is_finite()
                || right <= left
                || bottom <= top
            {
                return Err(PdfError::Invalid);
            }
            rects.push(PdfPictureRect {
                left,
                top,
                right,
                bottom,
            });
        }
        if !reader.finished() {
            return Err(PdfError::Invalid);
        }
        Ok(rects)
    }

    pub(crate) fn render_picture_rect(
        &mut self,
        page: usize,
        rect: PdfPictureRect,
        dpi: u32,
    ) -> Result<DynamicImage, PdfError> {
        if dpi == 0 {
            return Err(PdfError::InvalidDpi);
        }
        if !rect.left.is_finite()
            || !rect.top.is_finite()
            || !rect.right.is_finite()
            || !rect.bottom.is_finite()
            || rect.right <= rect.left
            || rect.bottom <= rect.top
        {
            return Err(PdfError::Invalid);
        }
        let page_u32 =
            u32::try_from(page).map_err(|_| PdfError::PageOutOfRange { page, pages: 0 })?;
        let mut payload = Vec::with_capacity(16);
        for value in [rect.left, rect.top, rect.right, rect.bottom] {
            payload.extend_from_slice(&value.to_le_bytes());
        }
        let body = self.request(KIND_RENDER_RECT, page_u32, dpi, &payload)?;
        self.parse_render_body(&body)
    }

    fn render_request(
        &mut self,
        kind: u8,
        page: usize,
        amount: u32,
    ) -> Result<DynamicImage, PdfError> {
        self.render_request_with_secret(kind, page, amount, &[])
    }

    fn render_request_with_secret(
        &mut self,
        kind: u8,
        page: usize,
        amount: u32,
        secret: &[u8],
    ) -> Result<DynamicImage, PdfError> {
        let page_u32 =
            u32::try_from(page).map_err(|_| PdfError::PageOutOfRange { page, pages: 0 })?;
        let body = self.request_with_secret(kind, page_u32, amount, &[], secret)?;
        self.parse_render_body(&body)
    }

    fn parse_render_body(&self, body: &[u8]) -> Result<DynamicImage, PdfError> {
        if body.first().copied() != Some(CODE_OK) {
            return Err(self.response_error(body));
        }
        let mut reader = BodyReader::new(body, CODE_OK).ok_or(PdfError::Invalid)?;
        let width = reader.u32().ok_or(PdfError::Invalid)?;
        let height = reader.u32().ok_or(PdfError::Invalid)?;
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(PdfError::Invalid)?;
        let raw = reader.take(expected).ok_or(PdfError::Invalid)?;
        if !reader.finished() {
            return Err(PdfError::Invalid);
        }
        let image = RgbaImage::from_raw(width, height, raw.to_vec()).ok_or(PdfError::Invalid)?;
        Ok(DynamicImage::ImageRgba8(image))
    }
}

impl Drop for PdfSession {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[cfg(test)]
mod tests {
    use super::{read_response, write_response};
    use std::io::Cursor;

    #[test]
    fn response_frame_accepts_a_body_bigger_than_the_old_64mb_limit() {
        let body = vec![7u8; 64 * 1024 * 1024 + 1024];
        let mut bytes = Vec::new();
        write_response(&mut bytes, &body).expect("large response writes");
        let mut reader = Cursor::new(bytes);
        let read = read_response(&mut reader).expect("large response reads");
        assert_eq!(read.len(), body.len());
        assert!(read.iter().all(|byte| *byte == 7));
    }
}
