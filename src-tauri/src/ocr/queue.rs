//! Background OCR queue with two workers, progress events and cancellation.
//!
//! A reading belongs to the content hash of the bytes that were read. It is
//! saved under that hash in `.ligpit/ocr/<sha256>.txt` and then every index
//! row with that hash is updated together with its search text in one
//! transaction, wherever the file is now. That makes filing a paper while it
//! is being read safe. Cloud files that are not downloaded stay queued and
//! are reported as waiting; an unavailable OS reader or a temporary system
//! failure leaves the file queued for the next start instead of saving a
//! finished failure.

use crate::clock::{self, Clock};
use crate::db::{self, Db, DbError};
use crate::fsops;
use crate::metadata;
use crate::ocr::{self, OcrEngine, OcrError, OcrOutcome};
use crate::qr;
use crate::qr_detect::{
    check_codes as check_picture_codes, CodeCheck as PictureCodeCheck, DetectedCode,
};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use thiserror::Error;

/// At most this many OCR jobs read at the same time.
pub const MAX_OCR_WORKERS: usize = 2;
const SHA_LOCK_STRIPES: usize = 64;

#[derive(Debug, Error)]
pub enum OcrQueueError {
    #[error(transparent)]
    Db(#[from] DbError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrFileState {
    Queued,
    Running,
    Done,
    Partial,
    NoText,
    NeedsPassword,
    Waiting,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrFileProgress {
    pub path: PathBuf,
    pub rel_path: String,
    pub state: OcrFileState,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrQueueSnapshot {
    pub total: usize,
    pub completed: usize,
    pub running: usize,
    pub queued: usize,
    pub waiting: usize,
    pub failed: usize,
    pub files: Vec<OcrFileProgress>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrProgressEvent {
    pub path: PathBuf,
    pub rel_path: String,
    pub state: OcrFileState,
    pub overall_done: usize,
    pub overall_total: usize,
    pub detail: Option<String>,
}

struct Job {
    path: PathBuf,
    rel_path: String,
    /// Background check of a saved unmarked reading. Its usable text and row
    /// state stay as they are while the check runs.
    keep_state: bool,
}

#[derive(Clone)]
struct Reading {
    state: OcrFileState,
    state_name: &'static str,
    engine: Option<String>,
    text: String,
    detail: Option<String>,
    rotation: Option<i32>,
    code_check: Option<u32>,
    has_code: Option<bool>,
    fresh: bool,
}

/// Three answers after looking for codes: not looked at, looked at (none or
/// some found), or could not be checked after the smaller-copy retry.
#[derive(Debug, Clone)]
enum CodeCheckOutcome {
    NotChecked,
    Checked(Vec<DetectedCode>),
    CouldNotCheck {
        codes: Vec<DetectedCode>,
        seen: bool,
    },
}

impl CodeCheckOutcome {
    fn codes(&self) -> &[DetectedCode] {
        match self {
            Self::NotChecked => &[],
            Self::Checked(codes) | Self::CouldNotCheck { codes, .. } => codes,
        }
    }

    fn could_not_check(&self) -> bool {
        matches!(self, Self::CouldNotCheck { .. })
    }

    fn mark(&self) -> Option<u32> {
        match self {
            Self::Checked(_) => Some(metadata::OCR_CODE_CHECK_VERSION),
            Self::CouldNotCheck { seen: true, .. } => Some(metadata::OCR_CODE_CHECK_VERSION),
            Self::NotChecked | Self::CouldNotCheck { seen: false, .. } => None,
        }
    }

    fn has_code(&self) -> Option<bool> {
        match self {
            Self::Checked(codes) => Some(!codes.is_empty()),
            Self::CouldNotCheck { codes, .. } => Some(!codes.is_empty()),
            Self::NotChecked => None,
        }
    }
}

struct CodeCheckAccumulator {
    found: Vec<DetectedCode>,
    failed: bool,
    seen: bool,
}

impl CodeCheckAccumulator {
    fn new() -> Self {
        Self {
            found: Vec::new(),
            failed: false,
            seen: false,
        }
    }

    fn observe(&mut self, image: &image::DynamicImage) {
        self.seen = true;
        match check_picture_codes(image) {
            PictureCodeCheck::NoCodes => {}
            PictureCodeCheck::Codes(codes) => push_detected_codes(&mut self.found, codes),
            PictureCodeCheck::CouldNotCheck(_) => self.failed = true,
        }
    }

    fn finish(self, missed_pictures: bool) -> CodeCheckOutcome {
        if self.failed || missed_pictures {
            CodeCheckOutcome::CouldNotCheck {
                codes: self.found,
                seen: self.seen,
            }
        } else {
            CodeCheckOutcome::Checked(self.found)
        }
    }
}

#[derive(Clone)]
struct CandidateReady {
    reading: Reading,
    words: String,
}

enum CandidateReadState {
    Running,
    Done(Option<CandidateReady>),
    Failed(OcrError),
}

struct CandidateRead {
    state: Mutex<CandidateReadState>,
    changed: Condvar,
}

fn start_candidate_read(
    inner: &Arc<Inner>,
    entry: Arc<CandidateRead>,
    image: Arc<image::DynamicImage>,
    codes: Vec<DetectedCode>,
) {
    let engine = Arc::clone(&inner.engine);
    let thread_entry = Arc::clone(&entry);
    let spawned = std::thread::Builder::new()
        .name("ligpit-qr-words".to_string())
        .spawn(move || {
            let ready = match engine.ocr_image(&image) {
                Ok(output) => {
                    let usable = ocr::alnum_count(&output.text) >= ocr::MIN_TEXT_ALNUM;
                    let reading = Reading::from_done(output, false, None);
                    let check = CodeCheckOutcome::Checked(codes.clone());
                    let sanitized = sanitize_reading(reading, &check);
                    let words = sanitized.text.clone();
                    let reading = if usable {
                        sanitized
                    } else {
                        Reading::no_text(None, None)
                    };
                    Ok(CandidateReady { reading, words })
                }
                Err(error) => Err(error),
            };
            let mut state = thread_entry
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *state = match ready {
                Ok(ready) => CandidateReadState::Done(Some(ready)),
                Err(error) => CandidateReadState::Failed(error),
            };
            thread_entry.changed.notify_all();
        });
    if spawned.is_err() {
        let mut state = entry
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *state = CandidateReadState::Failed(OcrError::Engine);
        entry.changed.notify_all();
    }
}

fn take_candidate_ready(inner: &Inner, sha256: &str) -> Option<Result<CandidateReady, OcrError>> {
    let entry = {
        let map = inner
            .candidate_reads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(map.get(sha256)?)
    };
    let mut state = entry
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    loop {
        match &mut *state {
            CandidateReadState::Running => {
                state = entry
                    .changed
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            CandidateReadState::Done(ready) => {
                let result = ready.clone();
                drop(state);
                inner
                    .candidate_reads
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(sha256);
                return result.map(Ok);
            }
            CandidateReadState::Failed(error) => {
                let error = std::mem::replace(error, OcrError::Engine);
                drop(state);
                inner
                    .candidate_reads
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(sha256);
                return Some(Err(error));
            }
        }
    }
}

fn rotation_header(degrees: i32) -> Option<i32> {
    let normalized = degrees.rem_euclid(360);
    if normalized == 0 {
        None
    } else {
        Some(normalized)
    }
}

impl Reading {
    fn has_words(&self) -> bool {
        !self.text.is_empty()
    }

    fn code_check_is_current(&self) -> bool {
        metadata::code_check_is_current_for(self.code_check, self.has_words(), self.has_code)
    }

    fn from_done(output: ocr::OcrOutput, partial: bool, rotation: Option<i32>) -> Self {
        let engine = if output.engine.trim().is_empty() {
            None
        } else {
            Some(output.engine)
        };
        if partial {
            Self {
                state: OcrFileState::Partial,
                state_name: "partial",
                engine,
                text: output.text,
                detail: Some("some pages could not be read".to_string()),
                rotation,
                code_check: None,
                has_code: None,
                fresh: true,
            }
        } else {
            Self {
                state: OcrFileState::Done,
                state_name: "done",
                engine,
                text: output.text,
                detail: None,
                rotation,
                code_check: None,
                has_code: None,
                fresh: true,
            }
        }
    }

    fn no_text(detail: Option<String>, rotation: Option<i32>) -> Self {
        Self {
            state: OcrFileState::NoText,
            state_name: "no_text",
            engine: None,
            text: String::new(),
            detail,
            rotation,
            code_check: None,
            has_code: None,
            fresh: true,
        }
    }

    fn needs_password(rotation: Option<i32>) -> Self {
        Self {
            state: OcrFileState::NeedsPassword,
            state_name: "needs_password",
            engine: None,
            text: String::new(),
            detail: Some("this PDF needs its password".to_string()),
            rotation,
            code_check: None,
            has_code: None,
            fresh: true,
        }
    }

    fn from_error(error: OcrError, rotation: Option<i32>) -> Self {
        Self::failed(error.to_string(), rotation)
    }

    fn failed(detail: String, rotation: Option<i32>) -> Self {
        Self {
            state: OcrFileState::Failed,
            state_name: "failed",
            engine: None,
            text: String::new(),
            detail: Some(detail),
            rotation,
            code_check: None,
            has_code: None,
            fresh: true,
        }
    }
}

fn cached_reading(
    record: Option<metadata::OcrRecord>,
    rotation: Option<i32>,
    code_check: Option<u32>,
    has_code: Option<bool>,
) -> Option<Reading> {
    let record = record?;
    match record.state.as_str() {
        "done" if ocr::alnum_count(&record.text) >= ocr::MIN_TEXT_ALNUM => Some(Reading {
            state: OcrFileState::Done,
            state_name: "done",
            engine: record.engine,
            text: record.text,
            detail: None,
            rotation,
            code_check,
            has_code,
            fresh: false,
        }),
        "no_text" => Some(Reading {
            state: OcrFileState::NoText,
            state_name: "no_text",
            engine: record.engine,
            text: String::new(),
            detail: None,
            rotation,
            code_check,
            has_code,
            fresh: false,
        }),
        "needs_password" => {
            let mut reading = Reading::needs_password(rotation);
            reading.code_check = code_check;
            reading.has_code = has_code;
            reading.fresh = false;
            Some(reading)
        }
        _ => None,
    }
}

fn saved_rotation(vault: &Path, sha256: &str) -> i32 {
    metadata::read_metadata(vault, sha256)
        .ok()
        .flatten()
        .map(|record| record.rotation_deg())
        .unwrap_or(0)
}

/// Only an old record without words needs its `has-code` line.
fn cached_has_code(
    vault: &Path,
    sha256: &str,
    code_check: Option<u32>,
    record: &metadata::OcrRecord,
) -> Option<bool> {
    if code_check == Some(1) && record.text.is_empty() {
        metadata::read_ocr_has_code(vault, sha256).ok().flatten()
    } else {
        None
    }
}

/// A saved reading is only reused when it was made in the page's current
/// direction.
fn cached_reading_current(vault: &Path, sha256: &str) -> Option<Reading> {
    let (record, stored_rotation, code_check) = metadata::read_ocr_record_full(vault, sha256)
        .ok()
        .flatten()?;
    if stored_rotation.unwrap_or(0) != saved_rotation(vault, sha256) {
        return None;
    }
    let has_code = cached_has_code(vault, sha256, code_check, &record);
    cached_reading(Some(record), stored_rotation, code_check, has_code)
}

fn cached_reading_any(vault: &Path, sha256: &str) -> Option<Reading> {
    let (record, stored_rotation, code_check) = metadata::read_ocr_record_full(vault, sha256)
        .ok()
        .flatten()?;
    let has_code = cached_has_code(vault, sha256, code_check, &record);
    cached_reading(Some(record), stored_rotation, code_check, has_code)
}

fn saved_text_reading(vault: &Path, sha256: &str) -> Option<Reading> {
    let (record, rotation, code_check) = metadata::read_ocr_record_full(vault, sha256)
        .ok()
        .flatten()?;
    let (state, state_name) = match record.state.as_str() {
        "done" => (OcrFileState::Done, "done"),
        "partial" => (OcrFileState::Partial, "partial"),
        _ => return None,
    };
    if ocr::alnum_count(&record.text) == 0 {
        return None;
    }
    Some(Reading {
        state,
        state_name,
        engine: record.engine,
        text: record.text,
        detail: None,
        rotation,
        code_check,
        has_code: None,
        fresh: false,
    })
}

fn saved_text_reading_current(vault: &Path, sha256: &str) -> Option<Reading> {
    let reading = saved_text_reading(vault, sha256)?;
    if reading.rotation.unwrap_or(0) != saved_rotation(vault, sha256) {
        return None;
    }
    Some(reading)
}

/// Waiting jobs in two first-in-first-out lines. Normal readings always run
/// before old code checks, and adding a job never walks either line.
#[derive(Default)]
struct JobLine {
    current: VecDeque<Job>,
    current_paths: HashSet<PathBuf>,
    old_checks: VecDeque<Job>,
}

impl JobLine {
    fn new() -> Self {
        Self::default()
    }

    fn is_empty(&self) -> bool {
        self.current.is_empty() && self.old_checks.is_empty()
    }

    fn only_old_work_left(&self) -> bool {
        self.current.is_empty()
    }

    fn push(&mut self, job: Job) {
        if job.keep_state {
            self.old_checks.push_back(job);
        } else {
            self.current_paths.insert(job.path.clone());
            self.current.push_back(job);
        }
    }

    fn pop_front(&mut self) -> Option<Job> {
        if let Some(job) = self.current.pop_front() {
            self.current_paths.remove(&job.path);
            return Some(job);
        }
        self.old_checks.pop_front()
    }

    fn has_current(&self, path: &Path) -> bool {
        self.current_paths.contains(path)
    }

    fn remove_path(&mut self, path: &Path) {
        let before = self.current.len();
        self.current.retain(|job| job.path != path);
        if self.current.len() != before {
            self.current_paths.remove(path);
        }
        self.old_checks.retain(|job| job.path != path);
    }

    fn remove_old_check(&mut self, path: &Path) -> bool {
        let before = self.old_checks.len();
        self.old_checks.retain(|job| job.path != path);
        self.old_checks.len() != before
    }

    fn clear(&mut self) {
        self.current.clear();
        self.current_paths.clear();
        self.old_checks.clear();
    }

    #[cfg(debug_assertions)]
    fn remove_current(&mut self) -> Vec<PathBuf> {
        self.current_paths.clear();
        self.current.drain(..).map(|job| job.path).collect()
    }
}

struct State {
    queue: JobLine,
    cancelled: bool,
    active: usize,
    active_paths: HashSet<PathBuf>,
    cancelled_paths: HashSet<PathBuf>,
    scheduled_paths: HashSet<PathBuf>,
    known: HashMap<PathBuf, OcrFileProgress>,
    order: Vec<PathBuf>,
    completed: usize,
    subscribers: Vec<mpsc::Sender<OcrProgressEvent>>,
    sha_stripes: Vec<Arc<Mutex<()>>>,
    force_paths: HashSet<PathBuf>,
    /// Read again after the running job, whatever the file holds.
    rerun_after: HashSet<PathBuf>,
    /// Read again after the running job only if the file's bytes changed.
    recheck_after: HashSet<PathBuf>,
    /// True while the background scanner is looking through saved readings.
    unmarked_scan_active: bool,
    #[cfg(debug_assertions)]
    workers_held: bool,
}

impl State {
    fn new() -> Self {
        Self {
            queue: JobLine::new(),
            cancelled: false,
            active: 0,
            active_paths: HashSet::new(),
            cancelled_paths: HashSet::new(),
            scheduled_paths: HashSet::new(),
            known: HashMap::new(),
            order: Vec::new(),
            completed: 0,
            subscribers: Vec::new(),
            sha_stripes: (0..SHA_LOCK_STRIPES)
                .map(|_| Arc::new(Mutex::new(())))
                .collect(),
            force_paths: HashSet::new(),
            rerun_after: HashSet::new(),
            recheck_after: HashSet::new(),
            unmarked_scan_active: false,
            #[cfg(debug_assertions)]
            workers_held: false,
        }
    }

    fn start_new_batch(&mut self) {
        self.known
            .retain(|_, entry| entry.state == OcrFileState::Waiting);
        let known = &self.known;
        self.order.retain(|path| known.contains_key(path));
        self.completed = 0;
    }
}

#[derive(Clone)]
struct QrMarkJob {
    sha256: String,
    contains: bool,
}

/// Sign-in mark work kept apart from `Inner`, so the saver thread waiting for
/// a mark or for the queue to close never keeps `Inner` alive.
struct QrMarks {
    state: Mutex<QrMarkState>,
    qr_marks_changed: Condvar,
}

struct QrMarkState {
    jobs: VecDeque<QrMarkJob>,
    /// One mark is past the gate and being read/written; close finishes it.
    writing: bool,
    closed: bool,
}

impl QrMarks {
    fn new() -> Self {
        Self {
            state: Mutex::new(QrMarkState {
                jobs: VecDeque::new(),
                writing: false,
                closed: false,
            }),
            qr_marks_changed: Condvar::new(),
        }
    }

    fn busy(&self) -> bool {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        !state.jobs.is_empty() || state.writing
    }
}

struct Inner {
    vault: PathBuf,
    db: Mutex<Option<Arc<Db>>>,
    db_gate: Mutex<()>,
    engine: Arc<dyn OcrEngine + Send + Sync>,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
    changed: Condvar,
    candidate_reads: Mutex<HashMap<String, Arc<CandidateRead>>>,
    gates: Option<Arc<crate::commands::Gates>>,
    qr_marks: Arc<QrMarks>,
    qr_mark_thread: Mutex<Option<JoinHandle<()>>>,
}

fn lock_state(inner: &Inner) -> MutexGuard<'_, State> {
    inner
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Inner {
    fn with_db<R>(&self, action: impl FnOnce(&Db) -> R) -> Option<R> {
        let _gate = self
            .db_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let db = self
            .db
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let db = db.as_ref()?;
        Some(action(db.as_ref()))
    }

    fn clear_db(&self) {
        let _gate = self
            .db_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *self
            .db
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    fn is_cancelled(&self) -> bool {
        lock_state(self).cancelled
    }

    fn is_path_cancelled(&self, path: &Path) -> bool {
        lock_state(self).cancelled_paths.contains(path)
    }

    fn sha_lock(&self, sha256: &str) -> Arc<Mutex<()>> {
        let index = sha256.bytes().fold(0usize, |acc, byte| {
            (acc * 31 + usize::from(byte)) % SHA_LOCK_STRIPES
        });
        let state = lock_state(self);
        Arc::clone(&state.sha_stripes[index])
    }
}

fn is_done_state(state: OcrFileState) -> bool {
    matches!(
        state,
        OcrFileState::Done
            | OcrFileState::Partial
            | OcrFileState::NoText
            | OcrFileState::NeedsPassword
            | OcrFileState::Failed
    )
}

fn make_event(state: &State, path: &Path) -> Option<OcrProgressEvent> {
    let entry = state.known.get(path)?;
    Some(OcrProgressEvent {
        path: entry.path.clone(),
        rel_path: entry.rel_path.clone(),
        state: entry.state,
        overall_done: state.completed,
        overall_total: state.order.len(),
        detail: entry.detail.clone(),
    })
}

fn set_state_inner(
    state: &mut State,
    path: &Path,
    new_state: OcrFileState,
    detail: Option<&str>,
) -> Option<OcrProgressEvent> {
    let (old_done, new_done) = {
        let entry = state.known.get_mut(path)?;
        let old_state = entry.state;
        entry.state = new_state;
        entry.detail = detail.map(str::to_string);
        (is_done_state(old_state), is_done_state(new_state))
    };
    if old_done && !new_done {
        state.completed = state.completed.saturating_sub(1);
    } else if !old_done && new_done {
        state.completed += 1;
    }
    make_event(state, path)
}

fn broadcast(inner: &Inner, event: OcrProgressEvent) {
    let mut state = lock_state(inner);
    state
        .subscribers
        .retain(|sender| sender.send(event.clone()).is_ok());
}

fn emit(inner: &Inner, path: &Path, state: OcrFileState, detail: Option<&str>) {
    let event = {
        let mut progress = lock_state(inner);
        set_state_inner(&mut progress, path, state, detail)
    };
    if let Some(event) = event {
        broadcast(inner, event);
    }
}

fn schedule_jobs(inner: &Inner, jobs: Vec<Job>) {
    let events = {
        let mut state = lock_state(inner);
        if state.cancelled {
            return;
        }
        let only_old_work_left = state.queue.only_old_work_left()
            && !state
                .known
                .values()
                .any(|entry| matches!(entry.state, OcrFileState::Queued | OcrFileState::Running));
        if only_old_work_left && jobs.iter().any(|job| !job.keep_state) {
            state.start_new_batch();
        }
        let mut added_paths = Vec::new();
        for job in jobs {
            let was_cancelled = state.cancelled_paths.remove(&job.path);
            if !state.scheduled_paths.insert(job.path.clone()) {
                if was_cancelled && state.active_paths.contains(&job.path) {
                    state.rerun_after.insert(job.path.clone());
                } else if state.active_paths.contains(&job.path) {
                    // Scheduled and no longer waiting in line: a worker holds it.
                    state.recheck_after.insert(job.path.clone());
                }
                continue;
            }
            if job.keep_state {
                state.queue.push(job);
                continue;
            }
            if !state.known.contains_key(&job.path) {
                state.order.push(job.path.clone());
                state.known.insert(
                    job.path.clone(),
                    OcrFileProgress {
                        path: job.path.clone(),
                        rel_path: job.rel_path.clone(),
                        state: OcrFileState::Queued,
                        detail: None,
                    },
                );
            } else {
                let old_state = state
                    .known
                    .get(&job.path)
                    .map(|entry| entry.state)
                    .unwrap_or(OcrFileState::Queued);
                if is_done_state(old_state) {
                    state.completed = state.completed.saturating_sub(1);
                }
                state.known.insert(
                    job.path.clone(),
                    OcrFileProgress {
                        path: job.path.clone(),
                        rel_path: job.rel_path.clone(),
                        state: OcrFileState::Queued,
                        detail: None,
                    },
                );
            }
            added_paths.push(job.path.clone());
            state.queue.push(job);
        }
        let mut events = Vec::new();
        if let Some(first) = added_paths.first() {
            if let Some(event) = make_event(&state, first) {
                events.push(event);
            }
        }
        events
    };
    for event in events {
        broadcast(inner, event);
    }
    inner.changed.notify_all();
}

fn relative_path(vault: &Path, path: &Path) -> Option<String> {
    let relative = if path.is_absolute() {
        path.strip_prefix(vault).ok()?
    } else {
        path
    };
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str()?.to_string()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(metadata::normalize_rel_path(&parts.join("/")))
}

fn fallback_rel_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn read_file_capped(path: &Path) -> std::result::Result<Vec<u8>, OcrError> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| OcrError::Io)?;
    if !meta.is_file() {
        return Err(OcrError::Io);
    }
    if meta.len() > ocr::MAX_INPUT_BYTES {
        return Err(OcrError::FileTooLarge);
    }
    let file = File::open(path).map_err(|_| OcrError::Io)?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(ocr::MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OcrError::Io)?;
    if bytes.len() as u64 > ocr::MAX_INPUT_BYTES {
        return Err(OcrError::FileTooLarge);
    }
    Ok(bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(debug_assertions)]
fn queue_is_cloud_placeholder(path: &Path) -> bool {
    if testing::is_marked_cloud_placeholder(path) {
        return true;
    }
    fsops::is_cloud_placeholder(path).unwrap_or(false)
}

#[cfg(not(debug_assertions))]
fn queue_is_cloud_placeholder(path: &Path) -> bool {
    fsops::is_cloud_placeholder(path).unwrap_or(false)
}

fn record_header_len(
    engine: Option<&str>,
    state: &str,
    rotation: Option<i32>,
    code_check: Option<u32>,
    has_code: Option<bool>,
) -> usize {
    let engine = match engine.map(str::trim) {
        Some(trimmed) if !trimmed.is_empty() && trimmed != "none" => trimmed,
        _ => "none",
    };
    let mut len = "engine: ".len() + engine.len() + 1 + "state: ".len() + state.len() + 1;
    if let Some(degrees) = rotation {
        len += "rotation: ".len() + degrees.to_string().len() + 1;
    }
    if let Some(version) = code_check {
        len += "code-check: ".len() + version.to_string().len() + 1;
    }
    if has_code.is_some() {
        len += "has-code: ".len() + "yes".len() + 1;
    }
    len + 1
}

fn fit_reading_for_save(
    reading: &Reading,
    code_check: Option<u32>,
    has_code: Option<bool>,
) -> Reading {
    let limit = metadata::MAX_OCR_BYTES as usize;
    let mut saved = reading.clone();
    let header = record_header_len(
        saved.engine.as_deref(),
        saved.state_name,
        saved.rotation,
        code_check,
        has_code,
    );
    if saved.text.len() + header <= limit {
        return saved;
    }
    if saved.state_name == "done" {
        saved.state = OcrFileState::Partial;
        saved.state_name = "partial";
        saved.detail = Some("this paper had too much text to keep all of it".to_string());
    }
    let header = record_header_len(
        saved.engine.as_deref(),
        saved.state_name,
        saved.rotation,
        code_check,
        has_code,
    );
    let max_text = limit.saturating_sub(header);
    if saved.text.len() > max_text {
        let mut end = max_text;
        while end > 0 && !saved.text.is_char_boundary(end) {
            end -= 1;
        }
        saved.text.truncate(end);
    }
    saved
}

/// True when saving this reading only notes that it was checked: no code was
/// found and nothing that was saved before changes.
fn only_adds_check_mark(
    old: Option<&metadata::OcrRecordFull>,
    new: &metadata::OcrRecord,
    rotation: Option<i32>,
    check: &CodeCheckOutcome,
) -> bool {
    let no_code = matches!(check, CodeCheckOutcome::Checked(codes) if codes.is_empty());
    no_code
        && old.is_some_and(|(old, old_rotation, _)| {
            *old_rotation == rotation
                && old.text == new.text
                && old.state == new.state
                && old.engine == new.engine
        })
}

fn finish_reading(
    inner: &Inner,
    job: &Job,
    sha256: &str,
    reading: &Reading,
    check: CodeCheckOutcome,
) -> bool {
    if inner.is_cancelled() || inner.is_path_cancelled(&job.path) {
        return false;
    }
    // Never overwrite an existing good reading with a failure from another
    // copy of the same content.
    let reading = match reading.state_name {
        "failed" => saved_text_reading(&inner.vault, sha256)
            .or_else(|| cached_reading_any(&inner.vault, sha256))
            .unwrap_or_else(|| reading.clone()),
        "partial" => match saved_text_reading(&inner.vault, sha256) {
            Some(saved) if ocr::alnum_count(&saved.text) > ocr::alnum_count(&reading.text) => saved,
            _ => reading.clone(),
        },
        _ => reading.clone(),
    };
    let reading_is_current = reading.code_check_is_current();
    let check_skipped = matches!(check, CodeCheckOutcome::NotChecked) && reading_is_current;
    let existing_has_code = if check_skipped {
        metadata::read_ocr_has_code(&inner.vault, sha256)
            .ok()
            .flatten()
            .or(reading.has_code)
    } else {
        None
    };
    let check = match check {
        CodeCheckOutcome::NotChecked if reading_is_current => CodeCheckOutcome::Checked(Vec::new()),
        CodeCheckOutcome::NotChecked if !reading.fresh => {
            let rotation = saved_rotation(&inner.vault, sha256);
            match read_file_capped(&job.path) {
                Ok(bytes) => check_codes_in_bytes(&bytes, rotation),
                Err(_) => CodeCheckOutcome::CouldNotCheck {
                    codes: Vec::new(),
                    seen: false,
                },
            }
        }
        other => other,
    };
    if check.could_not_check() {
        #[cfg(debug_assertions)]
        testing::record_could_not_check();
    }
    if matches!(check, CodeCheckOutcome::CouldNotCheck { seen: false, .. }) {
        #[cfg(debug_assertions)]
        let _ = &reading;
        leave_saved_reading_unseen(inner, job, sha256, "this file could not be checked");
        return false;
    }
    let code_check = if check_skipped {
        reading.code_check
    } else {
        check.mark()
    };
    let has_code = if check_skipped {
        existing_has_code
    } else {
        check.has_code()
    };
    let record_sign_in = if check_skipped {
        None
    } else {
        match &check {
            CodeCheckOutcome::Checked(codes) => Some(crate::qr::codes_contain_sign_in(codes)),
            CodeCheckOutcome::CouldNotCheck { codes, .. }
                if crate::qr::codes_contain_sign_in(codes) =>
            {
                Some(true)
            }
            CodeCheckOutcome::CouldNotCheck { .. } | CodeCheckOutcome::NotChecked => None,
        }
    };
    let mut reading = sanitize_reading(reading, &check);
    reading.code_check = code_check;
    reading.has_code = has_code;
    let reading = fit_reading_for_save(&reading, code_check, has_code);
    if inner.is_cancelled() {
        return false;
    }
    let rotation_guard = metadata::lock_rotation_gate();
    if inner.is_path_cancelled(&job.path) {
        drop(rotation_guard);
        return false;
    }
    let current_rotation = saved_rotation(&inner.vault, sha256);
    if reading.fresh && reading.rotation.unwrap_or(0) != current_rotation {
        drop(rotation_guard);
        if job.keep_state {
            return false;
        }
        let _ = inner.with_db(|db| db.requeue_running_hash(sha256));
        emit(
            inner,
            &job.path,
            OcrFileState::Queued,
            Some("page turned while reading"),
        );
        return true;
    }
    let old_saved = metadata::read_ocr_record_full(&inner.vault, sha256)
        .ok()
        .flatten();
    let old_time = old_saved
        .as_ref()
        .filter(|(old, _, _)| old.text == reading.text && old.state == reading.state_name)
        .and_then(|_| std::fs::metadata(metadata::ocr_path(&inner.vault, sha256)).ok())
        .and_then(|meta| meta.modified().ok());
    let record = metadata::OcrRecord {
        engine: reading.engine.clone(),
        state: reading.state_name.to_string(),
        text: reading.text.clone(),
    };
    let reading_changed = old_saved.as_ref().is_none_or(|(old, _, _)| {
        old.text != record.text || old.state != record.state || old.engine != record.engine
    });
    let save = if job.keep_state
        && only_adds_check_mark(old_saved.as_ref(), &record, reading.rotation, &check)
    {
        metadata::write_ocr_record_check_mark
    } else {
        metadata::write_ocr_record_checked_with_qr
    };
    let write_result = save(
        &inner.vault,
        sha256,
        &record,
        reading.rotation,
        code_check,
        has_code,
    );
    if write_result.is_ok() {
        if let Some(modified) = old_time {
            if let Ok(file) = std::fs::OpenOptions::new()
                .write(true)
                .open(metadata::ocr_path(&inner.vault, sha256))
            {
                let _ = file.set_modified(modified);
            }
        }
    }
    if write_result.is_err() {
        drop(rotation_guard);
        if job.keep_state {
            return false;
        }
        let _ = inner.with_db(|db| db.complete_ocr_hash(sha256, "failed", None, ""));
        {
            let mut state = lock_state(inner);
            state.force_paths.remove(&job.path);
        }
        emit(
            inner,
            &job.path,
            OcrFileState::Failed,
            Some("this file could not be saved"),
        );
        return false;
    }
    drop(rotation_guard);
    if let Some(contains_sign_in) = record_sign_in {
        if std::fs::symlink_metadata(crate::qr::record_path(&inner.vault, sha256)).is_ok() {
            let gate = inner
                .gates
                .as_ref()
                .and_then(|gates| gates.try_acquire_content(sha256));
            if inner.gates.is_none() || gate.is_some() {
                let _gate = gate;
                let _ = crate::qr::set_record_contains_sign_in_code(
                    &inner.vault,
                    sha256,
                    contains_sign_in,
                );
                crate::qr::clear_sign_in_pending(&inner.vault, sha256);
            } else {
                // A filing holds the content gate. Never wait on a reading
                // worker: the paper counts as "may hold a sign-in code" until
                // the background saver writes the answer.
                crate::qr::mark_sign_in_pending(&inner.vault, sha256);
                let mut marks = inner
                    .qr_marks
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                marks.jobs.push_back(QrMarkJob {
                    sha256: sha256.to_string(),
                    contains: contains_sign_in,
                });
                inner.qr_marks.qr_marks_changed.notify_all();
            }
        }
    }
    let search_text = if matches!(reading.state_name, "done" | "partial") {
        reading.text.as_str()
    } else {
        ""
    };
    let Some(result) = inner.with_db(|db| {
        db.complete_ocr_hash(
            sha256,
            reading.state_name,
            reading.engine.as_deref(),
            search_text,
        )
    }) else {
        return false;
    };
    {
        let mut state = lock_state(inner);
        if !job.keep_state || reading.fresh {
            state.force_paths.remove(&job.path);
        }
    }
    if job.keep_state {
        if reading_changed && result.as_ref().is_ok_and(|&count| count > 0) {
            crate::money_backfill::notify_reading_finished(&inner.vault, sha256);
        }
        return false;
    }
    match result {
        Ok(0) => {
            emit(
                inner,
                &job.path,
                OcrFileState::Waiting,
                Some("file changed while reading"),
            );
            false
        }
        Ok(_) => {
            emit(inner, &job.path, reading.state, reading.detail.as_deref());
            crate::money_backfill::notify_reading_finished(&inner.vault, sha256);
            false
        }
        Err(_) => {
            let _ = inner.with_db(|db| db.requeue_running_hash(sha256));
            emit(
                inner,
                &job.path,
                OcrFileState::Failed,
                Some("this file could not be saved"),
            );
            false
        }
    }
}

fn preserve_or_fail(inner: &Inner, job: &Job, sha256: &str, detail: String) {
    if let Some(cached) = cached_reading_any(&inner.vault, sha256) {
        let _ = finish_reading(inner, job, sha256, &cached, CodeCheckOutcome::NotChecked);
    } else {
        let rotation = rotation_header(saved_rotation(&inner.vault, sha256));
        let _ = finish_reading(
            inner,
            job,
            sha256,
            &Reading::failed(detail, rotation),
            CodeCheckOutcome::NotChecked,
        );
    }
}

fn leave_saved_reading_unseen(inner: &Inner, job: &Job, sha256: &str, detail: &str) {
    lock_state(inner).force_paths.remove(&job.path);
    if job.keep_state {
        return;
    }
    let signed = metadata::read_ocr_record_full(&inner.vault, sha256)
        .ok()
        .flatten()
        .is_some_and(|(record, _, _)| qr::mentions_secret_sign(&record.text));
    let _ = inner.with_db(|db| db.requeue_running_hash(sha256));
    if signed {
        let _ = inner.with_db(|db| db.complete_ocr_hash(sha256, "queued", None, ""));
    }
    emit(inner, &job.path, OcrFileState::Waiting, Some(detail));
}

fn fail_job_without_hash(inner: &Inner, job: &Job, error: OcrError) {
    if inner.is_cancelled() || inner.is_path_cancelled(&job.path) || job.keep_state {
        return;
    }
    if matches!(error, OcrError::Io) {
        lock_state(inner).force_paths.remove(&job.path);
        if !job.keep_state {
            emit(
                inner,
                &job.path,
                OcrFileState::Waiting,
                Some("this file could not be opened"),
            );
        }
        return;
    }
    match inner.with_db(|db| db.ocr_row_by_path(&job.rel_path)) {
        Some(Ok(Some(row))) => {
            if metadata::read_ocr_record_full(&inner.vault, &row.sha256)
                .ok()
                .flatten()
                .is_some()
            {
                leave_saved_reading_unseen(
                    inner,
                    job,
                    &row.sha256,
                    "this file could not be checked",
                );
            } else {
                preserve_or_fail(inner, job, &row.sha256, error.to_string())
            }
        }
        Some(Ok(None)) => {
            if !job.keep_state {
                emit(
                    inner,
                    &job.path,
                    OcrFileState::Failed,
                    Some(&error.to_string()),
                );
            }
        }
        Some(Err(_)) => {
            if !job.keep_state {
                emit(
                    inner,
                    &job.path,
                    OcrFileState::Failed,
                    Some("index is not available"),
                );
            }
        }
        None => {}
    }
}

fn handle_job_panic(inner: &Inner, job: &Job, observed_hash: &Mutex<Option<String>>) {
    if inner.is_cancelled() || inner.is_path_cancelled(&job.path) || job.keep_state {
        return;
    }
    let sha = observed_hash
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let Some(sha256) = sha {
        let _ = inner.with_db(|db| db.requeue_running_hash(&sha256));
        preserve_or_fail(
            inner,
            job,
            &sha256,
            "this file could not be read".to_string(),
        );
        return;
    }
    match inner.with_db(|db| db.ocr_row_by_path(&job.rel_path)) {
        Some(Ok(Some(row))) => preserve_or_fail(
            inner,
            job,
            &row.sha256,
            "this file could not be read".to_string(),
        ),
        Some(Ok(None)) => emit(
            inner,
            &job.path,
            OcrFileState::Failed,
            Some("this file could not be read"),
        ),
        Some(Err(_)) => emit(
            inner,
            &job.path,
            OcrFileState::Failed,
            Some("index is not available"),
        ),
        None => {}
    }
}

fn engine_with_retry<E: OcrEngine + ?Sized>(
    engine: &E,
    image: &image::DynamicImage,
    cancelled: &dyn Fn() -> bool,
) -> ocr::Result<ocr::OcrOutput> {
    match engine.ocr_image(image) {
        Err(error) if error.is_temporary() => {
            if cancelled() {
                Err(OcrError::Cancelled)
            } else {
                engine.ocr_image(image)
            }
        }
        result => result,
    }
}

fn looks_like_pdf_bytes(bytes: &[u8]) -> bool {
    let prefix = &bytes[..bytes.len().min(1024)];
    prefix.windows(5).any(|window| window == b"%PDF-")
}

fn push_detected_codes(target: &mut Vec<DetectedCode>, found: Vec<DetectedCode>) {
    for code in found {
        if target.len() >= crate::qr_detect::MAX_CODES {
            break;
        }
        target.push(code);
    }
}

fn check_image_codes(image: &image::DynamicImage) -> CodeCheckOutcome {
    match check_picture_codes(image) {
        PictureCodeCheck::NoCodes => CodeCheckOutcome::Checked(Vec::new()),
        PictureCodeCheck::Codes(codes) => CodeCheckOutcome::Checked(codes),
        PictureCodeCheck::CouldNotCheck(_) => CodeCheckOutcome::CouldNotCheck {
            codes: Vec::new(),
            seen: true,
        },
    }
}

fn check_codes_in_pdf_for_saved(bytes: &[u8], degrees: i32) -> CodeCheckOutcome {
    let mut accumulator = CodeCheckAccumulator::new();
    let engine = ocr::UnavailableEngine;
    let (_result, missed, checked) = ocr::ocr_pdf_with_page_hook(
        bytes,
        &engine,
        &|| false,
        Instant::now(),
        degrees,
        true,
        false,
        |image| accumulator.observe(image),
    );
    if !checked || missed > 0 {
        let seen = checked && accumulator.seen;
        return CodeCheckOutcome::CouldNotCheck {
            codes: accumulator.found,
            seen,
        };
    }
    accumulator.finish(false)
}

/// Finds codes on a page picture made from raw file bytes, used when a saved
/// reading is reused or checked again without calling the text engine.
fn check_codes_in_bytes(bytes: &[u8], degrees: i32) -> CodeCheckOutcome {
    if bytes.len() as u64 > ocr::MAX_INPUT_BYTES {
        return CodeCheckOutcome::CouldNotCheck {
            codes: Vec::new(),
            seen: false,
        };
    }
    let degrees = degrees.rem_euclid(360);
    if looks_like_pdf_bytes(bytes) {
        return check_codes_in_pdf_for_saved(bytes, degrees);
    }
    let Ok(image) = crate::decode::decode_bytes(bytes) else {
        return CodeCheckOutcome::CouldNotCheck {
            codes: Vec::new(),
            seen: false,
        };
    };
    let turned = ocr::rotate_image(image, degrees);
    check_image_codes(&turned)
}

fn image_with_codes<E: OcrEngine + ?Sized>(
    bytes: &[u8],
    engine: &E,
    degrees: i32,
    cancelled: &dyn Fn() -> bool,
) -> (ocr::Result<ocr::OcrBytesResult>, CodeCheckOutcome) {
    if bytes.len() as u64 > ocr::MAX_INPUT_BYTES {
        return (Err(OcrError::FileTooLarge), CodeCheckOutcome::NotChecked);
    }
    let image = match crate::decode::decode_bytes(bytes) {
        Ok(image) => image,
        Err(error) => return (Err(error.into()), CodeCheckOutcome::NotChecked),
    };
    if cancelled() {
        return (Err(OcrError::Cancelled), CodeCheckOutcome::NotChecked);
    }
    let turned = ocr::rotate_image(image, degrees.rem_euclid(360));
    let check = check_image_codes(&turned);
    let output = match engine_with_retry(engine, &turned, cancelled) {
        Ok(output) => output,
        Err(error) => return (Err(error), check),
    };
    if ocr::alnum_count(&output.text) < ocr::MIN_TEXT_ALNUM {
        return (
            Ok(ocr::OcrBytesResult {
                outcome: ocr::OcrOutcome::NoText,
                partial: false,
            }),
            check,
        );
    }
    (
        Ok(ocr::OcrBytesResult {
            outcome: ocr::OcrOutcome::Done(output),
            partial: false,
        }),
        check,
    )
}

fn read_with_codes<E: OcrEngine + ?Sized>(
    bytes: &[u8],
    engine: &E,
    degrees: i32,
    cancelled: &dyn Fn() -> bool,
) -> (ocr::Result<ocr::OcrBytesResult>, CodeCheckOutcome) {
    if bytes.len() as u64 > ocr::MAX_INPUT_BYTES {
        return (Err(OcrError::FileTooLarge), CodeCheckOutcome::NotChecked);
    }
    let normalized = degrees.rem_euclid(360);
    if looks_like_pdf_bytes(bytes) {
        let mut accumulator = CodeCheckAccumulator::new();
        let (result, missed, checked) = ocr::ocr_pdf_with_page_hook(
            bytes,
            engine,
            cancelled,
            Instant::now(),
            normalized,
            true,
            true,
            |image| accumulator.observe(image),
        );
        if !checked {
            return (result, CodeCheckOutcome::NotChecked);
        }
        let check = accumulator.finish(missed > 0);
        return (result, check);
    }
    image_with_codes(bytes, engine, normalized, cancelled)
}

fn line_names_strong_password(line: &str) -> bool {
    let lower = line.to_lowercase();
    if lower.contains("password") || lower.contains("passphrase") || lower.contains("passcode") {
        return true;
    }
    if lower
        .split(|ch: char| !ch.is_alphanumeric())
        .any(|word| matches!(word, "password" | "passphrase" | "passcode"))
    {
        return true;
    }
    let trimmed = lower.trim_start();
    if trimmed.starts_with("pass:")
        || trimmed.starts_with("pass =")
        || trimmed.starts_with("pass is")
    {
        return true;
    }
    let compact: String = lower.chars().filter(|ch| ch.is_alphanumeric()).collect();
    compact.contains("password") || compact.contains("passphrase") || compact.contains("passcode")
}

fn line_names_weak_password(line: &str) -> bool {
    let lower = line.to_lowercase();
    lower
        .split(|ch: char| !ch.is_alphanumeric())
        .any(|word| matches!(word, "pwd" | "pw"))
}

fn line_has_discount_or_person_sign(line: &str) -> bool {
    if line.contains('%') {
        return true;
    }
    let lower = line.to_lowercase();
    let words: Vec<&str> = lower
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    if words.iter().any(|word| {
        matches!(
            *word,
            "sc" | "senior"
                | "osca"
                | "naac"
                | "discount"
                | "disc"
                | "less"
                | "id"
                | "name"
                | "signature"
                | "vat"
                | "exempt"
        )
    }) {
        return true;
    }
    words
        .windows(2)
        .any(|pair| pair[0] == "solo" && pair[1] == "parent")
}

fn line_has_network_sign(line: &str) -> bool {
    let lower = line.to_lowercase();
    let words: Vec<&str> = lower
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    if words.iter().any(|word| {
        matches!(
            *word,
            "wifi" | "wlan" | "network" | "ssid" | "internet" | "router" | "hotspot"
        )
    }) {
        return true;
    }
    words
        .windows(2)
        .any(|pair| pair[0] == "wi" && pair[1] == "fi")
}

fn line_names_password_at(lines: &[&str], index: usize, has_wifi: bool) -> bool {
    let line = lines[index];
    if line_names_strong_password(line) {
        return true;
    }
    if !line_names_weak_password(line) || line_has_discount_or_person_sign(line) {
        return false;
    }
    if has_wifi || line_has_network_sign(line) {
        return true;
    }
    let mut previous = 0;
    let mut cursor = index;
    while cursor > 0 && previous < 2 {
        cursor -= 1;
        if lines[cursor].trim().is_empty() {
            continue;
        }
        previous += 1;
        if line_has_network_sign(lines[cursor]) {
            return true;
        }
    }
    lines[index + 1..]
        .iter()
        .find(|line| !line.trim().is_empty())
        .is_some_and(|line| line_has_network_sign(line))
}

fn password_name_end(lower: &str) -> Option<usize> {
    let mut ends: Vec<usize> = Vec::new();
    for name in ["password", "passphrase", "passcode"] {
        if let Some(start) = lower.find(name) {
            ends.push(start + name.len());
        }
    }
    for name in ["pwd", "pw"] {
        let mut search = 0;
        while let Some(found) = lower[search..].find(name) {
            let start = search + found;
            let end = start + name.len();
            let before_ok = lower[..start]
                .chars()
                .next_back()
                .is_none_or(|ch| !ch.is_alphanumeric());
            let after_ok = lower[end..]
                .chars()
                .next()
                .is_none_or(|ch| !ch.is_alphanumeric());
            if before_ok && after_ok {
                ends.push(end);
            }
            search = end;
        }
    }
    let trimmed_start = lower.len() - lower.trim_start().len();
    let trimmed = &lower[trimmed_start..];
    if trimmed.starts_with("pass:")
        || trimmed.starts_with("pass =")
        || trimmed.starts_with("pass is")
    {
        ends.push(trimmed_start + "pass".len());
    }
    ends.into_iter().min()
}

fn password_line_needs_next(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.ends_with(':') || trimmed.ends_with('=') {
        return true;
    }
    let lower = line.to_lowercase();
    let Some(end) = password_name_end(&lower) else {
        return false;
    };
    let rest = lower[end..].trim_start_matches(|ch: char| !ch.is_alphanumeric());
    let rest = if let Some(after_is) = rest.strip_prefix("is") {
        if !after_is.starts_with(|ch: char| ch.is_alphanumeric()) {
            after_is.trim_start_matches(|ch: char| !ch.is_alphanumeric())
        } else {
            rest
        }
    } else {
        rest
    };
    !rest.chars().any(|ch| ch.is_alphanumeric())
}

fn drop_password_lines(text: &str, has_wifi: bool) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let password_lines: Vec<bool> = (0..lines.len())
        .map(|index| line_names_password_at(&lines, index, has_wifi))
        .collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut drop_next_non_empty = false;
    for (index, &line) in lines.iter().enumerate() {
        if drop_next_non_empty {
            if line.trim().is_empty() {
                kept.push(line);
                continue;
            }
            drop_next_non_empty = password_lines[index] && password_line_needs_next(line);
            continue;
        }
        if password_lines[index] {
            drop_next_non_empty = password_line_needs_next(line);
            continue;
        }
        kept.push(line);
    }
    kept.join("\n")
}

fn is_secret_separator(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '-' | '\u{2010}'
                | '\u{2011}'
                | '\u{2012}'
                | '\u{2013}'
                | '\u{2014}'
                | '\u{2015}'
                | '\u{2212}'
        )
}

fn is_hyphen_char(ch: char) -> bool {
    matches!(
        ch,
        '-' | '\u{2010}'
            | '\u{2011}'
            | '\u{2012}'
            | '\u{2013}'
            | '\u{2014}'
            | '\u{2015}'
            | '\u{2212}'
    )
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn secret_has_word_edges(chars: &[char], first: usize, last: usize, key: &[char]) -> bool {
    if first > 0 && is_word_char(chars[first - 1]) {
        return false;
    }
    if last + 1 < chars.len() && is_word_char(chars[last + 1]) {
        return false;
    }
    let starts_numeric = key
        .first()
        .is_some_and(|ch| ch.is_ascii_digit() || *ch == '+');
    let ends_numeric = key.last().is_some_and(|ch| ch.is_ascii_digit());
    if ends_numeric
        && last + 2 < chars.len()
        && chars[last + 1] == '.'
        && chars[last + 2].is_ascii_digit()
    {
        return false;
    }
    if starts_numeric {
        let mut index = first;
        while index > 0 && is_hyphen_char(chars[index - 1]) {
            index -= 1;
        }
        if index < first && index > 0 && chars[index - 1].is_ascii_digit() {
            return false;
        }
    }
    if ends_numeric {
        let mut index = last + 1;
        while index < chars.len() && is_hyphen_char(chars[index]) {
            index += 1;
        }
        if index > last + 1 && index < chars.len() && chars[index].is_ascii_digit() {
            return false;
        }
    }
    true
}

fn remove_secret_occurrences_strict(text: &str, secret: &str) -> String {
    let secret_key: String = secret
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .flat_map(|ch| ch.to_lowercase())
        .collect();
    if secret_key.is_empty() {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let significant: Vec<usize> = chars
        .iter()
        .enumerate()
        .filter(|(_, ch)| !ch.is_whitespace())
        .map(|(index, _)| index)
        .collect();
    if significant.is_empty() {
        return text.to_string();
    }
    let mut removed = vec![false; chars.len()];
    let mut cursor = 0usize;
    while cursor < significant.len() {
        let mut candidate = String::new();
        let mut end = cursor;
        while end < significant.len() && candidate.chars().count() < secret_key.chars().count() {
            for lowered in chars[significant[end]].to_lowercase() {
                candidate.push(lowered);
            }
            end += 1;
        }
        if candidate == secret_key {
            let first = significant[cursor];
            let last = significant[end - 1];
            for slot in &mut removed[first..=last] {
                *slot = true;
            }
            cursor = end;
        } else {
            cursor += 1;
        }
    }
    let mut out = String::with_capacity(text.len());
    for (index, ch) in chars.into_iter().enumerate() {
        if !removed[index] {
            out.push(ch);
        }
    }
    out
}

fn remove_secret_occurrences(text: &str, secret: &str) -> String {
    let secret_key: Vec<char> = secret
        .chars()
        .filter(|ch| !is_secret_separator(*ch))
        .flat_map(|ch| ch.to_lowercase())
        .collect();
    if secret_key.is_empty() {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let units: Vec<(usize, char)> = chars
        .iter()
        .enumerate()
        .filter(|(_, ch)| !is_secret_separator(**ch))
        .flat_map(|(index, ch)| ch.to_lowercase().map(move |lower| (index, lower)))
        .collect();
    if units.len() < secret_key.len() {
        return text.to_string();
    }
    let mut removed = vec![false; chars.len()];
    let mut cursor = 0usize;
    while cursor + secret_key.len() <= units.len() {
        let matches = units[cursor..cursor + secret_key.len()]
            .iter()
            .zip(secret_key.iter())
            .all(|((_, unit), key)| unit == key);
        if matches {
            let first = units[cursor].0;
            let last = units[cursor + secret_key.len() - 1].0;
            if secret_has_word_edges(&chars, first, last, &secret_key) {
                for slot in &mut removed[first..=last] {
                    *slot = true;
                }
                cursor += secret_key.len();
                continue;
            }
        }
        cursor += 1;
    }
    let mut out = String::with_capacity(text.len());
    for (index, ch) in chars.into_iter().enumerate() {
        if !removed[index] {
            out.push(ch);
        }
    }
    out
}

fn finish_wordless_reading(mut reading: Reading) -> Reading {
    if reading.state == OcrFileState::Done && ocr::alnum_count(&reading.text) == 0 {
        reading.state = OcrFileState::NoText;
        reading.state_name = "no_text";
        reading.engine = None;
        reading.text.clear();
        reading.detail = None;
    }
    reading
}

fn sanitize_reading(mut reading: Reading, check: &CodeCheckOutcome) -> Reading {
    let unsure = matches!(check, CodeCheckOutcome::CouldNotCheck { seen: true, .. });
    let mut sign_in = false;
    let mut has_wifi = false;
    let mut strict_secrets: Vec<qr::Secret> = Vec::new();
    let mut payment_secrets: Vec<qr::Secret> = Vec::new();
    for code in check.codes() {
        let payload = code.payload.expose();
        match qr::understand(payload).kind {
            qr::QrKind::SignInCode => sign_in = true,
            qr::QrKind::Wifi => has_wifi = true,
            _ => {}
        }
        let is_payment = std::str::from_utf8(payload)
            .ok()
            .map(str::trim)
            .is_some_and(|text| text.starts_with("0002"));
        if is_payment {
            payment_secrets.extend(qr::payment_reading_secrets(payload));
        } else {
            strict_secrets.extend(qr::code_secrets(payload));
        }
    }
    if sign_in || (unsure && qr::mentions_sign_in_secret_sign(&reading.text)) {
        reading.state = OcrFileState::Done;
        reading.state_name = "done";
        reading.text.clear();
        reading.detail = None;
        return finish_wordless_reading(reading);
    }
    let mut text = if unsure {
        drop_password_lines(&reading.text, has_wifi)
    } else {
        let lines: Vec<&str> = reading.text.split('\n').collect();
        let password_lines: Vec<bool> = (0..lines.len())
            .map(|index| line_names_password_at(&lines, index, has_wifi))
            .collect();
        let mut kept: Vec<&str> = Vec::new();
        for (index, &line) in lines.iter().enumerate() {
            if line.to_lowercase().contains("otpauth") {
                continue;
            }
            if has_wifi && password_lines[index] {
                continue;
            }
            kept.push(line);
        }
        kept.join("\n")
    };
    for secret in &strict_secrets {
        text = remove_secret_occurrences_strict(&text, secret.expose());
    }
    for secret in &payment_secrets {
        text = remove_secret_occurrences(&text, secret.expose());
    }
    let collapse = has_wifi
        || !strict_secrets.is_empty()
        || !payment_secrets.is_empty()
        || (!unsure && text != reading.text);
    if collapse {
        let cleaned: Vec<&str> = text
            .split('\n')
            .filter(|line| !line.trim().is_empty())
            .collect();
        text = cleaned.join("\n");
    }
    reading.text = text;
    finish_wordless_reading(reading)
}

fn process_job(inner: &Inner, job: &Job, observed_hash: &Mutex<Option<String>>) -> bool {
    if inner.is_cancelled() || inner.is_path_cancelled(&job.path) {
        return false;
    }
    if queue_is_cloud_placeholder(&job.path) {
        {
            let mut state = lock_state(inner);
            state.force_paths.remove(&job.path);
        }
        if !job.keep_state {
            emit(
                inner,
                &job.path,
                OcrFileState::Waiting,
                Some("waiting for this file to download"),
            );
        }
        return false;
    }
    let bytes = match read_file_capped(&job.path) {
        Ok(bytes) => bytes,
        Err(error) => {
            fail_job_without_hash(inner, job, error);
            return false;
        }
    };
    let sha256 = sha256_hex(&bytes);
    *observed_hash
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(sha256.clone());
    if inner.is_cancelled() || inner.is_path_cancelled(&job.path) {
        return false;
    }
    let rotation = saved_rotation(&inner.vault, &sha256);
    let header = rotation_header(rotation);
    if !job.keep_state {
        match inner.with_db(|db| db.mark_ocr_running_hash(&sha256)) {
            Some(Ok(_)) => {}
            Some(Err(_)) => {
                emit(
                    inner,
                    &job.path,
                    OcrFileState::Failed,
                    Some("index is not available"),
                );
                return false;
            }
            None => return false,
        }
    }
    if inner.is_cancelled() || inner.is_path_cancelled(&job.path) {
        return false;
    }
    if !job.keep_state {
        emit(inner, &job.path, OcrFileState::Running, None);
    }

    let sha_lock = inner.sha_lock(&sha256);
    let guard = sha_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if inner.is_cancelled() {
        return false;
    }

    #[cfg(debug_assertions)]
    testing::wait_before_force_read(&job.path);
    let force = {
        let mut state = lock_state(inner);
        let force = state.force_paths.contains(&job.path);
        if force {
            // This reading will use fresh words, so it answers any Read again
            // request made before this check. A request made after the check
            // still leaves its rerun behind.
            state.rerun_after.remove(&job.path);
        }
        force
    };
    let candidate_outcome = if force {
        take_candidate_ready(inner, &sha256);
        None
    } else {
        take_candidate_ready(inner, &sha256)
    };
    let cached = if force || candidate_outcome.is_some() {
        None
    } else {
        cached_reading_current(&inner.vault, &sha256)
            .filter(|cached| cached.state != OcrFileState::NoText || cached.code_check_is_current())
            .or_else(|| {
                if job.keep_state {
                    saved_text_reading_current(&inner.vault, &sha256)
                } else {
                    None
                }
            })
    };
    let mut slept_during_reading = false;
    let mut code_check = CodeCheckOutcome::NotChecked;
    let reading = if let Some(Ok(candidate)) = candidate_outcome {
        // Saved words must be cleaned with the full code check, not only the
        // quick look that chose the candidate.
        code_check = check_codes_in_bytes(&bytes, rotation);
        Ok(candidate.reading)
    } else if let Some(Err(error)) = candidate_outcome {
        Err(error)
    } else if let Some(cached) = cached {
        code_check = if cached.code_check_is_current() {
            CodeCheckOutcome::NotChecked
        } else {
            check_codes_in_bytes(&bytes, rotation)
        };
        Ok(cached)
    } else {
        let job_path = &job.path;
        let attempt = || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                read_with_codes(&bytes, inner.engine.as_ref(), rotation, &|| {
                    inner.is_cancelled() || inner.is_path_cancelled(job_path)
                })
            }))
        };
        let started = inner.clock.sample();
        let mut outcome = attempt();
        let mut retries = 0usize;
        loop {
            if inner.is_cancelled() {
                break;
            }
            let retry = match &outcome {
                Ok((Err(OcrError::Pdf(crate::pdf::PdfError::TimedOut)), _)) => retries == 0,
                Ok((Err(OcrError::Pdf(crate::pdf::PdfError::HelperLost)), _)) => retries < 2,
                Ok((Err(error), _))
                    if error.is_temporary()
                        && clock::woke_from_sleep(started, inner.clock.sample()) =>
                {
                    retries < 2
                }
                _ => false,
            };
            if !retry || retries >= 2 {
                break;
            }
            retries += 1;
            outcome = attempt();
        }
        slept_during_reading = clock::woke_from_sleep(started, inner.clock.sample());
        match outcome {
            Ok((Ok(result), check)) => {
                code_check = check;
                if inner.is_cancelled() {
                    Err(OcrError::Cancelled)
                } else {
                    Ok(match result.outcome {
                        OcrOutcome::Done(output) => {
                            Reading::from_done(output, result.partial, header)
                        }
                        OcrOutcome::NoText => Reading::no_text(None, header),
                        OcrOutcome::NeedsPassword => Reading::needs_password(header),
                    })
                }
            }
            Ok((Err(error), check)) => {
                code_check = check;
                Err(error)
            }
            Err(_) => Ok(Reading::failed(
                "this file could not be read".to_string(),
                header,
            )),
        }
    };

    let reading = match reading {
        Ok(reading) => reading,
        Err(OcrError::Cancelled) => {
            return false;
        }
        Err(error)
            if error.is_reading_unavailable()
                || error.is_temporary()
                || matches!(
                    error,
                    OcrError::Pdf(crate::pdf::PdfError::LibraryUnavailable(_))
                )
                || (slept_during_reading
                    && matches!(error, OcrError::Pdf(crate::pdf::PdfError::HelperLost))) =>
        {
            if inner.is_cancelled() {
                return false;
            }
            // Keep the file eligible for the next start or an explicit retry.
            let detail = error.to_string();
            {
                let mut state = lock_state(inner);
                state.force_paths.remove(&job.path);
            }
            match inner.with_db(|db| db.requeue_running_hash(&sha256)) {
                Some(Ok(_)) => emit(inner, &job.path, OcrFileState::Waiting, Some(&detail)),
                Some(Err(_)) => emit(
                    inner,
                    &job.path,
                    OcrFileState::Failed,
                    Some("index is not available"),
                ),
                None => {}
            }
            return false;
        }
        Err(error) => Reading::from_error(error, header),
    };
    if inner.is_cancelled() || inner.is_path_cancelled(&job.path) {
        return false;
    }
    let needs_rerun = finish_reading(inner, job, &sha256, &reading, code_check);
    drop(guard);
    needs_rerun
}

const WAKE_CHECK_INTERVAL: Duration = Duration::from_secs(2);

fn retry_waiting_after_wake(inner: &Arc<Inner>) {
    let mut requeued = Vec::new();
    {
        let mut state = lock_state(inner);
        if state.cancelled {
            return;
        }
        let waiting: Vec<(PathBuf, String)> = state
            .known
            .iter()
            .filter(|(_, entry)| entry.state == OcrFileState::Waiting)
            .map(|(path, entry)| (path.clone(), entry.rel_path.clone()))
            .collect();
        for (path, rel_path) in waiting {
            if !state.scheduled_paths.insert(path.clone()) {
                continue;
            }
            if let Some(entry) = state.known.get_mut(&path) {
                entry.state = OcrFileState::Queued;
                entry.detail = None;
            }
            let job = Job {
                path: path.clone(),
                rel_path,
                keep_state: false,
            };
            state.queue.push(job);
            requeued.push(path);
        }
    }
    for path in &requeued {
        emit(inner, path, OcrFileState::Queued, None);
    }
    if !requeued.is_empty() {
        inner.changed.notify_all();
    }
}

fn spawn_wake_watcher(inner: &Arc<Inner>) {
    let weak = Arc::downgrade(inner);
    let clock = Arc::clone(&inner.clock);
    let _ = std::thread::Builder::new()
        .name("ligpit-ocr-wake".to_string())
        .spawn(move || {
            let mut baseline: Option<(Duration, Duration)> = None;
            loop {
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                let mut state = lock_state(&inner);
                if state.cancelled {
                    break;
                }
                let waiting = state
                    .known
                    .values()
                    .any(|entry| entry.state == OcrFileState::Waiting);
                if !waiting {
                    baseline = None;
                    state = match inner.changed.wait(state) {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    continue;
                }
                let sampled = *baseline.get_or_insert_with(|| clock.sample());
                let (next, timed_out) = match inner.changed.wait_timeout(state, WAKE_CHECK_INTERVAL)
                {
                    Ok((guard, result)) => (guard, result.timed_out()),
                    Err(poisoned) => {
                        let (guard, result) = poisoned.into_inner();
                        (guard, result.timed_out())
                    }
                };
                state = next;
                if state.cancelled {
                    break;
                }
                if !timed_out {
                    continue;
                }
                let sample = clock.sample();
                let woke = clock::woke_from_sleep(sampled, sample);
                baseline = Some(sample);
                drop(state);
                if woke {
                    retry_waiting_after_wake(&inner);
                }
            }
        });
}

fn spawn_unmarked_scan(inner: &Arc<Inner>) {
    {
        let mut state = lock_state(inner);
        if state.cancelled || state.unmarked_scan_active {
            return;
        }
        state.unmarked_scan_active = true;
    }
    let scan_inner = Arc::clone(inner);
    let spawned = std::thread::Builder::new()
        .name("ligpit-ocr-unmarked".to_string())
        .spawn(move || {
            run_unmarked_scan(&scan_inner);
            let mut state = lock_state(&scan_inner);
            state.unmarked_scan_active = false;
            drop(state);
            scan_inner.changed.notify_all();
        });
    if spawned.is_err() {
        let mut state = lock_state(inner);
        state.unmarked_scan_active = false;
        drop(state);
        inner.changed.notify_all();
    }
}

fn run_unmarked_scan(inner: &Arc<Inner>) {
    #[cfg(debug_assertions)]
    testing::wait_for_unmarked_scan_release();
    loop {
        let mut state = lock_state(inner);
        if state.cancelled {
            return;
        }
        if state.active == 0 && state.queue.is_empty() {
            drop(state);
            break;
        }
        state = match inner.changed.wait(state) {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
    }
    let Some(rows) =
        inner.with_db(|db| db.ocr_rows_needing_code_check(metadata::OCR_CODE_CHECK_VERSION))
    else {
        return;
    };
    let Ok(rows) = rows else {
        return;
    };
    let mut seen_hashes = HashSet::new();
    let mut jobs = Vec::new();
    let mut marks = Vec::new();
    let current_version = i64::from(metadata::OCR_CODE_CHECK_VERSION);
    for (row, has_words) in rows {
        if !seen_hashes.insert(row.sha256.clone()) {
            continue;
        }
        let record_path = metadata::ocr_path(&inner.vault, &row.sha256);
        let before = metadata::file_fingerprint(&record_path);
        let mark = match metadata::read_ocr_record_mark(&inner.vault, &row.sha256) {
            Ok(mark) => mark,
            Err(_) => continue,
        };
        #[cfg(debug_assertions)]
        if let Some(pause) = testing::take_unmarked_mark_pause(&row.sha256) {
            pause.enter();
        }
        let after = metadata::file_fingerprint(&record_path);
        let stable = before == after;
        let stamp = if stable { after } else { None };
        let (needs_check, saved_version, fingerprint) = match mark {
            metadata::OcrRecordMark::Missing => {
                let fingerprint = inner
                    .with_db(|db| db.ocr_record_stamp(&row.sha256))
                    .and_then(|result| result.ok())
                    .flatten()
                    .unwrap_or((0, 0));
                (false, current_version, fingerprint)
            }
            metadata::OcrRecordMark::Unmarked => {
                let version = 0i64;
                let fingerprint = stamp.unwrap_or((0, 0));
                (
                    !metadata::code_check_is_current_for(Some(0), has_words, None),
                    version,
                    fingerprint,
                )
            }
            metadata::OcrRecordMark::Checked(version) => {
                let fingerprint = stamp.unwrap_or((0, 0));
                let has_code = if stable && version == 1 && !has_words {
                    metadata::read_ocr_has_code(&inner.vault, &row.sha256)
                        .ok()
                        .flatten()
                } else {
                    None
                };
                (
                    !metadata::code_check_is_current_for(Some(version), has_words, has_code),
                    i64::from(version),
                    fingerprint,
                )
            }
        };
        if !stable {
            // The record was replaced while its header was read. Save no
            // mark for it; the next scan reads and checks the new reading.
            continue;
        }
        marks.push(db::OcrCodeMark {
            sha256: row.sha256.clone(),
            ocr_mtime_ns: fingerprint.0,
            ocr_size: fingerprint.1,
            code_check: saved_version,
        });
        if !needs_check {
            continue;
        }
        jobs.push(Job {
            path: inner.vault.join(&row.vault_rel_path),
            rel_path: row.vault_rel_path,
            keep_state: true,
        });
    }
    if !marks.is_empty() {
        let _ = inner.with_db(|db| db.write_ocr_code_marks_batch(&marks));
    }
    if jobs.is_empty() {
        return;
    }
    jobs.sort_by(|left, right| left.rel_path.cmp(&right.rel_path));
    schedule_jobs(inner, jobs);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QrMarkOutcome {
    Done,
    Empty,
    Busy,
    Closed,
}

/// Tries to save the front sign-in mark. It leaves the job queued while the
/// content gate is busy; once the gate is free it marks the job as being
/// written, finishes that write even if close arrives, and only then removes
/// it. Never waits for the gate.
fn try_finish_qr_mark(inner: &Inner, marks: &QrMarks) -> QrMarkOutcome {
    let job = {
        let state = marks
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.closed {
            return QrMarkOutcome::Closed;
        }
        match state.jobs.front() {
            Some(job) => job.clone(),
            None => return QrMarkOutcome::Empty,
        }
    };
    let gate = match inner.gates.as_ref() {
        Some(gates) => match gates.try_acquire_content(&job.sha256) {
            Some(gate) => Some(gate),
            None => return QrMarkOutcome::Busy,
        },
        None => None,
    };
    let started = {
        let mut state = marks
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.closed {
            false
        } else if state
            .jobs
            .front()
            .is_some_and(|first| first.sha256 == job.sha256 && first.contains == job.contains)
        {
            state.jobs.pop_front();
            state.writing = true;
            true
        } else {
            false
        }
    };
    if !started {
        drop(gate);
        let state = marks
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        return if state.closed {
            QrMarkOutcome::Closed
        } else {
            QrMarkOutcome::Empty
        };
    }
    // From here the mark is being written and is finished even if the queue
    // closes; close waits for this thread before returning.
    let _ = crate::qr::set_record_contains_sign_in_code(&inner.vault, &job.sha256, job.contains);
    crate::qr::clear_sign_in_pending(&inner.vault, &job.sha256);
    drop(gate);
    let closed = {
        let mut state = marks
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.writing = false;
        let closed = state.closed;
        marks.qr_marks_changed.notify_all();
        closed
    };
    inner.changed.notify_all();
    if closed {
        QrMarkOutcome::Closed
    } else {
        QrMarkOutcome::Done
    }
}

/// Saves sign-in answers that could not be written at once because a filing
/// held the content gate. One background thread per queue; the reading
/// workers never wait for the gate. It sleeps without a timer until a mark
/// arrives or the queue closes; only a busy gate is retried every 50 ms, and
/// a close wakes that retry too.
fn spawn_qr_mark_saver(inner: &Arc<Inner>) -> Option<JoinHandle<()>> {
    let weak = Arc::downgrade(inner);
    let marks = Arc::clone(&inner.qr_marks);
    std::thread::Builder::new()
        .name("ligpit-qr-marks".to_string())
        .spawn(move || loop {
            {
                let mut state = marks
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                while !state.closed && state.jobs.is_empty() {
                    state = marks
                        .qr_marks_changed
                        .wait(state)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                if state.closed {
                    return;
                }
            }
            loop {
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                match try_finish_qr_mark(&inner, &marks) {
                    QrMarkOutcome::Done | QrMarkOutcome::Empty => break,
                    QrMarkOutcome::Closed => return,
                    QrMarkOutcome::Busy => {
                        drop(inner);
                        let failed_at = Instant::now();
                        let mut state = marks
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        loop {
                            if state.closed {
                                return;
                            }
                            let remaining =
                                Duration::from_millis(50).saturating_sub(failed_at.elapsed());
                            if remaining.is_zero() {
                                break;
                            }
                            let (next, timeout) = marks
                                .qr_marks_changed
                                .wait_timeout(state, remaining)
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            state = next;
                            if state.closed {
                                return;
                            }
                            if timeout.timed_out() {
                                break;
                            }
                        }
                    }
                }
            }
        })
        .ok()
}

fn worker_loop(inner: Arc<Inner>) {
    loop {
        let job = {
            let mut state = lock_state(&inner);
            loop {
                if state.cancelled {
                    return;
                }
                #[cfg(debug_assertions)]
                if state.workers_held {
                    state = match inner.changed.wait(state) {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    continue;
                }
                if let Some(job) = state.queue.pop_front() {
                    state.active += 1;
                    state.active_paths.insert(job.path.clone());
                    break job;
                }
                state = match inner.changed.wait(state) {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
            }
        };
        let observed_hash = Mutex::new(None);
        let mut needs_rerun = false;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            process_job(&inner, &job, &observed_hash)
        })) {
            Ok(rerun) => needs_rerun = rerun,
            Err(_) => handle_job_panic(&inner, &job, &observed_hash),
        }
        let recheck = lock_state(&inner).recheck_after.remove(&job.path);
        let observed = observed_hash
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let content_changed = recheck
            && match observed.as_deref() {
                Some(old) => match read_file_capped(&job.path) {
                    Ok(bytes) => sha256_hex(&bytes) != old,
                    Err(_) => true,
                },
                None => true,
            };
        {
            let mut state = lock_state(&inner);
            state.active = state.active.saturating_sub(1);
            state.active_paths.remove(&job.path);
            state.scheduled_paths.remove(&job.path);
            // Both are taken here, so a request made during the check above still counts.
            let asked = state.rerun_after.remove(&job.path);
            let late = state.recheck_after.remove(&job.path);
            let rerun = (needs_rerun || content_changed || asked || late)
                && !state.cancelled
                && !state.cancelled_paths.contains(&job.path);
            if rerun && state.scheduled_paths.insert(job.path.clone()) {
                // A Read again request made while this job ran owns the next reading,
                // even if finishing this job cleared the flag.
                if asked {
                    state.force_paths.insert(job.path.clone());
                }
                if let Some(entry) = state.known.get_mut(&job.path) {
                    let old_state = entry.state;
                    entry.state = OcrFileState::Queued;
                    entry.detail = None;
                    if is_done_state(old_state) {
                        state.completed = state.completed.saturating_sub(1);
                    }
                } else if !job.keep_state {
                    state.order.push(job.path.clone());
                    state.known.insert(
                        job.path.clone(),
                        OcrFileProgress {
                            path: job.path.clone(),
                            rel_path: job.rel_path.clone(),
                            state: OcrFileState::Queued,
                            detail: None,
                        },
                    );
                }
                let again = Job {
                    path: job.path.clone(),
                    rel_path: job.rel_path.clone(),
                    keep_state: job.keep_state && !asked,
                };
                state.queue.push(again);
            }
            drop(state);
        }
        inner.changed.notify_all();
    }
}

/// Background text-reading queue. One instance serves a Vault and index.
pub struct OcrQueue {
    inner: Arc<Inner>,
}

impl OcrQueue {
    /// Starts the queue with the platform OS engine and resumes queued rows.
    pub fn new(vault_root: impl AsRef<Path>, db: Arc<Db>) -> Result<Self, OcrQueueError> {
        Self::with_engine(vault_root, db, ocr::default_engine())
    }

    /// Starts the queue with a specific engine and resumes queued rows.
    pub fn with_engine(
        vault_root: impl AsRef<Path>,
        db: Arc<Db>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
    ) -> Result<Self, OcrQueueError> {
        Self::with_engine_clock(vault_root, db, engine, clock::system())
    }

    /// Starts the queue sharing the app's content gates so a finishing code
    /// check never writes over a label, move or Undo in flight.
    pub(crate) fn with_engine_and_gates(
        vault_root: impl AsRef<Path>,
        db: Arc<Db>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        gates: Arc<crate::commands::Gates>,
    ) -> Result<Self, OcrQueueError> {
        Self::with_engine_clock_and_gates(vault_root, db, engine, clock::system(), Some(gates))
    }

    #[cfg(debug_assertions)]
    pub fn with_engine_and_clock(
        vault_root: impl AsRef<Path>,
        db: Arc<Db>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, OcrQueueError> {
        Self::with_engine_clock(vault_root, db, engine, clock)
    }

    fn with_engine_clock(
        vault_root: impl AsRef<Path>,
        db: Arc<Db>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, OcrQueueError> {
        Self::with_engine_clock_and_gates(vault_root, db, engine, clock, None)
    }

    fn with_engine_clock_and_gates(
        vault_root: impl AsRef<Path>,
        db: Arc<Db>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        clock: Arc<dyn Clock>,
        gates: Option<Arc<crate::commands::Gates>>,
    ) -> Result<Self, OcrQueueError> {
        let vault = vault_root.as_ref().to_path_buf();
        db.reset_running_ocr()?;
        let inner = Arc::new(Inner {
            vault,
            db: Mutex::new(Some(db)),
            db_gate: Mutex::new(()),
            engine,
            clock,
            state: Mutex::new(State::new()),
            changed: Condvar::new(),
            candidate_reads: Mutex::new(HashMap::new()),
            gates,
            qr_marks: Arc::new(QrMarks::new()),
            qr_mark_thread: Mutex::new(None),
        });
        let mark_thread = spawn_qr_mark_saver(&inner);
        *inner
            .qr_mark_thread
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = mark_thread;
        let queue = Self { inner };
        for index in 0..MAX_OCR_WORKERS {
            let worker_inner = Arc::clone(&queue.inner);
            let _ = std::thread::Builder::new()
                .name(format!("ligpit-ocr-{index}"))
                .spawn(move || worker_loop(worker_inner));
        }
        spawn_wake_watcher(&queue.inner);
        if let Err(error) = queue.resume_queued() {
            queue.shutdown();
            return Err(error);
        }
        Ok(queue)
    }

    /// Stops work for one path that is being removed. A queued job is dropped;
    /// a running job is told to finish without saving its reading. Nothing is
    /// written for this path unless it is queued again later.
    pub fn cancel_path(&self, path: &Path) {
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.inner.vault.join(path)
        };
        {
            let mut state = lock_state(&self.inner);
            if state.cancelled {
                return;
            }
            state.cancelled_paths.insert(resolved.clone());
            state.force_paths.remove(&resolved);
            state.rerun_after.remove(&resolved);
            state.recheck_after.remove(&resolved);
            state.queue.remove_path(&resolved);
            if !state.active_paths.contains(&resolved) {
                state.scheduled_paths.remove(&resolved);
            }
            if let Some(entry) = state.known.remove(&resolved) {
                if is_done_state(entry.state) {
                    state.completed = state.completed.saturating_sub(1);
                }
            }
            state.order.retain(|entry| entry != &resolved);
        }
        self.inner.changed.notify_all();
    }

    /// Adds files to the queue without waiting for reading. Paths already
    /// waiting in the queue are not added twice. Starting a new batch after
    /// the queue was idle clears finished entries so totals describe the
    /// current batch.
    pub fn enqueue(&self, paths: Vec<PathBuf>) {
        let jobs = paths
            .into_iter()
            .map(|path| {
                let resolved = if path.is_absolute() {
                    path
                } else {
                    self.inner.vault.join(path)
                };
                let rel_path = relative_path(&self.inner.vault, &resolved)
                    .unwrap_or_else(|| fallback_rel_path(&resolved));
                Job {
                    path: resolved,
                    rel_path,
                    keep_state: false,
                }
            })
            .collect();
        schedule_jobs(&self.inner, jobs);
    }

    /// Reads a candidate picture for deciding whether it is mainly a code.
    /// The reading runs on a background thread and is kept for the queue so
    /// the same picture is not handed to the reader twice. `None` means the
    /// reader was not ready, failed, or did not finish before `timeout`.
    pub(crate) fn read_candidate_words(
        &self,
        sha256: &str,
        image: Arc<image::DynamicImage>,
        codes: Vec<DetectedCode>,
        timeout: Duration,
        on_wait: &mut dyn FnMut(),
    ) -> Option<String> {
        let (entry, spawn) = {
            let mut map = self
                .inner
                .candidate_reads
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(existing) = map.get(sha256) {
                (Arc::clone(existing), None)
            } else {
                let entry = Arc::new(CandidateRead {
                    state: Mutex::new(CandidateReadState::Running),
                    changed: Condvar::new(),
                });
                map.insert(sha256.to_string(), Arc::clone(&entry));
                (entry, Some((image, codes)))
            }
        };
        if let Some((image, codes)) = spawn {
            start_candidate_read(&self.inner, Arc::clone(&entry), image, codes);
        }
        let started = Instant::now();
        let mut state = entry
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            match &*state {
                CandidateReadState::Done(Some(ready)) => {
                    return Some(ready.words.clone());
                }
                CandidateReadState::Done(None) | CandidateReadState::Failed(_) => return None,
                CandidateReadState::Running => {
                    let elapsed = started.elapsed();
                    if elapsed >= timeout {
                        return None;
                    }
                    on_wait();
                    let wait = (timeout - elapsed).min(Duration::from_millis(100));
                    let (next, _) = entry
                        .changed
                        .wait_timeout(state, wait)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state = next;
                }
            }
        }
    }

    /// Drops a candidate reading that will not reach the queue. A background
    /// reading still in flight keeps no map entry after this.
    pub(crate) fn discard_candidate_reading(&self, sha256: &str) {
        self.inner
            .candidate_reads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(sha256);
    }

    /// Schedules every row currently marked `queued` in the index.
    ///
    /// Call this after each index rebuild because a rebuilt index can hold
    /// queued rows whose OCR text is already saved under `.ligpit/ocr`. Those
    /// rows are filled from the saved text without reading the file or
    /// calling the engine again.
    pub fn resume_queued(&self) -> Result<usize, OcrQueueError> {
        let Some(rows) = self.inner.with_db(|db| db.queued_ocr_rows()) else {
            return Ok(0);
        };
        let rows = rows?;
        let mut jobs = Vec::new();
        let mut resolved: Vec<(PathBuf, String, Reading)> = Vec::new();
        let mut background_checks = 0usize;
        for row in rows {
            let path = self.inner.vault.join(&row.vault_rel_path);
            if let Some(original) = cached_reading_current(&self.inner.vault, &row.sha256) {
                if !original.code_check_is_current() {
                    background_checks += 1;
                    continue;
                }
                let reading = original;
                let search_text = if reading.state_name == "done" {
                    reading.text.as_str()
                } else {
                    ""
                };
                let Some(updated) = self.inner.with_db(|db| {
                    db.complete_ocr_hash(
                        &row.sha256,
                        reading.state_name,
                        reading.engine.as_deref(),
                        search_text,
                    )
                }) else {
                    return Ok(0);
                };
                let updated = updated?;
                if updated > 0 {
                    resolved.push((path, row.vault_rel_path, reading));
                    continue;
                }
            }
            jobs.push(Job {
                path,
                rel_path: row.vault_rel_path,
                keep_state: false,
            });
        }
        let job_count = jobs.len();
        let resolved_count = resolved.len();
        let had_jobs = !jobs.is_empty();
        schedule_jobs(&self.inner, jobs);
        if !resolved.is_empty() {
            let events = {
                let mut state = lock_state(&self.inner);
                if state.cancelled {
                    return Ok(resolved_count);
                }
                if !had_jobs && state.active == 0 && state.queue.is_empty() {
                    state.start_new_batch();
                }
                let mut events = Vec::new();
                for (path, rel_path, reading) in resolved {
                    if !state.known.contains_key(&path) {
                        state.order.push(path.clone());
                        state.known.insert(
                            path.clone(),
                            OcrFileProgress {
                                path: path.clone(),
                                rel_path,
                                state: OcrFileState::Queued,
                                detail: None,
                            },
                        );
                    }
                    if let Some(event) =
                        set_state_inner(&mut state, &path, reading.state, reading.detail.as_deref())
                    {
                        events.push(event);
                    }
                }
                events
            };
            for event in events {
                broadcast(&self.inner, event);
            }
        }
        let needs_mark_scan = self
            .inner
            .with_db(|db| db.ocr_rows_needing_code_check(metadata::OCR_CODE_CHECK_VERSION))
            .and_then(|result| result.ok())
            .is_some_and(|rows| !rows.is_empty());
        if needs_mark_scan {
            spawn_unmarked_scan(&self.inner);
        }
        Ok(job_count + resolved_count + background_checks)
    }

    /// Resets failed and partial rows to queued and schedules them again.
    pub fn retry_failed(&self) -> Result<usize, OcrQueueError> {
        let Some(rel_paths) = self.inner.with_db(|db| db.reset_failed_ocr()) else {
            return Ok(0);
        };
        let rel_paths = rel_paths?;
        let count = rel_paths.len();
        let jobs = rel_paths
            .into_iter()
            .map(|rel_path| Job {
                path: self.inner.vault.join(&rel_path),
                rel_path,
                keep_state: false,
            })
            .collect();
        schedule_jobs(&self.inner, jobs);
        Ok(count)
    }

    /// Retries one path, resetting its row to queued if it was failed or partial.
    pub fn retry_path(&self, path: &Path) -> Result<bool, OcrQueueError> {
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.inner.vault.join(path)
        };
        let rel_path = relative_path(&self.inner.vault, &resolved)
            .unwrap_or_else(|| fallback_rel_path(&resolved));
        let Some(was_retryable) = self.inner.with_db(|db| db.reset_failed_ocr_path(&rel_path))
        else {
            return Ok(false);
        };
        let was_retryable = was_retryable?;
        schedule_jobs(
            &self.inner,
            vec![Job {
                path: resolved,
                rel_path,
                keep_state: false,
            }],
        );
        Ok(was_retryable)
    }

    /// Runs the reader again for one path, ignoring a saved reading and
    /// keeping the old text in place until a new reading finishes. If the path
    /// is already running, one rerun is queued after it; asking again while a
    /// reading is waiting does not add a second job.
    pub fn reread_path(&self, path: &Path) {
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.inner.vault.join(path)
        };
        let rel_path = relative_path(&self.inner.vault, &resolved)
            .unwrap_or_else(|| fallback_rel_path(&resolved));
        let mut state = lock_state(&self.inner);
        if state.cancelled {
            return;
        }
        state.force_paths.insert(resolved.clone());
        // A paper still in line for its old code check is read now instead.
        if state.queue.remove_old_check(&resolved) {
            state.scheduled_paths.remove(&resolved);
        }
        if state.scheduled_paths.contains(&resolved) {
            if state.active_paths.contains(&resolved)
                || state
                    .known
                    .get(&resolved)
                    .is_some_and(|entry| entry.state == OcrFileState::Running)
            {
                state.rerun_after.insert(resolved);
            }
            return;
        }
        drop(state);
        schedule_jobs(
            &self.inner,
            vec![Job {
                path: resolved,
                rel_path,
                keep_state: false,
            }],
        );
    }

    /// Takes a pending "Read again" request away from a path that moved.
    pub fn take_force(&self, path: &Path) -> bool {
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.inner.vault.join(path)
        };
        lock_state(&self.inner).force_paths.remove(&resolved)
    }

    /// True while any reading is active or queued to run now (not waiting).
    pub(crate) fn is_active_any(&self) -> bool {
        let state = lock_state(&self.inner);
        state.active > 0 || !state.queue.is_empty()
    }

    /// True when this path has a reading queued or running in this session.
    pub fn is_active_for(&self, path: &Path) -> bool {
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.inner.vault.join(path)
        };
        lock_state(&self.inner).scheduled_paths.contains(&resolved)
    }

    /// True when this path has a full reading queued or running now, not only
    /// its background old-code check.
    pub(crate) fn is_reading_for(&self, path: &Path) -> bool {
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.inner.vault.join(path)
        };
        let state = lock_state(&self.inner);
        if !state.scheduled_paths.contains(&resolved) {
            return false;
        }
        state.queue.has_current(&resolved)
            || state.known.get(&resolved).is_some_and(|entry| {
                matches!(entry.state, OcrFileState::Queued | OcrFileState::Running)
            })
    }

    /// Returns a snapshot of per-file and overall progress.
    pub fn progress(&self) -> OcrQueueSnapshot {
        let state = lock_state(&self.inner);
        let mut files = Vec::with_capacity(state.order.len());
        let mut running = 0usize;
        let mut queued = 0usize;
        let mut waiting = 0usize;
        let mut failed = 0usize;
        for path in &state.order {
            let Some(entry) = state.known.get(path) else {
                continue;
            };
            files.push(entry.clone());
            match entry.state {
                OcrFileState::Queued => queued += 1,
                OcrFileState::Running => running += 1,
                OcrFileState::Waiting => waiting += 1,
                OcrFileState::Failed => failed += 1,
                OcrFileState::Done
                | OcrFileState::Partial
                | OcrFileState::NoText
                | OcrFileState::NeedsPassword => {}
            }
        }
        OcrQueueSnapshot {
            total: state.order.len(),
            completed: state.completed,
            running,
            queued,
            waiting,
            failed,
            files,
        }
    }

    /// One file's live progress without copying the whole queue.
    pub fn progress_for(&self, rel_path: &str) -> Option<OcrFileProgress> {
        let state = lock_state(&self.inner);
        if let Some(entry) = state.known.get(&self.inner.vault.join(rel_path)) {
            return Some(entry.clone());
        }
        if rel_path.is_ascii() {
            return None;
        }
        // The same accent can be saved as one character or as two.
        state
            .known
            .values()
            .find(|entry| metadata::same_rel_path(&entry.rel_path, rel_path))
            .cloned()
    }

    /// Subscribes to per-file progress events.
    pub fn subscribe(&self) -> mpsc::Receiver<OcrProgressEvent> {
        let (sender, receiver) = mpsc::channel();
        lock_state(&self.inner).subscribers.push(sender);
        receiver
    }

    /// Waits until no job is running or pending, up to `timeout`.
    pub fn wait_until_idle(&self, timeout: Duration) -> bool {
        #[cfg(debug_assertions)]
        if testing::idle_wait_is_forbidden() {
            testing::record_forbidden_idle_wait();
            return false;
        }
        let deadline = Instant::now() + timeout;
        loop {
            let reading_idle = {
                let state = lock_state(&self.inner);
                state.active == 0 && state.queue.is_empty() && !state.unmarked_scan_active
            };
            if reading_idle && !self.inner.qr_marks.busy() {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline.saturating_duration_since(now);
            let state = lock_state(&self.inner);
            let (next, _) = match self
                .inner
                .changed
                .wait_timeout(state, remaining.min(Duration::from_millis(20)))
            {
                Ok(pair) => pair,
                Err(poisoned) => poisoned.into_inner(),
            };
            drop(next);
        }
    }

    /// True while any sign-in mark is queued or being saved.
    pub(crate) fn qr_marks_busy(&self) -> bool {
        self.inner.qr_marks.busy()
    }

    /// Cancels pending work, leaves rows queued for the next start, and
    /// returns promptly without waiting for a running OS call.
    pub fn shutdown(&self) {
        let inner = &self.inner;
        {
            let mut state = inner
                .qr_marks
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.closed = true;
            // Queued marks are dropped on close. Their pending markers stay,
            // so those papers keep counting as "may hold a sign-in code"
            // until a later full check saves the answer.
            state.jobs.clear();
            inner.qr_marks.qr_marks_changed.notify_all();
        }
        let events = {
            let mut state = lock_state(inner);
            if state.cancelled {
                drop(state);
                if let Some(handle) = inner
                    .qr_mark_thread
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take()
                {
                    let _ = handle.join();
                }
                inner.changed.notify_all();
                return;
            }
            state.cancelled = true;
            state.queue.clear();
            state.unmarked_scan_active = false;
            let mut changed_paths = Vec::new();
            for path in state.order.clone() {
                if let Some(entry) = state.known.get_mut(&path) {
                    if entry.state == OcrFileState::Running {
                        entry.state = OcrFileState::Queued;
                        entry.detail = Some("cancelled; queued for next start".to_string());
                        changed_paths.push(path);
                    }
                }
            }
            changed_paths
                .iter()
                .filter_map(|path| make_event(&state, path))
                .collect::<Vec<_>>()
        };
        let _ = inner.with_db(|db| db.reset_running_ocr());
        for event in events {
            broadcast(inner, event);
        }
        inner.changed.notify_all();
        let handle = inner
            .qr_mark_thread
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
        inner.changed.notify_all();
    }

    /// Stops the queue, disconnects progress subscribers, and releases the
    /// index handle without waiting for a running OS reading to return.
    pub fn close(&self) {
        self.shutdown();
        {
            let mut state = lock_state(&self.inner);
            state.subscribers.clear();
        }
        self.inner.clear_db();
    }

    pub(crate) fn is_closed(&self) -> bool {
        lock_state(&self.inner).cancelled
    }
}

impl Drop for OcrQueue {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(debug_assertions)]
pub mod testing {
    use super::{fallback_rel_path, lock_state, relative_path, schedule_jobs, Job, OcrQueue};
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    thread_local! {
        static FORBID_IDLE_WAIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static FORBIDDEN_IDLE_WAITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Test hook: makes an idle wait on this thread record itself and fail
    /// fast, so a command waiting for the reader is caught before any timeout.
    pub fn forbid_idle_wait(forbid: bool) {
        FORBID_IDLE_WAIT.with(|flag| flag.set(forbid));
    }

    pub fn reset_forbidden_idle_waits() {
        FORBIDDEN_IDLE_WAITS.with(|count| count.set(0));
    }

    pub fn forbidden_idle_waits() -> usize {
        FORBIDDEN_IDLE_WAITS.with(|count| count.get())
    }

    pub(super) fn idle_wait_is_forbidden() -> bool {
        FORBID_IDLE_WAIT.with(|flag| flag.get())
    }

    pub(super) fn record_forbidden_idle_wait() {
        FORBIDDEN_IDLE_WAITS.with(|count| count.set(count.get() + 1));
    }

    fn placeholders() -> &'static Mutex<HashSet<PathBuf>> {
        static PLACEHOLDERS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
        PLACEHOLDERS.get_or_init(|| Mutex::new(HashSet::new()))
    }

    pub fn mark_cloud_placeholder_for(path: &Path) {
        placeholders()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(path.to_path_buf());
    }

    pub fn clear_cloud_placeholder_for(path: &Path) {
        placeholders()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(path);
    }

    pub(crate) fn is_marked_cloud_placeholder(path: &Path) -> bool {
        placeholders()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(path)
    }

    /// Number of hash serialization locks (bounded stripes, not one per file).
    pub fn sha_lock_count(queue: &OcrQueue) -> usize {
        lock_state(&queue.inner).sha_stripes.len()
    }

    /// Test hook: keeps workers from taking jobs, so a test can measure or
    /// inspect a waiting line without files being read.
    pub fn hold_workers(queue: &OcrQueue, hold: bool) {
        {
            let mut state = lock_state(&queue.inner);
            state.workers_held = hold;
        }
        if !hold {
            queue.inner.changed.notify_all();
        }
    }

    /// Test hook: puts old code checks in line without making files or
    /// running the background scanner.
    pub fn enqueue_old_checks(queue: &OcrQueue, paths: Vec<PathBuf>) {
        let jobs = paths
            .into_iter()
            .map(|path| {
                let resolved = if path.is_absolute() {
                    path
                } else {
                    queue.inner.vault.join(path)
                };
                let rel_path = relative_path(&queue.inner.vault, &resolved)
                    .unwrap_or_else(|| fallback_rel_path(&resolved));
                Job {
                    path: resolved,
                    rel_path,
                    keep_state: true,
                }
            })
            .collect();
        schedule_jobs(&queue.inner, jobs);
    }

    /// Test hook: drops waiting readings while keeping old code checks in line.
    pub fn clear_waiting_reads(queue: &OcrQueue) {
        let mut state = lock_state(&queue.inner);
        for path in state.queue.remove_current() {
            state.scheduled_paths.remove(&path);
        }
        state.known.clear();
        state.order.clear();
        state.completed = 0;
    }

    fn unmarked_scan_gate() -> &'static (Mutex<bool>, std::sync::Condvar) {
        static GATE: OnceLock<(Mutex<bool>, std::sync::Condvar)> = OnceLock::new();
        GATE.get_or_init(|| (Mutex::new(false), std::sync::Condvar::new()))
    }

    /// Test hook: holds the background record-mark scan before it reads any
    /// record header, so a test can look at the vault right after opening.
    pub fn hold_unmarked_scan(hold: bool) {
        let (lock, changed) = unmarked_scan_gate();
        let mut holding = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *holding = hold;
        if !hold {
            changed.notify_all();
        }
    }

    pub(super) fn wait_for_unmarked_scan_release() {
        let (lock, changed) = unmarked_scan_gate();
        let mut holding = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        while *holding {
            holding = changed
                .wait(holding)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    pub struct MarkPause {
        started: Mutex<bool>,
        released: Mutex<bool>,
        started_cv: Condvar,
        released_cv: Condvar,
    }

    impl MarkPause {
        fn new() -> Self {
            Self {
                started: Mutex::new(false),
                released: Mutex::new(false),
                started_cv: Condvar::new(),
                released_cv: Condvar::new(),
            }
        }

        pub(crate) fn enter(&self) {
            *self.started.lock().unwrap_or_else(|p| p.into_inner()) = true;
            self.started_cv.notify_all();
            let mut released = self.released.lock().unwrap_or_else(|p| p.into_inner());
            while !*released {
                released = self
                    .released_cv
                    .wait(released)
                    .unwrap_or_else(|p| p.into_inner());
            }
        }

        pub fn wait_started(&self, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            let mut started = self.started.lock().unwrap_or_else(|p| p.into_inner());
            while !*started {
                let now = Instant::now();
                if now >= deadline {
                    return false;
                }
                let (next, _) = self
                    .started_cv
                    .wait_timeout(started, deadline - now)
                    .unwrap_or_else(|p| p.into_inner());
                started = next;
            }
            true
        }

        pub fn release(&self) {
            *self.released.lock().unwrap_or_else(|p| p.into_inner()) = true;
            self.released_cv.notify_all();
        }
    }

    static UNMARKED_MARK_PAUSE: Mutex<Option<(Arc<MarkPause>, String)>> = Mutex::new(None);

    static FORCE_READ_PAUSE: Mutex<Option<(Arc<MarkPause>, PathBuf)>> = Mutex::new(None);

    /// Test hook: pauses a reading after it became active and before it reads
    /// whether Read again asked for fresh words.
    pub fn pause_before_force_read(path: &Path) -> Arc<MarkPause> {
        let pause = Arc::new(MarkPause::new());
        *FORCE_READ_PAUSE.lock().unwrap_or_else(|p| p.into_inner()) =
            Some((Arc::clone(&pause), path.to_path_buf()));
        pause
    }

    pub(crate) fn wait_before_force_read(path: &Path) {
        let pause = {
            let mut slot = FORCE_READ_PAUSE.lock().unwrap_or_else(|p| p.into_inner());
            if slot.as_ref().is_some_and(|(_, wanted)| wanted == path) {
                slot.take().map(|(pause, _)| pause)
            } else {
                None
            }
        };
        if let Some(pause) = pause {
            pause.enter();
        }
    }

    /// Test hook: pauses the background code-check scan after reading one OCR
    /// header and before it takes that record's changed time and size.
    pub fn pause_unmarked_scan_after_mark(sha256: &str) -> Arc<MarkPause> {
        let pause = Arc::new(MarkPause::new());
        *UNMARKED_MARK_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some((Arc::clone(&pause), sha256.to_string()));
        pause
    }

    pub(crate) fn take_unmarked_mark_pause(sha256: &str) -> Option<Arc<MarkPause>> {
        let mut slot = UNMARKED_MARK_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if slot.as_ref().is_some_and(|(_, wanted)| wanted == sha256) {
            slot.take().map(|(pause, _)| pause)
        } else {
            None
        }
    }

    static COULD_NOT_CHECK: AtomicUsize = AtomicUsize::new(0);

    pub(crate) fn record_could_not_check() {
        COULD_NOT_CHECK.fetch_add(1, Ordering::SeqCst);
    }

    pub fn could_not_check_count() -> usize {
        COULD_NOT_CHECK.load(Ordering::SeqCst)
    }

    pub fn reset_could_not_check_count() {
        COULD_NOT_CHECK.store(0, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod qr_mark_thread_tests {
    use super::*;

    fn test_queue() -> (tempfile::TempDir, OcrQueue, Arc<crate::commands::Gates>) {
        let temp = tempfile::tempdir().expect("temp");
        let vault = temp.path().join("vault");
        std::fs::create_dir_all(&vault).expect("vault");
        let db = Arc::new(Db::open_at(temp.path().join("index.sqlite3")).expect("db"));
        let gates = Arc::new(crate::commands::Gates::new());
        let queue = OcrQueue::with_engine_and_gates(
            &vault,
            db,
            Arc::new(crate::ocr::UnavailableEngine),
            Arc::clone(&gates),
        )
        .expect("queue");
        (temp, queue, gates)
    }

    #[test]
    fn the_mark_thread_sleeps_until_closed_and_does_not_hold_inner_alive() {
        let (temp, queue, gates) = test_queue();
        let weak = Arc::downgrade(&queue.inner);
        // Keep the content gate busy so the saver is in its 50 ms retry wait,
        // then close: the wake must end the thread and close without waiting
        // for the gate.
        let sha = "a".repeat(64);
        let guard = gates.acquire_content(&sha);
        crate::qr::mark_sign_in_pending(&queue.inner.vault, &sha);
        {
            let mut state = queue
                .inner
                .qr_marks
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.jobs.push_back(QrMarkJob {
                sha256: sha.clone(),
                contains: true,
            });
            queue.inner.qr_marks.qr_marks_changed.notify_all();
        }
        // While the gate is held, idle must not say true while the mark is
        // queued; close still returns quickly and drops the unsaved mark.
        assert!(!queue.wait_until_idle(Duration::from_millis(80)));
        assert!(queue.qr_marks_busy());
        let started = Instant::now();
        queue.close();
        // The gate stays held until after this, so waiting for it would never end.
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "close waited for the mark thread: {:?}",
            started.elapsed()
        );
        assert!(queue
            .inner
            .qr_mark_thread
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_none());
        drop(guard);
        drop(queue);
        let deadline = Instant::now() + Duration::from_secs(1);
        while weak.upgrade().is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(weak.upgrade().is_none(), "the saver kept Inner alive");
        drop(temp);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn idle_counts_a_mark_being_written_and_wakes_when_it_is_saved() {
        let (_temp, queue, _gates) = test_queue();
        let sha = "d".repeat(64);
        let vault = queue.inner.vault.clone();
        std::fs::create_dir_all(vault.join(".ligpit").join("qr")).expect("qr folder");
        let record = crate::qr::record_for_qr_picture(&vault, "QR Codes/Other/QR.png", &sha);
        crate::qr::write_record(&vault, &record).expect("record");
        let pause = crate::qr::testing::pause_next_sign_in_save(&sha);
        crate::qr::mark_sign_in_pending(&vault, &sha);
        {
            let mut state = queue
                .inner
                .qr_marks
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.jobs.push_back(QrMarkJob {
                sha256: sha.clone(),
                contains: false,
            });
            queue.inner.qr_marks.qr_marks_changed.notify_all();
        }
        assert!(pause.wait_started(Duration::from_secs(60)));
        assert!(queue.qr_marks_busy());
        assert!(!queue.wait_until_idle(Duration::from_millis(80)));
        pause.release();
        assert!(queue.wait_until_idle(Duration::from_secs(5)));
        assert!(!queue.qr_marks_busy());
        let saved = crate::qr::read_record(&vault, &sha)
            .expect("read")
            .expect("record");
        assert_eq!(saved.contains_sign_in_code, Some(false));
        queue.close();
    }

    #[test]
    fn closing_drops_an_unsaved_mark_and_keeps_the_paper_covered() {
        let (_temp, queue, gates) = test_queue();
        let sha = "e".repeat(64);
        let vault = queue.inner.vault.clone();
        std::fs::create_dir_all(vault.join(".ligpit").join("qr")).expect("qr folder");
        let mut record = crate::qr::record_for_qr_picture(&vault, "QR Codes/Other/QR.png", &sha);
        record.contains_sign_in_code = Some(false);
        crate::qr::write_record(&vault, &record).expect("record");
        let guard = gates.acquire_content(&sha);
        crate::qr::mark_sign_in_pending(&vault, &sha);
        {
            let mut state = queue
                .inner
                .qr_marks
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.jobs.push_back(QrMarkJob {
                sha256: sha.clone(),
                contains: true,
            });
            queue.inner.qr_marks.qr_marks_changed.notify_all();
        }
        let started = Instant::now();
        queue.close();
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(!queue.qr_marks_busy());
        let shown = crate::qr::read_record(&vault, &sha)
            .expect("read")
            .expect("record");
        assert_eq!(shown.contains_sign_in_code, None);
        drop(guard);
        crate::qr::clear_sign_in_pending(&vault, &sha);
    }
}

#[cfg(test)]
mod check_mark_tests {
    use super::*;

    fn record(text: &str) -> metadata::OcrRecord {
        metadata::OcrRecord {
            engine: Some("mock".to_string()),
            state: "done".to_string(),
            text: text.to_string(),
        }
    }

    #[test]
    fn only_an_unchanged_reading_with_no_code_is_a_check_mark() {
        let old = (record("Invented line"), Some(90), None);
        let none = CodeCheckOutcome::Checked(Vec::new());
        let new = record("Invented line");
        assert!(only_adds_check_mark(Some(&old), &new, Some(90), &none));
        assert!(!only_adds_check_mark(None, &new, Some(90), &none));
        assert!(!only_adds_check_mark(
            Some(&old),
            &record("Invented"),
            Some(90),
            &none
        ));
        assert!(!only_adds_check_mark(Some(&old), &new, None, &none));
        let unsure = CodeCheckOutcome::CouldNotCheck {
            codes: Vec::new(),
            seen: true,
        };
        assert!(!only_adds_check_mark(Some(&old), &new, Some(90), &unsure));
    }
}
