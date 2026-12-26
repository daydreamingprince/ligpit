//! Vault folders, scanning, metadata matching and index rebuilds.

use crate::db::{self, Db};
use crate::fsops::{self, EntryKind, FsError};
use crate::metadata::{self, Metadata, MetadataError, OcrRecord};
use crate::paths::{self, ShelfKind};
use crate::search;
use rusqlite::{params, Connection, Transaction};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsafePathKind {
    Link,
    NotDirectory,
}

#[derive(Debug, Error)]
pub enum VaultError {
    #[error("refusing unsafe Vault path: {}", path.display())]
    UnsafePath { path: PathBuf, kind: UnsafePathKind },
    #[error("cannot access {}: {}", path.display(), source)]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Metadata(#[from] MetadataError),
    #[error(transparent)]
    Db(#[from] db::DbError),
    #[error("scan was cancelled")]
    Cancelled,
}

impl VaultError {
    pub(crate) fn is_index_corruption(&self) -> bool {
        matches!(self, VaultError::Db(error) if db::is_index_corruption(error))
    }
}

impl From<rusqlite::Error> for VaultError {
    fn from(error: rusqlite::Error) -> Self {
        VaultError::Db(db::DbError::from(error))
    }
}

struct RetryScanContext {
    cancel: Arc<AtomicBool>,
    gates: Option<Arc<crate::commands::Gates>>,
}

thread_local! {
    static RETRY_SCAN_CONTEXT: RefCell<Option<RetryScanContext>> =
        const { RefCell::new(None) };
}

pub(crate) struct RetryScanGuard {
    previous: Option<RetryScanContext>,
}

impl Drop for RetryScanGuard {
    fn drop(&mut self) {
        RETRY_SCAN_CONTEXT.with(|slot| {
            *slot.borrow_mut() = self.previous.take();
        });
    }
}

pub(crate) fn enter_retry_scan(
    cancel: Arc<AtomicBool>,
    gates: Arc<crate::commands::Gates>,
) -> RetryScanGuard {
    let context = RetryScanContext {
        cancel,
        gates: Some(gates),
    };
    let previous = RETRY_SCAN_CONTEXT.with(|slot| slot.borrow_mut().replace(context));
    RetryScanGuard { previous }
}

pub(crate) fn scan_cancelled() -> bool {
    RETRY_SCAN_CONTEXT.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|context| context.cancel.load(Ordering::SeqCst))
    })
}

pub(crate) fn scan_retry_active() -> bool {
    RETRY_SCAN_CONTEXT.with(|slot| slot.borrow().is_some())
}

fn check_scan_cancelled() -> Result<(), VaultError> {
    if scan_cancelled() {
        Err(VaultError::Cancelled)
    } else {
        Ok(())
    }
}

pub(crate) fn acquire_retry_content_gates(
    shas: &[&str],
) -> Result<Option<Vec<crate::commands::ContentGateGuard>>, VaultError> {
    let Some((cancel, gates)) = RETRY_SCAN_CONTEXT.with(|slot| {
        slot.borrow().as_ref().map(|context| {
            (
                Arc::clone(&context.cancel),
                context.gates.as_ref().map(Arc::clone),
            )
        })
    }) else {
        return Ok(Some(Vec::new()));
    };
    let Some(gates) = gates else {
        return Ok(Some(Vec::new()));
    };
    check_scan_cancelled()?;
    let mut wanted: Vec<&str> = shas.to_vec();
    wanted.sort_unstable();
    wanted.dedup();
    let mut guards = Vec::with_capacity(wanted.len());
    for sha in wanted {
        let Some(guard) = gates.acquire_content_until(sha, &cancel) else {
            return Err(VaultError::Cancelled);
        };
        guards.push(guard);
    }
    check_scan_cancelled()?;
    Ok(Some(guards))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultLayout {
    pub root: PathBuf,
    pub inbox: PathBuf,
    pub ligpit: PathBuf,
    pub shelves: Vec<PathBuf>,
}

impl VaultLayout {
    pub fn shelf_dir(&self, shelf: ShelfKind) -> PathBuf {
        paths::shelf_dir(&self.root, shelf)
    }

    pub fn filing_dir(&self, shelf: ShelfKind, year: i32) -> PathBuf {
        paths::filing_dir(&self.root, shelf, year)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IssueKind {
    Unreadable,
    Unavailable,
    Vanished,
    SkippedLink,
    UnsupportedEntry,
    DirectoryUnreadable,
    InvalidMetadataName,
    CorruptMetadata,
    NewerMetadata,
    InvalidMetadata,
    OversizedMetadata,
    CorruptOcr,
    InvalidOcr,
    OversizedOcr,
    AmbiguousMetadata,
    MigrationDeferred,
    MigrationFailed,
    MetadataWriteFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultIssue {
    pub kind: IssueKind,
    pub rel_path: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migration {
    pub old_sha256: String,
    pub new_sha256: String,
    pub rel_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFile {
    pub rel_path: String,
    pub sha256: String,
    pub bytes: u64,
    pub mtime_ms: i64,
    pub ext: String,
    pub shelf: Option<String>,
    pub year: Option<i32>,
    pub metadata: Option<Metadata>,
    pub ocr_state: String,
    pub ocr_engine: Option<String>,
    pub ocr_text: Option<String>,
}

/// A saved record, file or folder that could not be read right now. Only
/// these transient read failures are tried again on their own; permanent
/// reasons for an incomplete scan are not retried forever.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum RetryTarget {
    Metadata(String),
    Ocr(String),
    Qr(String),
    Money(String),
    File(String),
    Directory(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultScan {
    pub root: PathBuf,
    pub files: Vec<ScannedFile>,
    pub placeholders: Vec<ScannedFile>,
    pub reminder_metadata: Vec<Metadata>,
    pub listed_dirs: BTreeMap<String, HashSet<String>>,
    pub issues: Vec<VaultIssue>,
    pub recovery: Vec<VaultIssue>,
    pub migrations: Vec<Migration>,
    pub complete: bool,
    pub migration_complete: bool,
    pub requeued_ocr: usize,
    pub(crate) retry_targets: Vec<RetryTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebuildReport {
    pub files_indexed: usize,
    pub reminders: usize,
    pub requeued_ocr: usize,
    pub complete: bool,
    pub issues: Vec<VaultIssue>,
    pub recovery: Vec<VaultIssue>,
    pub migrations: Vec<Migration>,
    pub(crate) retry_targets: Vec<RetryTarget>,
}

impl RebuildReport {
    pub(crate) fn retry_targets(&self) -> &[RetryTarget] {
        &self.retry_targets
    }
}

#[cfg(debug_assertions)]
#[doc(hidden)]
pub mod testing {
    use std::cell::{Cell, RefCell};
    #[cfg(unix)]
    use std::ffi::OsString;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    thread_local! {
        static HASH_CALLS: Cell<usize> = const { Cell::new(0) };
        static HASH_FAILURES: RefCell<Vec<(PathBuf, io::ErrorKind)>> =
            const { RefCell::new(Vec::new()) };
        static CLOUD_PATHS: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
        static DIR_FAILURES: RefCell<Vec<(PathBuf, io::ErrorKind)>> =
            const { RefCell::new(Vec::new()) };
        static SCAN_CALLS: Cell<usize> = const { Cell::new(0) };
        #[cfg(unix)]
        static NON_UTF8_NAMES: RefCell<Vec<(PathBuf, Vec<u8>)>> =
            const { RefCell::new(Vec::new()) };
        static HASH_MUTATIONS: RefCell<Vec<(PathBuf, Vec<u8>)>> =
            const { RefCell::new(Vec::new()) };
    }

    static RECONCILE_SCANS: AtomicUsize = AtomicUsize::new(0);
    static RETRY_PROBES: AtomicUsize = AtomicUsize::new(0);

    pub fn reset_reconcile_scans() {
        RECONCILE_SCANS.store(0, Ordering::SeqCst);
    }

    pub fn reconcile_scans() -> usize {
        RECONCILE_SCANS.load(Ordering::SeqCst)
    }

    pub(crate) fn record_reconcile_scan() {
        RECONCILE_SCANS.fetch_add(1, Ordering::SeqCst);
    }

    pub fn reset_retry_probes() {
        RETRY_PROBES.store(0, Ordering::SeqCst);
    }

    pub fn retry_probes() -> usize {
        RETRY_PROBES.load(Ordering::SeqCst)
    }

    pub(crate) fn record_retry_probe() {
        RETRY_PROBES.fetch_add(1, Ordering::SeqCst);
    }

    pub struct RecordReadPause {
        started: Mutex<bool>,
        released: Mutex<bool>,
        started_cv: Condvar,
        released_cv: Condvar,
    }

    impl RecordReadPause {
        fn new() -> Self {
            Self {
                started: Mutex::new(false),
                released: Mutex::new(false),
                started_cv: Condvar::new(),
                released_cv: Condvar::new(),
            }
        }

        pub(crate) fn enter(&self) {
            let _ = self.enter_checking(|| false);
        }

        pub(crate) fn enter_checking(&self, mut cancelled: impl FnMut() -> bool) -> bool {
            *self.started.lock().unwrap_or_else(|p| p.into_inner()) = true;
            self.started_cv.notify_all();
            let mut released = self.released.lock().unwrap_or_else(|p| p.into_inner());
            loop {
                if *released {
                    return true;
                }
                if cancelled() {
                    return false;
                }
                let (next, _) = self
                    .released_cv
                    .wait_timeout(released, Duration::from_millis(10))
                    .unwrap_or_else(|p| p.into_inner());
                released = next;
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

    static QR_RECORD_READ_PAUSE: Mutex<Option<(Arc<RecordReadPause>, String)>> = Mutex::new(None);

    /// Test hook: pauses repair_qr_records after it read a saved record and
    /// before it takes the record's changed time and size.
    pub fn pause_next_qr_record_read(sha256: &str) -> Arc<RecordReadPause> {
        let pause = Arc::new(RecordReadPause::new());
        *QR_RECORD_READ_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some((Arc::clone(&pause), sha256.to_string()));
        pause
    }

    pub(crate) fn take_qr_record_read_pause(sha256: &str) -> Option<Arc<RecordReadPause>> {
        let mut slot = QR_RECORD_READ_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if slot.as_ref().is_some_and(|(_, wanted)| wanted == sha256) {
            slot.take().map(|(pause, _)| pause)
        } else {
            None
        }
    }

    pub fn fail_hash_for(path: &Path, kind: io::ErrorKind) {
        HASH_FAILURES.with(|failures| {
            failures.borrow_mut().push((path.to_path_buf(), kind));
        });
    }

    pub fn mark_cloud_placeholder_for(path: &Path) {
        CLOUD_PATHS.with(|paths| paths.borrow_mut().push(path.to_path_buf()));
    }

    pub fn fail_read_dir_for(path: &Path, kind: io::ErrorKind) {
        DIR_FAILURES.with(|failures| {
            failures.borrow_mut().push((path.to_path_buf(), kind));
        });
    }

    #[cfg(unix)]
    pub fn inject_non_utf8_name_for(dir: &Path, bytes: &[u8]) {
        NON_UTF8_NAMES.with(|entries| {
            entries
                .borrow_mut()
                .push((dir.to_path_buf(), bytes.to_vec()));
        });
    }

    pub fn change_file_after_hash_for(path: &Path, bytes: &[u8]) {
        HASH_MUTATIONS.with(|mutations| {
            mutations
                .borrow_mut()
                .push((path.to_path_buf(), bytes.to_vec()));
        });
    }

    pub fn reset_hash_calls() {
        HASH_CALLS.with(|calls| calls.set(0));
    }

    pub fn hash_calls() -> usize {
        HASH_CALLS.with(|calls| calls.get())
    }

    pub fn reset_scan_calls() {
        SCAN_CALLS.with(|calls| calls.set(0));
    }

    pub fn scan_calls() -> usize {
        SCAN_CALLS.with(|calls| calls.get())
    }

    pub(crate) fn record_scan_call() {
        SCAN_CALLS.with(|calls| calls.set(calls.get() + 1));
    }

    pub(crate) fn record_hash_call() {
        HASH_CALLS.with(|calls| calls.set(calls.get() + 1));
    }

    pub fn clear() {
        HASH_FAILURES.with(|failures| failures.borrow_mut().clear());
        CLOUD_PATHS.with(|paths| paths.borrow_mut().clear());
        DIR_FAILURES.with(|failures| failures.borrow_mut().clear());
        #[cfg(unix)]
        NON_UTF8_NAMES.with(|entries| entries.borrow_mut().clear());
        HASH_MUTATIONS.with(|mutations| mutations.borrow_mut().clear());
    }

    pub(crate) fn take_hash_mutation(path: &Path) -> Option<Vec<u8>> {
        HASH_MUTATIONS.with(|mutations| {
            let mut entries = mutations.borrow_mut();
            let position = entries
                .iter()
                .position(|(candidate, _)| candidate == path)?;
            Some(entries.remove(position).1)
        })
    }

    pub(crate) fn take_hash_failure(path: &Path) -> Option<io::ErrorKind> {
        HASH_FAILURES.with(|failures| {
            failures
                .borrow()
                .iter()
                .find(|(candidate, _)| candidate == path)
                .map(|(_, kind)| *kind)
        })
    }

    pub(crate) fn is_marked_cloud_placeholder(path: &Path) -> bool {
        CLOUD_PATHS.with(|paths| paths.borrow().iter().any(|candidate| candidate == path))
    }

    pub(crate) fn take_read_dir_failure(dir: &Path) -> Option<io::ErrorKind> {
        DIR_FAILURES.with(|failures| {
            failures
                .borrow()
                .iter()
                .find(|(candidate, _)| candidate == dir)
                .map(|(_, kind)| *kind)
        })
    }

    #[cfg(unix)]
    pub(crate) fn injected_non_utf8_entries(dir: &Path) -> Vec<OsString> {
        use std::os::unix::ffi::OsStringExt;
        NON_UTF8_NAMES.with(|entries| {
            entries
                .borrow()
                .iter()
                .filter(|(candidate, _)| candidate == dir)
                .map(|(_, bytes)| OsString::from_vec(bytes.clone()))
                .collect()
        })
    }

    pub struct ReconcilePause {
        reached: Mutex<bool>,
        released: Mutex<bool>,
        reached_cv: Condvar,
        released_cv: Condvar,
    }

    impl ReconcilePause {
        fn new() -> Self {
            Self {
                reached: Mutex::new(false),
                released: Mutex::new(false),
                reached_cv: Condvar::new(),
                released_cv: Condvar::new(),
            }
        }

        pub fn wait_reached(&self, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            let mut reached = self.reached.lock().unwrap_or_else(|p| p.into_inner());
            while !*reached {
                let now = Instant::now();
                if now >= deadline {
                    return false;
                }
                let (next, _) = self
                    .reached_cv
                    .wait_timeout(reached, deadline - now)
                    .unwrap_or_else(|p| p.into_inner());
                reached = next;
            }
            true
        }

        pub fn release(&self) {
            *self.released.lock().unwrap_or_else(|p| p.into_inner()) = true;
            self.released_cv.notify_all();
        }

        pub(crate) fn enter(&self, cancel: Option<&std::sync::atomic::AtomicBool>) -> bool {
            self.enter_checking(|| {
                cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))
            })
        }

        pub(crate) fn enter_checking(&self, mut cancelled: impl FnMut() -> bool) -> bool {
            *self.reached.lock().unwrap_or_else(|p| p.into_inner()) = true;
            self.reached_cv.notify_all();
            let mut released = self.released.lock().unwrap_or_else(|p| p.into_inner());
            loop {
                if *released {
                    return true;
                }
                if cancelled() {
                    return false;
                }
                let (next, _) = self
                    .released_cv
                    .wait_timeout(released, Duration::from_millis(10))
                    .unwrap_or_else(|p| p.into_inner());
                released = next;
            }
        }
    }

    static RECONCILE_PAUSE: Mutex<Option<Arc<ReconcilePause>>> = Mutex::new(None);
    static RECONCILE_DURING_SCAN_PAUSE: Mutex<Option<Arc<ReconcilePause>>> = Mutex::new(None);
    static RECONCILE_BEFORE_APPLY_LOCK_PAUSE: Mutex<Option<Arc<ReconcilePause>>> = Mutex::new(None);

    /// Test hook: pauses a reconcile after its scan and before it writes the index.
    pub fn pause_next_reconcile_between_scan_and_write() -> Arc<ReconcilePause> {
        let pause = Arc::new(ReconcilePause::new());
        *RECONCILE_PAUSE.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::clone(&pause));
        pause
    }

    pub(crate) fn take_reconcile_pause() -> Option<Arc<ReconcilePause>> {
        RECONCILE_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }

    /// Test hook: pauses a retry scan after it walked the files and before it
    /// repairs saved records or paths.
    pub fn pause_next_reconcile_during_scan() -> Arc<ReconcilePause> {
        let pause = Arc::new(ReconcilePause::new());
        *RECONCILE_DURING_SCAN_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(Arc::clone(&pause));
        pause
    }

    pub(crate) fn take_reconcile_during_scan_pause() -> Option<Arc<ReconcilePause>> {
        RECONCILE_DURING_SCAN_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }

    /// Test hook: pauses a retry reconcile after its scan and before it takes
    /// the index write lock.
    pub fn pause_next_reconcile_before_apply_lock() -> Arc<ReconcilePause> {
        let pause = Arc::new(ReconcilePause::new());
        *RECONCILE_BEFORE_APPLY_LOCK_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(Arc::clone(&pause));
        pause
    }

    pub(crate) fn take_reconcile_before_apply_lock_pause() -> Option<Arc<ReconcilePause>> {
        RECONCILE_BEFORE_APPLY_LOCK_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }
}

#[cfg(debug_assertions)]
pub(crate) fn pause_reconcile_between_scan_and_write(cancel: Option<&AtomicBool>) -> bool {
    match testing::take_reconcile_pause() {
        Some(pause) => pause.enter(cancel),
        None => true,
    }
}

#[cfg(not(debug_assertions))]
pub(crate) fn pause_reconcile_between_scan_and_write(cancel: Option<&AtomicBool>) -> bool {
    let _ = cancel;
    true
}

#[cfg(debug_assertions)]
fn pause_reconcile_during_scan() -> Result<(), VaultError> {
    if scan_retry_active() {
        if let Some(pause) = testing::take_reconcile_during_scan_pause() {
            if !pause.enter_checking(scan_cancelled) {
                return Err(VaultError::Cancelled);
            }
        }
    }
    check_scan_cancelled()
}

#[cfg(not(debug_assertions))]
fn pause_reconcile_during_scan() -> Result<(), VaultError> {
    Ok(())
}

#[cfg(debug_assertions)]
fn pause_reconcile_before_apply_lock() -> Result<(), VaultError> {
    if scan_retry_active() {
        if let Some(pause) = testing::take_reconcile_before_apply_lock_pause() {
            if !pause.enter_checking(scan_cancelled) {
                return Err(VaultError::Cancelled);
            }
        }
    }
    check_scan_cancelled()
}

#[cfg(not(debug_assertions))]
fn pause_reconcile_before_apply_lock() -> Result<(), VaultError> {
    check_scan_cancelled()
}

#[cfg(debug_assertions)]
fn record_reconcile_scan() {
    testing::record_reconcile_scan();
}

#[cfg(not(debug_assertions))]
fn record_reconcile_scan() {}

#[cfg(debug_assertions)]
fn record_retry_probe() {
    testing::record_retry_probe();
}

#[cfg(not(debug_assertions))]
fn record_retry_probe() {}

#[cfg(not(debug_assertions))]
fn take_hash_failure(_path: &Path) -> Option<io::ErrorKind> {
    None
}

#[cfg(debug_assertions)]
fn take_hash_mutation(path: &Path) -> Option<Vec<u8>> {
    testing::take_hash_mutation(path)
}

#[cfg(not(debug_assertions))]
fn take_hash_mutation(_path: &Path) -> Option<Vec<u8>> {
    None
}

#[cfg(debug_assertions)]
fn take_hash_failure(path: &Path) -> Option<io::ErrorKind> {
    testing::take_hash_failure(path)
}

#[cfg(not(debug_assertions))]
fn is_marked_cloud_placeholder(_path: &Path) -> bool {
    false
}

#[cfg(debug_assertions)]
fn is_marked_cloud_placeholder(path: &Path) -> bool {
    testing::is_marked_cloud_placeholder(path)
}

#[cfg(not(debug_assertions))]
fn take_read_dir_failure(_dir: &Path) -> Option<io::ErrorKind> {
    None
}

#[cfg(debug_assertions)]
fn take_read_dir_failure(dir: &Path) -> Option<io::ErrorKind> {
    testing::take_read_dir_failure(dir)
}

fn kind_of(path: &Path) -> Result<Option<EntryKind>, VaultError> {
    fsops::entry_kind_no_follow(path).map_err(|source| VaultError::Io {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(windows)]
fn kind_and_meta_of(path: &Path) -> Result<Option<(EntryKind, fs::Metadata)>, VaultError> {
    fsops::entry_kind_and_metadata_no_follow(path).map_err(|source| VaultError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn entry_kind_and_meta(
    entry: &SortedEntry,
) -> Result<Option<(EntryKind, fs::Metadata)>, VaultError> {
    let metadata = match entry.metadata() {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(VaultError::Io {
                path: entry.path.clone(),
                source,
            })
        }
    };
    let file_type = match entry.file_type() {
        Ok(file_type) => file_type,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(VaultError::Io {
                path: entry.path.clone(),
                source,
            })
        }
    };
    let base_kind = if file_type.is_symlink() {
        EntryKind::Link
    } else if file_type.is_dir() {
        EntryKind::Dir
    } else if file_type.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };
    #[cfg(not(windows))]
    let kind = base_kind;
    #[cfg(windows)]
    let kind = {
        let mut kind = base_kind;
        if matches!(kind, EntryKind::File | EntryKind::Dir) {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                // Read the tag so redirect reparse points stay links while cloud
                // placeholders keep their underlying file or folder kind.
                match kind_and_meta_of(&entry.path)? {
                    Some((actual, _)) => kind = actual,
                    None => return Ok(None),
                }
            }
        }
        kind
    };
    Ok(Some((kind, metadata)))
}

fn require_dir_if_exists(path: &Path) -> Result<bool, VaultError> {
    match kind_of(path)? {
        None => Ok(false),
        Some(EntryKind::Dir) => Ok(true),
        Some(EntryKind::Link) => Err(VaultError::UnsafePath {
            path: path.to_path_buf(),
            kind: UnsafePathKind::Link,
        }),
        Some(_) => Err(VaultError::UnsafePath {
            path: path.to_path_buf(),
            kind: UnsafePathKind::NotDirectory,
        }),
    }
}

fn ensure_real_dir(path: &Path) -> Result<(), VaultError> {
    match kind_of(path)? {
        Some(EntryKind::Dir) => Ok(()),
        Some(EntryKind::Link) => Err(VaultError::UnsafePath {
            path: path.to_path_buf(),
            kind: UnsafePathKind::Link,
        }),
        Some(_) => Err(VaultError::UnsafePath {
            path: path.to_path_buf(),
            kind: UnsafePathKind::NotDirectory,
        }),
        None => match fs::create_dir(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => match kind_of(path)? {
                Some(EntryKind::Dir) => Ok(()),
                Some(EntryKind::Link) => Err(VaultError::UnsafePath {
                    path: path.to_path_buf(),
                    kind: UnsafePathKind::Link,
                }),
                _ => Err(VaultError::UnsafePath {
                    path: path.to_path_buf(),
                    kind: UnsafePathKind::NotDirectory,
                }),
            },
            Err(source) => Err(VaultError::Io {
                path: path.to_path_buf(),
                source,
            }),
        },
    }
}

fn year_name(name: &str) -> Option<i32> {
    if name.len() == 4 && name.bytes().all(|byte| byte.is_ascii_digit()) {
        name.parse::<i32>().ok()
    } else {
        None
    }
}

/// Whether Ligpit should set the Windows hidden attribute on `.ligpit` now.
/// `handled` means the app settings already mark this Vault on this computer,
/// `already_hidden` means the folder itself carries the bit, and
/// `real_folder` is false for a missing path, file, link or junction.
#[cfg(any(windows, test))]
fn should_hide_ligpit_folder(handled: bool, already_hidden: bool, real_folder: bool) -> bool {
    real_folder && !handled && !already_hidden
}

#[cfg(windows)]
fn same_vault_path(left: &Path, right: &Path) -> bool {
    let trim = |text: &str| text.trim_end_matches(['\\', '/']).to_string();
    trim(&left.to_string_lossy()).eq_ignore_ascii_case(&trim(&right.to_string_lossy()))
}

#[cfg(windows)]
pub(crate) fn ensure_ligpit_folder_hidden(vault: &Path, app_data_dir: &Path) {
    let Ok(settings) = crate::settings::read_settings(app_data_dir) else {
        return;
    };
    let handled = settings
        .hidden_ligpit_folders
        .iter()
        .any(|recorded| same_vault_path(recorded, vault));
    if handled {
        return;
    }
    let ligpit = vault.join(".ligpit");
    let real_folder = matches!(
        fsops::entry_kind_no_follow(&ligpit),
        Ok(Some(EntryKind::Dir))
    );
    if !real_folder {
        return;
    }
    let already_hidden = crate::trash::hidden_attribute_is_set(&ligpit);
    if should_hide_ligpit_folder(handled, already_hidden, real_folder) {
        let _ = crate::trash::hide_directory_preserving_attributes(&ligpit);
    }
    let _ = crate::settings::update_settings(app_data_dir, |current| {
        if !current
            .hidden_ligpit_folders
            .iter()
            .any(|recorded| same_vault_path(recorded, vault))
        {
            current.hidden_ligpit_folders.push(vault.to_path_buf());
        }
    });
}

#[cfg(not(windows))]
pub(crate) fn ensure_ligpit_folder_hidden(_vault: &Path, _app_data_dir: &Path) {}

pub fn create_vault(root: impl AsRef<Path>) -> Result<VaultLayout, VaultError> {
    let root = root.as_ref().to_path_buf();
    match kind_of(&root)? {
        Some(EntryKind::Dir) => {}
        Some(EntryKind::Link) => {
            return Err(VaultError::UnsafePath {
                path: root,
                kind: UnsafePathKind::Link,
            })
        }
        Some(_) => {
            return Err(VaultError::UnsafePath {
                path: root,
                kind: UnsafePathKind::NotDirectory,
            })
        }
        None => {
            fs::create_dir_all(&root).map_err(|source| VaultError::Io {
                path: root.clone(),
                source,
            })?;
            match kind_of(&root)? {
                Some(EntryKind::Dir) => {}
                Some(EntryKind::Link) => {
                    return Err(VaultError::UnsafePath {
                        path: root,
                        kind: UnsafePathKind::Link,
                    })
                }
                _ => {
                    return Err(VaultError::UnsafePath {
                        path: root,
                        kind: UnsafePathKind::NotDirectory,
                    })
                }
            }
        }
    }

    let inbox = root.join("Inbox");
    let ligpit = root.join(".ligpit");
    let metadata_dir = ligpit.join("metadata");
    let ocr_dir = ligpit.join("ocr");
    let shelf_paths: Vec<PathBuf> = paths::shelves()
        .into_iter()
        .map(|shelf| paths::shelf_dir(&root, shelf))
        .collect();

    // Preflight structural folders before creating anything so a linked or
    // file-shaped Vault root, .ligpit, Inbox or shelf leaves it untouched.
    let ligpit_existed = require_dir_if_exists(&ligpit)?;
    for path in [&metadata_dir, &ocr_dir, &inbox]
        .into_iter()
        .chain(shelf_paths.iter())
    {
        let _ = require_dir_if_exists(path)?;
    }

    ensure_real_dir(&ligpit)?;
    #[cfg(windows)]
    if !ligpit_existed {
        let _ = crate::trash::hide_directory_preserving_attributes(&ligpit);
    }
    #[cfg(not(windows))]
    let _ = ligpit_existed;
    ensure_real_dir(&metadata_dir)?;
    ensure_real_dir(&ocr_dir)?;
    ensure_real_dir(&inbox)?;
    for path in &shelf_paths {
        ensure_real_dir(path)?;
    }

    Ok(VaultLayout {
        root,
        inbox,
        ligpit,
        shelves: shelf_paths,
    })
}

const CREATED_YEAR_DIRS_FILE: &str = "created-year-folders.json";
const MAX_CREATED_YEAR_DIRS_BYTES: u64 = 64 * 1024;

#[derive(Debug, Serialize, Deserialize)]
struct CreatedYearDirsFile {
    version: u32,
    dirs: Vec<String>,
}

pub(crate) fn is_year_dir_rel(rel_path: &str) -> bool {
    let parts: Vec<&str> = rel_path.split('/').collect();
    if parts.len() != 2 {
        return false;
    }
    let shelf = parts[0];
    if !paths::shelves()
        .into_iter()
        .any(|candidate| candidate.folder_name() == shelf)
    {
        return false;
    }
    let year = parts[1];
    year.len() == 4 && year.bytes().all(|byte| byte.is_ascii_digit())
}

fn created_year_dirs_path(vault: &Path) -> PathBuf {
    vault.join(".ligpit").join(CREATED_YEAR_DIRS_FILE)
}

fn parse_created_year_dirs_file(path: &Path) -> Option<HashSet<String>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_CREATED_YEAR_DIRS_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let parsed = serde_json::from_slice::<CreatedYearDirsFile>(&bytes).ok()?;
    if parsed.version != 1 {
        return None;
    }
    let mut out = HashSet::new();
    for rel in parsed.dirs {
        if is_year_dir_rel(&rel) {
            out.insert(rel);
        }
    }
    Some(out)
}

/// Moves a damaged created-year record aside before a fresh one replaces it.
/// Returns false when no safe backup name or rename is available.
fn keep_aside_broken_created_year_dirs(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    for attempt in 0..64u32 {
        let nonce: u64 = rand::random();
        let name = if attempt == 0 {
            format!("{file_name}.broken-{nonce:016x}")
        } else {
            format!("{file_name}.broken-{nonce:016x}-{attempt}")
        };
        let target = parent.join(name);
        if fs::symlink_metadata(&target).is_ok() {
            continue;
        }
        match fs::rename(path, &target) {
            Ok(()) => {
                if let Ok(dir) = fs::File::open(parent) {
                    let _ = dir.sync_all();
                }
                return true;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }
    false
}

/// Lists the year folders this Vault knows Ligpit created. The record is
/// untrusted input from a synced folder: links, oversized, damaged or
/// unexpected entries are ignored.
pub fn read_created_year_dirs(vault: &Path) -> HashSet<String> {
    if !matches!(kind_of(vault), Ok(Some(EntryKind::Dir))) {
        return HashSet::new();
    }
    let dir = vault.join(".ligpit");
    if !matches!(kind_of(&dir), Ok(Some(EntryKind::Dir))) {
        return HashSet::new();
    }
    let path = created_year_dirs_path(vault);
    if !matches!(kind_of(&path), Ok(Some(EntryKind::File))) {
        return HashSet::new();
    }
    parse_created_year_dirs_file(&path).unwrap_or_default()
}

/// Saves the created year folder list. Failures are best effort: losing the
/// list only means an empty folder is kept, never that a person's folder is
/// removed.
pub fn write_created_year_dirs(vault: &Path, dirs: &HashSet<String>) -> bool {
    let ligpit = vault.join(".ligpit");
    if !matches!(kind_of(&ligpit), Ok(Some(EntryKind::Dir))) {
        return false;
    }
    let path = created_year_dirs_path(vault);
    match kind_of(&path) {
        Ok(Some(EntryKind::File)) => {
            if parse_created_year_dirs_file(&path).is_none()
                && !keep_aside_broken_created_year_dirs(&path)
            {
                return false;
            }
        }
        Ok(None) => {}
        _ => return false,
    }
    let mut sorted: Vec<String> = dirs
        .iter()
        .filter(|rel| is_year_dir_rel(rel))
        .cloned()
        .collect();
    sorted.sort();
    if sorted.is_empty() {
        return match fs::remove_file(&path) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(_) => false,
        };
    }
    let file = CreatedYearDirsFile {
        version: 1,
        dirs: sorted,
    };
    let mut bytes = match serde_json::to_vec_pretty(&file) {
        Ok(bytes) => bytes,
        Err(_) => return false,
    };
    bytes.push(b'\n');
    metadata::atomic_replace_file(&path, &bytes).is_ok()
}

fn clutter_file_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(".DS_Store") || name.eq_ignore_ascii_case("Thumbs.db")
}

/// Removes a year folder Ligpit created when it holds no files, counting a
/// lone .DS_Store or Thumbs.db as empty and deleting that clutter file.
/// Returns true when the folder is gone or was replaced, so its record can be
/// forgotten. A folder with any other entry is left untouched.
pub fn remove_created_year_dir_if_empty(vault: &Path, rel_path: &str) -> bool {
    if !is_year_dir_rel(rel_path) {
        return false;
    }
    let path = paths::filing_dir_for_rel(vault, rel_path);
    match path.parent().map(fsops::entry_kind_no_follow) {
        Some(Ok(Some(EntryKind::Dir))) => {}
        Some(Ok(None)) => return true,
        _ => return false,
    }
    match fsops::entry_kind_no_follow(&path) {
        Ok(None) => true,
        Ok(Some(EntryKind::Dir)) => {
            let Ok(entries) = fs::read_dir(&path) else {
                return false;
            };
            let mut clutter = Vec::new();
            for entry in entries {
                let Ok(entry) = entry else {
                    return false;
                };
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    return false;
                };
                if !clutter_file_name(name) {
                    return false;
                }
                match fsops::entry_kind_no_follow(&entry.path()) {
                    Ok(Some(EntryKind::File)) => clutter.push(entry.path()),
                    _ => return false,
                }
            }
            for file in clutter {
                match fs::remove_file(&file) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(_) => return false,
                }
            }
            match fs::remove_dir(&path) {
                Ok(()) => true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                Err(_) => false,
            }
        }
        Ok(Some(_)) => true,
        Err(_) => false,
    }
}

/// Cleans empty created year folders and stale records at Vault open.
pub fn prepare_created_year_dirs(vault: &Path) -> HashSet<String> {
    let mut created = read_created_year_dirs(vault);
    let mut changed = false;
    let snapshot: Vec<String> = created.iter().cloned().collect();
    for rel in snapshot {
        if !is_year_dir_rel(&rel) {
            changed |= created.remove(&rel);
            continue;
        }
        if remove_created_year_dir_if_empty(vault, &rel) {
            changed |= created.remove(&rel);
        }
    }
    if changed {
        write_created_year_dirs(vault, &created);
    }
    created
}

pub(crate) fn is_ignored_name(name: &str) -> bool {
    if name.starts_with('.') || name.contains(".ligpit-partial-") {
        return true;
    }
    matches!(
        name.to_lowercase().as_str(),
        "desktop.ini" | "thumbs.db" | "ehthumbs.db" | "icon\r"
    )
}

fn issue_kind_for_io(kind: io::ErrorKind) -> IssueKind {
    match kind {
        io::ErrorKind::NotFound => IssueKind::Vanished,
        io::ErrorKind::PermissionDenied => IssueKind::Unreadable,
        _ => IssueKind::Unavailable,
    }
}

fn fs_error_issue(error: &FsError) -> (IssueKind, String) {
    match error {
        FsError::SourceRead { source, .. } | FsError::Hash { source, .. } => (
            issue_kind_for_io(source.kind()),
            format!("{:?}", source.kind()),
        ),
        FsError::SourceSymlink { .. } => (IssueKind::SkippedLink, "symbolic link".to_string()),
        FsError::SourceNotRegular { .. } => (
            IssueKind::UnsupportedEntry,
            "not a regular file".to_string(),
        ),
        _ => (IssueKind::Unreadable, "could not read file".to_string()),
    }
}

fn mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn path_is_cloud_placeholder(path: &Path) -> bool {
    if is_marked_cloud_placeholder(path) {
        return true;
    }
    fsops::is_cloud_placeholder(path).unwrap_or(false)
}

fn path_is_cloud_placeholder_metadata(path: &Path, meta: &fs::Metadata) -> bool {
    if is_marked_cloud_placeholder(path) {
        return true;
    }
    fsops::is_cloud_placeholder_metadata(path, meta)
}

fn file_stat_without_open(path: &Path) -> (u64, i64) {
    match fs::symlink_metadata(path) {
        Ok(meta) => (meta.len(), mtime_ms(&meta)),
        Err(_) => (0, 0),
    }
}

fn hash_candidate(path: &Path) -> Result<(String, u64, i64), (IssueKind, String)> {
    #[cfg(debug_assertions)]
    testing::record_hash_call();
    if path_is_cloud_placeholder(path) {
        return Err((
            IssueKind::Unavailable,
            "cloud file is not downloaded".to_string(),
        ));
    }
    if let Some(kind) = take_hash_failure(path) {
        return Err((issue_kind_for_io(kind), format!("{kind:?}")));
    }
    let before = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err((IssueKind::Vanished, "file vanished during scan".to_string()))
        }
        Err(error) => {
            return Err((
                issue_kind_for_io(error.kind()),
                format!("{:?}", error.kind()),
            ))
        }
    };
    let sha256 = fsops::sha256_file(path).map_err(|error| fs_error_issue(&error))?;
    if let Some(bytes) = take_hash_mutation(path) {
        let _ = fs::write(path, bytes);
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err((IssueKind::Vanished, "file vanished during scan".to_string()))
        }
        Err(error) => {
            return Err((
                issue_kind_for_io(error.kind()),
                format!("{:?}", error.kind()),
            ))
        }
    };
    if !meta.is_file() {
        return Err((
            IssueKind::UnsupportedEntry,
            "not a regular file".to_string(),
        ));
    }
    if before.len() != meta.len() || mtime_ns(&before) != mtime_ns(&meta) {
        return Err((
            IssueKind::Unavailable,
            "file changed during scan".to_string(),
        ));
    }
    Ok((sha256, meta.len(), mtime_ms(&meta)))
}

#[derive(Clone)]
struct KnownFile {
    sha256: String,
    bytes: u64,
    mtime_ms: i64,
}

fn known_files_from_rows(rows: &[db::FileRow]) -> HashMap<String, KnownFile> {
    rows.iter()
        .map(|row| {
            (
                metadata::normalize_rel_path(&row.vault_rel_path),
                KnownFile {
                    sha256: row.sha256.clone(),
                    bytes: row.bytes.max(0) as u64,
                    mtime_ms: row.mtime_ms,
                },
            )
        })
        .collect()
}

fn previous_sha_by_path(rows: &[db::FileRow]) -> HashMap<String, String> {
    rows.iter()
        .map(|row| {
            (
                metadata::normalize_rel_path(&row.vault_rel_path),
                row.sha256.clone(),
            )
        })
        .collect()
}

struct RecordCache {
    stamps: HashMap<String, db::RecordStamp>,
    metadata: HashMap<String, Metadata>,
    ocr: HashMap<String, (OcrRecord, Option<i32>)>,
    code_marks: HashMap<String, db::OcrCodeMark>,
    qr_records: HashMap<String, db::QrRecordStamp>,
}

impl RecordCache {
    fn metadata_from_row(row: &db::FileRow, stamp: &db::RecordStamp) -> Metadata {
        let rotated_deg = if row.rotated_deg.rem_euclid(360) != 0 {
            Some(row.rotated_deg.rem_euclid(360))
        } else if stamp.metadata_has_rotation {
            Some(0)
        } else {
            None
        };
        Metadata {
            version: metadata::METADATA_VERSION,
            sha256: row.sha256.clone(),
            last_known_rel_path: stamp
                .metadata_rel_path
                .clone()
                .unwrap_or_else(|| row.vault_rel_path.clone()),
            store: row.store_text.clone(),
            item: row.item_text.clone(),
            date: row.date_text.clone(),
            due_date: row.due_date.clone(),
            reminder_note: row.reminder_note.clone(),
            state: row.state.clone().unwrap_or_else(|| "none".to_string()),
            snoozed_until: row.snoozed_until.clone(),
            filed_at_us: row.filed_at_us,
            rotated_deg,
            extra: Default::default(),
        }
    }
}

fn mtime_ns(meta: &fs::Metadata) -> Option<i64> {
    meta.modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_nanos().min(i64::MAX as u128) as i64)
}

fn entry_regular_file_fingerprint(entry: &SortedEntry) -> Option<(i64, i64)> {
    let file_type = entry.file_type().ok()?;
    if file_type.is_symlink() || !file_type.is_file() {
        return None;
    }
    let meta = entry.metadata().ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            && !matches!(
                fsops::entry_kind_no_follow(&entry.path),
                Ok(Some(EntryKind::File))
            )
        {
            return None;
        }
    }
    let mtime = mtime_ns(&meta)?;
    Some((mtime, meta.len() as i64))
}

struct WalkState {
    files: Vec<ScannedFile>,
    listed_dirs: BTreeMap<String, HashSet<String>>,
    issues: Vec<VaultIssue>,
    complete: bool,
    known: Option<HashMap<String, KnownFile>>,
    retry_targets: Vec<RetryTarget>,
}

fn listed_names(entries: &[SortedEntry]) -> HashSet<String> {
    entries
        .iter()
        .filter_map(|entry| entry.name.to_str())
        .map(metadata::normalize_rel_path)
        .collect()
}

fn push_issue(
    issues: &mut Vec<VaultIssue>,
    kind: IssueKind,
    rel_path: Option<String>,
    detail: String,
) {
    issues.push(VaultIssue {
        kind,
        rel_path,
        detail,
    });
}

fn extension_for_path(rel_path: &str) -> String {
    Path::new(rel_path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_lowercase()
}

fn shelf_and_year_for_path(rel_path: &str) -> (Option<String>, Option<i32>) {
    let parts: Vec<&str> = rel_path.split('/').collect();
    if parts.len() >= 2 {
        let first = parts[0];
        let first_key = paths::collision_key(first);
        for shelf in paths::shelves() {
            if first_key == paths::collision_key(shelf.folder_name()) {
                return (Some(shelf.folder_name().to_string()), year_name(parts[1]));
            }
        }
    }
    (None, None)
}

fn push_scanned_regular(
    state: &mut WalkState,
    rel_path: String,
    sha256: String,
    bytes: u64,
    mtime_ms_value: i64,
    shelf: Option<&str>,
    year: Option<i32>,
) {
    let ext = extension_for_path(&rel_path);
    state.files.push(ScannedFile {
        rel_path,
        sha256,
        bytes,
        mtime_ms: mtime_ms_value,
        ext,
        shelf: shelf.map(str::to_string),
        year,
        metadata: None,
        ocr_state: "queued".to_string(),
        ocr_engine: None,
        ocr_text: None,
    });
}

fn scan_regular_file(
    state: &mut WalkState,
    path: &Path,
    rel_path: String,
    shelf: Option<&str>,
    year: Option<i32>,
    meta: &fs::Metadata,
) -> Result<(), VaultError> {
    check_scan_cancelled()?;
    let normalized = metadata::normalize_rel_path(&rel_path);
    if let Some(known) = state
        .known
        .as_ref()
        .and_then(|cache| cache.get(&normalized))
        .cloned()
    {
        if path_is_cloud_placeholder_metadata(path, meta) {
            check_scan_cancelled()?;
            push_scanned_regular(
                state,
                rel_path,
                known.sha256,
                known.bytes,
                known.mtime_ms,
                shelf,
                year,
            );
            return Ok(());
        }
        let bytes = meta.len();
        let mtime = mtime_ms(meta);
        if bytes == known.bytes && mtime == known.mtime_ms {
            check_scan_cancelled()?;
            push_scanned_regular(state, rel_path, known.sha256, bytes, mtime, shelf, year);
            return Ok(());
        }
    }
    match hash_candidate(path) {
        Ok((sha256, bytes, mtime)) => {
            check_scan_cancelled()?;
            let ext = extension_for_path(&rel_path);
            state.files.push(ScannedFile {
                rel_path,
                sha256,
                bytes,
                mtime_ms: mtime,
                ext,
                shelf: shelf.map(str::to_string),
                year,
                metadata: None,
                ocr_state: "queued".to_string(),
                ocr_engine: None,
                ocr_text: None,
            });
        }
        Err((kind, detail)) => {
            check_scan_cancelled()?;
            state.complete = false;
            if matches!(
                kind,
                IssueKind::Unreadable | IssueKind::Unavailable | IssueKind::Vanished
            ) {
                state
                    .retry_targets
                    .push(RetryTarget::File(rel_path.clone()));
            }
            push_issue(&mut state.issues, kind, Some(rel_path), detail);
        }
    }
    Ok(())
}

struct SortedEntry {
    name: OsString,
    path: PathBuf,
    dir_entry: Option<fs::DirEntry>,
}

impl SortedEntry {
    fn file_type(&self) -> io::Result<fs::FileType> {
        match &self.dir_entry {
            Some(entry) => entry.file_type(),
            None => fs::symlink_metadata(&self.path).map(|meta| meta.file_type()),
        }
    }

    fn metadata(&self) -> io::Result<fs::Metadata> {
        match &self.dir_entry {
            Some(entry) => entry.metadata(),
            None => fs::symlink_metadata(&self.path),
        }
    }
}

fn sorted_entries(dir: &Path) -> Result<Vec<SortedEntry>, io::Error> {
    if let Some(kind) = take_read_dir_failure(dir) {
        return Err(io::Error::new(kind, "injected directory failure"));
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        entries.push(SortedEntry {
            name: entry.file_name(),
            path: entry.path(),
            dir_entry: Some(entry),
        });
    }
    #[cfg(all(unix, debug_assertions))]
    for name in testing::injected_non_utf8_entries(dir) {
        let path = dir.join(&name);
        entries.push(SortedEntry {
            name,
            path,
            dir_entry: None,
        });
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

fn walk_tree(
    dir: &Path,
    rel_prefix: &str,
    shelf: Option<&str>,
    year: Option<i32>,
    state: &mut WalkState,
) -> Result<(), VaultError> {
    check_scan_cancelled()?;
    let entries = match sorted_entries(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            check_scan_cancelled()?;
            state.complete = false;
            state
                .retry_targets
                .push(RetryTarget::Directory(rel_prefix.to_string()));
            push_issue(
                &mut state.issues,
                IssueKind::Vanished,
                Some(rel_prefix.to_string()),
                "folder vanished during scan".to_string(),
            );
            return Ok(());
        }
        Err(error) => {
            check_scan_cancelled()?;
            state.complete = false;
            state
                .retry_targets
                .push(RetryTarget::Directory(rel_prefix.to_string()));
            push_issue(
                &mut state.issues,
                IssueKind::DirectoryUnreadable,
                Some(rel_prefix.to_string()),
                format!("{:?}", error.kind()),
            );
            return Ok(());
        }
    };
    check_scan_cancelled()?;
    state.listed_dirs.insert(
        metadata::normalize_rel_path(rel_prefix),
        listed_names(&entries),
    );
    for sorted in entries {
        check_scan_cancelled()?;
        let Some(name) = sorted.name.to_str() else {
            state.complete = false;
            push_issue(
                &mut state.issues,
                IssueKind::UnsupportedEntry,
                Some(format!("{rel_prefix}/{}", sorted.name.to_string_lossy())),
                "name is not valid UTF-8".to_string(),
            );
            continue;
        };
        if is_ignored_name(name) {
            continue;
        }
        let rel_path = format!("{rel_prefix}/{name}");
        if !metadata::is_valid_rel_path(&rel_path) {
            state.complete = false;
            push_issue(
                &mut state.issues,
                IssueKind::UnsupportedEntry,
                Some(rel_path),
                "unsupported name on this system".to_string(),
            );
            continue;
        }
        let kind_with_meta = match entry_kind_and_meta(&sorted) {
            Ok(kind) => kind,
            Err(VaultError::Io { source, .. }) => {
                state.complete = false;
                state
                    .retry_targets
                    .push(RetryTarget::File(rel_path.clone()));
                push_issue(
                    &mut state.issues,
                    issue_kind_for_io(source.kind()),
                    Some(rel_path),
                    format!("{:?}", source.kind()),
                );
                continue;
            }
            Err(_) => {
                state.complete = false;
                push_issue(
                    &mut state.issues,
                    IssueKind::Unavailable,
                    Some(rel_path),
                    "cannot inspect entry".to_string(),
                );
                continue;
            }
        };
        let path = sorted.path;
        match kind_with_meta {
            Some((EntryKind::Dir, _)) => {
                walk_tree(&path, &rel_path, shelf, year, state)?;
            }
            Some((EntryKind::File, meta)) => {
                scan_regular_file(state, &path, rel_path, shelf, year, &meta)?;
            }
            Some((EntryKind::Link, _)) => {
                state.complete = false;
                push_issue(
                    &mut state.issues,
                    IssueKind::SkippedLink,
                    Some(rel_path),
                    "symbolic link or junction not followed".to_string(),
                );
            }
            Some((EntryKind::Other, _)) => {
                state.complete = false;
                push_issue(
                    &mut state.issues,
                    IssueKind::UnsupportedEntry,
                    Some(rel_path),
                    "unsupported entry type".to_string(),
                );
            }
            None => {
                state.complete = false;
                state
                    .retry_targets
                    .push(RetryTarget::File(rel_path.clone()));
                push_issue(
                    &mut state.issues,
                    IssueKind::Vanished,
                    Some(rel_path),
                    "entry vanished during scan".to_string(),
                );
            }
        }
    }
    Ok(())
}

fn walk_shelf(root: &Path, shelf: ShelfKind, state: &mut WalkState) -> Result<(), VaultError> {
    check_scan_cancelled()?;
    let shelf_path = paths::shelf_dir(root, shelf);
    if !require_dir_if_exists(&shelf_path)? {
        return Ok(());
    }
    let shelf_name = shelf.folder_name();
    let entries = match sorted_entries(&shelf_path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            check_scan_cancelled()?;
            state.complete = false;
            state
                .retry_targets
                .push(RetryTarget::Directory(shelf_name.to_string()));
            push_issue(
                &mut state.issues,
                IssueKind::Vanished,
                Some(shelf_name.to_string()),
                "shelf vanished during scan".to_string(),
            );
            return Ok(());
        }
        Err(error) => {
            check_scan_cancelled()?;
            state.complete = false;
            state
                .retry_targets
                .push(RetryTarget::Directory(shelf_name.to_string()));
            push_issue(
                &mut state.issues,
                IssueKind::DirectoryUnreadable,
                Some(shelf_name.to_string()),
                format!("{:?}", error.kind()),
            );
            return Ok(());
        }
    };
    check_scan_cancelled()?;
    state.listed_dirs.insert(
        metadata::normalize_rel_path(shelf_name),
        listed_names(&entries),
    );
    for sorted in entries {
        check_scan_cancelled()?;
        let Some(name) = sorted.name.to_str() else {
            state.complete = false;
            push_issue(
                &mut state.issues,
                IssueKind::UnsupportedEntry,
                Some(format!("{shelf_name}/{}", sorted.name.to_string_lossy())),
                "name is not valid UTF-8".to_string(),
            );
            continue;
        };
        if is_ignored_name(name) {
            continue;
        }
        let rel_path = format!("{shelf_name}/{name}");
        if !metadata::is_valid_rel_path(&rel_path) {
            state.complete = false;
            push_issue(
                &mut state.issues,
                IssueKind::UnsupportedEntry,
                Some(rel_path),
                "unsupported name on this system".to_string(),
            );
            continue;
        }
        let kind_with_meta = match entry_kind_and_meta(&sorted) {
            Ok(kind) => kind,
            Err(VaultError::Io { source, .. }) => {
                state.complete = false;
                state
                    .retry_targets
                    .push(RetryTarget::File(rel_path.clone()));
                push_issue(
                    &mut state.issues,
                    issue_kind_for_io(source.kind()),
                    Some(rel_path),
                    format!("{:?}", source.kind()),
                );
                continue;
            }
            Err(error) => return Err(error),
        };
        let path = sorted.path;
        match kind_with_meta {
            Some((EntryKind::Link, _)) => {
                state.complete = false;
                push_issue(
                    &mut state.issues,
                    IssueKind::SkippedLink,
                    Some(rel_path),
                    "symbolic link or junction not followed".to_string(),
                );
            }
            Some((EntryKind::Dir, _)) => {
                let parsed_year = year_name(name);
                walk_tree(&path, &rel_path, Some(shelf_name), parsed_year, state)?;
            }
            Some((EntryKind::File, meta)) => {
                if year_name(name).is_some() {
                    state.complete = false;
                    push_issue(
                        &mut state.issues,
                        IssueKind::UnsupportedEntry,
                        Some(rel_path),
                        "year folder is not a directory".to_string(),
                    );
                    continue;
                }
                scan_regular_file(state, &path, rel_path, Some(shelf_name), None, &meta)?;
            }
            Some((EntryKind::Other, _)) => {
                state.complete = false;
                push_issue(
                    &mut state.issues,
                    IssueKind::UnsupportedEntry,
                    Some(rel_path),
                    "unsupported shelf entry".to_string(),
                );
            }
            None => {
                state.complete = false;
                state
                    .retry_targets
                    .push(RetryTarget::File(rel_path.clone()));
                push_issue(
                    &mut state.issues,
                    IssueKind::Vanished,
                    Some(rel_path),
                    "unsupported shelf entry".to_string(),
                );
            }
        }
    }
    Ok(())
}

fn metadata_error_issue_kind(error: &MetadataError, for_ocr: bool) -> IssueKind {
    match error {
        MetadataError::Corrupt { .. } => {
            if for_ocr {
                IssueKind::CorruptOcr
            } else {
                IssueKind::CorruptMetadata
            }
        }
        MetadataError::UnsupportedVersion { .. } => IssueKind::NewerMetadata,
        MetadataError::TooLarge { .. } => {
            if for_ocr {
                IssueKind::OversizedOcr
            } else {
                IssueKind::OversizedMetadata
            }
        }
        MetadataError::Link { .. } => IssueKind::SkippedLink,
        _ => {
            if for_ocr {
                IssueKind::InvalidOcr
            } else {
                IssueKind::InvalidMetadata
            }
        }
    }
}

/// A sync service conflict copy keeps the canonical hash at the front of the
/// name, followed by a marker such as " (conflicted copy)" or ".sync-conflict-".
/// It is kept on disk and reported, never read as another version of the record.
fn metadata_conflict_copy_hash(name: &str) -> Option<&str> {
    if let Some((base, _)) = name.split_once(".json.sync-conflict-") {
        if metadata::is_valid_sha256(base) {
            return Some(base);
        }
    }
    let stem = name.strip_suffix(".json")?;
    if stem.len() <= 64 {
        return None;
    }
    let hash = stem.get(..64)?;
    if !metadata::is_valid_sha256(hash) {
        return None;
    }
    let rest = &stem[64..];
    let lower = rest.to_ascii_lowercase();
    let is_conflict_copy = lower.contains("conflict")
        || lower.starts_with(" (")
        || lower.starts_with(" -")
        || lower.starts_with('-')
        || lower.starts_with(".sync-conflict");
    if is_conflict_copy {
        Some(hash)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn load_metadata_records(
    vault: &Path,
    issues: &mut Vec<VaultIssue>,
    recovery: &mut Vec<VaultIssue>,
    complete: &mut bool,
    retry_targets: &mut Vec<RetryTarget>,
    cache: Option<&RecordCache>,
    stamps: &mut HashMap<String, db::RecordStamp>,
    changed: &mut HashSet<String>,
) -> Result<BTreeMap<String, Metadata>, VaultError> {
    check_scan_cancelled()?;
    let mut records = BTreeMap::new();
    if !scan_retry_active() {
        metadata::remove_legacy_code_check_cache(vault);
    }
    let dir = metadata::metadata_dir(vault);
    match kind_of(&dir) {
        Ok(Some(EntryKind::Dir)) => {}
        Ok(Some(EntryKind::Link)) => {
            *complete = false;
            let issue = VaultIssue {
                kind: IssueKind::SkippedLink,
                rel_path: Some(".ligpit/metadata".to_string()),
                detail: "metadata folder is a link; skipped".to_string(),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            return Ok(records);
        }
        Ok(Some(_)) => {
            *complete = false;
            let issue = VaultIssue {
                kind: IssueKind::DirectoryUnreadable,
                rel_path: Some(".ligpit/metadata".to_string()),
                detail: "metadata path is not a folder".to_string(),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            return Ok(records);
        }
        Ok(None) => return Ok(records),
        Err(_) => {
            *complete = false;
            retry_targets.push(RetryTarget::Directory(".ligpit/metadata".to_string()));
            return Ok(records);
        }
    }
    check_scan_cancelled()?;
    let entries = match sorted_entries(&dir) {
        Ok(entries) => entries,
        Err(error) => {
            check_scan_cancelled()?;
            *complete = false;
            retry_targets.push(RetryTarget::Directory(".ligpit/metadata".to_string()));
            let issue = VaultIssue {
                kind: IssueKind::DirectoryUnreadable,
                rel_path: Some(".ligpit/metadata".to_string()),
                detail: format!("{:?}", error.kind()),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            return Ok(records);
        }
    };
    for sorted in entries {
        check_scan_cancelled()?;
        let Some(name) = sorted.name.to_str() else {
            *complete = false;
            let issue = VaultIssue {
                kind: IssueKind::InvalidMetadataName,
                rel_path: Some(format!(
                    ".ligpit/metadata/{}",
                    sorted.name.to_string_lossy()
                )),
                detail: "metadata file name is not valid UTF-8".to_string(),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            continue;
        };
        if is_ignored_name(name) {
            continue;
        }
        if let Some(canonical_hash) = metadata_conflict_copy_hash(name) {
            let issue = VaultIssue {
                kind: IssueKind::AmbiguousMetadata,
                rel_path: Some(format!(".ligpit/metadata/{name}")),
                detail: format!(
                    "conflict copy of metadata record {canonical_hash}; kept and not merged"
                ),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            continue;
        }
        let Some(stem) = name.strip_suffix(".json") else {
            let issue = VaultIssue {
                kind: IssueKind::InvalidMetadataName,
                rel_path: Some(format!(".ligpit/metadata/{name}")),
                detail: "metadata file name is not a content hash".to_string(),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            continue;
        };
        if !metadata::is_valid_sha256(stem) {
            let issue = VaultIssue {
                kind: IssueKind::InvalidMetadataName,
                rel_path: Some(format!(".ligpit/metadata/{name}")),
                detail: "metadata file name is not a content hash".to_string(),
            };
            issues.push(issue.clone());
            recovery.push(issue);
            continue;
        }
        let fingerprint = entry_regular_file_fingerprint(&sorted);
        let cached = cache.and_then(|cache| {
            let stamp = cache.stamps.get(stem)?;
            if !stamp.metadata_valid || stamp.metadata_rel_path.is_none() {
                return None;
            }
            let (mtime, size) = fingerprint?;
            if stamp.metadata_mtime_ns == Some(mtime) && stamp.metadata_size == Some(size) {
                cache.metadata.get(stem).cloned()
            } else {
                None
            }
        });
        if let Some(record) = cached {
            records.insert(stem.to_string(), record);
            continue;
        }
        match metadata::read_metadata(vault, stem) {
            Ok(Some(record)) => {
                if let Some((mtime, size)) = fingerprint {
                    let old = cache.and_then(|cache| cache.stamps.get(stem));
                    let mut stamp = stamps
                        .get(stem)
                        .cloned()
                        .unwrap_or_else(|| db::RecordStamp::empty(stem));
                    stamp.metadata_mtime_ns = Some(mtime);
                    stamp.metadata_size = Some(size);
                    stamp.metadata_valid = true;
                    stamp.metadata_rel_path = Some(record.last_known_rel_path.clone());
                    stamp.metadata_has_rotation = record.rotated_deg.is_some();
                    if old != Some(&stamp) {
                        changed.insert(stem.to_string());
                    }
                    stamps.insert(stem.to_string(), stamp);
                }
                records.insert(record.sha256.clone(), record);
            }
            Ok(None) => {}
            Err(error) => {
                let kind = metadata_error_issue_kind(&error, false);
                let issue = VaultIssue {
                    kind,
                    rel_path: Some(format!(".ligpit/metadata/{name}")),
                    detail: error.to_string(),
                };
                issues.push(issue.clone());
                recovery.push(issue);
                if matches!(error, MetadataError::Io { .. }) {
                    // Keep what the index already knows; leave the old stamp so it is read again.
                    *complete = false;
                    retry_targets.push(RetryTarget::Metadata(stem.to_string()));
                    if let Some(known) = cache.and_then(|cache| cache.metadata.get(stem)) {
                        records.insert(stem.to_string(), known.clone());
                    }
                    continue;
                }
                if let Some((mtime, size)) = fingerprint {
                    let old = cache.and_then(|cache| cache.stamps.get(stem));
                    let mut stamp = stamps
                        .get(stem)
                        .cloned()
                        .unwrap_or_else(|| db::RecordStamp::empty(stem));
                    stamp.metadata_mtime_ns = Some(mtime);
                    stamp.metadata_size = Some(size);
                    stamp.metadata_valid = false;
                    stamp.metadata_rel_path = None;
                    stamp.metadata_has_rotation = false;
                    if old != Some(&stamp) {
                        changed.insert(stem.to_string());
                    }
                    stamps.insert(stem.to_string(), stamp);
                }
            }
        }
    }
    Ok(records)
}

type OcrRecordEntry = (OcrRecord, Option<i32>, Option<u32>);

#[allow(clippy::too_many_arguments)]
fn load_ocr_records(
    vault: &Path,
    issues: &mut Vec<VaultIssue>,
    complete: &mut bool,
    retry_targets: &mut Vec<RetryTarget>,
    cache: Option<&RecordCache>,
    stamps: &mut HashMap<String, db::RecordStamp>,
    changed: &mut HashSet<String>,
    code_marks: &mut Vec<db::OcrCodeMark>,
) -> Result<BTreeMap<String, OcrRecordEntry>, VaultError> {
    check_scan_cancelled()?;
    let mut records = BTreeMap::new();
    let dir = metadata::ocr_dir(vault);
    match kind_of(&dir) {
        Ok(Some(EntryKind::Dir)) => {}
        Ok(Some(EntryKind::Link)) => {
            *complete = false;
            push_issue(
                issues,
                IssueKind::SkippedLink,
                Some(".ligpit/ocr".to_string()),
                "OCR folder is a link; skipped".to_string(),
            );
            return Ok(records);
        }
        Ok(Some(_)) => {
            *complete = false;
            push_issue(
                issues,
                IssueKind::DirectoryUnreadable,
                Some(".ligpit/ocr".to_string()),
                "OCR path is not a folder".to_string(),
            );
            return Ok(records);
        }
        Ok(None) => return Ok(records),
        Err(_) => {
            *complete = false;
            retry_targets.push(RetryTarget::Directory(".ligpit/ocr".to_string()));
            return Ok(records);
        }
    }
    check_scan_cancelled()?;
    let entries = match sorted_entries(&dir) {
        Ok(entries) => entries,
        Err(error) => {
            check_scan_cancelled()?;
            *complete = false;
            retry_targets.push(RetryTarget::Directory(".ligpit/ocr".to_string()));
            push_issue(
                issues,
                IssueKind::DirectoryUnreadable,
                Some(".ligpit/ocr".to_string()),
                format!("{:?}", error.kind()),
            );
            return Ok(records);
        }
    };
    for sorted in entries {
        check_scan_cancelled()?;
        let Some(name) = sorted.name.to_str() else {
            *complete = false;
            push_issue(
                issues,
                IssueKind::InvalidOcr,
                Some(format!(".ligpit/ocr/{}", sorted.name.to_string_lossy())),
                "OCR file name is not valid UTF-8".to_string(),
            );
            continue;
        };
        if is_ignored_name(name) {
            continue;
        }
        let Some(stem) = name.strip_suffix(".txt") else {
            push_issue(
                issues,
                IssueKind::InvalidOcr,
                Some(format!(".ligpit/ocr/{name}")),
                "OCR file name is not a content hash".to_string(),
            );
            continue;
        };
        if !metadata::is_valid_sha256(stem) {
            push_issue(
                issues,
                IssueKind::InvalidOcr,
                Some(format!(".ligpit/ocr/{name}")),
                "OCR file name is not a content hash".to_string(),
            );
            continue;
        }
        let fingerprint = entry_regular_file_fingerprint(&sorted);
        let mut cached_payload: Option<OcrRecordEntry> = None;
        if let Some(cache) = cache {
            if let Some(stamp) = cache.stamps.get(stem) {
                if stamp.ocr_valid {
                    if let (Some((mtime, size)), Some((record, rotation))) =
                        (fingerprint, cache.ocr.get(stem))
                    {
                        if stamp.ocr_mtime_ns == Some(mtime) && stamp.ocr_size == Some(size) {
                            let (code_check, mark_failed) =
                                if crate::qr::mentions_secret_sign(&record.text) {
                                    // A reading with a secret sign always reads its
                                    // header before it is shown, so a checked one
                                    // shows at once and an unchecked one stays hidden.
                                    let mut mark_failed = false;
                                    let code_check =
                                        match metadata::read_ocr_record_mark(vault, stem) {
                                            Ok(metadata::OcrRecordMark::Checked(version)) => {
                                                Some(version)
                                            }
                                            Ok(_) => None,
                                            Err(error) => {
                                                if matches!(error, MetadataError::Io { .. }) {
                                                    *complete = false;
                                                    mark_failed = true;
                                                    retry_targets
                                                        .push(RetryTarget::Ocr(stem.to_string()));
                                                }
                                                if mark_failed {
                                                    None
                                                } else {
                                                    cache
                                                        .code_marks
                                                        .get(stem)
                                                        .filter(|mark| {
                                                            mark.ocr_mtime_ns == mtime
                                                                && mark.ocr_size == size
                                                        })
                                                        .map(|mark| {
                                                            (mark.code_check > 0)
                                                                .then_some(mark.code_check as u32)
                                                        })
                                                        .unwrap_or(None)
                                                }
                                            }
                                        };
                                    (code_check, mark_failed)
                                } else {
                                    (
                                        cache
                                            .code_marks
                                            .get(stem)
                                            .filter(|mark| {
                                                mark.ocr_mtime_ns == mtime && mark.ocr_size == size
                                            })
                                            .map(|mark| {
                                                (mark.code_check > 0)
                                                    .then_some(mark.code_check as u32)
                                            })
                                            .unwrap_or(None),
                                        false,
                                    )
                                };
                            if mark_failed {
                                // Never save a mark we could not read, and make
                                // the next scan read the whole record again so
                                // the hidden words can come back once readable.
                                if let Some(record_stamp) = stamps.get_mut(stem) {
                                    if record_stamp.ocr_valid {
                                        record_stamp.ocr_valid = false;
                                        changed.insert(stem.to_string());
                                    }
                                }
                            } else if crate::qr::mentions_secret_sign(&record.text) {
                                code_marks.push(db::OcrCodeMark {
                                    sha256: stem.to_string(),
                                    ocr_mtime_ns: mtime,
                                    ocr_size: size,
                                    code_check: i64::from(code_check.unwrap_or(0)),
                                });
                            }
                            cached_payload = Some((record.clone(), *rotation, code_check));
                        }
                    }
                }
            }
        }
        if let Some(record) = cached_payload {
            records.insert(stem.to_string(), record);
            continue;
        }
        match metadata::read_ocr_record_full(vault, stem) {
            Ok(Some((record, rotation, code_check))) => {
                if let Some((mtime, size)) = fingerprint {
                    let old = cache.and_then(|cache| cache.stamps.get(stem));
                    let mut stamp = stamps
                        .get(stem)
                        .cloned()
                        .unwrap_or_else(|| db::RecordStamp::empty(stem));
                    stamp.ocr_mtime_ns = Some(mtime);
                    stamp.ocr_size = Some(size);
                    stamp.ocr_valid = true;
                    if old != Some(&stamp) {
                        changed.insert(stem.to_string());
                    }
                    stamps.insert(stem.to_string(), stamp);
                    code_marks.push(db::OcrCodeMark {
                        sha256: stem.to_string(),
                        ocr_mtime_ns: mtime,
                        ocr_size: size,
                        code_check: i64::from(code_check.unwrap_or(0)),
                    });
                }
                records.insert(stem.to_string(), (record, rotation, code_check));
            }
            Ok(None) => {}
            Err(error) => {
                let kind = metadata_error_issue_kind(&error, true);
                push_issue(
                    issues,
                    kind,
                    Some(format!(".ligpit/ocr/{name}")),
                    error.to_string(),
                );
                if matches!(error, MetadataError::Io { .. }) {
                    // Keep the saved words the index already knows; leave the
                    // old stamp so the record is read again.
                    *complete = false;
                    retry_targets.push(RetryTarget::Ocr(stem.to_string()));
                    if let Some(known) = cache.and_then(|cache| cache.ocr.get(stem)) {
                        let code_check = cache
                            .and_then(|cache| cache.code_marks.get(stem))
                            .map(|mark| (mark.code_check > 0).then_some(mark.code_check as u32))
                            .unwrap_or(None);
                        records.insert(stem.to_string(), (known.0.clone(), known.1, code_check));
                    }
                    continue;
                }
                if let Some((mtime, size)) = fingerprint {
                    let old = cache.and_then(|cache| cache.stamps.get(stem));
                    let mut stamp = stamps
                        .get(stem)
                        .cloned()
                        .unwrap_or_else(|| db::RecordStamp::empty(stem));
                    stamp.ocr_mtime_ns = Some(mtime);
                    stamp.ocr_size = Some(size);
                    stamp.ocr_valid = false;
                    if old != Some(&stamp) {
                        changed.insert(stem.to_string());
                    }
                    stamps.insert(stem.to_string(), stamp);
                    code_marks.push(db::OcrCodeMark {
                        sha256: stem.to_string(),
                        ocr_mtime_ns: mtime,
                        ocr_size: size,
                        code_check: i64::from(metadata::OCR_CODE_CHECK_VERSION),
                    });
                }
            }
        }
    }
    Ok(records)
}

const MAX_MOVE_JOURNAL_BYTES: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveJournalRecord {
    version: u32,
    host: String,
    pid: u32,
    sha256: String,
    source: String,
    destination: String,
    expected_identity: Option<String>,
    complete: bool,
}

enum SafeVaultPath {
    File(PathBuf, fs::Metadata),
    Missing,
    Refused,
}

fn safe_vault_path(root: &Path, rel_path: &str) -> SafeVaultPath {
    if !metadata::is_valid_rel_path(rel_path) {
        return SafeVaultPath::Refused;
    }
    let parts: Vec<&str> = rel_path.split('/').collect();
    let mut current = root.to_path_buf();
    for (index, part) in parts.iter().enumerate() {
        current.push(part);
        let last = index + 1 == parts.len();
        match fsops::entry_kind_no_follow(&current) {
            Ok(Some(EntryKind::Dir)) => {
                if last {
                    return SafeVaultPath::Refused;
                }
            }
            Ok(Some(EntryKind::File)) if last => {
                let Ok(meta) = fs::symlink_metadata(&current) else {
                    return SafeVaultPath::Refused;
                };
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return SafeVaultPath::Refused;
                }
                return SafeVaultPath::File(current, meta);
            }
            Ok(Some(EntryKind::Link)) => return SafeVaultPath::Refused,
            Ok(Some(_)) => return SafeVaultPath::Refused,
            Ok(None) => return SafeVaultPath::Missing,
            Err(_) => return SafeVaultPath::Refused,
        }
    }
    SafeVaultPath::Refused
}

fn read_journal_capped(path: &Path, meta: &fs::Metadata) -> Option<Vec<u8>> {
    if meta.len() > MAX_MOVE_JOURNAL_BYTES {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_MOVE_JOURNAL_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_MOVE_JOURNAL_BYTES {
        return None;
    }
    Some(bytes)
}

fn remove_destination_and_journal(destination: &Path, journal_path: &Path) {
    if fs::remove_file(destination).is_ok() {
        if let Some(parent) = destination.parent() {
            let _ = fs::File::open(parent).and_then(|dir| dir.sync_all());
        }
        let _ = fs::remove_file(journal_path);
    }
}

fn destination_is_source_prefix(
    destination: &Path,
    source: &Path,
    destination_len: u64,
    source_len: u64,
) -> bool {
    if destination_len > source_len {
        return false;
    }
    let Ok(mut destination_file) = fs::File::open(destination) else {
        return false;
    };
    let Ok(mut source_file) = fs::File::open(source) else {
        return false;
    };
    let mut destination_buffer = [0u8; 64 * 1024];
    let mut source_buffer = [0u8; 64 * 1024];
    let mut remaining = destination_len;
    while remaining > 0 {
        let wanted = remaining.min(destination_buffer.len() as u64) as usize;
        if destination_file
            .read_exact(&mut destination_buffer[..wanted])
            .is_err()
            || source_file
                .read_exact(&mut source_buffer[..wanted])
                .is_err()
        {
            return false;
        }
        if destination_buffer[..wanted] != source_buffer[..wanted] {
            return false;
        }
        remaining -= wanted as u64;
    }
    true
}

pub(crate) fn recover_move_journals(root: &Path) {
    if !matches!(kind_of(root), Ok(Some(EntryKind::Dir))) {
        return;
    }
    let dir = root.join(".ligpit");
    if !matches!(kind_of(&dir), Ok(Some(EntryKind::Dir))) {
        return;
    }
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !(name.starts_with("move-") && name.ends_with(".json")) {
            continue;
        }
        let journal_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&journal_path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let Some(bytes) = read_journal_capped(&journal_path, &meta) else {
            continue;
        };
        let Ok(journal) = serde_json::from_slice::<MoveJournalRecord>(&bytes) else {
            continue;
        };
        if journal.version != fsops::MOVE_JOURNAL_VERSION {
            continue;
        }
        if journal.host != fsops::current_host_name() || fsops::process_is_alive(journal.pid) {
            continue;
        }
        if !metadata::is_valid_sha256(&journal.sha256)
            || !metadata::is_valid_rel_path(&journal.source)
            || !metadata::is_valid_rel_path(&journal.destination)
            || journal.source == journal.destination
        {
            continue;
        }
        let source = match safe_vault_path(root, &journal.source) {
            SafeVaultPath::File(path, meta) => (path, meta),
            SafeVaultPath::Missing => {
                let _ = fs::remove_file(&journal_path);
                continue;
            }
            SafeVaultPath::Refused => continue,
        };
        let destination = match safe_vault_path(root, &journal.destination) {
            SafeVaultPath::File(path, meta) => (path, meta),
            SafeVaultPath::Missing => {
                let _ = fs::remove_file(&journal_path);
                continue;
            }
            SafeVaultPath::Refused => continue,
        };
        let (source_path, source_meta) = source;
        let (destination_path, destination_meta) = destination;
        let source_identity = fsops::identity_token(&source_path);
        let destination_identity = fsops::identity_token(&destination_path);
        let (Some(source_identity), Some(destination_identity)) =
            (source_identity, destination_identity)
        else {
            continue;
        };
        if source_identity == destination_identity {
            continue;
        }
        if journal.expected_identity.as_deref() != Some(destination_identity.as_str()) {
            continue;
        }
        let Ok(source_sha) = fsops::sha256_file(&source_path) else {
            continue;
        };
        if source_sha != journal.sha256 {
            continue;
        }
        let tidy = if journal.complete {
            matches!(
                fsops::sha256_file(&destination_path),
                Ok(destination_sha) if destination_sha == journal.sha256
            )
        } else {
            destination_is_source_prefix(
                &destination_path,
                &source_path,
                destination_meta.len(),
                source_meta.len(),
            )
        };
        if tidy {
            remove_destination_and_journal(&destination_path, &journal_path);
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct UnfinishedMoveProtection {
    pub paths: Vec<String>,
    pub identities: Vec<String>,
    pub keep_journal_temp: bool,
}

/// Files that a still-present unfinished-move journal names or refers to by
/// file identity, plus whether its own temporary file may still be needed.
pub(crate) fn unfinished_move_protection(root: &Path) -> UnfinishedMoveProtection {
    let mut protection = UnfinishedMoveProtection::default();
    let dir = root.join(".ligpit");
    if !matches!(kind_of(&dir), Ok(Some(EntryKind::Dir))) {
        return protection;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return protection;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !(name.starts_with("move-") && name.ends_with(".json")) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        protection.keep_journal_temp = true;
        let Some(bytes) = read_journal_capped(&path, &meta) else {
            continue;
        };
        let Ok(journal) = serde_json::from_slice::<MoveJournalRecord>(&bytes) else {
            continue;
        };
        if journal.version != fsops::MOVE_JOURNAL_VERSION {
            continue;
        }
        if metadata::is_valid_rel_path(&journal.source) {
            protection.paths.push(journal.source);
        }
        if metadata::is_valid_rel_path(&journal.destination) {
            protection.paths.push(journal.destination);
        }
        if let Some(identity) = journal.expected_identity {
            protection.identities.push(identity);
        }
    }
    protection
}

pub(crate) fn another_file_has_hash(
    root: &Path,
    exclude_rel_path: &str,
    expected_bytes: u64,
    sha256: &str,
) -> bool {
    let exclude = metadata::normalize_rel_path(exclude_rel_path);
    let mut stack: Vec<(PathBuf, String)> = vec![(root.join("Inbox"), "Inbox".to_string())];
    for shelf in paths::shelves() {
        stack.push((
            paths::shelf_dir(root, shelf),
            shelf.folder_name().to_string(),
        ));
    }
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if is_ignored_name(name) {
                continue;
            }
            let rel_path = format!("{prefix}/{name}");
            if !metadata::is_valid_rel_path(&rel_path) {
                continue;
            }
            let path = entry.path();
            match fsops::entry_kind_no_follow(&path) {
                Ok(Some(EntryKind::Dir)) => stack.push((path, rel_path)),
                Ok(Some(EntryKind::File)) => {
                    if metadata::normalize_rel_path(&rel_path) == exclude {
                        continue;
                    }
                    if let Ok(meta) = fs::symlink_metadata(&path) {
                        if meta.len() == expected_bytes
                            && fsops::sha256_file(&path).ok().as_deref() == Some(sha256)
                        {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    false
}

fn qr_record_issue(error: &crate::qr::QrStoreError) -> (IssueKind, String) {
    match error {
        crate::qr::QrStoreError::UnsupportedVersion { .. } => (
            IssueKind::NewerMetadata,
            "newer QR record left as it is".to_string(),
        ),
        crate::qr::QrStoreError::Link { .. } | crate::qr::QrStoreError::NotDirectory { .. } => (
            IssueKind::CorruptMetadata,
            "linked QR record path not used".to_string(),
        ),
        crate::qr::QrStoreError::NotFile { .. } => (
            IssueKind::CorruptMetadata,
            "QR record path is not a file".to_string(),
        ),
        crate::qr::QrStoreError::TooLarge { .. } => (
            IssueKind::CorruptMetadata,
            "QR record is too large".to_string(),
        ),
        crate::qr::QrStoreError::Write { .. } => (
            IssueKind::MetadataWriteFailed,
            "QR record could not be saved".to_string(),
        ),
        _ => (
            IssueKind::CorruptMetadata,
            "QR record left as it is".to_string(),
        ),
    }
}

fn report_money_record_issues(
    vault: &Path,
    issues: &mut Vec<VaultIssue>,
    recovery: &mut Vec<VaultIssue>,
) -> Result<(), VaultError> {
    check_scan_cancelled()?;
    let dir = vault.join(".ligpit").join("money");
    let report =
        |issues: &mut Vec<VaultIssue>, recovery: &mut Vec<VaultIssue>, issue: VaultIssue| {
            issues.push(issue.clone());
            recovery.push(issue);
        };
    match kind_of(&dir) {
        Ok(Some(EntryKind::Dir)) => {}
        Ok(None) => return Ok(()),
        Ok(Some(_)) | Err(_) => {
            report(
                issues,
                recovery,
                VaultIssue {
                    kind: IssueKind::CorruptMetadata,
                    rel_path: Some(".ligpit/money".to_string()),
                    detail: "money records folder is not usable".to_string(),
                },
            );
            return Ok(());
        }
    }
    check_scan_cancelled()?;
    let entries = match sorted_entries(&dir) {
        Ok(entries) => entries,
        Err(_) => {
            check_scan_cancelled()?;
            report(
                issues,
                recovery,
                VaultIssue {
                    kind: IssueKind::CorruptMetadata,
                    rel_path: Some(".ligpit/money".to_string()),
                    detail: "money records folder could not be read".to_string(),
                },
            );
            return Ok(());
        }
    };
    for sorted in entries {
        check_scan_cancelled()?;
        let Some(name) = sorted.name.to_str() else {
            continue;
        };
        if is_ignored_name(name) {
            continue;
        }
        let Some(canonical) = metadata_conflict_copy_hash(name) else {
            continue;
        };
        report(
            issues,
            recovery,
            VaultIssue {
                kind: IssueKind::AmbiguousMetadata,
                rel_path: Some(format!(".ligpit/money/{name}")),
                detail: format!("conflict copy of money record {canonical}; kept and not merged"),
            },
        );
    }
    Ok(())
}

fn report_qr_conflict_copies(
    vault: &Path,
    issues: &mut Vec<VaultIssue>,
    recovery: &mut Vec<VaultIssue>,
) -> Result<(), VaultError> {
    check_scan_cancelled()?;
    let dir = crate::qr::qr_dir(vault);
    if !matches!(kind_of(&dir), Ok(Some(EntryKind::Dir))) {
        return Ok(());
    }
    check_scan_cancelled()?;
    let Ok(entries) = sorted_entries(&dir) else {
        check_scan_cancelled()?;
        return Ok(());
    };
    for sorted in entries {
        check_scan_cancelled()?;
        let Some(name) = sorted.name.to_str() else {
            continue;
        };
        if is_ignored_name(name) {
            continue;
        }
        let Some(canonical) = metadata_conflict_copy_hash(name) else {
            continue;
        };
        let issue = VaultIssue {
            kind: IssueKind::AmbiguousMetadata,
            rel_path: Some(format!(".ligpit/qr/{name}")),
            detail: format!("conflict copy of QR record {canonical}; kept and not merged"),
        };
        issues.push(issue.clone());
        recovery.push(issue);
    }
    Ok(())
}

fn push_qr_record_issue(
    issues: &mut Vec<VaultIssue>,
    recovery: &mut Vec<VaultIssue>,
    file: &ScannedFile,
    error: &crate::qr::QrStoreError,
) {
    let (kind, detail) = qr_record_issue(error);
    let issue = VaultIssue {
        kind,
        rel_path: Some(file.rel_path.clone()),
        detail,
    };
    issues.push(issue.clone());
    recovery.push(issue);
}

fn qr_record_stamp_for(
    file: &ScannedFile,
    record: &crate::qr::QrRecord,
    mtime: i64,
    size: i64,
) -> db::QrRecordStamp {
    db::QrRecordStamp {
        sha256: file.sha256.clone(),
        mtime_ns: mtime,
        size,
        search_text: search::qr_record_search_text(record),
    }
}

/// Repairs a QR picture whose record is missing after a crash between the
/// picture copy and its record. Existing records, newer records and damaged
/// records are never overwritten; the next opening only adds what is missing.
#[allow(clippy::too_many_arguments)]
fn repair_qr_records(
    root: &Path,
    files: &[ScannedFile],
    issues: &mut Vec<VaultIssue>,
    recovery: &mut Vec<VaultIssue>,
    complete: &mut bool,
    retry_targets: &mut Vec<RetryTarget>,
    cache: Option<&RecordCache>,
    updates: &mut Vec<db::QrRecordStamp>,
) -> Result<(), VaultError> {
    for file in files {
        check_scan_cancelled()?;
        if !crate::qr::is_qr_rel_path(&file.rel_path) {
            continue;
        }
        let record_path = crate::qr::record_path(root, &file.sha256);
        let before = metadata::file_fingerprint(&record_path);
        if let (Some(cache), Some((mtime, size))) = (cache, before) {
            if let Some(stamp) = cache.qr_records.get(&file.sha256) {
                if stamp.mtime_ns == mtime && stamp.size == size {
                    continue;
                }
            }
        }
        match crate::qr::read_record(root, &file.sha256) {
            Ok(Some(record)) => {
                #[cfg(debug_assertions)]
                if let Some(pause) = testing::take_qr_record_read_pause(&file.sha256) {
                    if scan_retry_active() {
                        if !pause.enter_checking(scan_cancelled) {
                            return Err(VaultError::Cancelled);
                        }
                    } else {
                        pause.enter();
                    }
                }
                check_scan_cancelled()?;
                let after = metadata::file_fingerprint(&record_path);
                if before.is_some() && before == after {
                    if let Some((mtime, size)) = after {
                        updates.push(qr_record_stamp_for(file, &record, mtime, size));
                    }
                }
            }
            Ok(None) => {
                let retry = scan_retry_active();
                let _gates = if retry {
                    acquire_retry_content_gates(&[file.sha256.as_str()])?
                } else {
                    None
                };
                if retry {
                    check_scan_cancelled()?;
                    let fresh_before = metadata::file_fingerprint(&record_path);
                    match crate::qr::read_record(root, &file.sha256) {
                        Ok(None) => {
                            if !root.join(&file.rel_path).is_file() {
                                continue;
                            }
                        }
                        Ok(Some(record)) => {
                            let after = metadata::file_fingerprint(&record_path);
                            if fresh_before.is_some() && fresh_before == after {
                                if let Some((mtime, size)) = after {
                                    updates.push(qr_record_stamp_for(file, &record, mtime, size));
                                }
                            }
                            continue;
                        }
                        Err(error) => {
                            if matches!(error, crate::qr::QrStoreError::Io { .. }) {
                                *complete = false;
                                retry_targets.push(RetryTarget::Qr(file.sha256.clone()));
                            }
                            push_qr_record_issue(issues, recovery, file, &error);
                            continue;
                        }
                    }
                }
                check_scan_cancelled()?;
                let record = crate::qr::record_for_qr_picture(root, &file.rel_path, &file.sha256);
                match crate::qr::write_record(root, &record) {
                    Ok(()) => {
                        if let Some((mtime, size)) = metadata::file_fingerprint(&record_path) {
                            updates.push(qr_record_stamp_for(file, &record, mtime, size));
                        }
                    }
                    Err(error) => {
                        push_qr_record_issue(issues, recovery, file, &error);
                    }
                }
            }
            Err(error) => {
                if matches!(error, crate::qr::QrStoreError::Io { .. }) {
                    *complete = false;
                    retry_targets.push(RetryTarget::Qr(file.sha256.clone()));
                }
                push_qr_record_issue(issues, recovery, file, &error);
            }
        }
    }
    Ok(())
}

fn validate_scan_structure(root: &Path) -> Result<(), VaultError> {
    let root_exists = require_dir_if_exists(root)?;
    if !root_exists {
        return Err(VaultError::Io {
            path: root.to_path_buf(),
            source: io::Error::new(io::ErrorKind::NotFound, "vault folder does not exist"),
        });
    }
    let _ = require_dir_if_exists(&root.join(".ligpit"))?;
    let _ = require_dir_if_exists(&root.join("Inbox"))?;
    let _ = require_dir_if_exists(&root.join(crate::qr::QR_CODES_FOLDER))?;
    for shelf in paths::shelves() {
        let _ = require_dir_if_exists(&paths::shelf_dir(root, shelf))?;
    }
    Ok(())
}

fn path_may_exist(root: &Path, rel_path: &str) -> bool {
    match fs::symlink_metadata(root.join(rel_path)) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(_) => true,
    }
}

fn listed_path_proved_gone(
    listed_dirs: &BTreeMap<String, HashSet<String>>,
    rel_path: &str,
) -> bool {
    let normalized = metadata::normalize_rel_path(rel_path);
    let components: Vec<&str> = normalized.split('/').collect();
    for depth in (0..components.len()).rev() {
        let ancestor = components[..depth].join("/");
        let next = components[depth];
        if let Some(names) = listed_dirs.get(&ancestor) {
            return !names.contains(next);
        }
    }
    false
}

fn migration_deferred(
    issues: &mut Vec<VaultIssue>,
    recovery: &mut Vec<VaultIssue>,
    rel_path: &str,
    reason: &str,
) {
    let issue = VaultIssue {
        kind: IssueKind::MigrationDeferred,
        rel_path: Some(rel_path.to_string()),
        detail: format!("metadata migration held: {reason}"),
    };
    issues.push(issue.clone());
    recovery.push(issue);
}

enum RetryMigrationOutcome {
    Migrated(Box<Metadata>),
    Skipped,
    OldRecordMissing,
}

fn push_migration_failed(
    issues: &mut Vec<VaultIssue>,
    recovery: &mut Vec<VaultIssue>,
    rel_path: &str,
    detail: String,
) {
    let issue = VaultIssue {
        kind: IssueKind::MigrationFailed,
        rel_path: Some(rel_path.to_string()),
        detail,
    };
    issues.push(issue.clone());
    recovery.push(issue);
}

fn same_metadata_ignoring_extra(left: &Metadata, right: &Metadata) -> bool {
    let mut left = left.clone();
    let mut right = right.clone();
    left.extra.clear();
    right.extra.clear();
    left == right
}

#[allow(clippy::too_many_arguments)]
fn retry_migrate_metadata(
    root: &Path,
    old: &Metadata,
    file: &ScannedFile,
    scanned_new: Option<Metadata>,
    issues: &mut Vec<VaultIssue>,
    recovery: &mut Vec<VaultIssue>,
    scan_complete: &mut bool,
    retry_targets: &mut Vec<RetryTarget>,
) -> Result<RetryMigrationOutcome, VaultError> {
    let _gates = acquire_retry_content_gates(&[old.sha256.as_str(), file.sha256.as_str()])?;
    let result = {
        let _rotation = metadata::lock_rotation_gate();
        check_scan_cancelled()?;
        let fresh_old = match metadata::read_metadata(root, &old.sha256) {
            Ok(Some(fresh)) => fresh,
            Ok(None) => return Ok(RetryMigrationOutcome::OldRecordMissing),
            Err(error) => {
                check_scan_cancelled()?;
                if matches!(error, MetadataError::Io { .. }) {
                    *scan_complete = false;
                    retry_targets.push(RetryTarget::Metadata(old.sha256.clone()));
                }
                push_migration_failed(issues, recovery, &file.rel_path, error.to_string());
                return Ok(RetryMigrationOutcome::Skipped);
            }
        };
        if !same_metadata_ignoring_extra(&fresh_old, old) {
            return Ok(RetryMigrationOutcome::Skipped);
        }
        match metadata::read_metadata(root, &file.sha256) {
            Ok(Some(fresh_new)) => {
                let unchanged = scanned_new
                    .as_ref()
                    .is_some_and(|scanned| same_metadata_ignoring_extra(&fresh_new, scanned));
                if fresh_new.has_filed_details() || !unchanged {
                    return Ok(RetryMigrationOutcome::Skipped);
                }
            }
            Ok(None) => {
                if scanned_new.is_some() {
                    return Ok(RetryMigrationOutcome::Skipped);
                }
            }
            Err(error) => {
                check_scan_cancelled()?;
                if matches!(error, MetadataError::Io { .. }) {
                    *scan_complete = false;
                    retry_targets.push(RetryTarget::Metadata(file.sha256.clone()));
                }
                push_migration_failed(issues, recovery, &file.rel_path, error.to_string());
                return Ok(RetryMigrationOutcome::Skipped);
            }
        }
        check_scan_cancelled()?;
        metadata::migrate_metadata(root, &old.sha256, &file.sha256, &file.rel_path)
    };
    match result {
        Ok(migrated) => {
            check_scan_cancelled()?;
            let _ = crate::money::carry_over(root, &old.sha256, &file.sha256, &file.rel_path);
            check_scan_cancelled()?;
            Ok(RetryMigrationOutcome::Migrated(Box::new(migrated)))
        }
        Err(error) => {
            check_scan_cancelled()?;
            if matches!(error, MetadataError::Io { .. }) {
                *scan_complete = false;
                retry_targets.push(RetryTarget::Metadata(file.sha256.clone()));
            }
            push_migration_failed(issues, recovery, &file.rel_path, error.to_string());
            Ok(RetryMigrationOutcome::Skipped)
        }
    }
}

pub fn scan_vault(root: impl AsRef<Path>) -> Result<VaultScan, VaultError> {
    Ok(scan_vault_inner(root, None, None, None)?.0)
}

type ScanResult = (
    VaultScan,
    Vec<db::RecordStamp>,
    Vec<db::OcrCodeMark>,
    Vec<db::QrRecordStamp>,
);

fn scan_vault_inner(
    root: impl AsRef<Path>,
    known: Option<HashMap<String, KnownFile>>,
    cache: Option<&RecordCache>,
    predecessor_by_path: Option<&HashMap<String, String>>,
) -> Result<ScanResult, VaultError> {
    #[cfg(debug_assertions)]
    testing::record_scan_call();
    let _read_budget = metadata::start_record_read_budget(metadata::SCAN_RECORD_READ_BUDGET);
    let root = root.as_ref().to_path_buf();
    if !scan_retry_active() {
        crate::money::clear_choice_cache(&root);
    }
    check_scan_cancelled()?;
    validate_scan_structure(&root)?;
    check_scan_cancelled()?;
    if !scan_retry_active() {
        metadata::apply_pending_restores(&root);
    }

    let mut issues = Vec::new();
    let mut recovery = Vec::new();
    let mut initial_complete = true;

    let mut migration_possible_old_hash = false;
    for shelf in paths::shelves() {
        check_scan_cancelled()?;
        if !require_dir_if_exists(&paths::shelf_dir(&root, shelf))? {
            migration_possible_old_hash = true;
        }
    }
    if !require_dir_if_exists(&root.join("Inbox"))? {
        migration_possible_old_hash = true;
    }
    check_scan_cancelled()?;
    let root_entries = match sorted_entries(&root) {
        Ok(entries) => entries,
        Err(source) => {
            check_scan_cancelled()?;
            return Err(VaultError::Io {
                path: root.clone(),
                source,
            });
        }
    };
    check_scan_cancelled()?;
    let mut listed_dirs: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    listed_dirs.insert(String::new(), listed_names(&root_entries));
    for sorted in root_entries {
        let Some(name) = sorted.name.to_str() else {
            initial_complete = false;
            push_issue(
                &mut issues,
                IssueKind::UnsupportedEntry,
                None,
                "root entry name is not valid UTF-8".to_string(),
            );
            continue;
        };
        if is_ignored_name(name) {
            continue;
        }
    }

    let mut stamps: HashMap<String, db::RecordStamp> =
        cache.map(|cache| cache.stamps.clone()).unwrap_or_default();
    let mut changed_stamps: HashSet<String> = HashSet::new();
    let mut retry_targets: Vec<RetryTarget> = Vec::new();
    let mut metadata_records = load_metadata_records(
        &root,
        &mut issues,
        &mut recovery,
        &mut initial_complete,
        &mut retry_targets,
        cache,
        &mut stamps,
        &mut changed_stamps,
    )?;
    let mut code_marks: Vec<db::OcrCodeMark> = Vec::new();
    let ocr_records = load_ocr_records(
        &root,
        &mut issues,
        &mut initial_complete,
        &mut retry_targets,
        cache,
        &mut stamps,
        &mut changed_stamps,
        &mut code_marks,
    )?;

    check_scan_cancelled()?;
    let mut walk = WalkState {
        files: Vec::new(),
        listed_dirs,
        issues: Vec::new(),
        complete: initial_complete,
        known,
        retry_targets: Vec::new(),
    };
    let inbox = root.join("Inbox");
    if matches!(kind_of(&inbox)?, Some(EntryKind::Dir)) {
        walk_tree(&inbox, "Inbox", None, None, &mut walk)?;
    }
    for shelf in paths::shelves() {
        check_scan_cancelled()?;
        walk_shelf(&root, shelf, &mut walk)?;
    }
    let qr_root = root.join(crate::qr::QR_CODES_FOLDER);
    if matches!(kind_of(&qr_root)?, Some(EntryKind::Dir)) {
        walk_tree(&qr_root, crate::qr::QR_CODES_FOLDER, None, None, &mut walk)?;
    }
    let known_files = walk.known.take();
    issues.extend(walk.issues);
    let listed_dirs = walk.listed_dirs;
    retry_targets.extend(walk.retry_targets);
    let mut files = walk.files;
    let mut scan_complete = walk.complete;
    files.sort_by(|left, right| left.rel_path.cmp(&right.rel_path));
    pause_reconcile_during_scan()?;
    let mut qr_updates: Vec<db::QrRecordStamp> = Vec::new();
    repair_qr_records(
        &root,
        &files,
        &mut issues,
        &mut recovery,
        &mut scan_complete,
        &mut retry_targets,
        cache,
        &mut qr_updates,
    )?;
    report_money_record_issues(&root, &mut issues, &mut recovery)?;
    report_qr_conflict_copies(&root, &mut issues, &mut recovery)?;
    let migration_complete = scan_complete && !migration_possible_old_hash;
    let present_hashes: HashSet<&str> = files.iter().map(|file| file.sha256.as_str()).collect();

    let mut migrations = Vec::new();
    let mut processed_paths: HashSet<(String, String)> = HashSet::new();
    let mut metadata_shas_by_path: Option<HashMap<String, Vec<String>>> = None;
    for file in &files {
        check_scan_cancelled()?;
        if metadata_records
            .get(&file.sha256)
            .is_some_and(Metadata::has_filed_details)
        {
            continue;
        }
        let normalized_path = metadata::normalize_rel_path(&file.rel_path);
        let key = (file.sha256.clone(), normalized_path.clone());
        if !processed_paths.insert(key) {
            continue;
        }
        if metadata_shas_by_path.is_none() {
            let mut map: HashMap<String, Vec<String>> = HashMap::new();
            for record in metadata_records.values() {
                map.entry(metadata::normalize_rel_path(&record.last_known_rel_path))
                    .or_default()
                    .push(record.sha256.clone());
            }
            metadata_shas_by_path = Some(map);
        }
        let candidates: Vec<&Metadata> = metadata_shas_by_path
            .as_ref()
            .and_then(|map| map.get(&normalized_path))
            .map(|shas| {
                shas.iter()
                    .filter(|sha| sha.as_str() != file.sha256.as_str())
                    .filter_map(|sha| metadata_records.get(sha))
                    .collect()
            })
            .unwrap_or_default();
        let old_candidate = if candidates.len() == 1 {
            Some(candidates[0].clone())
        } else if candidates.len() > 1 {
            let previous_sha = predecessor_by_path
                .and_then(|predecessors| predecessors.get(&normalized_path))
                .map(String::as_str);
            let matching: Vec<&Metadata> = candidates
                .iter()
                .copied()
                .filter(|record| Some(record.sha256.as_str()) == previous_sha)
                .collect();
            if matching.len() == 1 {
                Some(matching[0].clone())
            } else {
                let issue = VaultIssue {
                    kind: IssueKind::AmbiguousMetadata,
                    rel_path: Some(file.rel_path.clone()),
                    detail: "multiple metadata records match this path".to_string(),
                };
                issues.push(issue.clone());
                recovery.push(issue);
                None
            }
        } else {
            None
        };
        if let Some(old) = old_candidate {
            let old_hash_held_elsewhere = present_hashes.contains(old.sha256.as_str())
                || known_files.as_ref().is_some_and(|known| {
                    known.iter().any(|(path, known)| {
                        known.sha256 == old.sha256
                            && metadata::normalize_rel_path(path) != normalized_path
                            && !listed_path_proved_gone(&listed_dirs, path)
                    })
                });
            if old_hash_held_elsewhere {
                migration_deferred(
                    &mut issues,
                    &mut recovery,
                    &file.rel_path,
                    "the earlier file is still in the Vault",
                );
            } else if !migration_complete {
                let reason = if !scan_complete {
                    "the scan is incomplete"
                } else {
                    "some Vault folders were not scanned"
                };
                migration_deferred(&mut issues, &mut recovery, &file.rel_path, reason);
            } else {
                let outcome = if scan_retry_active() {
                    let scanned_new = metadata_records.get(&file.sha256).cloned();
                    retry_migrate_metadata(
                        &root,
                        &old,
                        file,
                        scanned_new,
                        &mut issues,
                        &mut recovery,
                        &mut scan_complete,
                        &mut retry_targets,
                    )?
                } else {
                    match metadata::migrate_metadata(
                        &root,
                        &old.sha256,
                        &file.sha256,
                        &file.rel_path,
                    ) {
                        Ok(migrated) => {
                            let _ = crate::money::carry_over(
                                &root,
                                &old.sha256,
                                &file.sha256,
                                &file.rel_path,
                            );
                            RetryMigrationOutcome::Migrated(Box::new(migrated))
                        }
                        Err(error) => {
                            push_migration_failed(
                                &mut issues,
                                &mut recovery,
                                &file.rel_path,
                                error.to_string(),
                            );
                            RetryMigrationOutcome::Skipped
                        }
                    }
                };
                match outcome {
                    RetryMigrationOutcome::Migrated(migrated) => {
                        metadata_records.remove(&old.sha256);
                        metadata_records.insert(file.sha256.clone(), *migrated);
                        if let Some(map) = metadata_shas_by_path.as_mut() {
                            if let Some(shas) = map.get_mut(&normalized_path) {
                                shas.retain(|sha| sha != &old.sha256);
                                if !shas.iter().any(|sha| sha == &file.sha256) {
                                    shas.push(file.sha256.clone());
                                }
                            }
                        }
                        migrations.push(Migration {
                            old_sha256: old.sha256,
                            new_sha256: file.sha256.clone(),
                            rel_path: file.rel_path.clone(),
                        });
                    }
                    RetryMigrationOutcome::OldRecordMissing => {
                        metadata_records.remove(&old.sha256);
                        if let Some(map) = metadata_shas_by_path.as_mut() {
                            if let Some(shas) = map.get_mut(&normalized_path) {
                                shas.retain(|sha| sha != &old.sha256);
                            }
                        }
                    }
                    RetryMigrationOutcome::Skipped => {}
                }
            }
        }
    }

    if scan_complete && migration_complete {
        let papers: Vec<(&str, &str)> = files
            .iter()
            .map(|file| (file.sha256.as_str(), file.rel_path.as_str()))
            .collect();
        // Damaged or unreadable metadata stays conservative: the slow path
        // re-reads every record to prove no other owner blocks a path.
        let known = if issues.is_empty() {
            Some(&metadata_records)
        } else {
            None
        };
        match crate::money::recover_left_behind_with_known(&root, &papers, known) {
            Ok(recovered) => {
                if recovered.unread > 0 {
                    scan_complete = false;
                    retry_targets.extend(
                        recovered
                            .unread_shas()
                            .iter()
                            .map(|sha| RetryTarget::Money(sha.clone())),
                    );
                }
            }
            Err(crate::money::MoneyError::Cancelled) => return Err(VaultError::Cancelled),
            Err(_) => scan_complete = false,
        }
    }

    let mut paths_by_sha: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for file in &files {
        check_scan_cancelled()?;
        paths_by_sha
            .entry(file.sha256.as_str())
            .or_default()
            .push(file.rel_path.as_str());
    }
    for (sha256, paths) in &paths_by_sha {
        check_scan_cancelled()?;
        let Some(record) = metadata_records.get(*sha256) else {
            continue;
        };
        let recorded_path_still_present = paths
            .iter()
            .any(|path| metadata::same_rel_path(path, &record.last_known_rel_path));
        if recorded_path_still_present {
            continue;
        }
        let Some(new_path) = paths.first() else {
            continue;
        };
        let scanned_path = record.last_known_rel_path.clone();
        if scan_retry_active() {
            let _gates = acquire_retry_content_gates(&[*sha256])?;
            let _rotation = metadata::lock_rotation_gate();
            check_scan_cancelled()?;
            let updated = match metadata::read_metadata(&root, sha256) {
                Ok(Some(mut updated)) => {
                    if updated.last_known_rel_path != scanned_path
                        || !root.join(*new_path).is_file()
                    {
                        continue;
                    }
                    updated.last_known_rel_path = (*new_path).to_string();
                    updated
                }
                Ok(None) => {
                    metadata_records.remove(*sha256);
                    continue;
                }
                Err(error) => {
                    check_scan_cancelled()?;
                    if matches!(error, MetadataError::Io { .. }) {
                        scan_complete = false;
                        retry_targets.push(RetryTarget::Metadata((*sha256).to_string()));
                    }
                    push_issue(
                        &mut issues,
                        IssueKind::MetadataWriteFailed,
                        Some((*new_path).to_string()),
                        error.to_string(),
                    );
                    continue;
                }
            };
            check_scan_cancelled()?;
            match metadata::write_metadata(&root, &updated) {
                Ok(()) => {
                    metadata_records.insert((*sha256).to_string(), updated);
                }
                Err(error) => {
                    check_scan_cancelled()?;
                    if matches!(error, MetadataError::Io { .. }) {
                        scan_complete = false;
                        retry_targets.push(RetryTarget::Metadata((*sha256).to_string()));
                    }
                    push_issue(
                        &mut issues,
                        IssueKind::MetadataWriteFailed,
                        Some((*new_path).to_string()),
                        error.to_string(),
                    );
                }
            }
            continue;
        }
        let mut updated = match metadata::read_metadata(&root, sha256) {
            Ok(Some(record)) => record,
            Ok(None) => {
                metadata_records.remove(*sha256);
                continue;
            }
            Err(error) => {
                if matches!(error, MetadataError::Io { .. }) {
                    scan_complete = false;
                    retry_targets.push(RetryTarget::Metadata((*sha256).to_string()));
                }
                push_issue(
                    &mut issues,
                    IssueKind::MetadataWriteFailed,
                    Some((*new_path).to_string()),
                    error.to_string(),
                );
                continue;
            }
        };
        updated.last_known_rel_path = (*new_path).to_string();
        match metadata::write_metadata(&root, &updated) {
            Ok(()) => {
                metadata_records.insert((*sha256).to_string(), updated);
            }
            Err(error) => {
                if matches!(error, MetadataError::Io { .. }) {
                    scan_complete = false;
                    retry_targets.push(RetryTarget::Metadata((*sha256).to_string()));
                }
                push_issue(
                    &mut issues,
                    IssueKind::MetadataWriteFailed,
                    Some((*new_path).to_string()),
                    error.to_string(),
                );
            }
        }
    }
    drop(paths_by_sha);

    let mut requeued_ocr = 0usize;
    let mut readable_hashes = HashSet::new();
    let mut readable_paths = HashSet::new();
    for file in &files {
        readable_hashes.insert(file.sha256.clone());
        readable_paths.insert(metadata::normalize_rel_path(&file.rel_path));
    }
    let hashes_with_records: HashSet<String> = metadata_records.keys().cloned().collect();
    let orphan_paths: HashSet<String> = metadata_records
        .values()
        .filter(|record| !readable_hashes.contains(&record.sha256))
        .map(|record| metadata::normalize_rel_path(&record.last_known_rel_path))
        .collect();
    let mut hashes_by_path: HashMap<String, HashSet<&str>> = HashMap::new();
    if !orphan_paths.is_empty() {
        for file in &files {
            let normalized = metadata::normalize_rel_path(&file.rel_path);
            if orphan_paths.contains(&normalized) {
                hashes_by_path
                    .entry(normalized)
                    .or_default()
                    .insert(file.sha256.as_str());
            }
        }
    }
    let mut reminder_metadata: Vec<Metadata> = metadata_records
        .into_values()
        .filter(|record| {
            let content_found = readable_hashes.contains(&record.sha256);
            let normalized_path = metadata::normalize_rel_path(&record.last_known_rel_path);
            let path_gone = listed_path_proved_gone(&listed_dirs, &record.last_known_rel_path);
            let path_holds_other_paper_with_record = !orphan_paths.is_empty()
                && hashes_by_path.get(&normalized_path).is_some_and(|hashes| {
                    hashes
                        .iter()
                        .any(|hash| *hash != record.sha256 && hashes_with_records.contains(*hash))
                });
            !((!content_found && path_gone && migration_complete)
                || (!content_found && path_holds_other_paper_with_record))
        })
        .collect();
    let metadata_index: HashMap<&str, usize> = reminder_metadata
        .iter()
        .enumerate()
        .map(|(index, record)| (record.sha256.as_str(), index))
        .collect();
    for file in &mut files {
        check_scan_cancelled()?;
        file.metadata = metadata_index
            .get(file.sha256.as_str())
            .map(|index| reminder_metadata[*index].clone());
        if !crate::intake::is_accepted_extension(&file.ext) {
            file.ocr_state = "unsupported".to_string();
            file.ocr_engine = None;
            file.ocr_text = None;
            continue;
        }
        match ocr_records.get(&file.sha256) {
            Some((record, rotation, code_check)) => {
                let current_rotation = file
                    .metadata
                    .as_ref()
                    .and_then(|metadata| metadata.rotated_deg)
                    .unwrap_or(0);
                let turned = rotation.unwrap_or(0) != current_rotation;
                let checked = metadata::code_check_is_current(*code_check);
                let withhold = !checked
                    && !record.text.is_empty()
                    && crate::qr::mentions_secret_sign(&record.text);
                file.ocr_state = if turned || withhold {
                    "queued".to_string()
                } else {
                    record.state.clone()
                };
                if withhold {
                    file.ocr_engine = None;
                    file.ocr_text = None;
                } else {
                    file.ocr_engine = record.engine.clone();
                    file.ocr_text = if record.text.is_empty() {
                        None
                    } else {
                        Some(record.text.clone())
                    };
                }
                if file.ocr_state == "queued" {
                    requeued_ocr += 1;
                }
            }
            None => {
                file.ocr_state = "queued".to_string();
                file.ocr_engine = None;
                file.ocr_text = None;
                requeued_ocr += 1;
            }
        }
    }
    drop(metadata_index);
    reminder_metadata.sort_by(|left, right| left.sha256.cmp(&right.sha256));

    let mut eligible_by_path: BTreeMap<String, Vec<Metadata>> = BTreeMap::new();
    for record in &reminder_metadata {
        if readable_hashes.contains(&record.sha256)
            || listed_path_proved_gone(&listed_dirs, &record.last_known_rel_path)
        {
            continue;
        }
        eligible_by_path
            .entry(metadata::normalize_rel_path(&record.last_known_rel_path))
            .or_default()
            .push(record.clone());
    }
    let mut placeholders = Vec::new();
    for (normalized_path, records) in eligible_by_path {
        check_scan_cancelled()?;
        if readable_paths.contains(&normalized_path) || records.len() != 1 {
            continue;
        }
        let Some(record) = records.into_iter().next() else {
            continue;
        };
        let rel_path = record.last_known_rel_path.clone();
        let (shelf, year) = shelf_and_year_for_path(&rel_path);
        let ext = extension_for_path(&rel_path);
        let (bytes, mtime) = file_stat_without_open(&root.join(&rel_path));
        let (ocr_state, ocr_engine, ocr_text) = match ocr_records.get(&record.sha256) {
            Some((ocr, rotation, code_check)) => {
                let current_rotation = record.rotated_deg.unwrap_or(0);
                let turned = rotation.unwrap_or(0) != current_rotation;
                let checked = metadata::code_check_is_current(*code_check);
                let withhold =
                    !checked && !ocr.text.is_empty() && crate::qr::mentions_secret_sign(&ocr.text);
                if turned || withhold {
                    requeued_ocr += 1;
                }
                if withhold {
                    ("queued".to_string(), None, None)
                } else if turned {
                    (
                        "queued".to_string(),
                        ocr.engine.clone(),
                        if ocr.text.is_empty() {
                            None
                        } else {
                            Some(ocr.text.clone())
                        },
                    )
                } else {
                    (
                        ocr.state.clone(),
                        ocr.engine.clone(),
                        if ocr.text.is_empty() {
                            None
                        } else {
                            Some(ocr.text.clone())
                        },
                    )
                }
            }
            None => {
                requeued_ocr += 1;
                ("queued".to_string(), None, None)
            }
        };
        placeholders.push(ScannedFile {
            rel_path,
            sha256: record.sha256.clone(),
            bytes,
            mtime_ms: mtime,
            ext,
            shelf,
            year,
            metadata: Some(record),
            ocr_state,
            ocr_engine,
            ocr_text,
        });
    }
    placeholders.sort_by(|left, right| left.rel_path.cmp(&right.rel_path));

    let record_stamps: Vec<db::RecordStamp> = changed_stamps
        .into_iter()
        .filter_map(|sha| stamps.remove(&sha))
        .collect();
    retry_targets.sort();
    retry_targets.dedup();
    let complete = scan_complete && retry_targets.is_empty();
    Ok((
        VaultScan {
            root,
            files,
            placeholders,
            reminder_metadata,
            listed_dirs,
            issues,
            recovery,
            migrations,
            complete,
            migration_complete,
            requeued_ocr,
            retry_targets,
        },
        record_stamps,
        code_marks,
        qr_updates,
    ))
}

fn basename(rel_path: &str) -> &str {
    rel_path.rsplit('/').next().unwrap_or(rel_path)
}

struct PreviousRow {
    row: db::FileRow,
    fts_name: Option<String>,
    fts_ocr: Option<String>,
}

fn previous_rows_sql() -> String {
    format!(
        "SELECT {}, fts.name, fts.ocr_text
         FROM files f
         LEFT JOIN files_fts fts ON fts.rowid = f.id
         ORDER BY f.vault_rel_path",
        db::FILE_ROW_COLUMNS
    )
}

fn load_previous_rows(conn: &Connection) -> Result<Vec<PreviousRow>, db::DbError> {
    let sql = previous_rows_sql();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| {
        Ok(PreviousRow {
            row: db::file_row_from_row(row)?,
            fts_name: row.get(19)?,
            fts_ocr: row.get(20)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn insert_scanned_file(tx: &Transaction<'_>, file: &ScannedFile) -> Result<(), rusqlite::Error> {
    let metadata = file.metadata.as_ref();
    let date = metadata.and_then(|record| record.date.clone());
    let store = metadata.and_then(|record| record.store.clone());
    let item = metadata.and_then(|record| record.item.clone());
    let due_date = metadata.and_then(|record| record.due_date.clone());
    let reminder_note = metadata.and_then(|record| record.reminder_note.clone());
    let state = metadata
        .map(|record| record.state.clone())
        .unwrap_or_else(|| "none".to_string());
    let snoozed_until = metadata.and_then(|record| record.snoozed_until.clone());
    let filed_at_us = metadata
        .filter(|_| file.shelf.is_some())
        .and_then(|record| record.filed_at_us);
    let rotated_deg = metadata.and_then(|record| record.rotated_deg).unwrap_or(0);
    tx.execute(
        "INSERT INTO files (
            vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year,
            date_text, store_text, item_text, due_date, reminder_note,
            state, snoozed_until, ocr_state, ocr_engine, rotated_deg, filed_at_us
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            file.rel_path,
            file.sha256,
            file.bytes as i64,
            file.mtime_ms,
            file.ext,
            file.shelf,
            file.year,
            date,
            store,
            item,
            due_date,
            reminder_note,
            state,
            snoozed_until,
            file.ocr_state,
            file.ocr_engine,
            rotated_deg,
            filed_at_us,
        ],
    )?;
    let file_id = tx.last_insert_rowid();
    let name = search::index_text(basename(&file.rel_path));
    let ocr_text = search::index_text(file.ocr_text.as_deref().unwrap_or(""));
    tx.execute(
        "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
        params![file_id, name, ocr_text],
    )?;
    Ok(())
}

fn insert_previous_row(
    tx: &Transaction<'_>,
    previous: &PreviousRow,
) -> Result<(), rusqlite::Error> {
    let row = &previous.row;
    tx.execute(
        "INSERT INTO files (
            vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year,
            date_text, store_text, item_text, due_date, reminder_note,
            state, snoozed_until, ocr_state, ocr_engine, rotated_deg, filed_at_us
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            row.vault_rel_path,
            row.sha256,
            row.bytes,
            row.mtime_ms,
            row.ext,
            row.shelf,
            row.year,
            row.date_text,
            row.store_text,
            row.item_text,
            row.due_date,
            row.reminder_note,
            row.state,
            row.snoozed_until,
            row.ocr_state,
            row.ocr_engine,
            row.rotated_deg,
            row.filed_at_us,
        ],
    )?;
    let file_id = tx.last_insert_rowid();
    let fallback_name = search::index_text(basename(&row.vault_rel_path));
    let name = previous
        .fts_name
        .as_deref()
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or(fallback_name);
    let ocr_text = previous.fts_ocr.clone().unwrap_or_default();
    tx.execute(
        "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
        params![file_id, name, ocr_text],
    )?;
    Ok(())
}

fn path_proved_gone(
    scan: &VaultScan,
    read_paths_by_sha: &BTreeMap<String, Vec<String>>,
    root: &Path,
    previous_path: &str,
    sha256: &str,
) -> bool {
    let normalized = metadata::normalize_rel_path(previous_path);
    if listed_path_proved_gone(&scan.listed_dirs, previous_path) {
        return true;
    }
    let read_elsewhere = read_paths_by_sha
        .get(sha256)
        .is_some_and(|paths| paths.iter().any(|path| path != &normalized));
    read_elsewhere && !path_may_exist(root, previous_path)
}

pub fn rebuild_index(root: impl AsRef<Path>, db: &Db) -> Result<RebuildReport, VaultError> {
    let previous_rows_before_scan = db.files()?;
    let predecessors = previous_sha_by_path(&previous_rows_before_scan);
    let (mut scan, record_stamps, code_marks, qr_stamps) =
        scan_vault_inner(root, None, None, Some(&predecessors))?;
    let root = scan.root.clone();
    let conn = db.lock_conn()?;
    let result: Result<(usize, usize), db::DbError> = (|| {
        let previous = load_previous_rows(&conn)?;
        let previous_locked: HashSet<String> = previous
            .iter()
            .filter(|entry| entry.row.ocr_state == "needs_password")
            .map(|entry| entry.row.sha256.clone())
            .collect();
        for file in &mut scan.files {
            if file.ocr_state == "queued" && previous_locked.contains(&file.sha256) {
                file.ocr_state = "needs_password".to_string();
                if scan.requeued_ocr > 0 {
                    scan.requeued_ocr -= 1;
                }
            }
        }
        let readable_paths: HashSet<String> = scan
            .files
            .iter()
            .map(|file| metadata::normalize_rel_path(&file.rel_path))
            .collect();
        let mut read_paths_by_sha: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for file in &scan.files {
            read_paths_by_sha
                .entry(file.sha256.clone())
                .or_default()
                .push(metadata::normalize_rel_path(&file.rel_path));
        }
        // File ids belong to one index build; every rebuild assigns fresh ids.
        // Nothing outside the current index should rely on an old id.
        let tx = conn.unchecked_transaction()?;
        db::ensure_file_id_highwater(&tx)?;
        tx.execute("DELETE FROM files", [])?;
        tx.execute("DELETE FROM reminders", [])?;
        tx.execute("DELETE FROM files_fts", [])?;
        let mut inserted_paths: HashSet<String> = HashSet::new();
        let mut files_indexed = 0usize;
        for file in &scan.files {
            insert_scanned_file(&tx, file)?;
            inserted_paths.insert(metadata::normalize_rel_path(&file.rel_path));
            files_indexed += 1;
        }
        for previous_row in &previous {
            let normalized = metadata::normalize_rel_path(&previous_row.row.vault_rel_path);
            if readable_paths.contains(&normalized) || inserted_paths.contains(&normalized) {
                continue;
            }
            if path_proved_gone(
                &scan,
                &read_paths_by_sha,
                &root,
                &previous_row.row.vault_rel_path,
                &previous_row.row.sha256,
            ) {
                continue;
            }
            insert_previous_row(&tx, previous_row)?;
            inserted_paths.insert(normalized);
            files_indexed += 1;
        }
        for placeholder in &scan.placeholders {
            let normalized = metadata::normalize_rel_path(&placeholder.rel_path);
            if readable_paths.contains(&normalized) || inserted_paths.contains(&normalized) {
                continue;
            }
            insert_scanned_file(&tx, placeholder)?;
            inserted_paths.insert(normalized);
            files_indexed += 1;
        }
        for record in &scan.reminder_metadata {
            if let Some(due_date) = record.due_date.as_deref() {
                tx.execute(
                    "INSERT OR IGNORE INTO reminders (sha256, due_date, note, state, snoozed_until)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        record.sha256,
                        due_date,
                        record.reminder_note,
                        record.state,
                        record.snoozed_until,
                    ],
                )?;
            }
        }
        db::write_record_stamps(&tx, &record_stamps)?;
        db::write_ocr_code_marks(&tx, &code_marks)?;
        db::write_qr_record_stamps(&tx, &qr_stamps)?;
        if scan.complete {
            let scan_hashes: HashSet<&str> =
                scan.files.iter().map(|file| file.sha256.as_str()).collect();
            let qr_hashes: HashSet<&str> = scan
                .files
                .iter()
                .filter(|file| crate::qr::is_qr_rel_path(&file.rel_path))
                .map(|file| file.sha256.as_str())
                .collect();
            cleanup_stale_helper_rows(&tx, &scan_hashes, &qr_hashes)?;
        }
        let reminders: i64 =
            tx.query_row("SELECT COUNT(*) FROM reminders", [], |row| row.get(0))?;
        tx.commit()?;
        db.bump_index_generation();
        Ok((files_indexed, reminders as usize))
    })();
    let (files_indexed, reminders) = result?;
    Ok(RebuildReport {
        files_indexed,
        reminders,
        requeued_ocr: scan.requeued_ocr,
        complete: scan.complete,
        issues: scan.issues,
        recovery: scan.recovery,
        migrations: scan.migrations,
        retry_targets: scan.retry_targets,
    })
}

struct ScannedMetadataFields {
    date: Option<String>,
    store: Option<String>,
    item: Option<String>,
    due_date: Option<String>,
    reminder_note: Option<String>,
    state: String,
    snoozed_until: Option<String>,
    filed_at_us: Option<i64>,
    rotated_deg: i32,
}

fn scanned_metadata_fields(file: &ScannedFile) -> ScannedMetadataFields {
    let record = file.metadata.as_ref();
    ScannedMetadataFields {
        date: record.and_then(|metadata| metadata.date.clone()),
        store: record.and_then(|metadata| metadata.store.clone()),
        item: record.and_then(|metadata| metadata.item.clone()),
        due_date: record.and_then(|metadata| metadata.due_date.clone()),
        reminder_note: record.and_then(|metadata| metadata.reminder_note.clone()),
        state: record
            .map(|metadata| metadata.state.clone())
            .unwrap_or_else(|| "none".to_string()),
        snoozed_until: record.and_then(|metadata| metadata.snoozed_until.clone()),
        filed_at_us: record
            .filter(|_| file.shelf.is_some())
            .and_then(|metadata| metadata.filed_at_us),
        rotated_deg: record
            .and_then(|metadata| metadata.rotated_deg)
            .unwrap_or(0),
    }
}

fn insert_reconciled_row(tx: &Transaction<'_>, file: &ScannedFile) -> Result<i64, rusqlite::Error> {
    let fields = scanned_metadata_fields(file);
    tx.execute(
        "INSERT INTO files (
            vault_rel_path, sha256, bytes, mtime_ms, ext, shelf, year,
            date_text, store_text, item_text, due_date, reminder_note,
            state, snoozed_until, ocr_state, ocr_engine, rotated_deg, filed_at_us
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            file.rel_path,
            file.sha256,
            file.bytes as i64,
            file.mtime_ms,
            file.ext,
            file.shelf,
            file.year,
            fields.date,
            fields.store,
            fields.item,
            fields.due_date,
            fields.reminder_note,
            fields.state,
            fields.snoozed_until,
            file.ocr_state,
            file.ocr_engine,
            fields.rotated_deg,
            fields.filed_at_us,
        ],
    )?;
    let id = tx.last_insert_rowid();
    let name = search::index_text(basename(&file.rel_path));
    let ocr_text = search::index_text(file.ocr_text.as_deref().unwrap_or(""));
    tx.execute(
        "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
        params![id, name, ocr_text],
    )?;
    Ok(id)
}

fn replace_fts_row(
    tx: &Transaction<'_>,
    id: i64,
    name: &str,
    ocr_text: &str,
) -> Result<(), rusqlite::Error> {
    tx.execute("DELETE FROM files_fts WHERE rowid = ?1", [id])?;
    tx.execute(
        "INSERT INTO files_fts (rowid, file_id, name, ocr_text) VALUES (?1, ?1, ?2, ?3)",
        params![id, search::index_text(name), ocr_text],
    )?;
    Ok(())
}

struct ReconciledUpdate {
    id: i64,
    row: db::FileRow,
    rename: bool,
    fts_ocr: Option<String>,
    replace_fts: bool,
}

fn cleanup_stale_helper_rows(
    conn: &Connection,
    present_hashes: &HashSet<&str>,
    qr_hashes: &HashSet<&str>,
) -> Result<(), db::DbError> {
    for (table, keep) in [
        ("record_stamps", present_hashes),
        ("ocr_code_marks", present_hashes),
        ("qr_record_stamps", qr_hashes),
        ("qr_search_marks_2", qr_hashes),
    ] {
        let stale: Vec<String> = {
            let mut stmt = conn.prepare(&format!("SELECT sha256 FROM {table}"))?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            out
        };
        let mut delete = conn.prepare(&format!("DELETE FROM {table} WHERE sha256 = ?1"))?;
        for sha256 in stale {
            if !keep.contains(sha256.as_str()) {
                delete.execute([sha256])?;
            }
        }
    }
    Ok(())
}

/// Reconciles the index with the Vault on every start. Unchanged files are
/// matched by path, size and modified time without being opened; only new or
/// changed files are hashed. Renames keep their row id when the content hash
/// matches a row whose old path is gone, and rows for deleted files are removed.
pub(crate) fn scan_for_reconcile(root: &Path, db: &Db) -> Result<ReconcileScan, VaultError> {
    record_reconcile_scan();
    let root = root.to_path_buf();
    let generation = db.index_generation();
    let previous_rows = db.files()?;
    let stamps = db.record_stamps()?;
    let code_marks = db.ocr_code_marks()?;
    let qr_records = db.qr_record_stamps()?;
    let qr_search_marks = db.qr_search_marks()?;
    let fts_ocr_by_id = db.fts_ocr_by_id()?;
    let known = known_files_from_rows(&previous_rows);
    let predecessors = previous_sha_by_path(&previous_rows);
    let mut cached_metadata: HashMap<String, Metadata> = HashMap::new();
    let mut cached_ocr: HashMap<String, (OcrRecord, Option<i32>)> = HashMap::new();
    for row in &previous_rows {
        if let Some(stamp) = stamps.get(&row.sha256) {
            if stamp.metadata_valid
                && stamp.metadata_mtime_ns.is_some()
                && stamp.metadata_rel_path.is_some()
            {
                cached_metadata
                    .entry(row.sha256.clone())
                    .or_insert_with(|| RecordCache::metadata_from_row(row, stamp));
            }
            if stamp.ocr_valid && stamp.ocr_mtime_ns.is_some() && row.rotated_deg == 0 {
                let text = fts_ocr_by_id.get(&row.id).cloned().unwrap_or_default();
                cached_ocr.entry(row.sha256.clone()).or_insert_with(|| {
                    (
                        OcrRecord {
                            engine: row.ocr_engine.clone(),
                            state: row.ocr_state.clone(),
                            text,
                        },
                        Some(0),
                    )
                });
            }
        }
    }
    let cache = RecordCache {
        stamps,
        metadata: cached_metadata,
        ocr: cached_ocr,
        code_marks,
        qr_records,
    };
    let (scan, stamp_updates, mark_updates, qr_updates) =
        scan_vault_inner(&root, Some(known), Some(&cache), Some(&predecessors))?;
    let scan_hashes: HashSet<&str> = scan.files.iter().map(|file| file.sha256.as_str()).collect();
    let qr_hashes: HashSet<&str> = scan
        .files
        .iter()
        .filter(|file| crate::qr::is_qr_rel_path(&file.rel_path))
        .map(|file| file.sha256.as_str())
        .collect();
    let helper_cleanup_needed = scan.complete
        && (cache
            .stamps
            .keys()
            .any(|sha| !scan_hashes.contains(sha.as_str()))
            || cache
                .code_marks
                .keys()
                .any(|sha| !scan_hashes.contains(sha.as_str()))
            || cache
                .qr_records
                .keys()
                .any(|sha| !qr_hashes.contains(sha.as_str()))
            || qr_search_marks
                .keys()
                .any(|sha| !qr_hashes.contains(sha.as_str())));

    Ok(ReconcileScan {
        scan,
        stamp_updates,
        mark_updates,
        qr_updates,
        previous_rows,
        fts_ocr_by_id,
        helper_cleanup_needed,
        generation,
    })
}

pub(crate) struct ReconcileScan {
    scan: VaultScan,
    stamp_updates: Vec<db::RecordStamp>,
    mark_updates: Vec<db::OcrCodeMark>,
    qr_updates: Vec<db::QrRecordStamp>,
    previous_rows: Vec<db::FileRow>,
    fts_ocr_by_id: HashMap<i64, String>,
    helper_cleanup_needed: bool,
    generation: u64,
}

impl ReconcileScan {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }
}

pub(crate) fn apply_reconcile(
    _root: &Path,
    db: &Db,
    bundle: ReconcileScan,
    expected_generation: Option<u64>,
) -> Result<Option<RebuildReport>, VaultError> {
    pause_reconcile_before_apply_lock()?;
    let ReconcileScan {
        scan,
        stamp_updates,
        mark_updates,
        qr_updates,
        previous_rows,
        fts_ocr_by_id,
        helper_cleanup_needed,
        generation: _,
    } = bundle;
    let scan_hashes: HashSet<&str> = scan.files.iter().map(|file| file.sha256.as_str()).collect();
    let qr_hashes: HashSet<&str> = scan
        .files
        .iter()
        .filter(|file| crate::qr::is_qr_rel_path(&file.rel_path))
        .map(|file| file.sha256.as_str())
        .collect();
    let result: Result<Option<(usize, usize)>, VaultError> = (|| {
        let conn = db.lock_conn()?;
        if expected_generation.is_some_and(|expected| db.index_generation() != expected) {
            return Ok(None);
        }
        if scan_cancelled() {
            return Err(VaultError::Cancelled);
        }

        let mut rows_by_path: HashMap<&str, &db::FileRow> = HashMap::new();
        let mut rename_candidates: HashMap<&str, Vec<&db::FileRow>> = HashMap::new();
        for row in &previous_rows {
            if scan_cancelled() {
                return Err(VaultError::Cancelled);
            }
            rows_by_path.insert(row.vault_rel_path.as_str(), row);
            rename_candidates
                .entry(row.sha256.as_str())
                .or_default()
                .push(row);
        }
        let mut normalized_rows: Option<HashMap<String, &db::FileRow>> = None;
        let mut scan_paths: Option<HashSet<&str>> = None;
        let mut matched_ids: HashSet<i64> = HashSet::new();
        let mut updates: Vec<ReconciledUpdate> = Vec::new();
        let mut inserts: Vec<&ScannedFile> = Vec::new();

        for file in &scan.files {
            if scan_cancelled() {
                return Err(VaultError::Cancelled);
            }
            let meta = file.metadata.as_ref();
            let expected_date = meta.and_then(|record| record.date.as_deref());
            let expected_store = meta.and_then(|record| record.store.as_deref());
            let expected_item = meta.and_then(|record| record.item.as_deref());
            let expected_due = meta.and_then(|record| record.due_date.as_deref());
            let expected_note = meta.and_then(|record| record.reminder_note.as_deref());
            let expected_state = meta.map(|record| record.state.as_str()).unwrap_or("none");
            let expected_snooze = meta.and_then(|record| record.snoozed_until.as_deref());
            let expected_filed_at = meta
                .filter(|_| file.shelf.is_some())
                .and_then(|record| record.filed_at_us);
            let expected_rotation = meta.and_then(|record| record.rotated_deg).unwrap_or(0);
            let raw_ocr_text = file.ocr_text.as_deref().unwrap_or("");
            let existing = rows_by_path
                .get(file.rel_path.as_str())
                .copied()
                .or_else(|| {
                    let map = normalized_rows.get_or_insert_with(|| {
                        let mut by_path = HashMap::new();
                        for row in &previous_rows {
                            by_path
                                .entry(metadata::normalize_rel_path(&row.vault_rel_path))
                                .or_insert(row);
                        }
                        by_path
                    });
                    map.get(&metadata::normalize_rel_path(&file.rel_path))
                        .copied()
                });
            if let Some(existing) = existing {
                matched_ids.insert(existing.id);
                let stat_changed =
                    existing.bytes != file.bytes as i64 || existing.mtime_ms != file.mtime_ms;
                let sha_changed = existing.sha256 != file.sha256;
                let metadata_changed = existing.date_text.as_deref() != expected_date
                    || existing.store_text.as_deref() != expected_store
                    || existing.item_text.as_deref() != expected_item
                    || existing.due_date.as_deref() != expected_due
                    || existing.reminder_note.as_deref() != expected_note
                    || existing.state.as_deref().unwrap_or("none") != expected_state
                    || existing.snoozed_until.as_deref() != expected_snooze
                    || existing.filed_at_us != expected_filed_at
                    || existing.rotated_deg != expected_rotation;
                let ocr_row_changed =
                    existing.ocr_state != file.ocr_state || existing.ocr_engine != file.ocr_engine;
                let existing_ocr_text = fts_ocr_by_id
                    .get(&existing.id)
                    .map(String::as_str)
                    .unwrap_or("");
                let ocr_text_matches = existing_ocr_text == raw_ocr_text;
                let ocr_text_changed =
                    !ocr_text_matches && existing_ocr_text != search::index_text(raw_ocr_text);
                let path_changed = existing.vault_rel_path != file.rel_path;
                if !stat_changed
                    && !sha_changed
                    && !metadata_changed
                    && !ocr_row_changed
                    && !ocr_text_changed
                    && !path_changed
                {
                    continue;
                }
                let mut updated = existing.clone();
                updated.vault_rel_path = file.rel_path.clone();
                updated.bytes = file.bytes as i64;
                updated.mtime_ms = file.mtime_ms;
                updated.ext = file.ext.clone();
                updated.shelf = file.shelf.clone();
                updated.year = file.year;
                if sha_changed {
                    updated.sha256 = file.sha256.clone();
                }
                if sha_changed || metadata_changed {
                    let fields = scanned_metadata_fields(file);
                    updated.date_text = fields.date;
                    updated.store_text = fields.store;
                    updated.item_text = fields.item;
                    updated.due_date = fields.due_date;
                    updated.reminder_note = fields.reminder_note;
                    updated.state = Some(fields.state);
                    updated.snoozed_until = fields.snoozed_until;
                    updated.filed_at_us = fields.filed_at_us;
                    updated.rotated_deg = fields.rotated_deg;
                }
                if sha_changed || ocr_row_changed {
                    updated.ocr_state = file.ocr_state.clone();
                    updated.ocr_engine = file.ocr_engine.clone();
                }
                let replace_fts = sha_changed || ocr_text_changed || path_changed;
                let fts_ocr = if replace_fts {
                    Some(if ocr_text_matches {
                        existing_ocr_text.to_string()
                    } else {
                        search::index_text(raw_ocr_text)
                    })
                } else {
                    None
                };
                updates.push(ReconciledUpdate {
                    id: existing.id,
                    row: updated,
                    rename: false,
                    fts_ocr,
                    replace_fts,
                });
                continue;
            }

            let rename = rename_candidates
                .get(file.sha256.as_str())
                .and_then(|list| {
                    let paths = scan_paths.get_or_insert_with(|| {
                        scan.files
                            .iter()
                            .map(|candidate| candidate.rel_path.as_str())
                            .collect()
                    });
                    list.iter()
                        .find(|row| {
                            !matched_ids.contains(&row.id)
                                && !paths.contains(row.vault_rel_path.as_str())
                        })
                        .map(|row| (*row).clone())
                });
            if let Some(existing) = rename {
                matched_ids.insert(existing.id);
                let fields = scanned_metadata_fields(file);
                let mut updated = existing.clone();
                updated.vault_rel_path = file.rel_path.clone();
                updated.bytes = file.bytes as i64;
                updated.mtime_ms = file.mtime_ms;
                updated.ext = file.ext.clone();
                updated.shelf = file.shelf.clone();
                updated.year = file.year;
                updated.date_text = fields.date;
                updated.store_text = fields.store;
                updated.item_text = fields.item;
                updated.due_date = fields.due_date;
                updated.reminder_note = fields.reminder_note;
                updated.state = Some(fields.state);
                updated.snoozed_until = fields.snoozed_until;
                updated.filed_at_us = fields.filed_at_us;
                updated.rotated_deg = fields.rotated_deg;
                updated.ocr_state = file.ocr_state.clone();
                updated.ocr_engine = file.ocr_engine.clone();
                updates.push(ReconciledUpdate {
                    id: existing.id,
                    row: updated,
                    rename: true,
                    fts_ocr: Some(search::index_text(raw_ocr_text)),
                    replace_fts: true,
                });
            } else {
                inserts.push(file);
            }
        }

        let mut removed: Vec<&db::FileRow> = Vec::new();
        for row in &previous_rows {
            if scan_cancelled() {
                return Err(VaultError::Cancelled);
            }
            if !matched_ids.contains(&row.id)
                && (scan.complete
                    || listed_path_proved_gone(&scan.listed_dirs, &row.vault_rel_path))
            {
                removed.push(row);
            }
        }
        let reminders: i64 = if updates.is_empty()
            && inserts.is_empty()
            && removed.is_empty()
            && stamp_updates.is_empty()
            && mark_updates.is_empty()
            && qr_updates.is_empty()
            && !helper_cleanup_needed
        {
            conn.query_row("SELECT COUNT(*) FROM reminders", [], |row| row.get(0))?
        } else {
            if scan_cancelled() {
                return Err(VaultError::Cancelled);
            }
            let tx = conn.unchecked_transaction()?;
            db::ensure_file_id_highwater(&tx)?;
            for row in &removed {
                if scan_cancelled() {
                    return Err(VaultError::Cancelled);
                }
                tx.execute("DELETE FROM files_fts WHERE rowid = ?1", [row.id])?;
                tx.execute("DELETE FROM files WHERE id = ?1", [row.id])?;
            }
            for update in updates.iter().filter(|update| update.rename) {
                if scan_cancelled() {
                    return Err(VaultError::Cancelled);
                }
                tx.execute(
                    "UPDATE files SET vault_rel_path = ?2 WHERE id = ?1",
                    params![update.id, format!("\u{0}reconcile-{}", update.id)],
                )?;
            }
            for update in updates.iter().filter(|update| !update.rename) {
                if scan_cancelled() {
                    return Err(VaultError::Cancelled);
                }
                let row = &update.row;
                tx.execute(
                    "UPDATE files SET
                        vault_rel_path = ?2, sha256 = ?3, bytes = ?4, mtime_ms = ?5,
                        ext = ?6, shelf = ?7, year = ?8, date_text = ?9,
                        store_text = ?10, item_text = ?11, due_date = ?12,
                        reminder_note = ?13, state = ?14, snoozed_until = ?15,
                        ocr_state = ?16, ocr_engine = ?17, filed_at_us = ?18,
                        rotated_deg = ?19
                     WHERE id = ?1",
                    params![
                        update.id,
                        row.vault_rel_path,
                        row.sha256,
                        row.bytes,
                        row.mtime_ms,
                        row.ext,
                        row.shelf,
                        row.year,
                        row.date_text,
                        row.store_text,
                        row.item_text,
                        row.due_date,
                        row.reminder_note,
                        row.state,
                        row.snoozed_until,
                        row.ocr_state,
                        row.ocr_engine,
                        row.filed_at_us,
                        row.rotated_deg,
                    ],
                )?;
                if update.replace_fts {
                    replace_fts_row(
                        &tx,
                        update.id,
                        basename(&row.vault_rel_path),
                        update.fts_ocr.as_deref().unwrap_or(""),
                    )?;
                }
            }
            for update in updates.iter().filter(|update| update.rename) {
                if scan_cancelled() {
                    return Err(VaultError::Cancelled);
                }
                let row = &update.row;
                tx.execute(
                    "UPDATE files SET
                        vault_rel_path = ?2, sha256 = ?3, bytes = ?4, mtime_ms = ?5,
                        ext = ?6, shelf = ?7, year = ?8, date_text = ?9,
                        store_text = ?10, item_text = ?11, due_date = ?12,
                        reminder_note = ?13, state = ?14, snoozed_until = ?15,
                        ocr_state = ?16, ocr_engine = ?17, filed_at_us = ?18,
                        rotated_deg = ?19
                     WHERE id = ?1",
                    params![
                        update.id,
                        row.vault_rel_path,
                        row.sha256,
                        row.bytes,
                        row.mtime_ms,
                        row.ext,
                        row.shelf,
                        row.year,
                        row.date_text,
                        row.store_text,
                        row.item_text,
                        row.due_date,
                        row.reminder_note,
                        row.state,
                        row.snoozed_until,
                        row.ocr_state,
                        row.ocr_engine,
                        row.filed_at_us,
                        row.rotated_deg,
                    ],
                )?;
                replace_fts_row(
                    &tx,
                    update.id,
                    basename(&row.vault_rel_path),
                    update.fts_ocr.as_deref().unwrap_or(""),
                )?;
            }
            for file in &inserts {
                if scan_cancelled() {
                    return Err(VaultError::Cancelled);
                }
                insert_reconciled_row(&tx, file)?;
            }
            db::write_record_stamps(&tx, &stamp_updates)?;
            db::write_ocr_code_marks(&tx, &mark_updates)?;
            db::write_qr_record_stamps(&tx, &qr_updates)?;
            tx.execute("DELETE FROM reminders", [])?;
            for record in &scan.reminder_metadata {
                if scan_cancelled() {
                    return Err(VaultError::Cancelled);
                }
                if let Some(due_date) = record.due_date.as_deref() {
                    tx.execute(
                        "INSERT OR IGNORE INTO reminders (sha256, due_date, note, state, snoozed_until)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![
                            record.sha256,
                            due_date,
                            record.reminder_note,
                            record.state,
                            record.snoozed_until,
                        ],
                    )?;
                }
            }
            if helper_cleanup_needed {
                cleanup_stale_helper_rows(&tx, &scan_hashes, &qr_hashes)?;
            }
            let reminders: i64 =
                tx.query_row("SELECT COUNT(*) FROM reminders", [], |row| row.get(0))?;
            if scan_cancelled() {
                return Err(VaultError::Cancelled);
            }
            tx.commit()?;
            db.bump_index_generation();
            reminders
        };
        let removed_ids: HashSet<i64> = removed.iter().map(|row| row.id).collect();
        let kept_previous = previous_rows
            .iter()
            .filter(|row| !matched_ids.contains(&row.id) && !removed_ids.contains(&row.id))
            .count();
        Ok(Some((scan.files.len() + kept_previous, reminders as usize)))
    })();
    let Some((files_indexed, reminders)) = result? else {
        return Ok(None);
    };
    Ok(Some(RebuildReport {
        files_indexed,
        reminders,
        requeued_ocr: scan.requeued_ocr,
        complete: scan.complete,
        issues: scan.issues,
        recovery: scan.recovery,
        migrations: scan.migrations,
        retry_targets: scan.retry_targets,
    }))
}

pub fn reconcile_index(root: impl AsRef<Path>, db: &Db) -> Result<RebuildReport, VaultError> {
    let root = root.as_ref().to_path_buf();
    let bundle = scan_for_reconcile(&root, db)?;
    match apply_reconcile(&root, db, bundle, None)? {
        Some(report) => Ok(report),
        None => Err(VaultError::Cancelled),
    }
}

pub(crate) fn any_retry_target_ready(root: &Path, targets: &[RetryTarget]) -> bool {
    record_retry_probe();
    let _budget = metadata::start_record_read_budget(Duration::ZERO);
    for target in targets {
        if scan_cancelled() {
            return false;
        }
        let ready = match target {
            RetryTarget::Metadata(sha256) => !matches!(
                metadata::read_metadata(root, sha256),
                Err(MetadataError::Io { .. })
            ),
            RetryTarget::Ocr(sha256) => !matches!(
                metadata::read_ocr_record_full(root, sha256),
                Err(MetadataError::Io { .. })
            ),
            RetryTarget::Qr(sha256) => !matches!(
                crate::qr::read_record(root, sha256),
                Err(crate::qr::QrStoreError::Io { .. })
            ),
            RetryTarget::Money(sha256) => !matches!(
                crate::money::read(root, sha256),
                Err(crate::money::MoneyError::Io { .. })
            ),
            RetryTarget::File(rel_path) => {
                let path = root.join(rel_path);
                match fs::symlink_metadata(&path) {
                    Ok(meta) => {
                        if fsops::is_cloud_placeholder_metadata(&path, &meta) {
                            false
                        } else if meta.is_file() {
                            match fs::File::open(&path) {
                                Ok(_) => true,
                                Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                                Err(_) => false,
                            }
                        } else {
                            true
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                    Err(_) => false,
                }
            }
            RetryTarget::Directory(rel_path) => {
                let path = root.join(rel_path);
                match fs::symlink_metadata(&path) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                    Err(_) => false,
                    Ok(meta) if !meta.is_dir() => true,
                    Ok(_) => sorted_entries(&path).is_ok(),
                }
            }
        };
        if ready {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_hide_ligpit_folder_only_when_new_unhandled_and_visible() {
        assert!(should_hide_ligpit_folder(false, false, true));
    }

    #[test]
    fn should_not_hide_ligpit_folder_handled_before() {
        assert!(!should_hide_ligpit_folder(true, false, true));
    }

    #[test]
    fn should_not_hide_ligpit_folder_already_hidden() {
        assert!(!should_hide_ligpit_folder(false, true, true));
    }

    #[test]
    fn should_not_hide_ligpit_folder_when_missing_or_a_link() {
        assert!(!should_hide_ligpit_folder(false, false, false));
    }

    #[test]
    fn ignored_names_cover_dotfiles_partials_and_os_clutter() {
        assert!(is_ignored_name(".DS_Store"));
        assert!(is_ignored_name(".hidden.pdf"));
        assert!(is_ignored_name("desktop.ini"));
        assert!(is_ignored_name("Desktop.INI"));
        assert!(is_ignored_name("Thumbs.db"));
        assert!(is_ignored_name(".doc.ligpit-partial-1234"));
        assert!(is_ignored_name("doc.ligpit-partial-1234"));
        assert!(!is_ignored_name("receipt.pdf"));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn unreadable_folders_are_retried_until_they_can_be_listed_again() {
        for (name, rel) in [
            ("inbox-sub", "Inbox/sub"),
            ("shelf", "Receipts"),
            ("metadata", ".ligpit/metadata"),
            ("ocr", ".ligpit/ocr"),
        ] {
            testing::clear();
            let temp = tempfile::tempdir().expect("temp");
            let vault = temp.path().join(format!("Vault-{name}"));
            create_vault(&vault).expect("vault");
            let folder = vault.join(rel);
            std::fs::create_dir_all(&folder).expect("folder");
            if rel == "Inbox/sub" {
                std::fs::write(folder.join("paper.txt"), b"invented paper").expect("paper");
            }
            testing::fail_read_dir_for(&folder, io::ErrorKind::PermissionDenied);
            let scan = scan_vault(&vault).expect("scan");
            testing::clear();
            assert!(
                !scan.complete,
                "{rel} unreadable must make the scan incomplete"
            );
            assert!(
                scan.retry_targets
                    .contains(&RetryTarget::Directory(rel.to_string())),
                "{rel} must be retried on its own, got {:?}",
                scan.retry_targets
            );
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn folder_retry_waits_while_unreadable_and_unblocks_when_readable_or_gone() {
        testing::clear();
        let temp = tempfile::tempdir().expect("temp");
        let vault = temp.path().join("Vault");
        create_vault(&vault).expect("vault");
        let folder = vault.join("Inbox").join("sub");
        std::fs::create_dir_all(&folder).expect("folder");
        let targets = vec![RetryTarget::Directory("Inbox/sub".to_string())];
        testing::fail_read_dir_for(&folder, io::ErrorKind::PermissionDenied);
        assert!(
            !any_retry_target_ready(&vault, &targets),
            "a folder that still cannot be listed is not ready"
        );
        testing::clear();
        assert!(
            any_retry_target_ready(&vault, &targets),
            "a readable folder is ready for a rescan"
        );
        testing::fail_read_dir_for(&folder, io::ErrorKind::NotFound);
        assert!(
            !any_retry_target_ready(&vault, &targets),
            "a folder that still exists but cannot be listed is not ready"
        );
        std::fs::remove_dir_all(&folder).expect("remove folder");
        assert!(
            any_retry_target_ready(&vault, &targets),
            "a folder that is really gone is ready for a rescan to clear it"
        );
        testing::clear();
    }

    #[test]
    fn previous_rows_query_uses_fts_rowid_index() {
        let conn = Connection::open_in_memory().expect("memory db");
        conn.execute_batch(db::SCHEMA_SQL).expect("schema");
        let sql = format!("EXPLAIN QUERY PLAN {}", previous_rows_sql());
        let mut stmt = conn.prepare(&sql).expect("plan query");
        let plan: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(3))
            .expect("plan rows")
            .map(|row| row.expect("plan row"))
            .collect();
        let plan = plan.join("\n");
        assert!(
            plan.contains("INDEX 0:= LEFT-JOIN"),
            "expected FTS rowid lookup plan, got:\n{plan}"
        );
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn setup_visible_folder() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempdir().expect("temp");
        let vault = temp.path().join("Vault");
        let app_data = temp.path().join("app-data");
        fs::create_dir_all(vault.join(".ligpit")).expect(".ligpit");
        fs::create_dir_all(vault.join("Inbox")).expect("Inbox");
        fs::create_dir_all(&app_data).expect("app-data");
        (temp, vault, app_data)
    }

    fn make_dir_link(target: &Path, link: &Path) -> bool {
        if std::os::windows::fs::symlink_dir(target, link).is_ok() {
            return true;
        }
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .status()
            .is_ok_and(|status| status.success())
    }

    #[test]
    fn opening_a_visible_unmarked_ligpit_folder_hides_it_once_and_records_it() {
        let (_temp, vault, app_data) = setup_visible_folder();
        ensure_ligpit_folder_hidden(&vault, &app_data);
        assert!(crate::trash::hidden_attribute_is_set(
            &vault.join(".ligpit")
        ));
        assert!(!crate::trash::hidden_attribute_is_set(&vault.join("Inbox")));
        let settings = crate::settings::read_settings(&app_data).expect("settings");
        assert!(settings
            .hidden_ligpit_folders
            .iter()
            .any(|recorded| same_vault_path(recorded, &vault)));
    }

    #[test]
    fn showing_the_folder_by_hand_is_not_undone_on_the_next_open() {
        let (_temp, vault, app_data) = setup_visible_folder();
        let settings = crate::settings::Settings {
            hidden_ligpit_folders: vec![vault.clone()],
            ..Default::default()
        };
        crate::settings::write_settings(&app_data, &settings).expect("settings");
        ensure_ligpit_folder_hidden(&vault, &app_data);
        assert!(!crate::trash::hidden_attribute_is_set(
            &vault.join(".ligpit")
        ));
    }

    #[test]
    fn an_already_hidden_folder_from_another_computer_is_marked() {
        let (_temp, vault, app_data) = setup_visible_folder();
        assert!(crate::trash::hide_directory_preserving_attributes(
            &vault.join(".ligpit")
        ));
        ensure_ligpit_folder_hidden(&vault, &app_data);
        assert!(crate::trash::hidden_attribute_is_set(
            &vault.join(".ligpit")
        ));
        let settings = crate::settings::read_settings(&app_data).expect("settings");
        assert!(settings
            .hidden_ligpit_folders
            .iter()
            .any(|recorded| same_vault_path(recorded, &vault)));
    }

    #[test]
    fn a_linked_ligpit_folder_is_left_visible_and_unrecorded() {
        let temp = tempdir().expect("temp");
        let outside = temp.path().join("outside");
        let vault = temp.path().join("Vault");
        let app_data = temp.path().join("app-data");
        fs::create_dir_all(&outside).expect("outside");
        fs::create_dir_all(&vault).expect("vault");
        fs::create_dir_all(&app_data).expect("app-data");
        if !make_dir_link(&outside, &vault.join(".ligpit")) {
            eprintln!("skipping linked .ligpit assertion: directory links unavailable");
            return;
        }
        ensure_ligpit_folder_hidden(&vault, &app_data);
        assert!(!crate::trash::hidden_attribute_is_set(&outside));
        assert!(!crate::trash::hidden_attribute_is_set(
            &vault.join(".ligpit")
        ));
        let settings = crate::settings::read_settings(&app_data).expect("settings");
        assert!(settings.hidden_ligpit_folders.is_empty());
    }
}
