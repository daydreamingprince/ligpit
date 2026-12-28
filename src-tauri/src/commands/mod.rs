//! Tauri commands and the shared app state behind them.

use crate::db::Db;
use crate::fsops::{self, EntryKind};
use crate::metadata;
use crate::ocr::queue::{OcrFileState, OcrProgressEvent, OcrQueue};
use crate::ocr::OcrEngine;
use crate::reminder_settings::ReminderPermission;
use crate::reminder_timer::{
    PermissionAsker, ReminderNotificationSystem, ReminderTimer, SystemTimerClock, TimerClock,
    TimerEngine,
};
use crate::reminders::Notifier;
use crate::settings;
use crate::sync;
use crate::vault::{self as vault_mod, VaultIssue, VaultLayout};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub mod files;
pub mod links;
pub mod login_start;
pub mod money;
pub mod money_book;
pub mod pdf_save;
pub mod pdftools;
pub mod qr;
pub mod reminders;
pub mod remove;
pub mod search;
pub mod updates;
pub mod vault;

pub use files::{
    FileEdits, FileResult, FileView, ImportUndoResult, MoneyView, PageImage, PreviewText,
    ReminderView, ShelfSummary, SuggestionView, UndoResult,
};
pub use money::MoneyPaperView;
pub use money_book::{BookPaper, BookProblem, MoneyBook, PossibleDouble};
pub use pdftools::{OpenPdf, PdfLoss, PdfPage, PdfPaper, PdfPaperState};
pub use qr::{QrBox, QrFound, QrLinkFlags, QrLinkPreview, QrOpened};
pub use reminders::ReminderRow;
pub use remove::{RemovalCheck, RemoveResult};
pub use search::SearchResult;
pub use vault::{SettingsView, VaultChoice, VaultInspect, VaultState, VaultStatus};

pub use crate::intake::{ImportStatus, ImportedFile};

pub(crate) const NO_VAULT_MESSAGE: &str = "Choose a folder for your Vault first.";
pub(crate) const VAULT_MISSING_MESSAGE: &str =
    "This Vault folder isn't available. Reconnect the drive or choose another folder.";
pub(crate) const VAULT_UNAVAILABLE_MESSAGE: &str =
    "This Vault couldn't be opened. Choose another folder.";
pub(crate) const SETTINGS_UNREADABLE_MESSAGE: &str =
    "Settings couldn't be read. Choose a folder for your Vault.";
pub(crate) const OUTSIDE_VAULT_MESSAGE: &str = "That file is outside the Vault.";
pub(crate) const NOT_FOUND_MESSAGE: &str = "This file isn't in the index any more.";
pub(crate) const FILE_MISSING_MESSAGE: &str = "This file isn't here any more.";
pub(crate) const VAULT_CHANGED_MESSAGE: &str = "The Vault changed. Try again.";
pub(crate) const UNDO_UNAVAILABLE_MESSAGE: &str =
    "Couldn't undo. The file has since moved or changed, so it stays where it is.";

/// Stable error envelope returned to the window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandError {
    pub code: String,
    pub message: String,
}

impl CommandError {
    pub(crate) fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.to_string(),
            message: message.to_string(),
        }
    }

    pub(crate) fn no_vault() -> Self {
        Self::new("noVault", NO_VAULT_MESSAGE)
    }

    pub(crate) fn vault_missing() -> Self {
        Self::new("vaultMissing", VAULT_MISSING_MESSAGE)
    }

    pub(crate) fn vault_unavailable() -> Self {
        Self::new("vaultUnavailable", VAULT_UNAVAILABLE_MESSAGE)
    }

    pub(crate) fn outside_vault() -> Self {
        Self::new("outsideVault", OUTSIDE_VAULT_MESSAGE)
    }

    pub(crate) fn not_found() -> Self {
        Self::new("notFound", NOT_FOUND_MESSAGE)
    }

    pub(crate) fn file_missing() -> Self {
        Self::new("fileMissing", FILE_MISSING_MESSAGE)
    }

    pub(crate) fn vault_changed() -> Self {
        Self::new("vaultChanged", VAULT_CHANGED_MESSAGE)
    }

    pub(crate) fn undo_unavailable() -> Self {
        Self::new("undoUnavailable", UNDO_UNAVAILABLE_MESSAGE)
    }

    pub(crate) fn from_db(error: crate::db::DbError, fallback_message: &str) -> Self {
        match error {
            crate::db::DbError::Closed => Self::vault_changed(),
            _ => Self::new("indexFailed", fallback_message),
        }
    }

    pub(crate) fn internal() -> Self {
        Self::new("internal", "Something went wrong. Try again.")
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for CommandError {}

/// Serialized OCR state values, camelCase on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OcrState {
    Queued,
    Running,
    Done,
    Partial,
    NoText,
    NeedsPassword,
    Waiting,
    Failed,
    Unsupported,
}

impl OcrState {
    pub(crate) fn from_db(value: &str) -> Self {
        match value {
            "queued" => OcrState::Queued,
            "running" => OcrState::Running,
            "done" => OcrState::Done,
            "partial" => OcrState::Partial,
            "no_text" => OcrState::NoText,
            "needs_password" => OcrState::NeedsPassword,
            "waiting" => OcrState::Waiting,
            "failed" => OcrState::Failed,
            "unsupported" => OcrState::Unsupported,
            _ => OcrState::Queued,
        }
    }

    pub(crate) fn from_queue(state: OcrFileState) -> Self {
        match state {
            OcrFileState::Queued => OcrState::Queued,
            OcrFileState::Running => OcrState::Running,
            OcrFileState::Done => OcrState::Done,
            OcrFileState::Partial => OcrState::Partial,
            OcrFileState::NoText => OcrState::NoText,
            OcrFileState::NeedsPassword => OcrState::NeedsPassword,
            OcrFileState::Waiting => OcrState::Waiting,
            OcrFileState::Failed => OcrState::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrProgressFileView {
    pub rel_path: String,
    pub state: OcrState,
    pub detail: Option<String>,
}

/// Typed payload of the single `ocr-progress` event. Sent at most about ten
/// times a second during a batch, and once more after the last change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrProgressPayload {
    pub files: Vec<OcrProgressFileView>,
    pub total: usize,
    pub completed: usize,
    pub running: usize,
    pub queued: usize,
    pub waiting: usize,
    pub failed: usize,
}

pub type ProgressSink = Arc<dyn Fn(OcrProgressPayload) + Send + Sync>;

/// Typed payload of the `import-progress` event. It holds counts only, never
/// a file name or path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportProgressPayload {
    pub done: usize,
    pub total: usize,
}

pub type ImportProgressSink = Arc<dyn Fn(ImportProgressPayload) + Send + Sync>;

/// Typed payload of the `pdf-save-progress` event. `done` counts copied
/// pages, and `total` is every page the save will copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfSaveProgressPayload {
    pub job_id: String,
    pub done: usize,
    pub total: usize,
}

pub type PdfSaveProgressSink = Arc<dyn Fn(PdfSaveProgressPayload) + Send + Sync>;

/// Single window event name for OCR progress updates.
pub const OCR_PROGRESS_EVENT: &str = "ocr-progress";

/// Single window event name for adding files progress updates.
pub const IMPORT_PROGRESS_EVENT: &str = "import-progress";

/// Single window event name for saving PDF pages progress updates.
pub const PDF_SAVE_PROGRESS_EVENT: &str = "pdf-save-progress";

pub(crate) struct VaultSession {
    pub(crate) root: PathBuf,
    pub(crate) db: Arc<Db>,
    pub(crate) queue: Arc<OcrQueue>,
    pub(crate) reminders: Arc<Mutex<crate::reminders::Reminders>>,
    reminder_timer: Arc<Mutex<Option<ReminderTimer>>>,
    pub(crate) waiting_details: Arc<Mutex<HashMap<String, String>>>,
    pub(crate) choice_cache: Arc<crate::money::ChoiceCache>,
    pub(crate) money_reading_cache: Mutex<crate::commands::files::MoneyReadingCache>,
    pub(crate) opened_pdfs: Mutex<HashMap<i64, pdftools::OpenedPdf>>,
    progress_thread: Mutex<Option<JoinHandle<()>>>,
    backfill_cancel: Arc<AtomicBool>,
    backfill_token: u64,
    backfill_thread: Mutex<Option<JoinHandle<()>>>,
    sink: ProgressSink,
    gates: Arc<Gates>,
    scan_retry: Mutex<Option<ScanRetryHandle>>,
}

const SCAN_RETRY_FIRST_DELAY: Duration = Duration::from_millis(200);
const SCAN_RETRY_MAX_DELAY: Duration = Duration::from_secs(300);

struct ScanRetryState {
    request_seq: u64,
    targets: Vec<vault_mod::RetryTarget>,
}

struct ScanRetryShared {
    state: Mutex<ScanRetryState>,
    changed: Condvar,
}

impl ScanRetryShared {
    fn new() -> Self {
        Self {
            state: Mutex::new(ScanRetryState {
                request_seq: 0,
                targets: Vec::new(),
            }),
            changed: Condvar::new(),
        }
    }

    fn request(&self, targets: Vec<vault_mod::RetryTarget>) {
        if targets.is_empty() {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.targets = targets;
        state.targets.sort();
        state.targets.dedup();
        state.request_seq = state.request_seq.wrapping_add(1);
        self.changed.notify_all();
    }

    /// Sets the flag under the lock, so a thread about to wait cannot miss it.
    fn cancel(&self, flag: &AtomicBool) {
        let _state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        flag.store(true, Ordering::SeqCst);
        self.changed.notify_all();
    }

    fn take_new_request(&self, seen: &mut u64, targets: &mut Vec<vault_mod::RetryTarget>) -> bool {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.request_seq == *seen {
            return false;
        }
        *seen = state.request_seq;
        *targets = state.targets.clone();
        true
    }

    fn wait_for_retry(&self, delay: Duration, cancel: &AtomicBool, seen: u64) -> bool {
        let deadline = Instant::now() + delay;
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if cancel.load(Ordering::SeqCst) || state.request_seq != seen {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return true;
            }
            let wait = (deadline - now).min(Duration::from_millis(100));
            let (next, _) = self
                .changed
                .wait_timeout(state, wait)
                .unwrap_or_else(|p| p.into_inner());
            state = next;
        }
    }
}

struct ScanRetryHandle {
    shared: Arc<ScanRetryShared>,
    cancel: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Clone)]
struct ScanRetryRunner {
    root: PathBuf,
    db: Arc<Db>,
    queue: Arc<OcrQueue>,
    gates: Arc<Gates>,
    sink: ProgressSink,
    reminders: Arc<Mutex<crate::reminders::Reminders>>,
    choice_cache: Arc<crate::money::ChoiceCache>,
    reminder_timer: Arc<Mutex<Option<ReminderTimer>>>,
}

enum RetryAttempt {
    Busy,
    NotReady,
    Stale,
    Failed,
    Cancelled,
    Permanent,
    Completed,
}

fn attempt_scan_retry(
    runner: &ScanRetryRunner,
    targets: &mut Vec<vault_mod::RetryTarget>,
    cancel: &Arc<AtomicBool>,
) -> RetryAttempt {
    if cancel.load(Ordering::SeqCst) {
        return RetryAttempt::Cancelled;
    }
    let _scan_guard = vault_mod::enter_retry_scan(Arc::clone(cancel), Arc::clone(&runner.gates));
    let bundle = {
        if retry_runner_busy(runner) {
            return RetryAttempt::Busy;
        }
        if !vault_mod::any_retry_target_ready(&runner.root, targets) {
            return RetryAttempt::NotReady;
        }
        match vault_mod::scan_for_reconcile(&runner.root, &runner.db) {
            Ok(bundle) => bundle,
            Err(vault_mod::VaultError::Db(crate::db::DbError::Closed)) => {
                return RetryAttempt::Cancelled
            }
            Err(vault_mod::VaultError::Cancelled) => return RetryAttempt::Cancelled,
            Err(_) => return RetryAttempt::Failed,
        }
    };
    if !vault_mod::pause_reconcile_between_scan_and_write(Some(cancel)) {
        return RetryAttempt::Cancelled;
    }
    if cancel.load(Ordering::SeqCst) {
        return RetryAttempt::Cancelled;
    }
    let expected_generation = bundle.generation();
    let report = {
        if retry_runner_busy(runner) {
            return RetryAttempt::Busy;
        }
        if cancel.load(Ordering::SeqCst) {
            return RetryAttempt::Cancelled;
        }
        match vault_mod::apply_reconcile(
            &runner.root,
            &runner.db,
            bundle,
            Some(expected_generation),
        ) {
            Ok(Some(report)) => report,
            Ok(None) => return RetryAttempt::Stale,
            Err(vault_mod::VaultError::Db(crate::db::DbError::Closed)) => {
                return RetryAttempt::Cancelled
            }
            Err(vault_mod::VaultError::Cancelled) => return RetryAttempt::Cancelled,
            Err(_) => return RetryAttempt::Failed,
        }
    };
    let recovered: Vec<vault_mod::RetryTarget> = targets
        .iter()
        .filter(|target| !report.retry_targets().contains(target))
        .cloned()
        .collect();
    if !recovered.is_empty() {
        let _ = crate::search::refresh_qr_search(&runner.root, &runner.db);
        runner
            .reminders
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .forget_missing_searches();
        if let Some(timer) = runner
            .reminder_timer
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
        {
            timer.wake();
        }
        notify_scan_retry_completed(runner, &recovered);
    }
    if report.complete {
        targets.clear();
        RetryAttempt::Completed
    } else if report.retry_targets().is_empty() {
        targets.clear();
        RetryAttempt::Permanent
    } else {
        *targets = report.retry_targets().to_vec();
        RetryAttempt::NotReady
    }
}

fn notify_scan_retry_completed(runner: &ScanRetryRunner, targets: &[vault_mod::RetryTarget]) {
    runner.choice_cache.clear();
    let _ = runner.choice_cache.load(None);
    let Ok(rows) = runner.db.files() else {
        return;
    };
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut files: Vec<OcrProgressFileView> = Vec::new();
    let mut push_row = |row: &crate::db::FileRow| {
        if !seen_paths.insert(row.vault_rel_path.clone()) {
            return;
        }
        files.push(OcrProgressFileView {
            rel_path: row.vault_rel_path.clone(),
            state: OcrState::from_db(&row.ocr_state),
            detail: Some(String::new()),
        });
    };
    let by_sha: HashMap<&str, &crate::db::FileRow> =
        rows.iter().map(|row| (row.sha256.as_str(), row)).collect();
    let by_path: HashMap<String, &crate::db::FileRow> = rows
        .iter()
        .map(|row| (metadata::normalize_rel_path(&row.vault_rel_path), row))
        .collect();
    for target in targets {
        match target {
            vault_mod::RetryTarget::Metadata(sha)
            | vault_mod::RetryTarget::Ocr(sha)
            | vault_mod::RetryTarget::Qr(sha)
            | vault_mod::RetryTarget::Money(sha) => {
                if let Some(row) = by_sha.get(sha.as_str()) {
                    push_row(row);
                    crate::money_backfill::notify_reading_finished(&runner.root, sha);
                } else if let Ok(Some(record)) = crate::money::read(&runner.root, sha) {
                    if let Some(row) =
                        by_path.get(&metadata::normalize_rel_path(&record.last_known_rel_path))
                    {
                        push_row(row);
                        crate::money_backfill::notify_reading_finished(&runner.root, sha);
                    }
                }
            }
            vault_mod::RetryTarget::File(rel_path) => {
                if let Some(row) = by_path.get(&metadata::normalize_rel_path(rel_path)) {
                    push_row(row);
                    crate::money_backfill::notify_reading_finished(&runner.root, &row.sha256);
                }
            }
        }
    }
    if files.is_empty() {
        return;
    }
    let total = files.len();
    let completed = files
        .iter()
        .filter(|file| {
            !matches!(
                file.state,
                OcrState::Queued | OcrState::Running | OcrState::Waiting
            )
        })
        .count();
    let running = files
        .iter()
        .filter(|file| file.state == OcrState::Running)
        .count();
    let queued = files
        .iter()
        .filter(|file| file.state == OcrState::Queued)
        .count();
    let waiting = files
        .iter()
        .filter(|file| file.state == OcrState::Waiting)
        .count();
    let failed = files
        .iter()
        .filter(|file| file.state == OcrState::Failed)
        .count();
    (runner.sink)(OcrProgressPayload {
        files,
        total,
        completed,
        running,
        queued,
        waiting,
        failed,
    });
}

fn retry_runner_busy(runner: &ScanRetryRunner) -> bool {
    let progress = runner.queue.progress();
    progress.running + progress.queued > 0
        || runner.queue.is_active_any()
        || runner.queue.qr_marks_busy()
        || runner.gates.is_busy()
}

fn run_scan_retry_worker(
    runner: ScanRetryRunner,
    shared: Arc<ScanRetryShared>,
    cancel: Arc<AtomicBool>,
) {
    let mut seen = 0u64;
    let mut targets: Vec<vault_mod::RetryTarget>;
    loop {
        {
            let mut state = shared.state.lock().unwrap_or_else(|p| p.into_inner());
            while state.request_seq == seen {
                if cancel.load(Ordering::SeqCst) {
                    return;
                }
                state = shared
                    .changed
                    .wait(state)
                    .unwrap_or_else(|p| p.into_inner());
            }
            seen = state.request_seq;
            targets = state.targets.clone();
        }
        if targets.is_empty() {
            continue;
        }
        let mut delay = SCAN_RETRY_FIRST_DELAY;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            if shared.take_new_request(&mut seen, &mut targets) {
                delay = SCAN_RETRY_FIRST_DELAY;
            }
            if targets.is_empty() {
                break;
            }
            if !shared.wait_for_retry(delay, &cancel, seen) {
                return;
            }
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            if shared.take_new_request(&mut seen, &mut targets) {
                delay = SCAN_RETRY_FIRST_DELAY;
                continue;
            }
            match attempt_scan_retry(&runner, &mut targets, &cancel) {
                RetryAttempt::Busy => {
                    delay = SCAN_RETRY_FIRST_DELAY;
                }
                RetryAttempt::NotReady => {
                    delay = (delay * 2).min(SCAN_RETRY_MAX_DELAY);
                }
                RetryAttempt::Stale => {
                    delay = SCAN_RETRY_FIRST_DELAY;
                }
                RetryAttempt::Failed => {
                    delay = (delay * 2).min(SCAN_RETRY_MAX_DELAY);
                }
                RetryAttempt::Cancelled => return,
                RetryAttempt::Permanent => {
                    targets.clear();
                    break;
                }
                RetryAttempt::Completed => {
                    targets.clear();
                    break;
                }
            }
        }
    }
}

impl VaultSession {
    pub(crate) fn request_scan_retry(&self, targets: Vec<vault_mod::RetryTarget>) {
        if targets.is_empty() {
            return;
        }
        let mut slot = self
            .scan_retry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(handle) = slot.as_ref() {
            handle.shared.request(targets);
            return;
        }
        let shared = Arc::new(ScanRetryShared::new());
        shared.request(targets);
        let cancel = Arc::new(AtomicBool::new(false));
        let runner = ScanRetryRunner {
            root: self.root.clone(),
            db: Arc::clone(&self.db),
            queue: Arc::clone(&self.queue),
            gates: Arc::clone(&self.gates),
            sink: Arc::clone(&self.sink),
            reminders: Arc::clone(&self.reminders),
            choice_cache: Arc::clone(&self.choice_cache),
            reminder_timer: Arc::clone(&self.reminder_timer),
        };
        let worker_shared = Arc::clone(&shared);
        let worker_cancel = Arc::clone(&cancel);
        let thread = std::thread::Builder::new()
            .name("ligpit-scan-retry".to_string())
            .spawn(move || run_scan_retry_worker(runner, worker_shared, worker_cancel))
            .ok();
        #[cfg(debug_assertions)]
        if thread.is_some() {
            testing::record_scan_retry_thread();
        }
        *slot = Some(ScanRetryHandle {
            shared,
            cancel,
            thread,
        });
    }

    /// Stops the second tries and says what they were still waiting for.
    pub(crate) fn stop_scan_retry(&self) -> Vec<vault_mod::RetryTarget> {
        let handle = self
            .scan_retry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let Some(mut handle) = handle else {
            return Vec::new();
        };
        handle.shared.cancel(&handle.cancel);
        if let Some(thread) = handle.thread.take() {
            let _ = thread.join();
        }
        let state = handle
            .shared
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        state.targets.clone()
    }

    /// Stops the reading queue and progress thread without waiting for a long
    /// reading to return.
    pub(crate) fn stop_reading(&self) {
        self.stop_scan_retry();
        if let Some(timer) = self
            .reminder_timer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            timer.stop();
        }
        self.reminders
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .stop_search();
        self.backfill_cancel.store(true, Ordering::SeqCst);
        if self.backfill_token != 0 {
            crate::money_backfill::unregister_worker(&self.root, self.backfill_token);
        }
        crate::money::unregister_choice_cache(&self.root, &self.choice_cache);
        self.queue.close();
        self.clear_opened_pdfs();
        crate::pdf::worker::end_cached_document_for_folder(&self.root);
        let handle = self
            .progress_thread
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
        let handle = self
            .backfill_thread
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
        self.choice_cache.clear();
        self.money_reading_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    pub(crate) fn clear_opened_pdfs(&self) {
        let mut opened = self
            .opened_pdfs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        opened.clear();
    }

    pub(crate) fn wake_reminder_timer(&self) {
        if let Some(timer) = self
            .reminder_timer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        {
            timer.wake();
        }
    }

    /// Stops background reading and closes the index connection.
    pub(crate) fn close(&self) {
        self.stop_reading();
        self.db.close();
    }
}

impl Drop for VaultSession {
    fn drop(&mut self) {
        self.close();
    }
}

fn system_now_us() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_micros().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

#[cfg(debug_assertions)]
fn filed_at_clock_offset_us() -> i64 {
    testing::filed_at_clock_offset_us()
}

#[cfg(not(debug_assertions))]
fn filed_at_clock_offset_us() -> i64 {
    0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UndoKind {
    Filing,
    Move,
    Rename,
}

#[derive(Debug, Clone)]
pub(crate) struct FilingUndoRecord {
    pub(crate) vault_root: PathBuf,
    pub(crate) id: i64,
    pub(crate) sequence: u64,
    pub(crate) kind: UndoKind,
    pub(crate) shelf: String,
    pub(crate) original_filename: String,
    pub(crate) filed_rel_path: String,
    pub(crate) filed_filename: String,
    pub(crate) sha256: String,
    pub(crate) previous_row: crate::db::FileRow,
    pub(crate) previous_metadata: Option<crate::metadata::Metadata>,
    pub(crate) written_metadata: Option<crate::metadata::Metadata>,
    pub(crate) previous_money: Option<crate::money::MoneyRecord>,
    pub(crate) written_money: Option<crate::money::MoneyRecord>,
    pub(crate) previous_qr_record: Option<Vec<u8>>,
    pub(crate) written_qr_record: Option<Vec<u8>>,
    pub(crate) year_dir_rel: String,
    pub(crate) filing_completed: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct MoneySetUndoRecord {
    pub(crate) vault_root: PathBuf,
    pub(crate) id: i64,
    pub(crate) sha256: String,
    pub(crate) previous: Option<crate::money::MoneyRecord>,
    pub(crate) written: crate::money::MoneyRecord,
}

/// One copy made by an intake drop, kept for one Undo of the whole drop.
#[derive(Clone)]
pub(crate) struct ImportUndoEntry {
    pub(crate) id: i64,
    pub(crate) vault_root: PathBuf,
    pub(crate) source_path: PathBuf,
    pub(crate) rel_path: String,
    pub(crate) sha256: String,
    pub(crate) wrote_qr_record: bool,
    pub(crate) previous_qr_record: Option<Vec<u8>>,
    pub(crate) written_qr_record: Option<Vec<u8>>,
    pub(crate) created_dirs: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct QrUndoRecord {
    pub vault_root: PathBuf,
    pub id: i64,
    pub sequence: u64,
    pub previous_row: crate::db::FileRow,
    pub current_row: crate::db::FileRow,
    pub previous_record: Option<Vec<u8>>,
    pub written_record: Option<Vec<u8>>,
    pub record_touched: bool,
    pub created_dirs: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct ShownName {
    pub(crate) base: String,
    pub(crate) shown: String,
    pub(crate) shelf: Option<String>,
}

/// Exact bytes of shared money, QR and source records borrowed back from another removed copy.
pub(crate) type BorrowedRecordBytes = (Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>);

pub(crate) struct Inner {
    session: Option<Arc<VaultSession>>,
    status: VaultStatus,
    last_filed: HashMap<String, String>,
    undo_records: HashMap<i64, FilingUndoRecord>,
    money_set_undo: HashMap<i64, MoneySetUndoRecord>,
    next_filing_seq: u64,
    session_created_year_dirs: HashSet<String>,
    shown_names: HashMap<i64, ShownName>,
    own_filenames: HashSet<String>,
    removed: HashMap<i64, remove::RemovalRecord>,
    copied_in: HashSet<String>,
    import_undo: HashMap<i64, ImportUndoEntry>,
    qr_undo: HashMap<i64, QrUndoRecord>,
    pdf_save_undo: HashMap<String, pdf_save::PdfSaveUndoRecord>,
}

impl Inner {
    /// Clears everything remembered for one Vault session: undo steps,
    /// shown names, removed records, copied marks and filed hints. Switching
    /// the Vault, even back to the same folder, starts a fresh history.
    fn clear_vault_history(&mut self) {
        self.last_filed.clear();
        self.undo_records.clear();
        self.money_set_undo.clear();
        self.next_filing_seq = 1;
        self.session_created_year_dirs.clear();
        self.shown_names.clear();
        self.own_filenames.clear();
        self.removed.clear();
        self.copied_in.clear();
        self.import_undo.clear();
        self.qr_undo.clear();
        self.pdf_save_undo.clear();
    }
}

enum InitPhase {
    Pending,
    Running,
    Done,
}

pub struct AppState {
    pub(crate) app_data_dir: PathBuf,
    pub(crate) engine: Arc<dyn OcrEngine + Send + Sync>,
    pub(crate) trash: Arc<dyn crate::trash::Trash>,
    pub(crate) sink: ProgressSink,
    pub(crate) import_sink: ImportProgressSink,
    pub(crate) pdf_save_sink: PdfSaveProgressSink,
    pub(crate) pdf_save_jobs: pdf_save::PdfSaveJobs,
    pub(crate) inner: Mutex<Inner>,
    init: Mutex<InitPhase>,
    init_cv: Condvar,
    pub(crate) gates: Arc<Gates>,
    storage_gate: Arc<Mutex<()>>,
    storage_revision: AtomicU64,
    apply_gate: Arc<Mutex<()>>,
    import_gate: Arc<Mutex<()>>,
    filed_at_clock: AtomicI64,
    maintenance: Arc<Mutex<()>>,
    pub(crate) reminder_system: Arc<ReminderNotificationSystem>,
    pub(crate) reminder_clock: Arc<dyn TimerClock>,
    pub(crate) reminder_settings_lock: Mutex<()>,
    away_timer: Mutex<Option<ReminderTimer>>,
    pub(crate) snap: Mutex<Option<crate::snap::commands::SnapRuntime>>,
    pub(crate) snap_epoch: AtomicU64,
}

pub(crate) struct StorageLockGuard<'a> {
    guard: Option<MutexGuard<'a, ()>>,
    revision: &'a AtomicU64,
}

impl Drop for StorageLockGuard<'_> {
    fn drop(&mut self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
        drop(self.guard.take());
    }
}

fn map_rebuild_error(error: crate::vault::VaultError) -> CommandError {
    match error {
        crate::vault::VaultError::Db(crate::db::DbError::Closed) => CommandError::vault_changed(),
        _ => CommandError::new("indexFailed", "The index couldn't be rebuilt."),
    }
}

struct SilentNotifier;

impl Notifier for SilentNotifier {
    fn notify(&mut self, _notice: &crate::reminders::Notice) -> bool {
        false
    }
}

struct GrantedAsker;

impl PermissionAsker for GrantedAsker {
    fn request_permission(&self) -> ReminderPermission {
        ReminderPermission::Granted
    }
}

struct ReconciledOpen {
    db: Arc<Db>,
    recovery: Vec<VaultIssue>,
    retry_targets: Vec<vault_mod::RetryTarget>,
}

impl AppState {
    /// Creates a state and performs startup synchronously. Tests call this directly.
    pub fn new(app_data_dir: impl Into<PathBuf>, engine: Arc<dyn OcrEngine + Send + Sync>) -> Self {
        Self::new_with_sink(app_data_dir, engine, Arc::new(|_| {}))
    }

    pub fn new_with_sink(
        app_data_dir: impl Into<PathBuf>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        sink: ProgressSink,
    ) -> Self {
        Self::new_with_sinks(app_data_dir, engine, sink, Arc::new(|_| {}))
    }

    pub fn new_with_sinks(
        app_data_dir: impl Into<PathBuf>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        sink: ProgressSink,
        import_sink: ImportProgressSink,
    ) -> Self {
        Self::with_trash_sinks(
            app_data_dir,
            engine,
            sink,
            import_sink,
            crate::trash::system_trash(),
        )
    }

    pub fn new_with_pdf_save_sink(
        app_data_dir: impl Into<PathBuf>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        pdf_save_sink: PdfSaveProgressSink,
    ) -> Self {
        Self::with_trash_and_pdf_save_sink(
            app_data_dir,
            engine,
            Arc::new(|_| {}),
            Arc::new(|_| {}),
            pdf_save_sink,
            crate::trash::system_trash(),
        )
    }

    pub fn new_with_trash(
        app_data_dir: impl Into<PathBuf>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        trash: Arc<dyn crate::trash::Trash>,
    ) -> Self {
        Self::with_trash_sinks(
            app_data_dir,
            engine,
            Arc::new(|_| {}),
            Arc::new(|_| {}),
            trash,
        )
    }

    fn with_trash_sinks(
        app_data_dir: impl Into<PathBuf>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        sink: ProgressSink,
        import_sink: ImportProgressSink,
        trash: Arc<dyn crate::trash::Trash>,
    ) -> Self {
        Self::with_trash_and_pdf_save_sink(
            app_data_dir,
            engine,
            sink,
            import_sink,
            Arc::new(|_| {}),
            trash,
        )
    }

    fn with_trash_and_pdf_save_sink(
        app_data_dir: impl Into<PathBuf>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        sink: ProgressSink,
        import_sink: ImportProgressSink,
        pdf_save_sink: PdfSaveProgressSink,
        trash: Arc<dyn crate::trash::Trash>,
    ) -> Self {
        let state = Self::with_parts(
            app_data_dir.into(),
            engine,
            sink,
            import_sink,
            pdf_save_sink,
            trash,
        );
        state.initialize();
        state
    }

    /// Creates a state and runs startup on a background thread, so the window
    /// can show before a rebuild finishes. Commands wait for initialization on
    /// their own blocking thread.
    pub fn deferred(
        app_data_dir: impl Into<PathBuf>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        sink: ProgressSink,
    ) -> Arc<Self> {
        Self::deferred_with_sinks(app_data_dir, engine, sink, Arc::new(|_| {}))
    }

    pub fn deferred_with_sinks(
        app_data_dir: impl Into<PathBuf>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        sink: ProgressSink,
        import_sink: ImportProgressSink,
    ) -> Arc<Self> {
        let state = Arc::new(Self::with_parts(
            app_data_dir.into(),
            engine,
            sink,
            import_sink,
            Arc::new(|_| {}),
            crate::trash::system_trash(),
        ));
        let background = Arc::clone(&state);
        let spawned = std::thread::Builder::new()
            .name("ligpit-startup".to_string())
            .spawn(move || background.initialize());
        if spawned.is_err() {
            state.initialize();
        }
        state
    }

    /// Creates a state with a supplied notification system and timer clock.
    /// Tests use this so no real notice is ever shown and time is controlled.
    pub fn new_with_reminder_runtime(
        app_data_dir: impl Into<PathBuf>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        system: Arc<ReminderNotificationSystem>,
        clock: Arc<dyn TimerClock>,
    ) -> Self {
        let state = Self::with_parts_and_runtime(
            app_data_dir.into(),
            engine,
            Arc::new(|_| {}),
            Arc::new(|_| {}),
            Arc::new(|_| {}),
            crate::trash::system_trash(),
            system,
            clock,
        );
        state.initialize();
        state
    }

    pub fn deferred_with_sinks_and_reminder_runtime(
        app_data_dir: impl Into<PathBuf>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        sink: ProgressSink,
        import_sink: ImportProgressSink,
        reminder_system: Arc<ReminderNotificationSystem>,
        reminder_clock: Arc<dyn TimerClock>,
    ) -> Arc<Self> {
        Self::deferred_with_all_sinks_and_reminder_runtime(
            app_data_dir,
            engine,
            sink,
            import_sink,
            Arc::new(|_| {}),
            reminder_system,
            reminder_clock,
        )
    }

    pub fn deferred_with_all_sinks_and_reminder_runtime(
        app_data_dir: impl Into<PathBuf>,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        sink: ProgressSink,
        import_sink: ImportProgressSink,
        pdf_save_sink: PdfSaveProgressSink,
        reminder_system: Arc<ReminderNotificationSystem>,
        reminder_clock: Arc<dyn TimerClock>,
    ) -> Arc<Self> {
        let state = Arc::new(Self::with_parts_and_runtime(
            app_data_dir.into(),
            engine,
            sink,
            import_sink,
            pdf_save_sink,
            crate::trash::system_trash(),
            reminder_system,
            reminder_clock,
        ));
        let background = Arc::clone(&state);
        let spawned = std::thread::Builder::new()
            .name("ligpit-startup".to_string())
            .spawn(move || background.initialize());
        if spawned.is_err() {
            state.initialize();
        }
        state
    }

    fn with_parts(
        app_data_dir: PathBuf,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        sink: ProgressSink,
        import_sink: ImportProgressSink,
        pdf_save_sink: PdfSaveProgressSink,
        trash: Arc<dyn crate::trash::Trash>,
    ) -> Self {
        let system =
            ReminderNotificationSystem::new(Box::new(SilentNotifier), Box::new(GrantedAsker));
        Self::with_parts_and_runtime(
            app_data_dir,
            engine,
            sink,
            import_sink,
            pdf_save_sink,
            trash,
            system,
            Arc::new(SystemTimerClock),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with_parts_and_runtime(
        app_data_dir: PathBuf,
        engine: Arc<dyn OcrEngine + Send + Sync>,
        sink: ProgressSink,
        import_sink: ImportProgressSink,
        pdf_save_sink: PdfSaveProgressSink,
        trash: Arc<dyn crate::trash::Trash>,
        reminder_system: Arc<ReminderNotificationSystem>,
        reminder_clock: Arc<dyn TimerClock>,
    ) -> Self {
        Self {
            app_data_dir,
            engine,
            trash,
            sink,
            import_sink,
            pdf_save_sink,
            pdf_save_jobs: pdf_save::PdfSaveJobs::default(),
            inner: Mutex::new(Inner {
                session: None,
                status: VaultStatus {
                    state: VaultState::NoVault,
                    vault: None,
                    sync_kind: None,
                    code: None,
                    message: None,
                    recovery: Vec::new(),
                },
                last_filed: HashMap::new(),
                undo_records: HashMap::new(),
                money_set_undo: HashMap::new(),
                next_filing_seq: 1,
                session_created_year_dirs: HashSet::new(),
                shown_names: HashMap::new(),
                own_filenames: HashSet::new(),
                removed: HashMap::new(),
                copied_in: HashSet::new(),
                import_undo: HashMap::new(),
                qr_undo: HashMap::new(),
                pdf_save_undo: HashMap::new(),
            }),
            init: Mutex::new(InitPhase::Pending),
            init_cv: Condvar::new(),
            gates: Arc::new(Gates::new()),
            storage_gate: Arc::new(Mutex::new(())),
            storage_revision: AtomicU64::new(0),
            apply_gate: Arc::new(Mutex::new(())),
            import_gate: Arc::new(Mutex::new(())),
            filed_at_clock: AtomicI64::new(0),
            maintenance: Arc::new(Mutex::new(())),
            reminder_system,
            reminder_clock,
            reminder_settings_lock: Mutex::new(()),
            away_timer: Mutex::new(None),
            snap: Mutex::new(None),
            snap_epoch: AtomicU64::new(0),
        }
    }

    /// Keeps notice checking alive while the saved Vault folder is away, as
    /// after a hidden login start with an unplugged drive. Uses only saved
    /// metadata and the notice ledger, never the index or a new Vault.
    fn start_away_timer(&self, root: PathBuf) {
        let reminders = Arc::new(Mutex::new(crate::reminders::Reminders::with_app_data(
            root.clone(),
            self.app_data_dir.clone(),
        )));
        let engine = TimerEngine::new(
            root,
            self.app_data_dir.clone(),
            reminders,
            Arc::clone(&self.reminder_system),
        );
        let timer = ReminderTimer::spawn(engine, Arc::clone(&self.reminder_clock));
        let previous = self
            .away_timer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .replace(timer);
        drop(previous);
    }

    fn stop_away_timer(&self) {
        let timer = self
            .away_timer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(timer) = timer {
            timer.stop();
        }
    }

    pub(crate) fn wait_initialized(&self) {
        let mut phase = self
            .init
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            match *phase {
                InitPhase::Done => return,
                InitPhase::Pending | InitPhase::Running => {
                    phase = self
                        .init_cv
                        .wait(phase)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            }
        }
    }

    fn set_phase(&self, next: InitPhase) {
        let done = matches!(next, InitPhase::Done);
        let mut phase = self
            .init
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *phase = next;
        if done {
            self.init_cv.notify_all();
        }
    }

    fn initialize(&self) {
        {
            let mut phase = self
                .init
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if matches!(*phase, InitPhase::Running | InitPhase::Done) {
                return;
            }
            *phase = InitPhase::Running;
        }
        self.initialize_inner();
        self.set_phase(InitPhase::Done);
    }

    fn initialize_inner(&self) {
        let _maintenance = self.lock_lifecycle();
        vault::cleanup_stale_switch_indexes(&self.app_data_dir);
        let settings = match settings::read_settings(&self.app_data_dir) {
            Ok(settings) => settings,
            Err(_) => {
                self.set_status_no_session(VaultStatus {
                    state: VaultState::Error,
                    vault: None,
                    sync_kind: None,
                    code: Some("settingsUnreadable".to_string()),
                    message: Some(SETTINGS_UNREADABLE_MESSAGE.to_string()),
                    recovery: Vec::new(),
                });
                return;
            }
        };
        let Some(root) = settings.vault_path else {
            return;
        };
        let root_text = root.to_string_lossy().into_owned();
        match fsops::entry_kind_no_follow(&root) {
            Ok(Some(EntryKind::Dir)) => {}
            _ => {
                self.start_away_timer(root);
                self.set_status_no_session(VaultStatus {
                    state: VaultState::Missing,
                    vault: Some(root_text),
                    sync_kind: None,
                    code: Some("vaultMissing".to_string()),
                    message: Some(VAULT_MISSING_MESSAGE.to_string()),
                    recovery: Vec::new(),
                });
                return;
            }
        }
        match self.open_session(root.clone(), true) {
            Ok((session, mut status)) => {
                status.vault = Some(root_text);
                let session_created_year_dirs = vault_mod::read_created_year_dirs(&session.root);
                *self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Inner {
                    session: Some(Arc::new(session)),
                    status,
                    last_filed: HashMap::new(),
                    undo_records: HashMap::new(),
                    money_set_undo: HashMap::new(),
                    next_filing_seq: 1,
                    session_created_year_dirs,
                    shown_names: HashMap::new(),
                    own_filenames: HashSet::new(),
                    removed: HashMap::new(),
                    copied_in: HashSet::new(),
                    import_undo: HashMap::new(),
                    qr_undo: HashMap::new(),
                    pdf_save_undo: HashMap::new(),
                };
            }
            Err(error) => {
                let still_there =
                    matches!(fsops::entry_kind_no_follow(&root), Ok(Some(EntryKind::Dir)));
                if still_there {
                    self.set_status_no_session(VaultStatus {
                        state: VaultState::Error,
                        vault: Some(root_text),
                        sync_kind: None,
                        code: Some(error.code),
                        message: Some(error.message),
                        recovery: Vec::new(),
                    });
                } else {
                    self.start_away_timer(root.clone());
                    self.set_status_no_session(VaultStatus {
                        state: VaultState::Missing,
                        vault: Some(root_text),
                        sync_kind: None,
                        code: Some("vaultMissing".to_string()),
                        message: Some(VAULT_MISSING_MESSAGE.to_string()),
                        recovery: Vec::new(),
                    });
                }
            }
        }
    }

    fn set_status_no_session(&self, status: VaultStatus) {
        self.discard_pending_pdf_saves();
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.session = None;
        inner.status = status;
    }

    fn open_reconciled_db(&self, root: &Path) -> Result<ReconciledOpen, CommandError> {
        let db = Db::open_with_status(&self.app_data_dir)
            .map_err(|_| CommandError::new("indexFailed", "The index couldn't be opened."))?
            .0;
        match vault_mod::reconcile_index(root, &db) {
            Ok(report) => {
                let retry_targets = report.retry_targets().to_vec();
                Ok(ReconciledOpen {
                    db: Arc::new(db),
                    recovery: report.recovery,
                    retry_targets,
                })
            }
            Err(error) if error.is_index_corruption() => {
                db.close();
                let index_path = crate::db::index_path(&self.app_data_dir);
                if std::fs::symlink_metadata(&index_path).is_ok() {
                    crate::db::set_aside_index(&self.app_data_dir, &index_path).map_err(|_| {
                        CommandError::new("indexFailed", "The index couldn't be rebuilt.")
                    })?;
                }
                let fresh = Db::open_with_status(&self.app_data_dir)
                    .map_err(|_| {
                        CommandError::new("indexFailed", "The index couldn't be rebuilt.")
                    })?
                    .0;
                let report = vault_mod::reconcile_index(root, &fresh).map_err(|_| {
                    CommandError::new("indexFailed", "The index couldn't be rebuilt.")
                })?;
                let retry_targets = report.retry_targets().to_vec();
                Ok(ReconciledOpen {
                    db: Arc::new(fresh),
                    recovery: report.recovery,
                    retry_targets,
                })
            }
            Err(_) => Err(CommandError::new(
                "indexFailed",
                "The index couldn't be rebuilt.",
            )),
        }
    }

    /// Opens a Vault session, reconciling the index with the Vault on every start.
    pub(crate) fn open_session(
        &self,
        root: PathBuf,
        _startup: bool,
    ) -> Result<(VaultSession, VaultStatus), CommandError> {
        let layout: VaultLayout =
            vault_mod::create_vault(&root).map_err(|_| CommandError::vault_unavailable())?;
        vault_mod::ensure_ligpit_folder_hidden(&layout.root, &self.app_data_dir);
        {
            let _storage = self.lock_storage();
            vault_mod::recover_move_journals(&layout.root);
            pdf_save::recover_pdf_save_journals(&layout.root);
            crate::leftovers::cleanup_vault_work_files(&layout.root);
            let _ = vault_mod::prepare_created_year_dirs(&layout.root);
        }
        let opened = self.open_reconciled_db(&layout.root)?;
        self.attach_session_full(
            layout.root,
            opened.db,
            opened.recovery,
            opened.retry_targets,
        )
    }

    /// Starts the reading queue and progress forwarding for an already indexed
    /// Vault and index connection.
    pub(crate) fn attach_session(
        &self,
        root: PathBuf,
        db: Arc<Db>,
    ) -> Result<(VaultSession, VaultStatus), CommandError> {
        self.attach_session_with_recovery(root, db, Vec::new())
    }

    pub(crate) fn attach_session_with_recovery(
        &self,
        root: PathBuf,
        db: Arc<Db>,
        recovery: Vec<VaultIssue>,
    ) -> Result<(VaultSession, VaultStatus), CommandError> {
        self.attach_session_full(root, db, recovery, Vec::new())
    }

    pub(crate) fn attach_session_full(
        &self,
        root: PathBuf,
        db: Arc<Db>,
        recovery: Vec<VaultIssue>,
        retry_targets: Vec<vault_mod::RetryTarget>,
    ) -> Result<(VaultSession, VaultStatus), CommandError> {
        self.discard_pending_pdf_saves();
        self.stop_away_timer();
        {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.shown_names.clear();
            inner.own_filenames.clear();
            inner.removed.clear();
            inner.copied_in.clear();
            inner.pdf_save_undo.clear();
        }
        // Refresh QR search words once on open from saved records; search
        // itself never opens record files.
        let _ = crate::search::refresh_qr_search(&root, &db);
        let choice_cache = crate::money::ChoiceCache::empty(&root);
        crate::money::register_choice_cache(&root, &choice_cache);
        let backfill_cancel = Arc::new(AtomicBool::new(false));
        let (backfill_token, backfill_thread) = match crate::money_backfill::spawn_worker(
            root.clone(),
            Arc::clone(&db),
            Arc::clone(&self.gates),
            Arc::clone(&backfill_cancel),
        ) {
            Some((token, handle)) => (token, Some(handle)),
            None => (0, None),
        };
        let queue = match OcrQueue::with_engine_and_gates(
            &root,
            Arc::clone(&db),
            Arc::clone(&self.engine),
            Arc::clone(&self.gates),
        ) {
            Ok(queue) => Arc::new(queue),
            Err(_) => {
                backfill_cancel.store(true, Ordering::SeqCst);
                if backfill_token != 0 {
                    crate::money_backfill::unregister_worker(&root, backfill_token);
                }
                crate::money::unregister_choice_cache(&root, &choice_cache);
                if let Some(handle) = backfill_thread {
                    let _ = handle.join();
                }
                choice_cache.clear();
                return Err(CommandError::new(
                    "readingFailed",
                    "Text reading couldn't start.",
                ));
            }
        };
        let waiting_details = Arc::new(Mutex::new(HashMap::new()));
        let progress_thread = spawn_progress_forwarder(
            queue.subscribe(),
            Arc::downgrade(&queue),
            Arc::clone(&self.sink),
            Arc::clone(&waiting_details),
        );
        let reminder_papers: Arc<dyn crate::reminders::Papers> = db.clone();
        let reminders = Arc::new(Mutex::new(
            crate::reminders::Reminders::with_app_data_papers_and_gates(
                root.clone(),
                self.app_data_dir.clone(),
                reminder_papers,
                Arc::clone(&self.gates),
            ),
        ));
        let timer_engine = TimerEngine::new(
            root.clone(),
            self.app_data_dir.clone(),
            Arc::clone(&reminders),
            Arc::clone(&self.reminder_system),
        );
        let reminder_timer = Arc::new(Mutex::new(Some(ReminderTimer::spawn(
            timer_engine,
            Arc::clone(&self.reminder_clock),
        ))));
        let sync_kind = sync::detect_synced_root(&root);
        let status = VaultStatus {
            state: VaultState::Ready,
            vault: Some(root.to_string_lossy().into_owned()),
            sync_kind,
            code: None,
            message: None,
            recovery,
        };
        let session = VaultSession {
            root,
            db,
            queue,
            reminders,
            reminder_timer,
            waiting_details,
            choice_cache,
            money_reading_cache: Mutex::new(crate::commands::files::MoneyReadingCache::new()),
            opened_pdfs: Mutex::new(HashMap::new()),
            progress_thread: Mutex::new(Some(progress_thread)),
            backfill_cancel,
            backfill_token,
            backfill_thread: Mutex::new(backfill_thread),
            sink: Arc::clone(&self.sink),
            gates: Arc::clone(&self.gates),
            scan_retry: Mutex::new(None),
        };
        session.request_scan_retry(retry_targets);
        Ok((session, status))
    }

    /// Opens an existing Vault without creating any folder inside it. Used
    /// when a fresh status check sees a previously missing drive again.
    pub(crate) fn open_existing_session(
        &self,
        root: PathBuf,
    ) -> Result<(VaultSession, VaultStatus), CommandError> {
        match fsops::entry_kind_no_follow(&root) {
            Ok(Some(EntryKind::Dir)) => {}
            _ => return Err(CommandError::vault_missing()),
        }
        vault_mod::ensure_ligpit_folder_hidden(&root, &self.app_data_dir);
        {
            let _storage = self.lock_storage();
            vault_mod::recover_move_journals(&root);
            pdf_save::recover_pdf_save_journals(&root);
            crate::leftovers::cleanup_vault_work_files(&root);
            let _ = vault_mod::prepare_created_year_dirs(&root);
        }
        let opened = self.open_reconciled_db(&root)?;
        self.attach_session_full(root, opened.db, opened.recovery, opened.retry_targets)
    }

    pub(crate) fn session(&self) -> Result<Arc<VaultSession>, CommandError> {
        self.wait_initialized();
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match inner.status.state {
            VaultState::Ready => {
                if let Some(session) = &inner.session {
                    return Ok(Arc::clone(session));
                }
                Err(CommandError::vault_changed())
            }
            VaultState::NoVault => Err(CommandError::no_vault()),
            VaultState::Missing => Err(CommandError::vault_missing()),
            VaultState::Error => Err(CommandError::new(
                inner.status.code.as_deref().unwrap_or("vaultUnavailable"),
                inner
                    .status
                    .message
                    .as_deref()
                    .unwrap_or(VAULT_UNAVAILABLE_MESSAGE),
            )),
        }
    }

    /// Refuses work that was paused or waited across a Vault switch, before
    /// it changes files in the old Vault or its closed index.
    pub(crate) fn ensure_session_current(
        &self,
        session: &Arc<VaultSession>,
    ) -> Result<(), CommandError> {
        self.wait_initialized();
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inner.status.state == VaultState::Ready
            && inner
                .session
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, session))
        {
            Ok(())
        } else {
            Err(CommandError::vault_changed())
        }
    }

    pub(crate) fn session_opt(&self) -> Option<Arc<VaultSession>> {
        self.wait_initialized();
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inner.status.state != VaultState::Ready {
            return None;
        }
        inner.session.clone()
    }

    /// Checks the disk for the saved Vault folder before returning the status.
    /// An unchanged ready Vault returns immediately without scanning. A ready
    /// Vault whose folder went away reports missing and closes its session; a
    /// missing folder that is back opens a session without creating folders.
    pub fn vault_status(&self) -> VaultStatus {
        self.wait_initialized();
        let _maintenance = self.lock_lifecycle();
        let (session, status) = {
            let inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (inner.session.clone(), inner.status.clone())
        };
        match status.state {
            VaultState::Ready => {
                let root = session
                    .as_ref()
                    .map(|session| session.root.clone())
                    .or_else(|| status.vault.as_ref().map(PathBuf::from));
                let Some(root) = root else {
                    return status;
                };
                if matches!(fsops::entry_kind_no_follow(&root), Ok(Some(EntryKind::Dir))) {
                    if let Some(session) = session.as_ref() {
                        session
                            .reminders
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .forget_missing_searches();
                        session.wake_reminder_timer();
                    }
                    return status;
                }
                let root_text = status
                    .vault
                    .clone()
                    .unwrap_or_else(|| root.to_string_lossy().into_owned());
                let missing = VaultStatus {
                    state: VaultState::Missing,
                    vault: Some(root_text),
                    sync_kind: None,
                    code: Some("vaultMissing".to_string()),
                    message: Some(VAULT_MISSING_MESSAGE.to_string()),
                    recovery: Vec::new(),
                };
                let session = {
                    let mut inner = self
                        .inner
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    inner.status = missing.clone();
                    inner.session.clone()
                };
                if let Some(session) = session {
                    session.stop_reading();
                }
                self.start_away_timer(root);
                missing
            }
            VaultState::Missing => {
                let Some(root_text) = status.vault.clone() else {
                    return status;
                };
                let root = PathBuf::from(&root_text);
                if !matches!(fsops::entry_kind_no_follow(&root), Ok(Some(EntryKind::Dir))) {
                    return status;
                }
                let old_session = {
                    let mut inner = self
                        .inner
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    inner.session.take()
                };
                if let Some(old) = old_session {
                    old.close();
                }
                match self.open_existing_session(root.clone()) {
                    Ok((session, mut ready)) => {
                        ready.vault = Some(root_text);
                        let session_created_year_dirs =
                            vault_mod::read_created_year_dirs(&session.root);
                        let mut inner = self
                            .inner
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        inner.session = Some(Arc::new(session));
                        inner.status = ready.clone();
                        inner.session_created_year_dirs = session_created_year_dirs;
                        ready
                    }
                    Err(error) => {
                        let still_there =
                            matches!(fsops::entry_kind_no_follow(&root), Ok(Some(EntryKind::Dir)));
                        if still_there {
                            self.stop_away_timer();
                        } else {
                            self.start_away_timer(root.clone());
                        }
                        let next = if still_there {
                            VaultStatus {
                                state: VaultState::Error,
                                vault: Some(root_text),
                                sync_kind: None,
                                code: Some(error.code),
                                message: Some(error.message),
                                recovery: Vec::new(),
                            }
                        } else {
                            VaultStatus {
                                state: VaultState::Missing,
                                vault: Some(root_text),
                                sync_kind: None,
                                code: Some("vaultMissing".to_string()),
                                message: Some(VAULT_MISSING_MESSAGE.to_string()),
                                recovery: Vec::new(),
                            }
                        };
                        let mut inner = self
                            .inner
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        inner.session = None;
                        inner.status = next.clone();
                        next
                    }
                }
            }
            _ => status,
        }
    }

    /// True while a paper is being read, imported, moved or saved.
    pub(crate) fn papers_busy(&self) -> bool {
        let reading = self.session_opt().is_some_and(|session| {
            let progress = session.queue.progress();
            progress.running + progress.queued > 0
                || session.queue.is_active_any()
                || session.queue.qr_marks_busy()
        });
        let importing = self.import_gate.try_lock().is_err();
        let storage = self.storage_gate.try_lock().is_err();
        reading || importing || storage || self.gates.is_busy()
    }

    pub fn close_for_exit(&self) {
        self.discard_pending_pdf_saves();
        self.stop_away_timer();
        self.snap_stop_for_exit();
        if let Some(session) = self.session_opt() {
            session.close();
        }
    }

    /// Opens the same Vault again after an install failed before the app
    /// could be replaced or closed, so the desk keeps working.
    pub(crate) fn reopen_after_failed_install(&self, root: &Path) -> bool {
        self.discard_pending_pdf_saves();
        let _maintenance = self.lock_lifecycle();
        let old = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.session.take()
        };
        drop(old);
        let root_text = root.to_string_lossy().into_owned();
        match self.open_session(root.to_path_buf(), false) {
            Ok((session, mut status)) => {
                status.vault = Some(root_text);
                let session_created_year_dirs = vault_mod::read_created_year_dirs(&session.root);
                let mut inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                inner.session = Some(Arc::new(session));
                inner.status = status;
                inner.last_filed = HashMap::new();
                inner.undo_records = HashMap::new();
                inner.next_filing_seq = 1;
                inner.session_created_year_dirs = session_created_year_dirs;
                inner.shown_names = HashMap::new();
                inner.own_filenames = HashSet::new();
                inner.removed = HashMap::new();
                inner.copied_in = HashSet::new();
                inner.import_undo = HashMap::new();
                inner.qr_undo = HashMap::new();
                inner.pdf_save_undo = HashMap::new();
                true
            }
            Err(error) => {
                self.set_status_no_session(VaultStatus {
                    state: VaultState::Error,
                    vault: Some(root_text),
                    sync_kind: None,
                    code: Some(error.code),
                    message: Some(error.message),
                    recovery: Vec::new(),
                });
                false
            }
        }
    }

    pub fn wait_until_ocr_idle(&self, timeout: Duration) -> bool {
        match self.session_opt() {
            Some(session) => session.queue.wait_until_idle(timeout),
            None => true,
        }
    }

    /// Waits until the background money work has finished its backfill and
    /// any named paper or shop answer it was given.
    pub fn wait_until_money_idle(&self, timeout: Duration) -> bool {
        match self.session_opt() {
            Some(session) => crate::money_backfill::wait_until_idle(&session.root, timeout),
            None => true,
        }
    }

    pub(crate) fn lock_lifecycle(&self) -> MutexGuard<'_, ()> {
        self.maintenance
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Rebuilds the index from the Vault and resumes any queued readings.
    pub fn rebuild_index(&self) -> Result<crate::vault::RebuildReport, CommandError> {
        self.wait_initialized();
        let _maintenance = self.lock_lifecycle();
        let session = self.session()?;
        let mut discarded_scans = 0usize;
        let report = loop {
            let scan_under_lock = discarded_scans >= 2;
            let held = scan_under_lock.then(|| {
                let apply = self.lock_apply();
                let storage = self.lock_storage();
                (storage, apply)
            });
            let revision = self.storage_revision.load(Ordering::SeqCst);
            let bundle = vault_mod::scan_for_rebuild(&session.root, &session.db)
                .map_err(map_rebuild_error)?;
            let (storage, apply) = match held {
                Some(held) => held,
                None => {
                    let apply = self.lock_apply();
                    let storage = self.lock_storage();
                    (storage, apply)
                }
            };
            if !scan_under_lock && self.storage_revision.load(Ordering::SeqCst) != revision {
                drop(apply);
                drop(storage);
                discarded_scans += 1;
                continue;
            }
            let report =
                vault_mod::apply_rebuild(&session.db, bundle).map_err(map_rebuild_error)?;
            drop(apply);
            drop(storage);
            break report;
        };
        session.request_scan_retry(report.retry_targets().to_vec());
        let _ = crate::search::refresh_qr_search(&session.root, &session.db);
        session
            .reminders
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .forget_missing_searches();
        session.wake_reminder_timer();
        session.queue.resume_queued().map_err(|error| match error {
            crate::ocr::queue::OcrQueueError::Db(crate::db::DbError::Closed) => {
                CommandError::vault_changed()
            }
            _ => CommandError::new("indexFailed", "The index couldn't be rebuilt."),
        })?;
        Ok(report)
    }

    pub(crate) fn acquire_file_gate(&self, id: i64) -> FileGateGuard {
        self.gates.acquire_file(id)
    }

    pub(crate) fn acquire_content_gate(&self, sha256: &str) -> ContentGateGuard {
        self.gates.acquire_content(sha256)
    }

    pub(crate) fn acquire_sha_gates(
        &self,
        db: &Db,
        sha256: &str,
    ) -> Result<ShaGates, crate::db::DbError> {
        self.gates.acquire_sha(db, sha256)
    }

    /// Microseconds since the Unix epoch, strictly increasing in this process
    /// so papers filed quickly in sequence or across a clock change still have
    /// a clear newest first.
    pub(crate) fn next_filed_at_us(&self) -> i64 {
        let now = system_now_us()
            .saturating_add(filed_at_clock_offset_us())
            .max(1);
        let mut current = self.filed_at_clock.load(Ordering::Relaxed);
        loop {
            let next = now.max(current.saturating_add(1));
            match self.filed_at_clock.compare_exchange_weak(
                current,
                next,
                Ordering::SeqCst,
                Ordering::Relaxed,
            ) {
                Ok(_) => return next,
                Err(actual) => current = actual,
            }
        }
    }

    pub(crate) fn lock_storage(&self) -> StorageLockGuard<'_> {
        StorageLockGuard {
            guard: Some(
                self.storage_gate
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            ),
            revision: &self.storage_revision,
        }
    }

    pub(crate) fn lock_apply(&self) -> MutexGuard<'_, ()> {
        self.apply_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn mark_session_created_year_dir(&self, session: &VaultSession, rel_path: &str) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inner.session_created_year_dirs.insert(rel_path.to_string()) {
            let _ =
                vault_mod::write_created_year_dirs(&session.root, &inner.session_created_year_dirs);
        }
    }

    pub(crate) fn is_session_created_year_dir(&self, rel_path: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .session_created_year_dirs
            .contains(rel_path)
    }

    pub(crate) fn forget_session_created_year_dir(&self, session: &VaultSession, rel_path: &str) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inner.session_created_year_dirs.remove(rel_path) {
            let _ =
                vault_mod::write_created_year_dirs(&session.root, &inner.session_created_year_dirs);
        }
    }

    pub(crate) fn record_filing(&self, mut record: FilingUndoRecord) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inner
            .session
            .as_ref()
            .is_none_or(|session| session.root != record.vault_root)
        {
            return;
        }
        let sequence = inner.next_filing_seq;
        inner.next_filing_seq = inner.next_filing_seq.saturating_add(1);
        record.sequence = sequence;
        record.filing_completed = false;
        inner.undo_records.insert(record.id, record);
    }

    pub(crate) fn mark_filing_completed(&self, id: i64, shelf: &str, title: &str) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(record) = inner.undo_records.get_mut(&id) {
            record.filing_completed = true;
        }
        inner
            .last_filed
            .insert(shelf.to_string(), title.to_string());
    }

    pub(crate) fn undo_record(&self, id: i64) -> Option<FilingUndoRecord> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .undo_records
            .get(&id)
            .cloned()
    }

    pub(crate) fn finish_undo_record(&self, id: i64, shelf: &str, filed_filename: &str) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let removed = inner.undo_records.remove(&id);
        if let Some(record) = &removed {
            inner
                .own_filenames
                .remove(&crate::paths::collision_key(&record.filed_rel_path));
        }
        let kind = removed.map(|record| record.kind);
        if kind != Some(UndoKind::Filing) {
            return;
        }
        let was_last = inner
            .last_filed
            .get(shelf)
            .is_some_and(|title| title == filed_filename);
        if was_last {
            let previous_title = inner
                .undo_records
                .values()
                .filter(|record| record.shelf == shelf && record.filing_completed)
                .max_by_key(|record| record.sequence)
                .map(|record| record.filed_filename.clone());
            match previous_title {
                Some(title) => {
                    inner.last_filed.insert(shelf.to_string(), title);
                }
                None => {
                    inner.last_filed.remove(shelf);
                }
            }
        }
    }

    pub(crate) fn last_filed_title(&self, shelf: &str) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .last_filed
            .get(shelf)
            .cloned()
    }

    pub(crate) fn set_last_filed_title(&self, shelf: &str, title: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .last_filed
            .insert(shelf.to_string(), title.to_string());
    }

    pub(crate) fn store_removed(&self, record: remove::RemovalRecord) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inner
            .session
            .as_ref()
            .is_some_and(|session| session.root == record.vault_root)
        {
            inner.removed.insert(record.row.id, record);
        }
    }

    pub(crate) fn removed_record(&self, id: i64) -> Option<remove::RemovalRecord> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .removed
            .get(&id)
            .cloned()
    }

    pub(crate) fn forget_removed(&self, id: i64) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .removed
            .remove(&id);
    }

    pub(crate) fn store_pdf_save_undo(&self, job_id: String, record: pdf_save::PdfSaveUndoRecord) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inner
            .session
            .as_ref()
            .is_some_and(|session| session.root == record.vault_root)
        {
            inner.pdf_save_undo.insert(job_id, record);
        }
    }

    pub(crate) fn pdf_save_undo_record(&self, job_id: &str) -> Option<pdf_save::PdfSaveUndoRecord> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pdf_save_undo
            .get(job_id)
            .cloned()
    }

    pub(crate) fn forget_pdf_save_undo(&self, job_id: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pdf_save_undo
            .remove(job_id);
    }

    /// Identical copies share one money, QR or source record. When the last
    /// copy was removed its record bytes were saved on that copy; restoring an
    /// earlier copy first can still bring the shared record back from it.
    pub(crate) fn borrow_removed_record_bytes(
        &self,
        vault_root: &Path,
        sha256: &str,
        except_id: i64,
    ) -> BorrowedRecordBytes {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut money = None;
        let mut qr = None;
        let mut source = None;
        for (id, record) in &inner.removed {
            if *id == except_id || record.vault_root != vault_root || record.row.sha256 != sha256 {
                continue;
            }
            if money.is_none() {
                money = record.removed_money.clone();
            }
            if qr.is_none() {
                qr = record.removed_qr.clone();
            }
            if source.is_none() {
                source = record.removed_source.clone();
            }
        }
        (money, qr, source)
    }

    pub(crate) fn clear_borrowed_removed_record_bytes(
        &self,
        vault_root: &Path,
        sha256: &str,
        except_id: i64,
    ) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (id, record) in &mut inner.removed {
            if *id == except_id || record.vault_root != vault_root || record.row.sha256 != sha256 {
                continue;
            }
            record.removed_money = None;
            record.removed_qr = None;
            record.removed_source = None;
        }
    }

    pub(crate) fn mark_copied_in(&self, sha256: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .copied_in
            .insert(sha256.to_string());
    }

    pub(crate) fn was_copied_in_session(&self, sha256: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .copied_in
            .contains(sha256)
    }

    pub(crate) fn record_import_undo(&self, entry: ImportUndoEntry) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inner
            .session
            .as_ref()
            .is_some_and(|session| session.root == entry.vault_root)
        {
            inner.import_undo.insert(entry.id, entry);
        }
    }

    pub(crate) fn import_undo_record(&self, id: i64) -> Option<ImportUndoEntry> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .import_undo
            .get(&id)
            .cloned()
    }

    pub(crate) fn forget_import_undo(&self, id: i64) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .import_undo
            .remove(&id);
    }

    pub(crate) fn clear_filing_undo(&self, id: i64) {
        if let Some(old) = self.undo_record(id) {
            self.finish_undo_record(id, &old.shelf, &old.filed_filename);
        }
    }

    /// Drops older per-picture undo entries once a newer action really
    /// succeeded. Older entries stay usable when the newer action fails.
    pub(crate) fn clear_older_undo_for_action(&self, id: i64) {
        self.forget_qr_undo(id);
        self.forget_removed(id);
        self.forget_import_undo(id);
    }

    pub(crate) fn record_qr_undo(&self, mut entry: QrUndoRecord) {
        self.clear_filing_undo(entry.id);
        self.clear_older_undo_for_action(entry.id);
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inner
            .session
            .as_ref()
            .is_some_and(|session| session.root == entry.vault_root)
        {
            let sequence = inner.next_filing_seq;
            inner.next_filing_seq = inner.next_filing_seq.saturating_add(1);
            entry.sequence = sequence;
            inner.qr_undo.insert(entry.id, entry);
        }
    }

    pub(crate) fn qr_undo_record(&self, id: i64) -> Option<QrUndoRecord> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .qr_undo
            .get(&id)
            .cloned()
    }

    pub(crate) fn forget_qr_undo(&self, id: i64) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .qr_undo
            .remove(&id);
    }

    pub(crate) fn remember_own_filing(&self, shelf: &str, year: i32, filename: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .own_filenames
            .insert(crate::paths::collision_key(&format!(
                "{shelf}/{year}/{filename}"
            )));
    }

    pub(crate) fn own_filing_taken(&self, shelf: &str, year: i32, filename: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .own_filenames
            .contains(&crate::paths::collision_key(&format!(
                "{shelf}/{year}/{filename}"
            )))
    }

    pub(crate) fn forget_own_filing(&self, shelf: &str, year: i32, filename: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .own_filenames
            .remove(&crate::paths::collision_key(&format!(
                "{shelf}/{year}/{filename}"
            )));
    }
}

pub(crate) struct Gates {
    file: Mutex<HashSet<i64>>,
    file_cv: Condvar,
    content: Mutex<HashSet<String>>,
    content_cv: Condvar,
}

impl Gates {
    pub(crate) fn is_busy(&self) -> bool {
        let files = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !files.is_empty() {
            return true;
        }
        let content = self
            .content
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        !content.is_empty()
    }

    pub(crate) fn acquire_sha(
        self: &Arc<Self>,
        db: &Db,
        sha256: &str,
    ) -> Result<ShaGates, crate::db::DbError> {
        let rows = db.files_by_sha(sha256)?;
        let mut ids: Vec<i64> = rows.into_iter().map(|row| row.id).collect();
        ids.sort_unstable();
        ids.dedup();
        let files = ids.into_iter().map(|id| self.acquire_file(id)).collect();
        let content = self.acquire_content(sha256);
        Ok(ShaGates {
            _files: files,
            content: Some(content),
        })
    }

    pub(crate) fn acquire_sha_until(
        self: &Arc<Self>,
        db: &Db,
        sha256: &str,
        cancel: &AtomicBool,
    ) -> Result<Option<ShaGates>, crate::db::DbError> {
        let rows = db.files_by_sha(sha256)?;
        let mut ids: Vec<i64> = rows.into_iter().map(|row| row.id).collect();
        ids.sort_unstable();
        ids.dedup();
        if cancel.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let mut files = Vec::new();
        for id in ids {
            let Some(guard) = self.acquire_file_until(id, cancel) else {
                return Ok(None);
            };
            files.push(guard);
        }
        let Some(content) = self.acquire_content_until(sha256, cancel) else {
            return Ok(None);
        };
        Ok(Some(ShaGates {
            _files: files,
            content: Some(content),
        }))
    }

    fn acquire_file_until(self: &Arc<Self>, id: i64, cancel: &AtomicBool) -> Option<FileGateGuard> {
        let mut held = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while held.contains(&id) {
            if cancel.load(Ordering::SeqCst) {
                return None;
            }
            let (next, _) = self
                .file_cv
                .wait_timeout(held, Duration::from_millis(10))
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            held = next;
        }
        if cancel.load(Ordering::SeqCst) {
            return None;
        }
        held.insert(id);
        Some(FileGateGuard {
            gates: Arc::clone(self),
            id,
        })
    }

    pub(crate) fn acquire_content_until(
        self: &Arc<Self>,
        sha256: &str,
        cancel: &AtomicBool,
    ) -> Option<ContentGateGuard> {
        let mut held = self
            .content
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while held.contains(sha256) {
            if cancel.load(Ordering::SeqCst) {
                return None;
            }
            let (next, _) = self
                .content_cv
                .wait_timeout(held, Duration::from_millis(10))
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            held = next;
        }
        if cancel.load(Ordering::SeqCst) {
            return None;
        }
        held.insert(sha256.to_string());
        Some(ContentGateGuard {
            gates: Arc::clone(self),
            sha256: sha256.to_string(),
        })
    }

    pub(crate) fn new() -> Self {
        Self {
            file: Mutex::new(HashSet::new()),
            file_cv: Condvar::new(),
            content: Mutex::new(HashSet::new()),
            content_cv: Condvar::new(),
        }
    }

    fn acquire_file(self: &Arc<Self>, id: i64) -> FileGateGuard {
        let mut held = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while held.contains(&id) {
            held = self
                .file_cv
                .wait(held)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        held.insert(id);
        FileGateGuard {
            gates: Arc::clone(self),
            id,
        }
    }

    pub(crate) fn try_acquire_content(self: &Arc<Self>, sha256: &str) -> Option<ContentGateGuard> {
        let mut held = self
            .content
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if held.contains(sha256) {
            return None;
        }
        held.insert(sha256.to_string());
        Some(ContentGateGuard {
            gates: Arc::clone(self),
            sha256: sha256.to_string(),
        })
    }

    pub(crate) fn acquire_content(self: &Arc<Self>, sha256: &str) -> ContentGateGuard {
        let mut held = self
            .content
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while held.contains(sha256) {
            held = self
                .content_cv
                .wait(held)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        held.insert(sha256.to_string());
        ContentGateGuard {
            gates: Arc::clone(self),
            sha256: sha256.to_string(),
        }
    }
}

pub(crate) struct ShaGates {
    _files: Vec<FileGateGuard>,
    content: Option<ContentGateGuard>,
}

impl ShaGates {
    pub(crate) fn release_content(&mut self) {
        self.content = None;
    }
}

pub(crate) struct FileGateGuard {
    gates: Arc<Gates>,
    id: i64,
}

impl Drop for FileGateGuard {
    fn drop(&mut self) {
        let mut held = self
            .gates
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        held.remove(&self.id);
        self.gates.file_cv.notify_all();
    }
}

pub(crate) struct ContentGateGuard {
    gates: Arc<Gates>,
    sha256: String,
}

impl Drop for ContentGateGuard {
    fn drop(&mut self) {
        let mut held = self
            .gates
            .content
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        held.remove(&self.sha256);
        self.gates.content_cv.notify_all();
    }
}

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const LARGE_BATCH_PROGRESS_INTERVAL: Duration = Duration::from_millis(500);
const LARGE_BATCH_ENTRIES: usize = 200;

fn progress_interval(entries: usize) -> Duration {
    if entries > LARGE_BATCH_ENTRIES {
        LARGE_BATCH_PROGRESS_INTERVAL
    } else {
        PROGRESS_INTERVAL
    }
}

type ProgressStateMap = HashMap<String, (String, OcrState, Option<String>)>;

fn snapshot_states(snapshot: &crate::ocr::queue::OcrQueueSnapshot) -> ProgressStateMap {
    snapshot
        .files
        .iter()
        .map(|file| {
            (
                crate::metadata::normalize_rel_path(&file.rel_path),
                (
                    file.rel_path.clone(),
                    OcrState::from_queue(file.state),
                    file.detail.clone(),
                ),
            )
        })
        .collect()
}

fn progress_payload(
    snapshot: &crate::ocr::queue::OcrQueueSnapshot,
    previous: &mut ProgressStateMap,
) -> OcrProgressPayload {
    let mut current = ProgressStateMap::with_capacity(snapshot.files.len());
    let mut changed = Vec::new();
    for file in &snapshot.files {
        let key = crate::metadata::normalize_rel_path(&file.rel_path);
        let state = OcrState::from_queue(file.state);
        let is_changed = match previous.get(&key) {
            None => true,
            Some((previous_path, previous_state, previous_detail)) => {
                previous_path != &file.rel_path
                    || previous_state != &state
                    || previous_detail != &file.detail
            }
        };
        if is_changed {
            changed.push(OcrProgressFileView {
                rel_path: file.rel_path.clone(),
                state,
                detail: file.detail.clone(),
            });
        }
        current.insert(key, (file.rel_path.clone(), state, file.detail.clone()));
    }
    *previous = current;
    OcrProgressPayload {
        files: changed,
        total: snapshot.total,
        completed: snapshot.completed,
        running: snapshot.running,
        queued: snapshot.queued,
        waiting: snapshot.waiting,
        failed: snapshot.failed,
    }
}

fn emit_progress(
    queue: &Weak<OcrQueue>,
    sink: &ProgressSink,
    waiting_details: &Mutex<HashMap<String, String>>,
    previous: &mut ProgressStateMap,
) -> bool {
    let Some(queue) = queue.upgrade() else {
        return false;
    };
    if queue.is_closed() {
        return false;
    }
    let snapshot = queue.progress();
    {
        let mut waiting = waiting_details
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for file in &snapshot.files {
            if file.state == OcrFileState::Waiting {
                if let Some(detail) = &file.detail {
                    waiting.insert(file.rel_path.clone(), detail.clone());
                }
            } else {
                waiting.remove(&file.rel_path);
            }
        }
    }
    let payload = progress_payload(&snapshot, previous);
    sink(payload);
    true
}

fn spawn_progress_forwarder(
    receiver: mpsc::Receiver<OcrProgressEvent>,
    queue: Weak<OcrQueue>,
    sink: ProgressSink,
    waiting_details: Arc<Mutex<HashMap<String, String>>>,
) -> JoinHandle<()> {
    let initial_snapshot = queue.upgrade().and_then(|queue| {
        if queue.is_closed() {
            None
        } else {
            Some(queue.progress())
        }
    });
    let initial_previous = initial_snapshot
        .as_ref()
        .map(snapshot_states)
        .unwrap_or_default();
    let initial_payload = initial_snapshot.as_ref().map(|snapshot| {
        let mut previous = initial_previous.clone();
        let mut payload = progress_payload(snapshot, &mut previous);
        payload.files.clear();
        payload
    });
    std::thread::Builder::new()
        .name("ligpit-ocr-progress".to_string())
        .spawn(move || {
            let mut previous = initial_previous;
            let mut last_emit: Option<Instant> = None;
            if let Some(payload) = initial_payload {
                sink(payload);
                last_emit = Some(Instant::now());
            }
            let mut dirty = false;
            loop {
                if !dirty {
                    match receiver.recv() {
                        Ok(_) => {
                            dirty = true;
                            let interval = progress_interval(previous.len());
                            let due = last_emit
                                .map(|time| time.elapsed() >= interval)
                                .unwrap_or(true);
                            if due {
                                if !emit_progress(&queue, &sink, &waiting_details, &mut previous) {
                                    break;
                                }
                                last_emit = Some(Instant::now());
                                dirty = false;
                            }
                        }
                        Err(_) => break,
                    }
                    continue;
                }
                let interval = progress_interval(previous.len());
                let wait = last_emit
                    .map(|time| interval.saturating_sub(time.elapsed()))
                    .unwrap_or(Duration::ZERO);
                if wait.is_zero() {
                    if !emit_progress(&queue, &sink, &waiting_details, &mut previous) {
                        break;
                    }
                    last_emit = Some(Instant::now());
                    dirty = false;
                    continue;
                }
                match receiver.recv_timeout(wait) {
                    Ok(_) => dirty = true,
                    Err(RecvTimeoutError::Timeout) => {
                        if !emit_progress(&queue, &sink, &waiting_details, &mut previous) {
                            break;
                        }
                        last_emit = Some(Instant::now());
                        dirty = false;
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        if dirty {
                            let _ = emit_progress(&queue, &sink, &waiting_details, &mut previous);
                        }
                        break;
                    }
                }
            }
        })
        .expect("progress thread should start")
}

/// Placeholder command kept for the shell smoke test.
#[tauri::command]
pub fn placeholder() -> &'static str {
    "ok"
}

#[cfg(debug_assertions)]
pub mod testing {
    use std::cell::Cell;
    use std::io;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    static SCAN_RETRY_THREADS: AtomicUsize = AtomicUsize::new(0);
    static PDF_SAVE_JOURNAL_WRITES: AtomicUsize = AtomicUsize::new(0);
    static CRASH_AFTER_PDF_SAVE_JOURNAL_WRITE: AtomicUsize = AtomicUsize::new(0);
    type RemoveDirHook = Arc<dyn Fn(&Path) -> Option<io::Error> + Send + Sync>;
    static PDF_SAVE_REMOVE_DIR_HOOK: Mutex<Option<RemoveDirHook>> = Mutex::new(None);

    pub fn set_pdf_save_remove_dir_hook<F>(hook: F)
    where
        F: Fn(&Path) -> Option<io::Error> + Send + Sync + 'static,
    {
        *PDF_SAVE_REMOVE_DIR_HOOK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::new(hook));
    }

    pub fn clear_pdf_save_remove_dir_hook() {
        *PDF_SAVE_REMOVE_DIR_HOOK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub(crate) fn pdf_save_remove_dir_error(path: &Path) -> Option<io::Error> {
        let hook = PDF_SAVE_REMOVE_DIR_HOOK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        hook.as_ref().and_then(|hook| hook(path))
    }

    /// Makes the current process exit without cleanup after this many
    /// successful PDF save journal writes, so a parent test can recover the
    /// Vault as after a crash.
    pub fn crash_after_pdf_save_journal_write(count: usize) {
        PDF_SAVE_JOURNAL_WRITES.store(0, Ordering::SeqCst);
        CRASH_AFTER_PDF_SAVE_JOURNAL_WRITE.store(count, Ordering::SeqCst);
    }

    pub(crate) fn note_pdf_save_journal_write() {
        let writes = PDF_SAVE_JOURNAL_WRITES.fetch_add(1, Ordering::SeqCst) + 1;
        let crash_at = CRASH_AFTER_PDF_SAVE_JOURNAL_WRITE.load(Ordering::SeqCst);
        if crash_at != 0 && writes == crash_at {
            std::process::exit(86);
        }
    }

    pub fn reset_scan_retry_threads() {
        SCAN_RETRY_THREADS.store(0, Ordering::SeqCst);
    }

    pub fn scan_retry_threads() -> usize {
        SCAN_RETRY_THREADS.load(Ordering::SeqCst)
    }

    pub(crate) fn record_scan_retry_thread() {
        SCAN_RETRY_THREADS.fetch_add(1, Ordering::SeqCst);
    }

    thread_local! {
        static FAIL_NEXT_INDEX_UPDATE: Cell<bool> = const { Cell::new(false) };
        static FAIL_NEXT_POST_MOVE_METADATA_WRITE: Cell<bool> = const { Cell::new(false) };
        static FAIL_NEXT_MONEY_WRITE: Cell<bool> = const { Cell::new(false) };
        static FAIL_NEXT_POST_MOVE_MONEY_WRITE: Cell<bool> = const { Cell::new(false) };
        static FAIL_NEXT_IMPORT_INDEX_INSERT: Cell<bool> = const { Cell::new(false) };
        static FAIL_NEXT_PDF_SAVE_INDEX_INSERT: Cell<bool> = const { Cell::new(false) };
        static FAIL_NEXT_SETTINGS_WRITE: Cell<bool> = const { Cell::new(false) };
        static FAIL_NEXT_LIVE_INDEX_MOVE: Cell<bool> = const { Cell::new(false) };
        static FAIL_NEXT_QR_RECORD_WRITE: Cell<bool> = const { Cell::new(false) };
        static FAIL_NEXT_UPDATE_INSTALL: Cell<bool> = const { Cell::new(false) };
        static FILED_AT_CLOCK_OFFSET_US: Cell<i64> = const { Cell::new(0) };
    }

    /// Test hook: shifts the clock read by `next_filed_at_us` on this thread.
    pub fn set_filed_at_clock_offset_us(offset_us: i64) {
        FILED_AT_CLOCK_OFFSET_US.with(|offset| offset.set(offset_us));
    }

    pub(crate) fn filed_at_clock_offset_us() -> i64 {
        FILED_AT_CLOCK_OFFSET_US.with(|offset| offset.get())
    }

    /// A test-controlled pause used to keep one running call between its
    /// session lookup and its slow work.
    pub struct PauseGate {
        started: Mutex<bool>,
        released: Mutex<bool>,
        started_cv: Condvar,
        released_cv: Condvar,
    }

    impl PauseGate {
        fn new() -> Self {
            Self {
                started: Mutex::new(false),
                released: Mutex::new(false),
                started_cv: Condvar::new(),
                released_cv: Condvar::new(),
            }
        }

        pub(crate) fn enter_and_wait(&self) {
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

        /// Waits until the paused call reaches the gate.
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

    static PAGE_IMAGE_PAUSE: Mutex<Option<(Arc<PauseGate>, String)>> = Mutex::new(None);
    static PDF_SAVE_AFTER_PUBLISH_PAUSE: Mutex<Option<(Arc<PauseGate>, String)>> = Mutex::new(None);
    static PDF_SAVE_BEFORE_SOURCE_CHECK_PAUSE: Mutex<Option<(Arc<PauseGate>, String)>> =
        Mutex::new(None);

    /// A step in saving where a test can pause a job.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum PdfSaveStage {
        Checking,
        Writing,
        Placing,
        Rechecking,
        Finishing,
    }

    struct PdfSaveStageState {
        logs: Vec<(String, Vec<PdfSaveStage>)>,
        pauses: Vec<(Arc<PauseGate>, String, PdfSaveStage)>,
    }

    static PDF_SAVE_STAGES: Mutex<PdfSaveStageState> = Mutex::new(PdfSaveStageState {
        logs: Vec::new(),
        pauses: Vec::new(),
    });

    pub fn pause_next_pdf_save_at(marker: &str, stage: PdfSaveStage) -> Arc<PauseGate> {
        let gate = Arc::new(PauseGate::new());
        let mut state = PDF_SAVE_STAGES.lock().unwrap_or_else(|p| p.into_inner());
        if !state.logs.iter().any(|(job, _)| job == marker) {
            state.logs.push((marker.to_string(), Vec::new()));
        }
        state.pauses.retain(|(_, job, _)| job != marker);
        state
            .pauses
            .push((Arc::clone(&gate), marker.to_string(), stage));
        gate
    }

    pub(crate) fn pdf_save_stage_reached(job_id: &str, stage: PdfSaveStage) {
        let gate = {
            let mut state = PDF_SAVE_STAGES.lock().unwrap_or_else(|p| p.into_inner());
            let Some((_, log)) = state.logs.iter_mut().find(|(job, _)| job == job_id) else {
                return;
            };
            log.push(stage);
            let index = state
                .pauses
                .iter()
                .position(|(_, job, paused)| job == job_id && *paused == stage);
            index.map(|index| state.pauses.remove(index).0)
        };
        if let Some(gate) = gate {
            gate.enter_and_wait();
        }
    }

    pub fn pdf_save_stages(marker: &str) -> Vec<PdfSaveStage> {
        let state = PDF_SAVE_STAGES.lock().unwrap_or_else(|p| p.into_inner());
        state
            .logs
            .iter()
            .find(|(job, _)| job == marker)
            .map(|(_, log)| log.clone())
            .unwrap_or_default()
    }

    pub fn clear_pdf_save_stages(marker: &str) {
        let mut state = PDF_SAVE_STAGES.lock().unwrap_or_else(|p| p.into_inner());
        state.logs.retain(|(job, _)| job != marker);
        state.pauses.retain(|(_, job, _)| job != marker);
    }
    static IMPORT_PAUSE: Mutex<Option<(Arc<PauseGate>, String)>> = Mutex::new(None);
    static IMPORT_AFTER_PAUSE: Mutex<Option<(Arc<PauseGate>, String, usize)>> = Mutex::new(None);
    static FILING_PAUSE: Mutex<Vec<(Arc<PauseGate>, String)>> = Mutex::new(Vec::new());
    static FILING_AFTER_READING_PAUSE: Mutex<Vec<(Arc<PauseGate>, String)>> =
        Mutex::new(Vec::new());
    static CHANGED_FILING_PAUSE: Mutex<Vec<(Arc<PauseGate>, String)>> = Mutex::new(Vec::new());
    static EDIT_PAUSE: Mutex<Vec<(Arc<PauseGate>, String)>> = Mutex::new(Vec::new());
    static UNDO_PAUSE: Mutex<Vec<(Arc<PauseGate>, String)>> = Mutex::new(Vec::new());
    static MONEY_SET_CURRENCY_PAUSE: Mutex<Vec<(Arc<PauseGate>, String)>> = Mutex::new(Vec::new());

    pub fn pause_next_page_image(marker: &str) -> Arc<PauseGate> {
        let gate = Arc::new(PauseGate::new());
        *PAGE_IMAGE_PAUSE.lock().unwrap_or_else(|p| p.into_inner()) =
            Some((Arc::clone(&gate), marker.to_string()));
        gate
    }

    pub(crate) fn take_page_image_pause_for(path: &std::path::Path) -> Option<Arc<PauseGate>> {
        let mut slot = PAGE_IMAGE_PAUSE.lock().unwrap_or_else(|p| p.into_inner());
        let matches = slot
            .as_ref()
            .is_some_and(|(_, marker)| path.to_string_lossy().contains(marker.as_str()));
        if matches {
            slot.take().map(|(gate, _)| gate)
        } else {
            None
        }
    }

    pub fn pause_next_pdf_save_before_source_check(marker: &str) -> Arc<PauseGate> {
        let gate = Arc::new(PauseGate::new());
        *PDF_SAVE_BEFORE_SOURCE_CHECK_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some((Arc::clone(&gate), marker.to_string()));
        gate
    }

    pub(crate) fn take_pdf_save_before_source_check_pause_for(
        job_id: &str,
    ) -> Option<Arc<PauseGate>> {
        let mut slot = PDF_SAVE_BEFORE_SOURCE_CHECK_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let matches = slot.as_ref().is_some_and(|(_, marker)| marker == job_id);
        if matches {
            slot.take().map(|(gate, _)| gate)
        } else {
            None
        }
    }

    pub fn pause_next_pdf_save_after_publish(marker: &str) -> Arc<PauseGate> {
        let gate = Arc::new(PauseGate::new());
        *PDF_SAVE_AFTER_PUBLISH_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some((Arc::clone(&gate), marker.to_string()));
        gate
    }

    pub(crate) fn take_pdf_save_after_publish_pause_for(job_id: &str) -> Option<Arc<PauseGate>> {
        let mut slot = PDF_SAVE_AFTER_PUBLISH_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let matches = slot.as_ref().is_some_and(|(_, marker)| marker == job_id);
        if matches {
            slot.take().map(|(gate, _)| gate)
        } else {
            None
        }
    }

    pub fn pause_next_import(marker: &str) -> Arc<PauseGate> {
        let gate = Arc::new(PauseGate::new());
        *IMPORT_PAUSE.lock().unwrap_or_else(|p| p.into_inner()) =
            Some((Arc::clone(&gate), marker.to_string()));
        gate
    }

    pub fn pause_import_after(marker: &str, after: usize) -> Arc<PauseGate> {
        let gate = Arc::new(PauseGate::new());
        *IMPORT_AFTER_PAUSE.lock().unwrap_or_else(|p| p.into_inner()) =
            Some((Arc::clone(&gate), marker.to_string(), after));
        gate
    }

    pub(crate) fn take_import_after_pause_for<I: Iterator<Item = String>>(
        mut paths: I,
    ) -> Option<(Arc<PauseGate>, usize)> {
        let mut slot = IMPORT_AFTER_PAUSE.lock().unwrap_or_else(|p| p.into_inner());
        let matches = slot
            .as_ref()
            .is_some_and(|(_, marker, _)| paths.any(|path| path.contains(marker.as_str())));
        if matches {
            slot.take().map(|(gate, _, after)| (gate, after))
        } else {
            None
        }
    }

    pub fn pause_next_filing(marker: &str) -> Arc<PauseGate> {
        let gate = Arc::new(PauseGate::new());
        FILING_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((Arc::clone(&gate), marker.to_string()));
        gate
    }

    pub(crate) fn take_filing_pause_for(path: &str) -> Option<Arc<PauseGate>> {
        let mut slot = FILING_PAUSE.lock().unwrap_or_else(|p| p.into_inner());
        let index = slot
            .iter()
            .position(|(_, marker)| path.contains(marker.as_str()))?;
        Some(slot.remove(index).0)
    }

    pub fn pause_next_filing_after_reading(marker: &str) -> Arc<PauseGate> {
        let gate = Arc::new(PauseGate::new());
        FILING_AFTER_READING_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((Arc::clone(&gate), marker.to_string()));
        gate
    }

    pub(crate) fn take_filing_after_reading_pause_for(path: &str) -> Option<Arc<PauseGate>> {
        let mut slot = FILING_AFTER_READING_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let index = slot
            .iter()
            .position(|(_, marker)| path.contains(marker.as_str()))?;
        Some(slot.remove(index).0)
    }

    pub fn pause_next_changed_filing(marker: &str) -> Arc<PauseGate> {
        let gate = Arc::new(PauseGate::new());
        CHANGED_FILING_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((Arc::clone(&gate), marker.to_string()));
        gate
    }

    pub(crate) fn take_changed_filing_pause_for(path: &str) -> Option<Arc<PauseGate>> {
        let mut slot = CHANGED_FILING_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let index = slot
            .iter()
            .position(|(_, marker)| path.contains(marker.as_str()))?;
        Some(slot.remove(index).0)
    }

    pub fn clear_changed_filing_pauses() {
        CHANGED_FILING_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    pub fn pause_next_edit(marker: &str) -> Arc<PauseGate> {
        let gate = Arc::new(PauseGate::new());
        EDIT_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((Arc::clone(&gate), marker.to_string()));
        gate
    }

    pub fn pause_next_move(marker: &str) -> Arc<PauseGate> {
        pause_next_edit(marker)
    }

    pub fn pause_next_rename(marker: &str) -> Arc<PauseGate> {
        pause_next_edit(marker)
    }

    pub fn clear_edit_pauses() {
        EDIT_PAUSE.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }

    pub(crate) fn take_edit_pause_for(path: &str) -> Option<Arc<PauseGate>> {
        let mut slot = EDIT_PAUSE.lock().unwrap_or_else(|p| p.into_inner());
        let index = slot
            .iter()
            .position(|(_, marker)| path.contains(marker.as_str()))?;
        Some(slot.remove(index).0)
    }

    pub fn pause_next_undo(marker: &str) -> Arc<PauseGate> {
        let gate = Arc::new(PauseGate::new());
        UNDO_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((Arc::clone(&gate), marker.to_string()));
        gate
    }

    pub fn pause_next_undo_filing(marker: &str) -> Arc<PauseGate> {
        pause_next_undo(marker)
    }

    pub fn clear_undo_pauses() {
        UNDO_PAUSE.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }

    pub(crate) fn take_undo_pause_for(path: &str) -> Option<Arc<PauseGate>> {
        let mut slot = UNDO_PAUSE.lock().unwrap_or_else(|p| p.into_inner());
        let index = slot
            .iter()
            .position(|(_, marker)| path.contains(marker.as_str()))?;
        Some(slot.remove(index).0)
    }

    pub fn pause_next_money_set_currency(marker: &str) -> Arc<PauseGate> {
        let gate = Arc::new(PauseGate::new());
        MONEY_SET_CURRENCY_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((Arc::clone(&gate), marker.to_string()));
        gate
    }

    pub(crate) fn take_money_set_currency_pause_for(path: &str) -> Option<Arc<PauseGate>> {
        let mut slot = MONEY_SET_CURRENCY_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let index = slot
            .iter()
            .position(|(_, marker)| path.contains(marker.as_str()))?;
        Some(slot.remove(index).0)
    }

    pub fn money_reading_cache_stats(
        state: &super::AppState,
        root: &std::path::Path,
    ) -> (usize, usize) {
        crate::commands::files::testing::money_reading_cache_stats(state, root)
    }

    pub(crate) fn take_import_pause_for<I: Iterator<Item = String>>(
        mut paths: I,
    ) -> Option<Arc<PauseGate>> {
        let mut slot = IMPORT_PAUSE.lock().unwrap_or_else(|p| p.into_inner());
        let matches = slot
            .as_ref()
            .is_some_and(|(_, marker)| paths.any(|path| path.contains(marker.as_str())));
        if matches {
            slot.take().map(|(gate, _)| gate)
        } else {
            None
        }
    }

    /// Makes the next `file_file` index update on this thread fail after the
    /// move and metadata write.
    pub fn fail_next_index_update() {
        FAIL_NEXT_INDEX_UPDATE.with(|flag| flag.set(true));
    }

    /// Makes the next `file_file` metadata write after the move fail on this
    /// thread.
    pub fn fail_next_post_move_metadata_write() {
        FAIL_NEXT_POST_MOVE_METADATA_WRITE.with(|flag| flag.set(true));
    }

    /// Makes the next money record write on this thread fail.
    pub fn fail_next_money_write() {
        FAIL_NEXT_MONEY_WRITE.with(|flag| flag.set(true));
    }

    /// Makes the next money record write after a move on this thread fail.
    pub fn fail_next_post_move_money_write() {
        FAIL_NEXT_POST_MOVE_MONEY_WRITE.with(|flag| flag.set(true));
    }

    /// Makes the next `import_paths` index insert on this thread fail after
    /// the copy into Inbox.
    pub fn fail_next_import_index_insert() {
        FAIL_NEXT_IMPORT_INDEX_INSERT.with(|flag| flag.set(true));
    }

    /// Makes the next `save_pdfs` index insert on this thread fail after the
    /// new files are placed.
    pub fn fail_next_pdf_save_index_insert() {
        FAIL_NEXT_PDF_SAVE_INDEX_INSERT.with(|flag| flag.set(true));
    }

    /// Clears a pending injected `save_pdfs` index insert failure.
    pub fn clear_fail_next_pdf_save_index_insert() {
        FAIL_NEXT_PDF_SAVE_INDEX_INSERT.with(|flag| flag.set(false));
    }

    /// Makes the next Vault switch fail when saving settings on this thread.
    pub fn fail_next_settings_write() {
        FAIL_NEXT_SETTINGS_WRITE.with(|flag| flag.set(true));
    }

    /// Makes the next Vault switch fail while moving the old live index aside.
    pub fn fail_next_live_index_move() {
        FAIL_NEXT_LIVE_INDEX_MOVE.with(|flag| flag.set(true));
    }

    /// Makes the next QR record write or removal on this thread fail.
    pub fn fail_next_qr_record_write() {
        FAIL_NEXT_QR_RECORD_WRITE.with(|flag| flag.set(true));
    }

    /// Makes the next update install fail before the installer starts on
    /// this thread, to prove the marker is undone and the desk keeps working.
    pub fn fail_next_update_install() {
        FAIL_NEXT_UPDATE_INSTALL.with(|flag| flag.set(true));
    }

    pub(crate) fn take_fail_next_index_update() -> bool {
        FAIL_NEXT_INDEX_UPDATE.with(|flag| {
            let value = flag.get();
            flag.set(false);
            value
        })
    }

    pub(crate) fn take_fail_next_post_move_metadata_write() -> bool {
        FAIL_NEXT_POST_MOVE_METADATA_WRITE.with(|flag| {
            let value = flag.get();
            flag.set(false);
            value
        })
    }

    pub(crate) fn take_fail_next_money_write() -> bool {
        FAIL_NEXT_MONEY_WRITE.with(|flag| {
            let value = flag.get();
            flag.set(false);
            value
        })
    }

    pub(crate) fn take_fail_next_post_move_money_write() -> bool {
        FAIL_NEXT_POST_MOVE_MONEY_WRITE.with(|flag| {
            let value = flag.get();
            flag.set(false);
            value
        })
    }

    pub(crate) fn take_fail_next_import_index_insert() -> bool {
        FAIL_NEXT_IMPORT_INDEX_INSERT.with(|flag| {
            let value = flag.get();
            flag.set(false);
            value
        })
    }

    pub(crate) fn take_fail_next_pdf_save_index_insert() -> bool {
        FAIL_NEXT_PDF_SAVE_INDEX_INSERT.with(|flag| {
            let value = flag.get();
            flag.set(false);
            value
        })
    }

    pub(crate) fn take_fail_next_settings_write() -> bool {
        FAIL_NEXT_SETTINGS_WRITE.with(|flag| {
            let value = flag.get();
            flag.set(false);
            value
        })
    }

    pub(crate) fn take_fail_next_live_index_move() -> bool {
        FAIL_NEXT_LIVE_INDEX_MOVE.with(|flag| {
            let value = flag.get();
            flag.set(false);
            value
        })
    }

    pub(crate) fn take_fail_next_qr_record_write() -> bool {
        FAIL_NEXT_QR_RECORD_WRITE.with(|flag| {
            let value = flag.get();
            flag.set(false);
            value
        })
    }

    pub(crate) fn take_fail_next_update_install() -> bool {
        FAIL_NEXT_UPDATE_INSTALL.with(|flag| {
            let value = flag.get();
            flag.set(false);
            value
        })
    }
}

#[cfg(not(debug_assertions))]
pub(crate) fn take_fail_next_index_update() -> bool {
    false
}

#[cfg(not(debug_assertions))]
pub(crate) fn take_fail_next_post_move_metadata_write() -> bool {
    false
}

#[cfg(not(debug_assertions))]
pub(crate) fn take_fail_next_money_write() -> bool {
    false
}

#[cfg(not(debug_assertions))]
pub(crate) fn take_fail_next_post_move_money_write() -> bool {
    false
}

#[cfg(not(debug_assertions))]
pub(crate) fn take_fail_next_import_index_insert() -> bool {
    false
}

#[cfg(not(debug_assertions))]
pub(crate) fn take_fail_next_pdf_save_index_insert() -> bool {
    false
}

#[cfg(not(debug_assertions))]
pub(crate) fn take_fail_next_settings_write() -> bool {
    false
}

#[cfg(not(debug_assertions))]
pub(crate) fn take_fail_next_live_index_move() -> bool {
    false
}

#[cfg(not(debug_assertions))]
pub(crate) fn take_fail_next_qr_record_write() -> bool {
    false
}

#[cfg(not(debug_assertions))]
pub(crate) fn take_fail_next_update_install() -> bool {
    false
}

#[cfg(debug_assertions)]
pub(crate) use testing::{
    take_fail_next_import_index_insert, take_fail_next_index_update,
    take_fail_next_live_index_move, take_fail_next_money_write,
    take_fail_next_pdf_save_index_insert, take_fail_next_post_move_metadata_write,
    take_fail_next_post_move_money_write, take_fail_next_qr_record_write,
    take_fail_next_settings_write, take_fail_next_update_install,
};

#[cfg(test)]
mod update_busy_tests {
    use super::*;

    #[test]
    fn a_waiting_paper_is_not_busy_and_quit_does_not_wait_for_it() {
        let temp = tempfile::tempdir().expect("temp");
        let vault = temp.path().join("vault");
        std::fs::create_dir_all(&vault).expect("vault");
        let app_data = temp.path().join("app-data");
        crate::settings::write_settings(
            &app_data,
            &crate::settings::Settings {
                vault_path: Some(vault.clone()),
                ..Default::default()
            },
        )
        .expect("settings");
        let state = Arc::new(AppState::new(
            &app_data,
            Arc::new(crate::ocr::UnavailableEngine),
        ));
        let source = temp.path().join("invented-paper.png");
        let image = image::RgbImage::from_pixel(40, 40, image::Rgb([240, 240, 240]));
        image.save(&source).expect("png");
        state
            .import_paths(vec![source.to_string_lossy().into_owned()])
            .expect("import");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let progress = state.session_opt().expect("session").queue.progress();
            if progress.waiting > 0 && progress.running == 0 && progress.queued == 0 {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "reading did not reach waiting: {progress:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = state.wait_until_money_idle(Duration::from_secs(5));
        assert!(!state.papers_busy());
        let started = std::time::Instant::now();
        state.close_for_exit();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "quit waited for a waiting paper: {:?}",
            started.elapsed()
        );
    }
}
