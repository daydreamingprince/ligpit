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

use crate::db::{Db, DbError};
use crate::fsops;
use crate::metadata;
use crate::ocr::{self, OcrEngine, OcrError, OcrOutcome};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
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
}

#[derive(Clone)]
struct Reading {
    state: OcrFileState,
    state_name: &'static str,
    engine: Option<String>,
    text: String,
    detail: Option<String>,
}

impl Reading {
    fn from_done(output: ocr::OcrOutput, partial: bool) -> Self {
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
            }
        } else {
            Self {
                state: OcrFileState::Done,
                state_name: "done",
                engine,
                text: output.text,
                detail: None,
            }
        }
    }

    fn no_text(detail: Option<String>) -> Self {
        Self {
            state: OcrFileState::NoText,
            state_name: "no_text",
            engine: None,
            text: String::new(),
            detail,
        }
    }

    fn needs_password() -> Self {
        Self {
            state: OcrFileState::NeedsPassword,
            state_name: "needs_password",
            engine: None,
            text: String::new(),
            detail: Some("this PDF needs its password".to_string()),
        }
    }

    fn from_error(error: OcrError) -> Self {
        Self::failed(error.to_string())
    }

    fn failed(detail: String) -> Self {
        Self {
            state: OcrFileState::Failed,
            state_name: "failed",
            engine: None,
            text: String::new(),
            detail: Some(detail),
        }
    }
}

fn cached_reading(record: Option<metadata::OcrRecord>) -> Option<Reading> {
    let record = record?;
    match record.state.as_str() {
        "done" if ocr::alnum_count(&record.text) >= ocr::MIN_TEXT_ALNUM => Some(Reading {
            state: OcrFileState::Done,
            state_name: "done",
            engine: record.engine,
            text: record.text,
            detail: None,
        }),
        "no_text" => Some(Reading {
            state: OcrFileState::NoText,
            state_name: "no_text",
            engine: record.engine,
            text: String::new(),
            detail: None,
        }),
        "needs_password" => Some(Reading::needs_password()),
        _ => None,
    }
}

struct State {
    queue: VecDeque<Job>,
    cancelled: bool,
    active: usize,
    scheduled_paths: HashSet<PathBuf>,
    known: HashMap<PathBuf, OcrFileProgress>,
    order: Vec<PathBuf>,
    completed: usize,
    subscribers: Vec<mpsc::Sender<OcrProgressEvent>>,
    sha_stripes: Vec<Arc<Mutex<()>>>,
}

impl State {
    fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            cancelled: false,
            active: 0,
            scheduled_paths: HashSet::new(),
            known: HashMap::new(),
            order: Vec::new(),
            completed: 0,
            subscribers: Vec::new(),
            sha_stripes: (0..SHA_LOCK_STRIPES)
                .map(|_| Arc::new(Mutex::new(())))
                .collect(),
        }
    }
}

struct Inner {
    vault: PathBuf,
    db: Mutex<Option<Arc<Db>>>,
    db_gate: Mutex<()>,
    engine: Arc<dyn OcrEngine + Send + Sync>,
    state: Mutex<State>,
    changed: Condvar,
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
        if state.active == 0 && state.queue.is_empty() {
            state.known.clear();
            state.order.clear();
            state.completed = 0;
            state.scheduled_paths.clear();
        }
        let mut added_paths = Vec::new();
        for job in jobs {
            if !state.scheduled_paths.insert(job.path.clone()) {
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
            state.queue.push_back(job);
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

fn finish_reading(inner: &Inner, job: &Job, sha256: &str, reading: &Reading) {
    if inner.is_cancelled() {
        return;
    }
    // Never overwrite an existing good reading with a failure from another
    // copy of the same content.
    let reading = if reading.state_name == "failed" {
        match cached_reading(
            metadata::read_ocr_record(&inner.vault, sha256)
                .ok()
                .flatten(),
        ) {
            Some(cached) => cached,
            None => reading.clone(),
        }
    } else {
        reading.clone()
    };
    if inner.is_cancelled() {
        return;
    }
    if metadata::write_ocr_state(
        &inner.vault,
        sha256,
        reading.state_name,
        reading.engine.as_deref(),
        &reading.text,
    )
    .is_err()
    {
        let _ = inner.with_db(|db| db.complete_ocr_hash(sha256, "failed", None, ""));
        emit(
            inner,
            &job.path,
            OcrFileState::Failed,
            Some("this file could not be saved"),
        );
        return;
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
        return;
    };
    match result {
        Ok(0) => {
            emit(
                inner,
                &job.path,
                OcrFileState::Queued,
                Some("file changed while reading"),
            );
        }
        Ok(_) => emit(inner, &job.path, reading.state, reading.detail.as_deref()),
        Err(_) => {
            let _ = inner.with_db(|db| db.requeue_running_hash(sha256));
            emit(
                inner,
                &job.path,
                OcrFileState::Failed,
                Some("this file could not be saved"),
            );
        }
    }
}

fn preserve_or_fail(inner: &Inner, job: &Job, sha256: &str, detail: String) {
    if let Some(cached) = cached_reading(
        metadata::read_ocr_record(&inner.vault, sha256)
            .ok()
            .flatten(),
    ) {
        finish_reading(inner, job, sha256, &cached);
    } else {
        finish_reading(inner, job, sha256, &Reading::failed(detail));
    }
}

fn fail_job_without_hash(inner: &Inner, job: &Job, error: OcrError) {
    if inner.is_cancelled() {
        return;
    }
    match inner.with_db(|db| db.ocr_row_by_path(&job.rel_path)) {
        Some(Ok(Some(row))) => preserve_or_fail(inner, job, &row.sha256, error.to_string()),
        Some(Ok(None)) => emit(
            inner,
            &job.path,
            OcrFileState::Failed,
            Some(&error.to_string()),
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

fn handle_job_panic(inner: &Inner, job: &Job, observed_hash: &Mutex<Option<String>>) {
    if inner.is_cancelled() {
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

fn process_job(inner: &Inner, job: &Job, observed_hash: &Mutex<Option<String>>) {
    if queue_is_cloud_placeholder(&job.path) {
        emit(
            inner,
            &job.path,
            OcrFileState::Waiting,
            Some("waiting for this file to download"),
        );
        return;
    }
    let bytes = match read_file_capped(&job.path) {
        Ok(bytes) => bytes,
        Err(error) => {
            fail_job_without_hash(inner, job, error);
            return;
        }
    };
    let sha256 = sha256_hex(&bytes);
    *observed_hash
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(sha256.clone());
    if inner.is_cancelled() {
        return;
    }
    match inner.with_db(|db| db.mark_ocr_running_hash(&sha256)) {
        Some(Ok(_)) => {}
        Some(Err(_)) => {
            emit(
                inner,
                &job.path,
                OcrFileState::Failed,
                Some("index is not available"),
            );
            return;
        }
        None => return,
    }
    if inner.is_cancelled() {
        return;
    }
    emit(inner, &job.path, OcrFileState::Running, None);

    let sha_lock = inner.sha_lock(&sha256);
    let guard = sha_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if inner.is_cancelled() {
        return;
    }

    let existing = metadata::read_ocr_record(&inner.vault, &sha256)
        .ok()
        .flatten();
    let reading = if let Some(cached) = cached_reading(existing) {
        Ok(cached)
    } else {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ocr::ocr_bytes_cancellable(&bytes, inner.engine.as_ref(), &|| inner.is_cancelled())
        })) {
            Ok(Ok(result)) => {
                if inner.is_cancelled() {
                    Err(OcrError::Cancelled)
                } else {
                    Ok(match result.outcome {
                        OcrOutcome::Done(output) => Reading::from_done(output, result.partial),
                        OcrOutcome::NoText => Reading::no_text(None),
                        OcrOutcome::NeedsPassword => Reading::needs_password(),
                    })
                }
            }
            Ok(Err(error)) => Err(error),
            Err(_) => Ok(Reading::failed("this file could not be read".to_string())),
        }
    };

    let reading = match reading {
        Ok(reading) => reading,
        Err(OcrError::Cancelled) => {
            return;
        }
        Err(error) if error.is_reading_unavailable() || error.is_temporary() => {
            if inner.is_cancelled() {
                return;
            }
            // Keep the file eligible for the next start or an explicit retry.
            let detail = error.to_string();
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
            return;
        }
        Err(error) => Reading::from_error(error),
    };
    if inner.is_cancelled() {
        return;
    }
    finish_reading(inner, job, &sha256, &reading);
    drop(guard);
}

fn worker_loop(inner: Arc<Inner>) {
    loop {
        let job = {
            let mut state = lock_state(&inner);
            loop {
                if state.cancelled {
                    return;
                }
                if let Some(job) = state.queue.pop_front() {
                    state.active += 1;
                    break job;
                }
                state = match inner.changed.wait(state) {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
            }
        };
        let observed_hash = Mutex::new(None);
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            process_job(&inner, &job, &observed_hash)
        }))
        .is_err()
        {
            handle_job_panic(&inner, &job, &observed_hash);
        }
        let mut state = lock_state(&inner);
        state.active = state.active.saturating_sub(1);
        state.scheduled_paths.remove(&job.path);
        drop(state);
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
        let vault = vault_root.as_ref().to_path_buf();
        db.reset_running_ocr()?;
        let inner = Arc::new(Inner {
            vault,
            db: Mutex::new(Some(db)),
            db_gate: Mutex::new(()),
            engine,
            state: Mutex::new(State::new()),
            changed: Condvar::new(),
        });
        let queue = Self { inner };
        for index in 0..MAX_OCR_WORKERS {
            let worker_inner = Arc::clone(&queue.inner);
            let _ = std::thread::Builder::new()
                .name(format!("ligpit-ocr-{index}"))
                .spawn(move || worker_loop(worker_inner));
        }
        if let Err(error) = queue.resume_queued() {
            queue.shutdown();
            return Err(error);
        }
        Ok(queue)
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
                }
            })
            .collect();
        schedule_jobs(&self.inner, jobs);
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
        for row in rows {
            let path = self.inner.vault.join(&row.vault_rel_path);
            if let Some(reading) = cached_reading(
                metadata::read_ocr_record(&self.inner.vault, &row.sha256)
                    .ok()
                    .flatten(),
            ) {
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
                    state.known.clear();
                    state.order.clear();
                    state.completed = 0;
                    state.scheduled_paths.clear();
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
        Ok(job_count + resolved_count)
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
            }],
        );
        Ok(was_retryable)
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

    /// Subscribes to per-file progress events.
    pub fn subscribe(&self) -> mpsc::Receiver<OcrProgressEvent> {
        let (sender, receiver) = mpsc::channel();
        lock_state(&self.inner).subscribers.push(sender);
        receiver
    }

    /// Waits until no job is running or pending, up to `timeout`.
    pub fn wait_until_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = lock_state(&self.inner);
        loop {
            if state.active == 0 && state.queue.is_empty() {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, _) = match self.inner.changed.wait_timeout(state, remaining) {
                Ok(pair) => pair,
                Err(poisoned) => poisoned.into_inner(),
            };
            state = next;
        }
    }

    /// Cancels pending work, leaves rows queued for the next start, and
    /// returns promptly without waiting for a running OS call.
    pub fn shutdown(&self) {
        let inner = &self.inner;
        let events = {
            let mut state = lock_state(inner);
            if state.cancelled {
                return;
            }
            state.cancelled = true;
            state.queue.clear();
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
    use super::{lock_state, OcrQueue};
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};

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
}
