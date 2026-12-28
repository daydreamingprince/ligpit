//! Process helper for Apple Vision readings.
//!
//! The app sends decoded, oriented RGB pixels on white to one long-lived child
//! process over stdin and receives observations or an error domain and code
//! over stdout. A hung helper can be ended without hanging the app, and the
//! helper exits as soon as its stdin closes, including when the app is force
//! quit. An idle helper is ended after a wait so its memory returns to the
//! system; the next page starts a new helper.

use crate::clock::{self, Clock, WaitError};
use crate::decode;
use crate::ocr::group::OcrPoint;
use crate::ocr::vision::{recognize_pixels, recognize_rgb_pixels, RawObservation};
use crate::ocr::{EngineFailure, OcrError, Result, HELPER_FAILURE_DOMAIN};
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
#[cfg(debug_assertions)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// Private argument that starts the OCR helper instead of the app.
pub const HELPER_ARG: &str = "--ligpit-ocr-helper";
const FAKE_ARG_PREFIX: &str = "--ocr-helper-fake=";

const FIRST_ANSWER_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_FIRST_ANSWER_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const PAGE_TIMEOUT: Duration = Duration::from_secs(45);
const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

fn next_first_answer_timeout(current: Duration) -> Duration {
    current.saturating_mul(2).min(MAX_FIRST_ANSWER_TIMEOUT)
}

const REQUEST_MAGIC: [u8; 4] = *b"LGRQ";
const RGB_REQUEST_MAGIC: [u8; 4] = *b"LGRC";
const RESPONSE_MAGIC: [u8; 4] = *b"LGRS";
const REQUEST_HEADER_LEN: usize = 20;
const MAX_PIXEL_BYTES: u64 =
    (decode::MAX_DECODE_LONG_EDGE_PX as u64) * (decode::MAX_DECODE_LONG_EDGE_PX as u64) * 4;
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MAX_OBSERVATIONS: usize = 100_000;
const MAX_CANDIDATES: usize = 3;
const MAX_TEXT_BYTES: usize = 1024 * 1024;
const MAX_DOMAIN_BYTES: usize = 256;

const CODE_TIMEOUT: isize = 1;
const CODE_BAD_REPLY: isize = 2;
const CODE_DIED: isize = 3;
const CODE_SPAWN: isize = 4;
pub(crate) const CODE_PIXEL_ERROR: isize = 5;

fn expected_rgb_pixel_bytes(width: u32, height: u32) -> Option<usize> {
    let width = u64::from(width);
    let height = u64::from(height);
    if width == 0 || height == 0 {
        return None;
    }
    if width > u64::from(decode::MAX_DECODE_LONG_EDGE_PX)
        || height > u64::from(decode::MAX_DECODE_LONG_EDGE_PX)
    {
        return None;
    }
    let pixels = width.checked_mul(height)?;
    let bytes = pixels.checked_mul(3)?;
    if bytes > MAX_PIXEL_BYTES {
        return None;
    }
    usize::try_from(bytes).ok()
}

fn expected_pixel_bytes(width: u32, height: u32) -> Option<usize> {
    let width = u64::from(width);
    let height = u64::from(height);
    if width == 0 || height == 0 {
        return None;
    }
    if width > u64::from(decode::MAX_IMAGE_EDGE_PX) || height > u64::from(decode::MAX_IMAGE_EDGE_PX)
    {
        return None;
    }
    let pixels = width.checked_mul(height)?;
    if pixels > decode::MAX_IMAGE_PIXELS {
        return None;
    }
    let bytes = pixels.checked_mul(4)?;
    if bytes > MAX_PIXEL_BYTES {
        return None;
    }
    usize::try_from(bytes).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PixelFormat {
    Rgba,
    Rgb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProtocolError {
    Invalid,
    Cut,
}

#[derive(Debug)]
pub(crate) struct ReadRequest {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) sequence: u32,
    pub(crate) pixels: Vec<u8>,
    pub(crate) format: PixelFormat,
}

#[cfg(test)]
pub(crate) fn write_request<W: Write>(
    writer: &mut W,
    width: u32,
    height: u32,
    sequence: u32,
    pixels: &[u8],
) -> io::Result<()> {
    let expected = expected_pixel_bytes(width, height)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad image size"))?;
    if pixels.len() != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bad pixel length",
        ));
    }
    let mut header = [0u8; REQUEST_HEADER_LEN];
    header[..4].copy_from_slice(&REQUEST_MAGIC);
    header[4..8].copy_from_slice(&width.to_le_bytes());
    header[8..12].copy_from_slice(&height.to_le_bytes());
    header[12..16].copy_from_slice(&(expected as u32).to_le_bytes());
    header[16..20].copy_from_slice(&sequence.to_le_bytes());
    writer.write_all(&header)?;
    writer.write_all(pixels)?;
    writer.flush()
}

pub(crate) fn write_rgb_request<W: Write>(
    writer: &mut W,
    width: u32,
    height: u32,
    sequence: u32,
    pixels: &[u8],
) -> io::Result<()> {
    let expected = expected_rgb_pixel_bytes(width, height)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad image size"))?;
    if pixels.len() != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bad pixel length",
        ));
    }
    let mut header = [0u8; REQUEST_HEADER_LEN];
    header[..4].copy_from_slice(&RGB_REQUEST_MAGIC);
    header[4..8].copy_from_slice(&width.to_le_bytes());
    header[8..12].copy_from_slice(&height.to_le_bytes());
    header[12..16].copy_from_slice(&(expected as u32).to_le_bytes());
    header[16..20].copy_from_slice(&sequence.to_le_bytes());
    writer.write_all(&header)?;
    writer.write_all(pixels)?;
    writer.flush()
}

fn request_read_error(error: io::Error) -> ProtocolError {
    if error.kind() == io::ErrorKind::UnexpectedEof {
        ProtocolError::Cut
    } else {
        ProtocolError::Invalid
    }
}

pub(crate) fn read_request<R: Read>(
    reader: &mut R,
) -> std::result::Result<ReadRequest, ProtocolError> {
    let mut header = [0u8; REQUEST_HEADER_LEN];
    reader.read_exact(&mut header).map_err(request_read_error)?;
    let format = if header[..4] == REQUEST_MAGIC {
        PixelFormat::Rgba
    } else if header[..4] == RGB_REQUEST_MAGIC {
        PixelFormat::Rgb
    } else {
        return Err(ProtocolError::Invalid);
    };
    let width = u32::from_le_bytes(header[4..8].try_into().expect("header width"));
    let height = u32::from_le_bytes(header[8..12].try_into().expect("header height"));
    let payload_len =
        u32::from_le_bytes(header[12..16].try_into().expect("header payload")) as usize;
    let sequence = u32::from_le_bytes(header[16..20].try_into().expect("header sequence"));
    let expected = match format {
        PixelFormat::Rgba => expected_pixel_bytes(width, height),
        PixelFormat::Rgb => expected_rgb_pixel_bytes(width, height),
    }
    .ok_or(ProtocolError::Invalid)?;
    if payload_len != expected {
        return Err(ProtocolError::Invalid);
    }
    let mut pixels = vec![0u8; expected];
    reader.read_exact(&mut pixels).map_err(request_read_error)?;
    Ok(ReadRequest {
        width,
        height,
        sequence,
        pixels,
        format,
    })
}

#[derive(Debug, PartialEq)]
pub(crate) enum HelperReply {
    Observations(Vec<RawObservation>),
    Failure(EngineFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplyError {
    Cut,
    Invalid,
    TooLarge,
    Io,
}

fn reply_read_error(error: io::Error) -> ReplyError {
    if error.kind() == io::ErrorKind::UnexpectedEof {
        ReplyError::Cut
    } else {
        ReplyError::Io
    }
}

pub(crate) fn write_reply<W: Write>(writer: &mut W, reply: &HelperReply) -> io::Result<()> {
    let mut body = Vec::new();
    body.extend_from_slice(&RESPONSE_MAGIC);
    match reply {
        HelperReply::Observations(observations) => {
            if observations.len() > MAX_OBSERVATIONS {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "too many observations",
                ));
            }
            body.push(0);
            body.extend_from_slice(&(observations.len() as u32).to_le_bytes());
            for observation in observations {
                if observation.texts.len() > MAX_CANDIDATES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "too many candidates",
                    ));
                }
                let mut flags = 0u8;
                if let Some(confidence) = observation.confidence {
                    if !confidence.is_finite() {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad confidence"));
                    }
                    flags |= 1;
                }
                body.push(flags);
                if let Some(confidence) = observation.confidence {
                    body.extend_from_slice(&confidence.to_le_bytes());
                }
                for corner in &observation.corners {
                    if !corner.x.is_finite() || !corner.y.is_finite() {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad corner"));
                    }
                    body.extend_from_slice(&corner.x.to_le_bytes());
                    body.extend_from_slice(&corner.y.to_le_bytes());
                }
                body.push(observation.texts.len() as u8);
                for text in &observation.texts {
                    let bytes = text.as_bytes();
                    if bytes.len() > MAX_TEXT_BYTES {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "text too long"));
                    }
                    body.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                    body.extend_from_slice(bytes);
                }
            }
        }
        HelperReply::Failure(failure) => {
            let domain = failure.domain().as_bytes();
            if domain.len() > MAX_DOMAIN_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "domain too long",
                ));
            }
            body.push(1);
            body.extend_from_slice(&(domain.len() as u32).to_le_bytes());
            body.extend_from_slice(domain);
            body.extend_from_slice(&(failure.code() as i64).to_le_bytes());
        }
    }
    if body.len() > MAX_RESPONSE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "response too large",
        ));
    }
    let len = u32::try_from(body.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "response too large"))?;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&body)?;
    writer.flush()
}

fn take_slice<'a>(
    body: &'a [u8],
    cursor: &mut usize,
    len: usize,
) -> std::result::Result<&'a [u8], ReplyError> {
    let end = cursor.checked_add(len).ok_or(ReplyError::Invalid)?;
    if end > body.len() {
        return Err(ReplyError::Invalid);
    }
    let slice = &body[*cursor..end];
    *cursor = end;
    Ok(slice)
}

fn take_u8(body: &[u8], cursor: &mut usize) -> std::result::Result<u8, ReplyError> {
    Ok(take_slice(body, cursor, 1)?[0])
}

fn take_u32(body: &[u8], cursor: &mut usize) -> std::result::Result<u32, ReplyError> {
    let bytes = take_slice(body, cursor, 4)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn take_f32(body: &[u8], cursor: &mut usize) -> std::result::Result<f32, ReplyError> {
    let bytes = take_slice(body, cursor, 4)?;
    let value = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if !value.is_finite() {
        return Err(ReplyError::Invalid);
    }
    Ok(value)
}

fn take_string(body: &[u8], cursor: &mut usize) -> std::result::Result<String, ReplyError> {
    let len = take_u32(body, cursor)? as usize;
    if len > MAX_TEXT_BYTES {
        return Err(ReplyError::Invalid);
    }
    let bytes = take_slice(body, cursor, len)?;
    let text = std::str::from_utf8(bytes).map_err(|_| ReplyError::Invalid)?;
    Ok(text.to_string())
}

pub(crate) fn read_reply<R: Read>(reader: &mut R) -> std::result::Result<HelperReply, ReplyError> {
    let mut len_bytes = [0u8; 4];
    reader
        .read_exact(&mut len_bytes)
        .map_err(reply_read_error)?;
    let body_len = u32::from_le_bytes(len_bytes) as usize;
    if body_len > MAX_RESPONSE_BYTES {
        return Err(ReplyError::TooLarge);
    }
    if body_len < 5 {
        return Err(ReplyError::Invalid);
    }
    let mut body = vec![0u8; body_len];
    reader.read_exact(&mut body).map_err(reply_read_error)?;
    if body[..4] != RESPONSE_MAGIC {
        return Err(ReplyError::Invalid);
    }
    let kind = body[4];
    let mut cursor = 5usize;
    let reply = match kind {
        0 => {
            let count = take_u32(&body, &mut cursor)? as usize;
            if count > MAX_OBSERVATIONS {
                return Err(ReplyError::Invalid);
            }
            let mut observations = Vec::new();
            for _ in 0..count {
                let flags = take_u8(&body, &mut cursor)?;
                if flags & !1 != 0 {
                    return Err(ReplyError::Invalid);
                }
                let confidence = if flags & 1 != 0 {
                    Some(take_f32(&body, &mut cursor)?)
                } else {
                    None
                };
                let mut corners = [
                    OcrPoint { x: 0.0, y: 0.0 },
                    OcrPoint { x: 0.0, y: 0.0 },
                    OcrPoint { x: 0.0, y: 0.0 },
                    OcrPoint { x: 0.0, y: 0.0 },
                ];
                for corner in &mut corners {
                    corner.x = take_f32(&body, &mut cursor)?;
                    corner.y = take_f32(&body, &mut cursor)?;
                }
                let candidate_count = take_u8(&body, &mut cursor)? as usize;
                if candidate_count > MAX_CANDIDATES {
                    return Err(ReplyError::Invalid);
                }
                let mut texts = Vec::new();
                for _ in 0..candidate_count {
                    texts.push(take_string(&body, &mut cursor)?);
                }
                observations.push(RawObservation {
                    texts,
                    confidence,
                    corners,
                });
            }
            HelperReply::Observations(observations)
        }
        1 => {
            let domain_len = take_u32(&body, &mut cursor)? as usize;
            if domain_len > MAX_DOMAIN_BYTES {
                return Err(ReplyError::Invalid);
            }
            let domain_bytes = take_slice(&body, &mut cursor, domain_len)?;
            let domain = std::str::from_utf8(domain_bytes).map_err(|_| ReplyError::Invalid)?;
            let code_bytes = take_slice(&body, &mut cursor, 8)?;
            let code = i64::from_le_bytes([
                code_bytes[0],
                code_bytes[1],
                code_bytes[2],
                code_bytes[3],
                code_bytes[4],
                code_bytes[5],
                code_bytes[6],
                code_bytes[7],
            ]);
            let code = isize::try_from(code).map_err(|_| ReplyError::Invalid)?;
            HelperReply::Failure(EngineFailure::new(domain, code))
        }
        _ => return Err(ReplyError::Invalid),
    };
    if cursor != body.len() {
        return Err(ReplyError::Invalid);
    }
    Ok(reply)
}

fn temporary_failure(code: isize) -> OcrError {
    OcrError::EngineFailure(EngineFailure::new(HELPER_FAILURE_DOMAIN, code))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExchangeError {
    Timeout,
    BadReply,
    Died,
}

impl ExchangeError {
    fn code(self) -> isize {
        match self {
            ExchangeError::Timeout => CODE_TIMEOUT,
            ExchangeError::BadReply => CODE_BAD_REPLY,
            ExchangeError::Died => CODE_DIED,
        }
    }
}

impl From<ReplyError> for ExchangeError {
    fn from(error: ReplyError) -> Self {
        match error {
            ReplyError::Io => ExchangeError::Died,
            ReplyError::Cut | ReplyError::Invalid | ReplyError::TooLarge => ExchangeError::BadReply,
        }
    }
}

struct HelperConfig {
    program: Option<PathBuf>,
    args: Vec<OsString>,
    first_answer_timeout: Duration,
    page_timeout: Duration,
    idle_timeout: Duration,
    clock: Arc<dyn Clock>,
}

struct HelperChild {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
}

struct HelperState {
    child: Option<HelperChild>,
    warm: bool,
    next_sequence: u32,
    first_answer_timeout: Duration,
    last_used: Duration,
}

struct IdleWake {
    generation: Mutex<u64>,
    changed: Condvar,
}

impl IdleWake {
    fn new() -> Self {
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

    fn signal(&self) {
        let mut generation = self.lock();
        *generation = generation.wrapping_add(1);
        self.changed.notify_all();
    }
}

pub(crate) struct HelperService {
    config: HelperConfig,
    state: Mutex<HelperState>,
    current_pid: AtomicU32,
    idle_wake: Arc<IdleWake>,
    #[cfg(debug_assertions)]
    idle_offset: Mutex<Duration>,
    #[cfg(debug_assertions)]
    idle_wakes: AtomicUsize,
    #[cfg(debug_assertions)]
    idle_checks: AtomicUsize,
    #[cfg(debug_assertions)]
    helper_starts: AtomicUsize,
    #[cfg(debug_assertions)]
    recognize_calls: AtomicUsize,
    #[cfg(debug_assertions)]
    helper_pids: Mutex<Vec<u32>>,
    #[cfg(debug_assertions)]
    observed_timeouts: Mutex<Vec<Duration>>,
}

impl std::fmt::Debug for HelperService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HelperService")
            .field("pid", &self.current_pid())
            .finish()
    }
}

static SHARED_HELPER: OnceLock<Arc<HelperService>> = OnceLock::new();

pub(crate) fn shared_service() -> Arc<HelperService> {
    Arc::clone(SHARED_HELPER.get_or_init(|| {
        HelperService::new(HelperConfig {
            program: std::env::current_exe().ok(),
            args: vec![OsString::from(HELPER_ARG)],
            first_answer_timeout: FIRST_ANSWER_TIMEOUT,
            page_timeout: PAGE_TIMEOUT,
            idle_timeout: IDLE_TIMEOUT,
            clock: clock::system(),
        })
    }))
}

#[cfg(test)]
mod monitor_test_hook {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Condvar, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    static ENABLED: AtomicBool = AtomicBool::new(false);

    struct State {
        reached: bool,
        released: bool,
        finished: bool,
    }

    static STATE: Mutex<State> = Mutex::new(State {
        reached: false,
        released: false,
        finished: false,
    });
    static REACHED: Condvar = Condvar::new();
    static RELEASED: Condvar = Condvar::new();
    static FINISHED: Condvar = Condvar::new();

    fn state() -> MutexGuard<'static, State> {
        STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn enable() {
        let mut current = state();
        current.reached = false;
        current.released = false;
        current.finished = false;
        ENABLED.store(true, Ordering::SeqCst);
    }

    pub(super) fn pause_if_enabled() {
        if !ENABLED.swap(false, Ordering::SeqCst) {
            return;
        }
        let mut current = state();
        current.reached = true;
        REACHED.notify_all();
        while !current.released {
            current = RELEASED
                .wait(current)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    pub(super) fn wait_reached(timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut current = state();
        while !current.reached {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            current = REACHED
                .wait_timeout(current, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        true
    }

    pub(super) fn release() {
        let mut current = state();
        current.released = true;
        RELEASED.notify_all();
    }

    pub(super) fn finished() {
        let mut current = state();
        current.finished = true;
        FINISHED.notify_all();
    }

    pub(super) fn wait_finished(timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut current = state();
        while !current.finished {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            current = FINISHED
                .wait_timeout(current, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        true
    }
}

fn idle_monitor(weak: std::sync::Weak<HelperService>, wake: Arc<IdleWake>, idle_timeout: Duration) {
    loop {
        let generation = wake.lock();
        let Some(service) = weak.upgrade() else {
            break;
        };
        #[cfg(debug_assertions)]
        service.idle_wakes.fetch_add(1, Ordering::SeqCst);
        let wait_for = {
            let mut state = service.lock_state();
            if state.child.is_none() {
                None
            } else {
                let elapsed = service.idle_now().saturating_sub(state.last_used);
                if elapsed >= idle_timeout {
                    service.end_helper(&mut state);
                    None
                } else {
                    Some(idle_timeout - elapsed)
                }
            }
        };
        #[cfg(debug_assertions)]
        service.idle_checks.fetch_add(1, Ordering::SeqCst);
        let observed = *generation;
        #[cfg(test)]
        monitor_test_hook::pause_if_enabled();
        drop(generation);
        drop(service);
        let mut generation = wake.lock();
        if *generation != observed {
            continue;
        }
        if let Some(duration) = wait_for {
            let deadline = Instant::now() + duration;
            loop {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                generation = wake.wait_timeout(generation, deadline - now);
                if *generation != observed {
                    break;
                }
            }
        } else {
            while *generation == observed {
                generation = wake.wait(generation);
            }
        }
    }
    #[cfg(test)]
    monitor_test_hook::finished();
}

impl HelperService {
    fn new(config: HelperConfig) -> Arc<Self> {
        let first_answer_timeout = config.first_answer_timeout;
        let idle_timeout = config.idle_timeout;
        let last_used = config.clock.now();
        let service = Arc::new(Self {
            config,
            state: Mutex::new(HelperState {
                child: None,
                warm: false,
                next_sequence: 0,
                first_answer_timeout,
                last_used,
            }),
            current_pid: AtomicU32::new(0),
            idle_wake: Arc::new(IdleWake::new()),
            #[cfg(debug_assertions)]
            idle_offset: Mutex::new(Duration::ZERO),
            #[cfg(debug_assertions)]
            idle_wakes: AtomicUsize::new(0),
            #[cfg(debug_assertions)]
            idle_checks: AtomicUsize::new(0),
            #[cfg(debug_assertions)]
            helper_starts: AtomicUsize::new(0),
            #[cfg(debug_assertions)]
            recognize_calls: AtomicUsize::new(0),
            #[cfg(debug_assertions)]
            helper_pids: Mutex::new(Vec::new()),
            #[cfg(debug_assertions)]
            observed_timeouts: Mutex::new(Vec::new()),
        });
        if !idle_timeout.is_zero() {
            let weak = Arc::downgrade(&service);
            let wake = Arc::clone(&service.idle_wake);
            let _ = thread::Builder::new()
                .name("ligpit-ocr-idle".to_string())
                .spawn(move || idle_monitor(weak, wake, idle_timeout));
        }
        service
    }

    fn idle_now(&self) -> Duration {
        let now = self.config.clock.now();
        #[cfg(debug_assertions)]
        {
            let offset = *self
                .idle_offset
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            now.saturating_add(offset)
        }
        #[cfg(not(debug_assertions))]
        {
            now
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn advance_idle_clock(&self, by: Duration) {
        *self
            .idle_offset
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) += by;
        self.idle_wake.signal();
    }

    #[cfg(debug_assertions)]
    pub(crate) fn idle_wakes(&self) -> usize {
        self.idle_wakes.load(Ordering::SeqCst)
    }

    #[cfg(debug_assertions)]
    pub(crate) fn idle_checks(&self) -> usize {
        self.idle_checks.load(Ordering::SeqCst)
    }

    #[cfg(debug_assertions)]
    pub(crate) fn helper_starts(&self) -> usize {
        self.helper_starts.load(Ordering::SeqCst)
    }

    #[cfg(debug_assertions)]
    pub(crate) fn recognize_calls(&self) -> usize {
        self.recognize_calls.load(Ordering::SeqCst)
    }

    #[cfg(debug_assertions)]
    pub(crate) fn helper_pids(&self) -> Vec<u32> {
        self.helper_pids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    #[cfg(debug_assertions)]
    pub(crate) fn observed_timeouts(&self) -> Vec<Duration> {
        self.observed_timeouts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    #[cfg(debug_assertions)]
    pub(crate) fn for_tests(
        program: PathBuf,
        fake_mode: Option<&str>,
        first_answer_timeout: Duration,
        page_timeout: Duration,
    ) -> Arc<Self> {
        Self::for_tests_with_idle(
            program,
            fake_mode,
            first_answer_timeout,
            page_timeout,
            IDLE_TIMEOUT,
        )
    }

    #[cfg(debug_assertions)]
    pub(crate) fn for_tests_with_idle(
        program: PathBuf,
        fake_mode: Option<&str>,
        first_answer_timeout: Duration,
        page_timeout: Duration,
        idle_timeout: Duration,
    ) -> Arc<Self> {
        Self::for_tests_with_idle_clock(
            program,
            fake_mode,
            first_answer_timeout,
            page_timeout,
            idle_timeout,
            clock::system(),
        )
    }

    #[cfg(debug_assertions)]
    pub(crate) fn for_tests_with_idle_clock(
        program: PathBuf,
        fake_mode: Option<&str>,
        first_answer_timeout: Duration,
        page_timeout: Duration,
        idle_timeout: Duration,
        clock: Arc<dyn Clock>,
    ) -> Arc<Self> {
        let mut args = vec![OsString::from(HELPER_ARG)];
        if let Some(mode) = fake_mode {
            args.push(OsString::from(format!("{FAKE_ARG_PREFIX}{mode}")));
        }
        Self::new(HelperConfig {
            program: Some(program),
            args,
            first_answer_timeout,
            page_timeout,
            idle_timeout,
            clock,
        })
    }

    pub(crate) fn current_pid(&self) -> Option<u32> {
        match self.current_pid.load(Ordering::SeqCst) {
            0 => None,
            pid => Some(pid),
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn is_warm(&self) -> bool {
        self.lock_state().warm
    }

    fn end_helper(&self, state: &mut HelperState) {
        if let Some(HelperChild {
            mut child,
            stdin,
            stdout,
        }) = state.child.take()
        {
            drop(stdin);
            drop(stdout);
            let _ = child.kill();
            let _ = child.wait();
        }
        state.warm = false;
        self.current_pid.store(0, Ordering::SeqCst);
    }

    fn lock_state(&self) -> MutexGuard<'_, HelperState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn reap_dead(&self, state: &mut HelperState) {
        let dead = match state.child.as_mut() {
            Some(child) => matches!(child.child.try_wait(), Ok(Some(_))),
            None => false,
        };
        if dead {
            state.child = None;
            state.warm = false;
            self.current_pid.store(0, Ordering::SeqCst);
        }
    }

    fn spawn(&self, state: &mut HelperState) -> std::result::Result<(), isize> {
        let Some(program) = self.config.program.as_ref() else {
            return Err(CODE_SPAWN);
        };
        let mut command = Command::new(program);
        command.args(&self.config.args);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|_| CODE_SPAWN)?;
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CODE_SPAWN);
        };
        let Some(stdout) = child.stdout.take() else {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            return Err(CODE_SPAWN);
        };
        let pid = child.id();
        self.current_pid.store(pid, Ordering::SeqCst);
        #[cfg(debug_assertions)]
        {
            self.helper_starts.fetch_add(1, Ordering::SeqCst);
            self.helper_pids
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(pid);
        }
        state.child = Some(HelperChild {
            child,
            stdin,
            stdout,
        });
        state.warm = false;
        state.last_used = self.idle_now();
        Ok(())
    }

    fn exchange(
        child: &mut HelperChild,
        width: u32,
        height: u32,
        sequence: u32,
        pixels: &[u8],
        timeout: Duration,
        clock: &dyn Clock,
    ) -> std::result::Result<HelperReply, ExchangeError> {
        let HelperChild {
            child: process,
            stdin,
            stdout,
        } = child;
        let (sender, receiver) = mpsc::channel();
        thread::scope(|scope| {
            let worker = scope.spawn(move || {
                let outcome = write_rgb_request(stdin, width, height, sequence, pixels)
                    .map_err(|_| ExchangeError::Died)
                    .and_then(|()| read_reply(stdout).map_err(ExchangeError::from));
                let _ = sender.send(outcome);
            });
            let outcome = match clock::wait_for(&receiver, clock, timeout) {
                Ok(outcome) => outcome,
                Err(WaitError::Timeout) => Err(ExchangeError::Timeout),
                Err(WaitError::Disconnected) => Err(ExchangeError::Died),
            };
            if outcome.is_err() {
                let _ = process.kill();
                let _ = process.wait();
            }
            let _ = worker.join();
            outcome
        })
    }

    pub(crate) fn recognize(
        &self,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Result<Vec<RawObservation>> {
        self.recognize_with(width, height, pixels, false)
    }

    pub(crate) fn recognize_fresh(
        &self,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Result<Vec<RawObservation>> {
        self.recognize_with(width, height, pixels, true)
    }

    fn recognize_with(
        &self,
        width: u32,
        height: u32,
        pixels: &[u8],
        fresh: bool,
    ) -> Result<Vec<RawObservation>> {
        let mut state = self.lock_state();
        self.reap_dead(&mut state);
        if fresh && state.child.is_some() {
            self.end_helper(&mut state);
        }
        if state.child.is_none() {
            if let Err(code) = self.spawn(&mut state) {
                return Err(temporary_failure(code));
            }
        }
        let next = state.next_sequence.wrapping_add(1);
        let sequence = if next == 0 { 1 } else { next };
        state.next_sequence = sequence;
        let was_warm = state.warm;
        let timeout = if was_warm {
            self.config.page_timeout
        } else {
            state.first_answer_timeout
        };
        #[cfg(debug_assertions)]
        self.observed_timeouts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(timeout);
        let outcome = match state.child.as_mut() {
            Some(child) => {
                #[cfg(debug_assertions)]
                self.recognize_calls.fetch_add(1, Ordering::SeqCst);
                Self::exchange(
                    child,
                    width,
                    height,
                    sequence,
                    pixels,
                    timeout,
                    self.config.clock.as_ref(),
                )
            }
            None => Err(ExchangeError::Died),
        };
        let result = match outcome {
            Ok(HelperReply::Observations(observations)) => {
                state.warm = true;
                state.first_answer_timeout = self.config.first_answer_timeout;
                Ok(observations)
            }
            Ok(HelperReply::Failure(failure)) => {
                if failure.is_temporary() {
                    self.end_helper(&mut state);
                } else {
                    state.warm = true;
                    state.first_answer_timeout = self.config.first_answer_timeout;
                }
                Err(OcrError::EngineFailure(failure))
            }
            Err(error) => {
                state.child = None;
                state.warm = false;
                self.current_pid.store(0, Ordering::SeqCst);
                if error == ExchangeError::Timeout && !was_warm {
                    state.first_answer_timeout =
                        next_first_answer_timeout(state.first_answer_timeout);
                }
                Err(temporary_failure(error.code()))
            }
        };
        state.last_used = self.idle_now();
        drop(state);
        self.idle_wake.signal();
        result
    }
}

impl Drop for HelperService {
    fn drop(&mut self) {
        self.idle_wake.signal();
        let mut state = self.lock_state();
        if let Some(HelperChild {
            mut child,
            stdin,
            stdout,
        }) = state.child.take()
        {
            drop(stdin);
            drop(stdout);
            for _ in 0..100 {
                match child.try_wait() {
                    Ok(Some(_)) => return,
                    Ok(None) => thread::sleep(Duration::from_millis(5)),
                    Err(_) => break,
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(debug_assertions)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum FakeMode {
    Answer,
    EmptyOnce,
    EmptyTwice,
    EmptyAlways,
    Hang,
    HangOnce,
    DieHalfway,
    DieHalfwayOnce,
    Nonsense,
    HugeLength,
    TempError,
    TempErrorOnce,
    PermanentError,
    SlowOnce,
    TimeoutCheck,
    WaitForFile(PathBuf),
}

#[cfg(debug_assertions)]
impl FakeMode {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "answer" => Some(Self::Answer),
            "empty-once" => Some(Self::EmptyOnce),
            "empty-twice" => Some(Self::EmptyTwice),
            "empty-always" => Some(Self::EmptyAlways),
            "hang" => Some(Self::Hang),
            "hang-once" => Some(Self::HangOnce),
            "die-halfway" => Some(Self::DieHalfway),
            "die-halfway-once" => Some(Self::DieHalfwayOnce),
            "nonsense" => Some(Self::Nonsense),
            "huge-length" => Some(Self::HugeLength),
            "temp-error" => Some(Self::TempError),
            "temp-error-once" => Some(Self::TempErrorOnce),
            "permanent-error" => Some(Self::PermanentError),
            "slow-once" => Some(Self::SlowOnce),
            "timeout-check" => Some(Self::TimeoutCheck),
            _ => value
                .strip_prefix("wait-file:")
                .map(|path| Self::WaitForFile(PathBuf::from(path))),
        }
    }
}

#[cfg(not(debug_assertions))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FakeMode {}

/// Runs the helper server when the private helper argument is present.
/// Returns immediately in the normal app process.
pub fn run_helper_if_requested() {
    let mut args = std::env::args_os().skip(1);
    let Some(first) = args.next() else {
        return;
    };
    if first != OsStr::new(HELPER_ARG) {
        return;
    }
    #[cfg(debug_assertions)]
    let fake = args
        .next()
        .and_then(|arg| arg.into_string().ok())
        .and_then(|arg| arg.strip_prefix(FAKE_ARG_PREFIX).and_then(FakeMode::parse));
    #[cfg(not(debug_assertions))]
    let fake = None;
    run_helper_server(fake);
}

#[cfg(debug_assertions)]
fn fake_empty() -> HelperReply {
    HelperReply::Observations(Vec::new())
}

#[cfg(debug_assertions)]
fn fake_answer() -> HelperReply {
    HelperReply::Observations(vec![RawObservation {
        texts: vec!["Fake helper reading 2468".to_string()],
        confidence: Some(0.9),
        corners: [
            OcrPoint { x: 0.1, y: 0.1 },
            OcrPoint { x: 0.7, y: 0.1 },
            OcrPoint { x: 0.7, y: 0.2 },
            OcrPoint { x: 0.1, y: 0.2 },
        ],
    }])
}

#[cfg(debug_assertions)]
const FAKE_TEMP_ERROR_DELAY: Duration = Duration::from_millis(200);
#[cfg(debug_assertions)]
const FAKE_SLOW_DELAY: Duration = Duration::from_millis(600);

#[cfg(debug_assertions)]
fn fake_temporary_failure() -> HelperReply {
    HelperReply::Failure(EngineFailure::new("TextRecognition.CRImageReaderError", 1))
}

#[cfg(debug_assertions)]
fn fake_permanent_failure() -> HelperReply {
    HelperReply::Failure(EngineFailure::new("com.apple.Vision", 13))
}

#[cfg(debug_assertions)]
enum FakeAction {
    Reply(HelperReply),
    ReplyAfter(Duration, HelperReply),
    WaitForFile(PathBuf),
    Hang,
    DieHalfway,
    Nonsense,
    HugeLength,
}

#[cfg(debug_assertions)]
fn fake_action(mode: &FakeMode, sequence: u32) -> FakeAction {
    match mode {
        FakeMode::Answer => FakeAction::Reply(fake_answer()),
        FakeMode::EmptyOnce => {
            if sequence <= 1 {
                FakeAction::Reply(fake_empty())
            } else {
                FakeAction::Reply(fake_answer())
            }
        }
        FakeMode::EmptyTwice => {
            if sequence <= 2 {
                FakeAction::Reply(fake_empty())
            } else {
                FakeAction::Reply(fake_answer())
            }
        }
        FakeMode::EmptyAlways => FakeAction::Reply(fake_empty()),
        FakeMode::Hang => FakeAction::Hang,
        FakeMode::HangOnce => {
            if sequence <= 1 {
                FakeAction::Hang
            } else {
                FakeAction::Reply(fake_answer())
            }
        }
        FakeMode::DieHalfway => FakeAction::DieHalfway,
        FakeMode::DieHalfwayOnce => {
            if sequence <= 1 {
                FakeAction::DieHalfway
            } else {
                FakeAction::Reply(fake_answer())
            }
        }
        FakeMode::Nonsense => FakeAction::Nonsense,
        FakeMode::HugeLength => FakeAction::HugeLength,
        FakeMode::TempError => FakeAction::Reply(fake_temporary_failure()),
        FakeMode::TempErrorOnce => {
            if sequence <= 1 {
                FakeAction::ReplyAfter(FAKE_TEMP_ERROR_DELAY, fake_temporary_failure())
            } else {
                FakeAction::Reply(fake_answer())
            }
        }
        FakeMode::PermanentError => FakeAction::Reply(fake_permanent_failure()),
        FakeMode::SlowOnce => {
            if sequence <= 1 {
                FakeAction::Hang
            } else {
                FakeAction::ReplyAfter(FAKE_SLOW_DELAY, fake_answer())
            }
        }
        FakeMode::TimeoutCheck => {
            if sequence == 2 {
                FakeAction::Reply(fake_answer())
            } else {
                FakeAction::Hang
            }
        }
        FakeMode::WaitForFile(path) => FakeAction::WaitForFile(path.clone()),
    }
}

fn run_helper_server(fake: Option<FakeMode>) -> ! {
    #[cfg(not(debug_assertions))]
    let _ = fake;
    let (sender, receiver) = mpsc::channel::<ReadRequest>();
    let reader = thread::Builder::new()
        .name("ligpit-ocr-helper-stdin".to_string())
        .spawn(move || {
            let stdin = io::stdin();
            let mut reader = stdin.lock();
            loop {
                match read_request(&mut reader) {
                    Ok(request) => {
                        if sender.send(request).is_err() {
                            std::process::exit(0);
                        }
                    }
                    Err(_) => std::process::exit(0),
                }
            }
        });
    if reader.is_err() {
        std::process::exit(0);
    }
    let stdout = io::stdout();
    let mut out = stdout.lock();
    for request in receiver {
        #[cfg(debug_assertions)]
        if let Some(mode) = &fake {
            match fake_action(mode, request.sequence) {
                FakeAction::Reply(reply) => {
                    if write_reply(&mut out, &reply).is_err() {
                        std::process::exit(0);
                    }
                }
                FakeAction::ReplyAfter(delay, reply) => {
                    thread::sleep(delay);
                    if write_reply(&mut out, &reply).is_err() {
                        std::process::exit(0);
                    }
                }
                FakeAction::WaitForFile(path) => {
                    while !path.exists() {
                        thread::sleep(Duration::from_millis(5));
                    }
                    if write_reply(&mut out, &fake_answer()).is_err() {
                        std::process::exit(0);
                    }
                }
                FakeAction::Hang => loop {
                    thread::sleep(Duration::from_secs(3600));
                },
                FakeAction::DieHalfway => {
                    let partial = [100u8, 0, 0, 0, 1, 2, 3, 4, 5];
                    let _ = out.write_all(&partial);
                    let _ = out.flush();
                    std::process::exit(1);
                }
                FakeAction::Nonsense => {
                    let body = [b'X'; 8];
                    let _ = out.write_all(&(body.len() as u32).to_le_bytes());
                    let _ = out.write_all(&body);
                    let _ = out.flush();
                }
                FakeAction::HugeLength => {
                    let _ = out.write_all(&u32::MAX.to_le_bytes());
                    let _ = out.flush();
                    loop {
                        thread::sleep(Duration::from_secs(3600));
                    }
                }
            }
            continue;
        }
        let ReadRequest {
            width,
            height,
            pixels,
            format,
            ..
        } = request;
        let recognized = match format {
            PixelFormat::Rgb => recognize_rgb_pixels(width, height, pixels),
            PixelFormat::Rgba => recognize_pixels(width, height, &pixels),
        };
        let reply = match recognized {
            Ok(observations) => HelperReply::Observations(observations),
            Err(failure) => HelperReply::Failure(failure),
        };
        if write_reply(&mut out, &reply).is_err() {
            std::process::exit(0);
        }
    }
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::EngineFailure;

    #[test]
    fn first_answer_timeout_doubles_to_twenty_minutes() {
        assert_eq!(
            next_first_answer_timeout(Duration::from_secs(300)),
            Duration::from_secs(600)
        );
        assert_eq!(
            next_first_answer_timeout(Duration::from_secs(600)),
            Duration::from_secs(1200)
        );
        assert_eq!(
            next_first_answer_timeout(Duration::from_secs(1200)),
            Duration::from_secs(1200)
        );
        assert_eq!(
            next_first_answer_timeout(Duration::from_millis(400)),
            Duration::from_millis(800)
        );
    }

    #[test]
    fn request_round_trip_and_bad_lengths_are_rejected() {
        let pixels = vec![255u8; 2 * 2 * 4];
        let mut bytes = Vec::new();
        write_request(&mut bytes, 2, 2, 7, &pixels).expect("write request");
        let request = read_request(&mut io::Cursor::new(&bytes)).expect("read request");
        assert_eq!(request.width, 2);
        assert_eq!(request.height, 2);
        assert_eq!(request.sequence, 7);
        assert_eq!(request.pixels, pixels);

        let mut wrong = bytes.clone();
        wrong[12..16].copy_from_slice(&100u32.to_le_bytes());
        assert_eq!(
            read_request(&mut io::Cursor::new(&wrong)).unwrap_err(),
            ProtocolError::Invalid
        );

        let mut huge = [0u8; REQUEST_HEADER_LEN];
        huge[..4].copy_from_slice(&REQUEST_MAGIC);
        huge[4..8].copy_from_slice(&1u32.to_le_bytes());
        huge[8..12].copy_from_slice(&1u32.to_le_bytes());
        huge[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            read_request(&mut io::Cursor::new(&huge)).unwrap_err(),
            ProtocolError::Invalid
        );

        assert!(write_request(&mut Vec::new(), 2, 2, 1, &[0u8; 4]).is_err());
    }

    #[test]
    fn rgb_request_round_trip_and_bad_lengths_are_rejected() {
        let pixels = vec![200u8; 2 * 2 * 3];
        let mut bytes = Vec::new();
        write_rgb_request(&mut bytes, 2, 2, 9, &pixels).expect("write rgb request");
        let request = read_request(&mut io::Cursor::new(&bytes)).expect("read rgb request");
        assert_eq!(request.width, 2);
        assert_eq!(request.height, 2);
        assert_eq!(request.sequence, 9);
        assert_eq!(request.pixels, pixels);
        assert_eq!(request.format, PixelFormat::Rgb);

        let mut wrong = bytes.clone();
        wrong[12..16].copy_from_slice(&5u32.to_le_bytes());
        assert_eq!(
            read_request(&mut io::Cursor::new(&wrong)).unwrap_err(),
            ProtocolError::Invalid
        );

        let mut tiny_claims_huge = [0u8; REQUEST_HEADER_LEN];
        tiny_claims_huge[..4].copy_from_slice(&RGB_REQUEST_MAGIC);
        tiny_claims_huge[4..8].copy_from_slice(&100_000u32.to_le_bytes());
        tiny_claims_huge[8..12].copy_from_slice(&100_000u32.to_le_bytes());
        tiny_claims_huge[12..16].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(
            read_request(&mut io::Cursor::new(&tiny_claims_huge)).unwrap_err(),
            ProtocolError::Invalid
        );

        let mut too_wide = [0u8; REQUEST_HEADER_LEN];
        too_wide[..4].copy_from_slice(&RGB_REQUEST_MAGIC);
        too_wide[4..8].copy_from_slice(&(crate::decode::MAX_DECODE_LONG_EDGE_PX + 1).to_le_bytes());
        too_wide[8..12].copy_from_slice(&1u32.to_le_bytes());
        too_wide[12..16].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            read_request(&mut io::Cursor::new(&too_wide)).unwrap_err(),
            ProtocolError::Invalid
        );

        assert!(write_rgb_request(&mut Vec::new(), 2, 2, 1, &[0u8; 3]).is_err());
        assert!(write_rgb_request(&mut Vec::new(), 0, 2, 1, &[]).is_err());
    }

    #[test]
    fn reply_round_trip_keeps_observations_and_errors() {
        let observations = vec![RawObservation {
            texts: vec!["first candidate".to_string(), "second".to_string()],
            confidence: Some(0.75),
            corners: [
                OcrPoint { x: 0.1, y: 0.2 },
                OcrPoint { x: 0.3, y: 0.2 },
                OcrPoint { x: 0.3, y: 0.4 },
                OcrPoint { x: 0.1, y: 0.4 },
            ],
        }];
        let reply = HelperReply::Observations(observations);
        let mut bytes = Vec::new();
        write_reply(&mut bytes, &reply).expect("write reply");
        assert_eq!(
            read_reply(&mut io::Cursor::new(&bytes)).expect("read reply"),
            reply
        );

        let error = HelperReply::Failure(EngineFailure::new("com.apple.Vision", 20));
        let mut bytes = Vec::new();
        write_reply(&mut bytes, &error).expect("write error reply");
        assert_eq!(
            read_reply(&mut io::Cursor::new(&bytes)).expect("read error reply"),
            error
        );
    }

    #[test]
    fn reply_rejects_huge_or_nonsense_lengths_before_allocating() {
        let huge = u32::MAX.to_le_bytes();
        assert_eq!(
            read_reply(&mut io::Cursor::new(huge)).unwrap_err(),
            ReplyError::TooLarge
        );

        let mut nonsense = Vec::new();
        nonsense.extend_from_slice(&8u32.to_le_bytes());
        nonsense.extend_from_slice(b"XXXXXXXX");
        assert_eq!(
            read_reply(&mut io::Cursor::new(&nonsense)).unwrap_err(),
            ReplyError::Invalid
        );

        let mut inner_huge = Vec::new();
        let body_len = 4 + 1 + 4 + 1 + 4; // magic + kind + count + flags + huge text length
        inner_huge.extend_from_slice(&(body_len as u32).to_le_bytes());
        inner_huge.extend_from_slice(&RESPONSE_MAGIC);
        inner_huge.push(0);
        inner_huge.extend_from_slice(&1u32.to_le_bytes());
        inner_huge.push(0);
        inner_huge.extend_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            read_reply(&mut io::Cursor::new(&inner_huge)).unwrap_err(),
            ReplyError::Invalid
        );

        let mut cut = Vec::new();
        cut.extend_from_slice(&100u32.to_le_bytes());
        cut.extend_from_slice(b"short");
        assert_eq!(
            read_reply(&mut io::Cursor::new(&cut)).unwrap_err(),
            ReplyError::Cut
        );
    }

    #[test]
    fn idle_monitor_as_last_owner_does_not_deadlock() {
        monitor_test_hook::enable();
        let service = HelperService::new(HelperConfig {
            program: None,
            args: Vec::new(),
            first_answer_timeout: Duration::from_secs(1),
            page_timeout: Duration::from_secs(1),
            idle_timeout: Duration::from_secs(60),
            clock: clock::system(),
        });
        assert!(
            monitor_test_hook::wait_reached(Duration::from_secs(5)),
            "idle monitor should reach the pause point"
        );
        assert_eq!(Arc::strong_count(&service), 2);
        drop(service);
        monitor_test_hook::release();
        assert!(
            monitor_test_hook::wait_finished(Duration::from_secs(3)),
            "idle monitor deadlocked when it held the last reference"
        );
    }

    #[test]
    fn reply_rejects_bad_counts_flags_utf8_and_trailing_bytes() {
        fn framed(body: &[u8]) -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(body);
            out
        }

        let mut too_many = Vec::new();
        too_many.extend_from_slice(&RESPONSE_MAGIC);
        too_many.push(0);
        too_many.extend_from_slice(&(MAX_OBSERVATIONS as u32 + 1).to_le_bytes());
        assert_eq!(
            read_reply(&mut io::Cursor::new(framed(&too_many))).unwrap_err(),
            ReplyError::Invalid
        );

        let mut bad_flags = Vec::new();
        bad_flags.extend_from_slice(&RESPONSE_MAGIC);
        bad_flags.push(0);
        bad_flags.extend_from_slice(&1u32.to_le_bytes());
        bad_flags.push(2);
        assert_eq!(
            read_reply(&mut io::Cursor::new(framed(&bad_flags))).unwrap_err(),
            ReplyError::Invalid
        );

        let mut bad_utf8 = Vec::new();
        bad_utf8.extend_from_slice(&RESPONSE_MAGIC);
        bad_utf8.push(0);
        bad_utf8.extend_from_slice(&1u32.to_le_bytes());
        bad_utf8.push(0);
        for _ in 0..4 {
            bad_utf8.extend_from_slice(&0f32.to_le_bytes());
            bad_utf8.extend_from_slice(&0f32.to_le_bytes());
        }
        bad_utf8.push(1);
        bad_utf8.extend_from_slice(&1u32.to_le_bytes());
        bad_utf8.push(0xff);
        assert_eq!(
            read_reply(&mut io::Cursor::new(framed(&bad_utf8))).unwrap_err(),
            ReplyError::Invalid
        );

        let mut valid = Vec::new();
        write_reply(
            &mut valid,
            &HelperReply::Failure(EngineFailure::new("com.apple.Vision", 9)),
        )
        .expect("valid reply");
        let mut trailing = valid.clone();
        trailing.push(0);
        let len = (trailing.len() - 4) as u32;
        trailing[..4].copy_from_slice(&len.to_le_bytes());
        assert_eq!(
            read_reply(&mut io::Cursor::new(&trailing)).unwrap_err(),
            ReplyError::Invalid
        );
    }
}
