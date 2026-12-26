//! Offline reminder core: Coming Up list, reminder edits and due notices.
//!
//! The module is not connected to commands or a notification plugin yet. It
//! reads and writes the reminder fields stored in each paper's
//! `.ligpit/metadata/<sha256>.json` record, so reminders survive deleting the
//! SQLite index. Announced notices are remembered in a separate
//! `.ligpit/reminders-notices.json` file so older metadata records stay
//! unchanged and older versions of Ligpit skip the extra file. The caller
//! passes the local time with its UTC offset, and a `Notifier` implementation
//! delivers the notices this module decides are due.

use crate::commands::Gates;
use crate::db::{Db, ReminderIndexRow};
use crate::fsops;
use crate::metadata::{self, Metadata, MetadataError};
use crate::paths;
use crate::reminder_settings::{lead_date, load_settings, Lead, ReminderKind, ReminderTimes};
use crate::vault::{self, VaultError};
use chrono::{DateTime, Datelike, Days, FixedOffset, NaiveDate, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;

/// Days after today included in the Coming Up list, inclusive.
pub const COMING_UP_DAYS: u64 = 30;
/// Local hour when a reminder due today is announced.
pub const NOTICE_HOUR: u32 = 9;

const NOTICE_TITLE: &str = "Coming up in Ligpit";
/// A normal timer may be a few minutes late. A gap longer than fifteen
/// minutes means the computer slept or the app paused, so missed notices are
/// summed up instead of arriving as a burst.
const LONG_BREAK_SECONDS: i64 = 15 * 60;
const SUMMARY_ITEMS: usize = 3;
const NOTICE_LEDGER_FILE: &str = "reminders-notices.json";
const NOTICE_LEDGER_VERSION: u32 = 2;
const LEGACY_NOTICE_LEDGER_VERSION: u32 = 1;
const MAX_NOTICE_LEDGER_BYTES: u64 = 32 * 1024 * 1024;
/// A saved start time more than one day in the future comes from a clock that
/// was set wrong. It is corrected once in the notice mark, never the record.
const MAX_FUTURE_ORIGIN_US: i64 = 24 * 60 * 60 * 1_000_000;

#[derive(Debug, Error)]
pub enum ReminderError {
    #[error(transparent)]
    Metadata(#[from] MetadataError),
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error("this paper has no reminder")]
    NoReminder,
    #[error("this paper was not found in the Vault")]
    PaperNotFound,
    #[error("nothing to undo")]
    NothingToUndo,
    #[error("the snooze date must be after today")]
    InvalidSnoozeDate,
    #[error("cannot save reminder notices: {0}")]
    NoticeStore(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderRow {
    pub sha256: String,
    pub path: String,
    pub title: String,
    pub shelf: Option<String>,
    pub due_date: NaiveDate,
    pub state: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeItem {
    pub sha256: String,
    pub title: String,
    pub due_date: NaiveDate,
    pub overdue: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    pub items: Vec<NoticeItem>,
}

/// A later job connects this trait to the local notification plugin.
pub trait Notifier {
    fn notify(&mut self, notice: &Notice) -> bool;
}

/// One open reminder as projected in the rebuildable index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexReminder {
    pub sha256: String,
    pub path: String,
    pub bytes: u64,
    pub due_date: String,
    pub state: String,
    pub snoozed_until: Option<String>,
}

/// Where the rebuildable index says each paper is and what content it has.
pub trait Papers: Send + Sync {
    fn path_for(&self, sha256: &str) -> Option<String>;
    fn is_at(&self, rel_path: &str, sha256: &str) -> bool;
    fn open_reminders(&self) -> Option<Vec<IndexReminder>> {
        None
    }
    fn size_for(&self, _sha256: &str) -> Option<u64> {
        None
    }
    fn sizes_for(&self, sha256: &str) -> BTreeSet<u64> {
        self.size_for(sha256).into_iter().collect()
    }
    fn relocate_path(
        &self,
        _sha256: &str,
        _old_paths: &[String],
        _new_path: &str,
        _shelf: Option<&str>,
        _year: Option<i32>,
    ) -> bool {
        false
    }
    fn db(&self) -> Option<&Db> {
        None
    }
}

impl Papers for Db {
    fn path_for(&self, sha256: &str) -> Option<String> {
        self.find_file_by_sha(sha256)
            .ok()
            .flatten()
            .map(|row| row.vault_rel_path)
    }

    fn is_at(&self, rel_path: &str, sha256: &str) -> bool {
        self.ocr_row_by_path(rel_path)
            .ok()
            .flatten()
            .is_some_and(|row| row.sha256 == sha256)
    }

    fn open_reminders(&self) -> Option<Vec<IndexReminder>> {
        self.reminder_index_rows().ok().map(|rows| {
            rows.into_iter()
                .map(
                    |ReminderIndexRow {
                         sha256,
                         vault_rel_path,
                         bytes,
                         due_date,
                         state,
                         snoozed_until,
                     }| IndexReminder {
                        sha256,
                        path: vault_rel_path,
                        bytes,
                        due_date,
                        state,
                        snoozed_until,
                    },
                )
                .collect()
        })
    }

    fn size_for(&self, sha256: &str) -> Option<u64> {
        self.find_file_by_sha(sha256)
            .ok()
            .flatten()
            .and_then(|row| u64::try_from(row.bytes).ok())
    }

    fn sizes_for(&self, sha256: &str) -> BTreeSet<u64> {
        self.files_by_sha(sha256)
            .map(|rows| {
                rows.into_iter()
                    .filter_map(|row| u64::try_from(row.bytes).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn relocate_path(
        &self,
        sha256: &str,
        old_paths: &[String],
        new_path: &str,
        shelf: Option<&str>,
        year: Option<i32>,
    ) -> bool {
        self.relocate_file_path(sha256, old_paths, new_path, shelf, year)
            .unwrap_or(false)
    }

    fn db(&self) -> Option<&Db> {
        Some(self)
    }
}

impl<T: Papers + ?Sized> Papers for Arc<T> {
    fn path_for(&self, sha256: &str) -> Option<String> {
        (**self).path_for(sha256)
    }

    fn is_at(&self, rel_path: &str, sha256: &str) -> bool {
        (**self).is_at(rel_path, sha256)
    }

    fn open_reminders(&self) -> Option<Vec<IndexReminder>> {
        (**self).open_reminders()
    }

    fn size_for(&self, sha256: &str) -> Option<u64> {
        (**self).size_for(sha256)
    }

    fn sizes_for(&self, sha256: &str) -> BTreeSet<u64> {
        (**self).sizes_for(sha256)
    }

    fn relocate_path(
        &self,
        sha256: &str,
        old_paths: &[String],
        new_path: &str,
        shelf: Option<&str>,
        year: Option<i32>,
    ) -> bool {
        (**self).relocate_path(sha256, old_paths, new_path, shelf, year)
    }

    fn db(&self) -> Option<&Db> {
        (**self).db()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TickReport {
    pub notices: usize,
    pub reminders: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
struct NoticeMark {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    due_date: Option<String>,
    #[serde(default)]
    due_announced: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    announced_leads: Vec<String>,
    /// Version 1 marks only had `due_announced`. They still silence every lead
    /// for that due date so an upgrade never repeats a notice on the same day.
    #[serde(default, skip_serializing_if = "is_false")]
    legacy_all_leads: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snooze_announced: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    announced_on: Option<String>,
    /// First observation time for a record without a saved reminder time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fallback_origin_us: Option<i64>,
    /// Saved time for a reminder restored by Undo on this computer. Kept in
    /// the notice mark so Undo leaves the restored paper record untouched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    undo_origin_us: Option<i64>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Microseconds since the Unix epoch when the current reminder came into
/// being. It lives in the paper's metadata extra fields so it survives an
/// index rebuild and syncs with the Vault; older Ligpit rewrites keep it as an
/// unknown field.
pub(crate) const REMINDER_ORIGIN_FIELD: &str = "reminderOriginUs";

fn sanitize_origin_us(value: Option<i64>) -> Option<i64> {
    value.filter(|value| *value > 0)
}

pub(crate) fn reminder_origin_us(metadata: &Metadata) -> Option<i64> {
    metadata
        .extra
        .get(REMINDER_ORIGIN_FIELD)
        .and_then(serde_json::Value::as_i64)
        .and_then(|value| sanitize_origin_us(Some(value)))
}

pub(crate) fn set_reminder_origin_us(metadata: &mut Metadata, value: Option<i64>) {
    match sanitize_origin_us(value) {
        Some(value) => {
            metadata.extra.insert(
                REMINDER_ORIGIN_FIELD.to_string(),
                serde_json::Value::from(value),
            );
        }
        None => {
            metadata.extra.remove(REMINDER_ORIGIN_FIELD);
        }
    }
}

/// Stamps a new origin when a reminder begins or its due date changes. A
/// reminder that already existed for the same due date keeps its saved time.
pub(crate) fn ensure_reminder_origin_us(
    metadata: &mut Metadata,
    previous_active_same_due: bool,
    now_us: i64,
) {
    let active =
        matches!(metadata.state.as_str(), "pending" | "snoozed") && metadata.due_date.is_some();
    if !active {
        set_reminder_origin_us(metadata, None);
        return;
    }
    if !previous_active_same_due || reminder_origin_us(metadata).is_none() {
        set_reminder_origin_us(metadata, Some(now_us));
    }
}

/// Stamps or clears the saved time when Undo restores a reminder.
pub(crate) fn restore_reminder_origin_us(metadata: &mut Metadata, now_us: Option<i64>) {
    let active =
        matches!(metadata.state.as_str(), "pending" | "snoozed") && metadata.due_date.is_some();
    if active {
        set_reminder_origin_us(metadata, now_us);
    } else {
        set_reminder_origin_us(metadata, None);
    }
}

pub(crate) fn timestamp_us(now: DateTime<FixedOffset>) -> i64 {
    now.timestamp_micros().max(1)
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
struct FolderLedger {
    #[serde(default)]
    notices_started: bool,
    #[serde(default)]
    announced: BTreeMap<String, NoticeMark>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct NoticeLedgerFile {
    version: u32,
    #[serde(default)]
    folders: BTreeMap<String, FolderLedger>,
}

impl NoticeLedgerFile {
    fn empty() -> Self {
        Self {
            version: NOTICE_LEDGER_VERSION,
            folders: BTreeMap::new(),
        }
    }
}

struct LoadedNoticeLedger {
    ledger: FolderLedger,
    file: NoticeLedgerFile,
    key: String,
    can_save: bool,
    upgrade: bool,
}

impl LoadedNoticeLedger {
    fn fresh(key: &str, notices_started: bool) -> Self {
        let folder = FolderLedger {
            notices_started,
            announced: BTreeMap::new(),
        };
        let mut file = NoticeLedgerFile::empty();
        file.folders.insert(key.to_string(), folder.clone());
        Self {
            ledger: folder,
            file,
            key: key.to_string(),
            can_save: true,
            upgrade: false,
        }
    }
}

fn folder_key(vault: &Path) -> String {
    let canonical = fs::canonicalize(vault).unwrap_or_else(|_| vault.to_path_buf());
    let text = canonical.to_string_lossy();
    hex_digest(text.as_bytes())
}

fn notice_ledger_path(app_data: &Path) -> PathBuf {
    app_data.join(NOTICE_LEDGER_FILE)
}

#[derive(Deserialize)]
struct LegacyNoticeLedger {
    #[allow(dead_code)]
    version: u32,
    #[serde(default)]
    announced: BTreeMap<String, NoticeMark>,
}

impl FolderLedger {
    /// Loads the current folder's section from the app data ledger without
    /// letting a damaged or unavailable file stop reminders. A damaged or
    /// oversized regular file is moved aside so a new ledger can be written;
    /// newer versions, links, folders and read errors are left completely
    /// untouched and only disable saving for this pass.
    fn load_for_session(app_data: &Path, vault: &Path) -> LoadedNoticeLedger {
        let key = folder_key(vault);
        let path = notice_ledger_path(app_data);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return LoadedNoticeLedger::fresh(&key, false);
            }
            Err(_) => {
                let mut loaded = LoadedNoticeLedger::fresh(&key, true);
                loaded.can_save = false;
                return loaded;
            }
        };
        if !meta.file_type().is_file() || meta.file_type().is_symlink() {
            let mut loaded = LoadedNoticeLedger::fresh(&key, true);
            loaded.can_save = false;
            return loaded;
        }
        if meta.len() > MAX_NOTICE_LEDGER_BYTES {
            return set_aside_damaged_ledger(app_data, &path, &key);
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(_) => {
                let mut loaded = LoadedNoticeLedger::fresh(&key, true);
                loaded.can_save = false;
                return loaded;
            }
        };
        let value: serde_json::Value = match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(_) => return set_aside_damaged_ledger(app_data, &path, &key),
        };
        let version = value
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        if version > u64::from(NOTICE_LEDGER_VERSION) {
            let mut loaded = LoadedNoticeLedger::fresh(&key, true);
            loaded.can_save = false;
            return loaded;
        }
        if version == u64::from(LEGACY_NOTICE_LEDGER_VERSION) {
            let legacy: LegacyNoticeLedger = match serde_json::from_value(value) {
                Ok(legacy) => legacy,
                Err(_) => return set_aside_damaged_ledger(app_data, &path, &key),
            };
            let mut announced = legacy.announced;
            for mark in announced.values_mut() {
                if mark.due_announced && mark.announced_leads.is_empty() {
                    mark.legacy_all_leads = true;
                }
            }
            let folder = FolderLedger {
                notices_started: true,
                announced,
            };
            let mut file = NoticeLedgerFile::empty();
            file.folders.insert(key.clone(), folder.clone());
            return LoadedNoticeLedger {
                ledger: folder,
                file,
                key,
                can_save: true,
                upgrade: true,
            };
        }
        if version != u64::from(NOTICE_LEDGER_VERSION) {
            return set_aside_damaged_ledger(app_data, &path, &key);
        }
        let file: NoticeLedgerFile = match serde_json::from_value(value) {
            Ok(file) => file,
            Err(_) => return set_aside_damaged_ledger(app_data, &path, &key),
        };
        let mut ledger = file.folders.get(&key).cloned().unwrap_or_default();
        let mut normalized = false;
        for mark in ledger.announced.values_mut() {
            if mark.due_announced
                && mark.announced_leads.is_empty()
                && !mark.legacy_all_leads
                && mark.snooze_announced.is_none()
                && mark.fallback_origin_us.is_none()
            {
                mark.legacy_all_leads = true;
                normalized = true;
            }
        }
        LoadedNoticeLedger {
            ledger,
            file,
            key,
            can_save: true,
            upgrade: normalized,
        }
    }

    fn save(
        &self,
        app_data: &Path,
        mut file: NoticeLedgerFile,
        key: &str,
    ) -> Result<(), ReminderError> {
        fsops::ensure_dir(app_data)
            .map_err(|error| ReminderError::NoticeStore(error.to_string()))?;
        file.version = NOTICE_LEDGER_VERSION;
        file.folders.insert(key.to_string(), self.clone());
        let mut bytes = serde_json::to_vec_pretty(&file)
            .map_err(|error| ReminderError::NoticeStore(error.to_string()))?;
        bytes.push(b'\n');
        let path = notice_ledger_path(app_data);
        metadata::atomic_replace_file(&path, &bytes)?;
        Ok(())
    }
}

fn set_aside_damaged_ledger(app_data: &Path, path: &Path, key: &str) -> LoadedNoticeLedger {
    if !set_aside_notice_ledger(path) {
        let mut loaded = LoadedNoticeLedger::fresh(key, true);
        loaded.can_save = false;
        return loaded;
    }
    let empty = LoadedNoticeLedger::fresh(key, true);
    let can_save = empty
        .ledger
        .save(app_data, empty.file.clone(), &empty.key)
        .is_ok();
    LoadedNoticeLedger {
        ledger: empty.ledger,
        file: empty.file,
        key: empty.key,
        can_save,
        upgrade: false,
    }
}

static LAST_SET_ASIDE_STAMP: AtomicU64 = AtomicU64::new(0);

fn next_set_aside_stamp() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_nanos()).ok())
        .unwrap_or_default();
    let mut previous = LAST_SET_ASIDE_STAMP.load(Ordering::Relaxed);
    loop {
        let candidate = now.max(previous.saturating_add(1));
        match LAST_SET_ASIDE_STAMP.compare_exchange_weak(
            previous,
            candidate,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return candidate,
            Err(actual) => previous = actual,
        }
    }
}

fn set_aside_notice_ledger(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    for _ in 0..8 {
        let stamp = next_set_aside_stamp();
        let nonce: u32 = rand::random();
        let name = format!("{NOTICE_LEDGER_FILE}.corrupt-{stamp:016x}-{nonce:08x}");
        let target = parent.join(&name);
        if fs::symlink_metadata(&target).is_ok() {
            continue;
        }
        match fsops::move_into_dir(path, parent, &name) {
            Ok(published) => {
                prune_notice_set_asides(parent, &published.path);
                return true;
            }
            Err(_) => return false,
        }
    }
    false
}

fn is_own_notice_set_aside(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix(NOTICE_LEDGER_FILE)
        .and_then(|rest| rest.strip_prefix(".corrupt-"))
    else {
        return false;
    };
    let bytes = rest.as_bytes();
    bytes.len() == 25
        && bytes[..16]
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        && bytes[16] == b'-'
        && bytes[17..]
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Keeps the newly set-aside file plus the two newest older ones that match
/// our exact own filename pattern. Anything else, including lookalikes and
/// non-regular entries, is never touched.
fn prune_notice_set_asides(parent: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    let mut ours = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !is_own_notice_set_aside(name) {
            continue;
        }
        let entry_path = entry.path();
        if entry_path == keep {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&entry_path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        ours.push((name.to_string(), entry_path));
    }
    ours.sort_by(|left, right| right.0.cmp(&left.0));
    for (_, old_path) in ours.into_iter().skip(2) {
        let _ = fs::remove_file(old_path);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReminderSnapshot {
    due_date: Option<String>,
    reminder_note: Option<String>,
    state: String,
    snoozed_until: Option<String>,
    origin_us: Option<i64>,
}

impl ReminderSnapshot {
    fn from_metadata(metadata: &Metadata) -> Self {
        Self {
            due_date: metadata.due_date.clone(),
            reminder_note: metadata.reminder_note.clone(),
            state: metadata.state.clone(),
            snoozed_until: metadata.snoozed_until.clone(),
            origin_us: reminder_origin_us(metadata),
        }
    }

    fn apply(&self, metadata: &mut Metadata) {
        metadata.due_date = self.due_date.clone();
        metadata.reminder_note = self.reminder_note.clone();
        metadata.state = self.state.clone();
        metadata.snoozed_until = self.snoozed_until.clone();
        set_reminder_origin_us(metadata, self.origin_us);
    }
}

#[derive(Clone)]
struct SnoozeSnapshot {
    reminder: ReminderSnapshot,
    mark: Option<NoticeMark>,
}

struct OpenedNoticeLedger {
    ledger: FolderLedger,
    file: NoticeLedgerFile,
    key: String,
    can_save: bool,
    needs_save: bool,
}

#[derive(Clone)]
struct LivePaper {
    path: String,
    title: String,
    shelf: Option<String>,
    metadata: Option<Metadata>,
}

pub struct Reminders {
    vault: PathBuf,
    app_data: PathBuf,
    papers: Option<Arc<dyn Papers>>,
    search: Option<Arc<PathSearch>>,
    done_undo: HashMap<String, ReminderSnapshot>,
    snooze_undo: HashMap<String, SnoozeSnapshot>,
    notice_marks: BTreeMap<String, NoticeMark>,
    cleared_notice_marks: BTreeSet<String>,
    notices_started_memory: bool,
    last_tick_utc: Option<DateTime<Utc>>,
}

impl Reminders {
    pub fn new(vault: impl Into<PathBuf>) -> Self {
        let vault = vault.into();
        let app_data = vault.clone();
        Self::with_app_data(vault, app_data)
    }

    pub fn with_app_data(vault: impl Into<PathBuf>, app_data: impl Into<PathBuf>) -> Self {
        Self {
            vault: vault.into(),
            app_data: app_data.into(),
            papers: None,
            search: None,
            done_undo: HashMap::new(),
            snooze_undo: HashMap::new(),
            notice_marks: BTreeMap::new(),
            cleared_notice_marks: BTreeSet::new(),
            notices_started_memory: false,
            last_tick_utc: None,
        }
    }

    pub fn with_papers(vault: impl Into<PathBuf>, papers: impl Papers + 'static) -> Self {
        let vault = vault.into();
        let app_data = vault.clone();
        Self::with_app_data_and_papers(vault, app_data, papers)
    }

    pub fn with_app_data_and_papers(
        vault: impl Into<PathBuf>,
        app_data: impl Into<PathBuf>,
        papers: impl Papers + 'static,
    ) -> Self {
        let gates = Arc::new(Gates::new());
        Self::with_app_data_papers_and_gates(vault, app_data, Arc::new(papers), gates)
    }

    pub(crate) fn with_app_data_papers_and_gates(
        vault: impl Into<PathBuf>,
        app_data: impl Into<PathBuf>,
        papers: Arc<dyn Papers>,
        gates: Arc<Gates>,
    ) -> Self {
        let vault = vault.into();
        let search = Arc::new(PathSearch::new(vault.clone(), Arc::clone(&papers), gates));
        Self {
            vault,
            app_data: app_data.into(),
            papers: Some(papers),
            search: Some(search),
            done_undo: HashMap::new(),
            snooze_undo: HashMap::new(),
            notice_marks: BTreeMap::new(),
            cleared_notice_marks: BTreeSet::new(),
            notices_started_memory: false,
            last_tick_utc: None,
        }
    }

    pub(crate) fn search_handle(&self) -> Option<Arc<PathSearch>> {
        self.search.as_ref().map(Arc::clone)
    }

    /// How long the timer should wait before waking to retry a pending search.
    pub(crate) fn search_retry_wait(&self) -> Option<Duration> {
        self.search.as_ref().and_then(|search| search.retry_wait())
    }

    pub(crate) fn stop_search(&self) {
        if let Some(search) = &self.search {
            search.stop();
        }
    }

    pub fn forget_missing_searches(&self) {
        if let Some(search) = &self.search {
            search.forget_missing();
        }
    }

    pub fn vault(&self) -> &Path {
        &self.vault
    }

    pub fn coming_up(&self, today: NaiveDate) -> Result<Vec<ReminderRow>, ReminderError> {
        let horizon = today
            .checked_add_days(Days::new(COMING_UP_DAYS))
            .unwrap_or(NaiveDate::MAX);
        self.open_reminders(today, Some(horizon))
    }

    /// Every open reminder, however far off, in the same order as Coming Up.
    pub fn list_reminders(&self, today: NaiveDate) -> Result<Vec<ReminderRow>, ReminderError> {
        self.open_reminders(today, None)
    }

    fn open_reminders(
        &self,
        today: NaiveDate,
        horizon: Option<NaiveDate>,
    ) -> Result<Vec<ReminderRow>, ReminderError> {
        let loaded = load_papers_for_coming_up(
            &self.vault,
            self.papers.as_deref(),
            self.search.as_ref(),
            today,
            horizon,
        )?;
        let mut rows = Vec::new();
        for (sha256, paper) in loaded {
            let Some(metadata) = paper.metadata else {
                continue;
            };
            if !matches!(metadata.state.as_str(), "pending" | "snoozed") {
                continue;
            }
            let Some(due_date) = metadata.due_date.as_deref().and_then(parse_date) else {
                continue;
            };
            let snoozed_until = metadata.snoozed_until.as_deref().and_then(parse_date);
            if metadata.state == "snoozed" {
                if let Some(until) = snoozed_until {
                    if until > today {
                        continue;
                    }
                }
            }
            let in_window = match horizon {
                Some(horizon) => {
                    due_date <= horizon
                        || (metadata.state == "snoozed"
                            && snoozed_until.is_some_and(|until| until <= horizon))
                }
                None => true,
            };
            if !in_window {
                continue;
            }
            rows.push(ReminderRow {
                sha256,
                path: paper.path,
                title: paper.title,
                shelf: paper.shelf,
                due_date,
                state: metadata.state,
                note: metadata.reminder_note,
            });
        }
        rows.sort_by(|left, right| {
            let left_overdue = left.due_date < today;
            let right_overdue = right.due_date < today;
            right_overdue
                .cmp(&left_overdue)
                .then_with(|| left.due_date.cmp(&right.due_date))
                .then_with(|| left.sha256.cmp(&right.sha256))
                .then_with(|| left.path.cmp(&right.path))
        });
        Ok(rows)
    }

    pub fn set_reminder(
        &mut self,
        sha256: &str,
        due_date: NaiveDate,
        note: Option<&str>,
    ) -> Result<(), ReminderError> {
        self.set_reminder_inner(sha256, due_date, note, None)
    }

    /// Sets a reminder with the session clock's saved time, so a date set
    /// after its lead already passed stays silent from the start.
    pub fn set_reminder_at(
        &mut self,
        sha256: &str,
        due_date: NaiveDate,
        note: Option<&str>,
        now: DateTime<FixedOffset>,
    ) -> Result<(), ReminderError> {
        self.set_reminder_inner(sha256, due_date, note, Some(timestamp_us(now)))
    }

    fn set_reminder_inner(
        &mut self,
        sha256: &str,
        due_date: NaiveDate,
        note: Option<&str>,
        origin_now_us: Option<i64>,
    ) -> Result<(), ReminderError> {
        if !metadata::is_valid_sha256(sha256) {
            return Err(MetadataError::InvalidHash.into());
        }
        let existing = metadata::read_metadata(&self.vault, sha256)?;
        let mut record = existing;
        let mut live_path = None;
        if let Some(index) = self.papers.as_deref() {
            let metadata_path = record
                .as_ref()
                .map(|current| current.last_known_rel_path.as_str());
            live_path = resolve_indexed_path(&self.vault, index, sha256, metadata_path, None);
            if live_path.is_none() {
                if let Some(search) = &self.search {
                    if let Some(indexed_path) = index.path_for(sha256) {
                        let mut old_paths = vec![indexed_path];
                        if let Some(path) = metadata_path {
                            if !old_paths.iter().any(|old| old == path) {
                                old_paths.push(path.to_string());
                            }
                        }
                        let sizes = index.sizes_for(sha256);
                        if !sizes.is_empty() {
                            live_path = search.locate_one(sha256, sizes, old_paths);
                        }
                    }
                }
            }
            if live_path.is_none() {
                return Err(ReminderError::PaperNotFound);
            }
        } else {
            if let Some(current) = &record {
                let path = self.vault.join(&current.last_known_rel_path);
                if is_regular_file(&path) {
                    live_path = Some(current.last_known_rel_path.clone());
                }
            }
            if live_path.is_none() {
                let mut papers = load_live_papers(&self.vault)?;
                let paper = papers.remove(sha256).ok_or(ReminderError::PaperNotFound)?;
                live_path = Some(paper.path);
                if let Some(updated) = paper.metadata {
                    record = Some(updated);
                }
            }
        }
        let path = live_path.expect("a live path was found");
        let mut record = record.unwrap_or_else(|| Metadata::new(sha256, path.clone()));
        let previous_due = record.due_date.clone();
        let previous_state = record.state.clone();
        let due_key = format_date(due_date);
        record.last_known_rel_path = path;
        record.due_date = Some(due_key.clone());
        record.reminder_note = note
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        record.state = "pending".to_string();
        record.snoozed_until = None;
        let previous_active_same_due = matches!(previous_state.as_str(), "pending" | "snoozed")
            && previous_due.as_deref() == Some(due_key.as_str());
        if let Some(now_us) = origin_now_us {
            if !previous_active_same_due || reminder_origin_us(&record).is_none() {
                set_reminder_origin_us(&mut record, Some(now_us));
            }
        } else if !previous_active_same_due || reminder_origin_us(&record).is_none() {
            // Direct callers have no session clock; keep their reminders open
            // to catch-up like older Ligpit did. The app's command always
            // supplies the clock and stamps the real saved time.
            set_reminder_origin_us(&mut record, Some(1));
        }
        metadata::write_metadata(&self.vault, &record)?;
        self.done_undo.remove(sha256);
        self.snooze_undo.remove(sha256);
        if previous_due.as_deref() != Some(due_key.as_str())
            || matches!(previous_state.as_str(), "done" | "none")
        {
            let _ = self.clear_notice_mark(sha256);
        }
        Ok(())
    }

    /// Clears the reminder's date, note and snooze and sets its state to `none`.
    pub fn remove_reminder(&mut self, sha256: &str) -> Result<(), ReminderError> {
        if !metadata::is_valid_sha256(sha256) {
            return Err(MetadataError::InvalidHash.into());
        }
        let mut record = self.load_reminder(sha256)?;
        if record.state == "none"
            && record.due_date.is_none()
            && record.reminder_note.is_none()
            && record.snoozed_until.is_none()
        {
            return Err(ReminderError::NoReminder);
        }
        record.due_date = None;
        record.reminder_note = None;
        record.snoozed_until = None;
        record.state = "none".to_string();
        set_reminder_origin_us(&mut record, None);
        metadata::write_metadata(&self.vault, &record)?;
        self.done_undo.remove(sha256);
        self.snooze_undo.remove(sha256);
        self.clear_notice_mark(sha256)?;
        Ok(())
    }

    pub fn snooze_reminder(
        &mut self,
        sha256: &str,
        today: NaiveDate,
        until: NaiveDate,
    ) -> Result<(), ReminderError> {
        if until <= today {
            return Err(ReminderError::InvalidSnoozeDate);
        }
        let mut record = self.load_reminder(sha256)?;
        if record.due_date.is_none() || !matches!(record.state.as_str(), "pending" | "snoozed") {
            return Err(ReminderError::NoReminder);
        }
        let snapshot = ReminderSnapshot::from_metadata(&record);
        let due_key = record.due_date.clone().unwrap_or_default();
        let opened = self.open_notice_ledger();
        let prior_mark = opened.ledger.announced.get(sha256).cloned();
        record.state = "snoozed".to_string();
        record.snoozed_until = Some(format_date(until));
        metadata::write_metadata(&self.vault, &record)?;

        let mut new_mark = prior_mark.clone().unwrap_or_default();
        if new_mark.due_date.as_deref() != Some(due_key.as_str()) {
            new_mark = NoticeMark {
                due_date: Some(due_key),
                ..NoticeMark::default()
            };
        }
        new_mark.snooze_announced = None;
        let mark_changed = (prior_mark.is_some() || new_mark.due_announced)
            && prior_mark.as_ref() != Some(&new_mark);
        let OpenedNoticeLedger {
            mut ledger,
            file,
            key,
            can_save,
            needs_save,
        } = opened;
        if mark_changed {
            self.put_notice_mark(&mut ledger, sha256.to_string(), new_mark);
        }
        self.save_notice_ledger(&ledger, file, &key, can_save, needs_save || mark_changed);
        self.snooze_undo.insert(
            sha256.to_string(),
            SnoozeSnapshot {
                reminder: snapshot,
                mark: prior_mark,
            },
        );
        Ok(())
    }

    pub fn done_reminder(&mut self, sha256: &str) -> Result<(), ReminderError> {
        let mut record = self.load_reminder(sha256)?;
        if record.state == "done" {
            if record.due_date.is_none() {
                return Err(ReminderError::NoReminder);
            }
            self.clear_notice_mark(sha256)?;
            return Ok(());
        }
        if record.due_date.is_none() || !matches!(record.state.as_str(), "pending" | "snoozed") {
            return Err(ReminderError::NoReminder);
        }
        let snapshot = ReminderSnapshot::from_metadata(&record);
        record.state = "done".to_string();
        set_reminder_origin_us(&mut record, None);
        metadata::write_metadata(&self.vault, &record)?;
        self.done_undo.insert(sha256.to_string(), snapshot);
        self.clear_notice_mark(sha256)?;
        Ok(())
    }

    pub fn undo_done(&mut self, sha256: &str) -> Result<(), ReminderError> {
        self.undo_done_inner(sha256, None)
    }

    pub fn undo_done_at(
        &mut self,
        sha256: &str,
        now: DateTime<FixedOffset>,
    ) -> Result<(), ReminderError> {
        self.undo_done_inner(sha256, Some(now))
    }

    fn undo_done_inner(
        &mut self,
        sha256: &str,
        origin_now: Option<DateTime<FixedOffset>>,
    ) -> Result<(), ReminderError> {
        let record = self.load_reminder(sha256)?;
        if let Some(snapshot) = self.done_undo.get(sha256).cloned() {
            let mut restored = record;
            snapshot.apply(&mut restored);
            if origin_now.is_none() {
                restore_reminder_origin_us(&mut restored, None);
            }
            metadata::write_metadata(&self.vault, &restored)?;
            self.done_undo.remove(sha256);
            match origin_now {
                Some(now) => self.reset_mark_for_undo(sha256, now),
                None => self.clear_notice_mark(sha256)?,
            }
            return Ok(());
        }
        if record.state != "done" || record.due_date.is_none() {
            return Err(ReminderError::NothingToUndo);
        }
        let mut restored = record;
        restored.state = if restored.snoozed_until.is_some() {
            "snoozed".to_string()
        } else {
            "pending".to_string()
        };
        if origin_now.is_none() {
            restore_reminder_origin_us(&mut restored, None);
        }
        metadata::write_metadata(&self.vault, &restored)?;
        match origin_now {
            Some(now) => self.reset_mark_for_undo(sha256, now),
            None => self.clear_notice_mark(sha256)?,
        }
        Ok(())
    }

    pub fn undo_snooze(&mut self, sha256: &str) -> Result<(), ReminderError> {
        self.undo_snooze_inner(sha256, None)
    }

    pub fn undo_snooze_at(
        &mut self,
        sha256: &str,
        now: DateTime<FixedOffset>,
    ) -> Result<(), ReminderError> {
        self.undo_snooze_inner(sha256, Some(now))
    }

    fn undo_snooze_inner(
        &mut self,
        sha256: &str,
        origin_now: Option<DateTime<FixedOffset>>,
    ) -> Result<(), ReminderError> {
        let record = self.load_reminder(sha256)?;
        if record.state != "snoozed" {
            return Err(ReminderError::NothingToUndo);
        }
        let Some(snapshot) = self.snooze_undo.get(sha256).cloned() else {
            return Err(ReminderError::NothingToUndo);
        };
        let mut restored = record;
        snapshot.reminder.apply(&mut restored);
        if origin_now.is_none() {
            restore_reminder_origin_us(&mut restored, None);
        }
        let restored_due_key = restored.due_date.clone();
        metadata::write_metadata(&self.vault, &restored)?;

        let OpenedNoticeLedger {
            mut ledger,
            file,
            key,
            can_save,
            needs_save,
        } = self.open_notice_ledger();
        let current_mark = ledger.announced.get(sha256).cloned();
        let mut restored_mark = snapshot.mark.unwrap_or_default();
        if let Some(current) = &current_mark {
            let same_due_date = restored_mark.due_date.is_none()
                || restored_mark.due_date.as_deref() == current.due_date.as_deref();
            if same_due_date {
                restored_mark.due_date = current.due_date.clone();
                restored_mark.due_announced |= current.due_announced;
                for lead in &current.announced_leads {
                    if !restored_mark.announced_leads.contains(lead) {
                        restored_mark.announced_leads.push(lead.clone());
                    }
                }
                restored_mark.legacy_all_leads |= current.legacy_all_leads;
            }
            restored_mark.fallback_origin_us = restored_mark
                .fallback_origin_us
                .or(current.fallback_origin_us);
            if current.undo_origin_us.is_some() {
                restored_mark.undo_origin_us = current.undo_origin_us;
            }
        }
        if let Some(now) = origin_now {
            restored_mark.undo_origin_us = Some(timestamp_us(now));
            if restored_mark.due_date.is_none() {
                restored_mark.due_date = restored_due_key;
            }
        }
        let restored_mark = if restored_mark.due_date.is_some()
            || restored_mark.due_announced
            || restored_mark.snooze_announced.is_some()
            || restored_mark.undo_origin_us.is_some()
        {
            Some(restored_mark)
        } else {
            None
        };
        let changed = if current_mark != restored_mark {
            match restored_mark {
                Some(mark) => {
                    self.put_notice_mark(&mut ledger, sha256.to_string(), mark);
                }
                None => {
                    self.remove_notice_mark(&mut ledger, sha256);
                }
            }
            true
        } else {
            false
        };
        self.save_notice_ledger(&ledger, file, &key, can_save, needs_save || changed);
        self.snooze_undo.remove(sha256);
        Ok(())
    }

    /// Checks which reminders need a notice for `now` and hands them to
    /// `notifier`. Each configured lead time is announced once per due date,
    /// so "3 days before" and "on the day" are separate notices. A paper is
    /// also announced once when its snooze ends.
    pub fn tick(
        &mut self,
        now: DateTime<FixedOffset>,
        notifier: &mut dyn Notifier,
    ) -> Result<TickReport, ReminderError> {
        let plan = self.prepare_tick(now)?;
        let mut delivered = Vec::with_capacity(plan.batches.len());
        for batch in &plan.batches {
            delivered.push(notifier.notify(&batch.notice));
        }
        self.finish_tick(plan, &delivered, false)
    }

    fn prepare_tick(&mut self, now: DateTime<FixedOffset>) -> Result<PreparedTick, ReminderError> {
        if let Some(search) = &self.search {
            search.start_pending_retry();
        }
        let today = now.date_naive();
        let time = (now.hour(), now.minute(), now.second());
        let utc = now.with_timezone(&Utc);
        let long_break = match self.last_tick_utc {
            Some(previous) => {
                utc.signed_duration_since(previous).num_seconds() > LONG_BREAK_SECONDS
            }
            None => false,
        };
        let times = load_settings(&self.app_data).settings.times;
        let (loaded, open_hashes) = match self.papers.as_deref() {
            Some(index) => match index.open_reminders() {
                Some(rows) => {
                    let open_hashes: BTreeSet<String> =
                        rows.iter().map(|row| row.sha256.clone()).collect();
                    let widest = times.widest_days();
                    let candidates: Vec<&IndexReminder> = rows
                        .iter()
                        .filter(|row| index_row_could_fire(row, today, time, widest))
                        .collect();
                    let loaded =
                        load_index_papers(&self.vault, index, self.search.as_ref(), &candidates)?;
                    (loaded, open_hashes)
                }
                None => {
                    let loaded =
                        load_reminder_papers(&self.vault, Some(index), self.search.as_ref())?;
                    let open_hashes = loaded.keys().cloned().collect();
                    (loaded, open_hashes)
                }
            },
            None => {
                let loaded = load_reminder_papers(&self.vault, None, None)?;
                let open_hashes = loaded.keys().cloned().collect();
                (loaded, open_hashes)
            }
        };
        let OpenedNoticeLedger {
            mut ledger,
            file,
            key,
            can_save,
            needs_save,
        } = self.open_notice_ledger();
        let mut ledger_changed = needs_save;
        let pruned_shas: Vec<String> = ledger
            .announced
            .keys()
            .filter(|sha256| !open_hashes.contains(*sha256))
            .cloned()
            .collect();
        for sha256 in pruned_shas {
            if self.remove_notice_mark(&mut ledger, &sha256) {
                ledger_changed = true;
            }
        }

        let mut candidates: Vec<(NoticeItem, String, NoticeMark, PaperCheck)> = Vec::new();
        let mut quiet_marks: Vec<(String, NoticeMark, PaperCheck)> = Vec::new();
        for (sha256, paper) in loaded {
            let Some(metadata) = paper.metadata.as_ref() else {
                continue;
            };
            if !matches!(metadata.state.as_str(), "pending" | "snoozed") {
                continue;
            }
            let Some(due_date) = metadata.due_date.as_deref().and_then(parse_date) else {
                continue;
            };
            let snoozed_until = if metadata.state == "snoozed" {
                metadata.snoozed_until.as_deref().and_then(parse_date)
            } else {
                None
            };
            let due_key = format_date(due_date);
            let mark = ledger.announced.get(&sha256).cloned().unwrap_or_default();
            let check = PaperCheck {
                due_key,
                state: metadata.state.clone(),
                snoozed_until: metadata.snoozed_until.clone(),
            };
            let kind = reminder_kind(&paper);
            let leads = times.for_kind(kind);
            let decision = decide_paper(
                &DecisionPaper {
                    due_date,
                    state: metadata.state.as_str(),
                    snoozed_until,
                    saved_origin_us: reminder_origin_us(metadata),
                    leads,
                },
                &mark,
                now,
            );
            if let Some(quiet) = decision.quiet_mark {
                if ledger.announced.get(&sha256) != Some(&quiet) {
                    quiet_marks.push((sha256.clone(), quiet, check.clone()));
                }
            }
            if let Some(notice_mark) = decision.notice_mark {
                candidates.push((
                    NoticeItem {
                        sha256: sha256.clone(),
                        title: paper.title.clone(),
                        due_date,
                        overdue: due_date < today,
                    },
                    sha256,
                    notice_mark,
                    check,
                ));
            }
        }
        candidates.sort_by(|left, right| {
            right
                .0
                .overdue
                .cmp(&left.0.overdue)
                .then_with(|| left.0.due_date.cmp(&right.0.due_date))
                .then_with(|| left.0.sha256.cmp(&right.0.sha256))
        });

        let summarize = candidates.len() > 2 || (long_break && candidates.len() > 1);
        let mut batches = Vec::new();
        if !candidates.is_empty() {
            if summarize {
                let items: Vec<NoticeItem> = candidates
                    .iter()
                    .map(|(item, _, _, _)| item.clone())
                    .collect();
                let marks = candidates
                    .iter()
                    .map(|(_, sha, mark, check)| (sha.clone(), mark.clone(), (*check).clone()))
                    .collect();
                batches.push(TickBatch {
                    notice: summary_notice(&items, today),
                    marks,
                });
            } else {
                for (item, sha256, mark, check) in candidates {
                    batches.push(TickBatch {
                        notice: single_notice(item, today),
                        marks: vec![(sha256, mark, check)],
                    });
                }
            }
        }
        Ok(PreparedTick {
            today,
            utc,
            batches,
            quiet_marks,
            ledger,
            file,
            key,
            can_save,
            ledger_changed,
        })
    }

    fn finish_tick(
        &mut self,
        mut plan: PreparedTick,
        delivered: &[bool],
        confirm: bool,
    ) -> Result<TickReport, ReminderError> {
        let mut report = TickReport::default();
        for (sha256, mark, check) in &plan.quiet_marks {
            if confirm && !self.paper_still_matches(sha256, check) {
                continue;
            }
            if plan.ledger.announced.get(sha256) != Some(mark) {
                self.put_notice_mark(&mut plan.ledger, sha256.clone(), mark.clone());
                plan.ledger_changed = true;
            }
        }
        for (index, batch) in plan.batches.iter().enumerate() {
            if !delivered.get(index).copied().unwrap_or(false) {
                if confirm {
                    for (sha256, _, check) in &batch.marks {
                        if !self.paper_still_matches(sha256, check)
                            && self.remove_notice_mark(&mut plan.ledger, sha256)
                        {
                            plan.ledger_changed = true;
                        }
                    }
                }
                continue;
            }
            let mut delivered_marks = 0usize;
            for (sha256, mark, check) in &batch.marks {
                if confirm && !self.paper_still_matches(sha256, check) {
                    if self.remove_notice_mark(&mut plan.ledger, sha256) {
                        plan.ledger_changed = true;
                    }
                    continue;
                }
                self.put_notice_mark(&mut plan.ledger, sha256.clone(), mark.clone());
                delivered_marks += 1;
            }
            if delivered_marks > 0 {
                plan.ledger_changed = true;
                report.notices += 1;
                report.reminders += delivered_marks;
            }
        }
        self.save_notice_ledger(
            &plan.ledger,
            plan.file.clone(),
            &plan.key,
            plan.can_save,
            plan.ledger_changed,
        );
        self.last_tick_utc = Some(plan.utc);
        let _ = plan.today;
        Ok(report)
    }

    fn paper_still_matches(&self, sha256: &str, check: &PaperCheck) -> bool {
        match metadata::read_metadata(&self.vault, sha256) {
            Ok(Some(record)) => {
                record.state == check.state
                    && record.due_date.as_deref() == Some(check.due_key.as_str())
                    && record.snoozed_until == check.snoozed_until
            }
            _ => false,
        }
    }

    fn confirm_batch(&self, batch: &TickBatch) -> bool {
        batch
            .marks
            .iter()
            .all(|(sha256, _, check)| self.paper_still_matches(sha256, check))
    }

    fn backfill_notices(&mut self, now: DateTime<FixedOffset>) -> Result<(), ReminderError> {
        let mut plan = self.prepare_tick(now)?;
        for (sha256, mark, check) in &plan.quiet_marks {
            if !self.paper_still_matches(sha256, check) {
                continue;
            }
            if plan.ledger.announced.get(sha256) != Some(mark) {
                self.put_notice_mark(&mut plan.ledger, sha256.clone(), mark.clone());
                plan.ledger_changed = true;
            }
        }
        for batch in &plan.batches {
            for (sha256, mark, check) in &batch.marks {
                if !self.paper_still_matches(sha256, check) {
                    continue;
                }
                self.put_notice_mark(&mut plan.ledger, sha256.clone(), mark.clone());
            }
        }
        plan.ledger.notices_started = true;
        plan.ledger_changed = true;
        self.notices_started_memory = true;
        self.save_notice_ledger(
            &plan.ledger,
            plan.file.clone(),
            &plan.key,
            plan.can_save,
            plan.ledger_changed,
        );
        self.last_tick_utc = Some(plan.utc);
        Ok(())
    }

    /// Called when notices are first turned on for this folder. Times already
    /// reached are marked as announced silently; later leads still notify.
    pub fn ensure_notices_started(
        &mut self,
        now: DateTime<FixedOffset>,
    ) -> Result<bool, ReminderError> {
        let OpenedNoticeLedger {
            ledger,
            file,
            key,
            can_save,
            needs_save,
        } = self.open_notice_ledger();
        if ledger.notices_started {
            self.notices_started_memory = true;
            self.save_notice_ledger(&ledger, file, &key, can_save, needs_save);
            return Ok(false);
        }
        self.backfill_notices(now)?;
        Ok(true)
    }

    /// Turning notices back on after they were off uses the same rule as the
    /// first turn-on: every moment already reached is marked silently.
    pub fn notices_turned_on(&mut self, now: DateTime<FixedOffset>) -> Result<bool, ReminderError> {
        self.backfill_notices(now)?;
        Ok(true)
    }

    /// Turning notices off clears every folder's started flag so opening any
    /// folder after turn-on backfills the moments that passed while they were
    /// off, not only the folder that was open at turn-off.
    pub fn notices_turned_off(&mut self) {
        let OpenedNoticeLedger {
            mut ledger,
            mut file,
            key,
            can_save,
            needs_save,
        } = self.open_notice_ledger();
        self.notices_started_memory = false;
        let mut changed = ledger.notices_started;
        ledger.notices_started = false;
        for folder in file.folders.values_mut() {
            if folder.notices_started {
                folder.notices_started = false;
                changed = true;
            }
        }
        self.save_notice_ledger(&ledger, file, &key, can_save, needs_save || changed);
    }

    /// The next local moment any open paper can be due a notice, or `None`
    /// when nothing future is open. It never hashes papers and never notifies.
    pub fn next_due_moment(
        &mut self,
        now: DateTime<FixedOffset>,
        times: &ReminderTimes,
    ) -> Result<Option<DateTime<FixedOffset>>, ReminderError> {
        let today = now.date_naive();
        let widest = times.widest_days();
        let loaded = match self.papers.as_deref() {
            Some(index) => match index.open_reminders() {
                Some(rows) => {
                    let horizon = today
                        .checked_add_days(Days::new(u64::try_from(widest + 2).unwrap_or(0)))
                        .unwrap_or(NaiveDate::MAX);
                    let candidates: Vec<&IndexReminder> = rows
                        .iter()
                        .filter(|row| {
                            if row.state == "snoozed" {
                                return true;
                            }
                            parse_date(&row.due_date).is_some_and(|due| due <= horizon)
                        })
                        .collect();
                    load_index_papers(&self.vault, index, self.search.as_ref(), &candidates)?
                }
                None => load_reminder_papers(&self.vault, Some(index), self.search.as_ref())?,
            },
            None => load_reminder_papers(&self.vault, None, None)?,
        };
        let OpenedNoticeLedger { ledger, .. } = self.open_notice_ledger();
        let mut earliest: Option<DateTime<FixedOffset>> = None;
        for (sha256, paper) in loaded {
            let Some(metadata) = paper.metadata.as_ref() else {
                continue;
            };
            if !matches!(metadata.state.as_str(), "pending" | "snoozed") {
                continue;
            }
            let Some(due_date) = metadata.due_date.as_deref().and_then(parse_date) else {
                continue;
            };
            let snoozed_until = if metadata.state == "snoozed" {
                metadata.snoozed_until.as_deref().and_then(parse_date)
            } else {
                None
            };
            let mark = ledger.announced.get(&sha256).cloned().unwrap_or_default();
            let kind = reminder_kind(&paper);
            let decision = decide_paper(
                &DecisionPaper {
                    due_date,
                    state: metadata.state.as_str(),
                    snoozed_until,
                    saved_origin_us: reminder_origin_us(metadata),
                    leads: times.for_kind(kind),
                },
                &mark,
                now,
            );
            if decision.notice_mark.is_some() {
                earlier_moment(&mut earliest, now);
            } else if let Some(next) = decision.next_moment {
                earlier_moment(&mut earliest, if next <= now { now } else { next });
            }
        }
        Ok(earliest)
    }

    fn load_reminder(&self, sha256: &str) -> Result<Metadata, ReminderError> {
        metadata::read_metadata(&self.vault, sha256)?.ok_or(ReminderError::NoReminder)
    }

    fn open_notice_ledger(&mut self) -> OpenedNoticeLedger {
        let loaded = FolderLedger::load_for_session(&self.app_data, &self.vault);
        let mut ledger = loaded.ledger;
        let mut file = loaded.file;
        let mut needs_save = loaded.upgrade;
        if self.notices_started_memory && !ledger.notices_started {
            ledger.notices_started = true;
            needs_save = true;
        }
        if ledger.notices_started {
            self.notices_started_memory = true;
        }
        for (sha256, mark) in &self.notice_marks {
            if ledger.announced.get(sha256) != Some(mark) {
                ledger.announced.insert(sha256.clone(), mark.clone());
                needs_save = true;
            }
        }
        for sha256 in &self.cleared_notice_marks {
            if ledger.announced.remove(sha256).is_some() {
                needs_save = true;
            }
        }
        self.notice_marks = ledger.announced.clone();
        file.folders.insert(loaded.key.clone(), ledger.clone());
        OpenedNoticeLedger {
            ledger,
            file,
            key: loaded.key,
            can_save: loaded.can_save,
            needs_save,
        }
    }

    fn put_notice_mark(&mut self, ledger: &mut FolderLedger, sha256: String, mark: NoticeMark) {
        self.notice_marks.insert(sha256.clone(), mark.clone());
        self.cleared_notice_marks.remove(&sha256);
        ledger.announced.insert(sha256, mark);
    }

    fn remove_notice_mark(&mut self, ledger: &mut FolderLedger, sha256: &str) -> bool {
        let removed_from_ledger = ledger.announced.remove(sha256).is_some();
        let removed_from_memory = self.notice_marks.remove(sha256).is_some();
        if removed_from_ledger || removed_from_memory {
            self.cleared_notice_marks.insert(sha256.to_string());
        }
        removed_from_ledger
    }

    fn save_notice_ledger(
        &self,
        ledger: &FolderLedger,
        file: NoticeLedgerFile,
        key: &str,
        can_save: bool,
        changed: bool,
    ) {
        if changed && can_save {
            let _ = ledger.save(&self.app_data, file, key);
        }
    }

    fn clear_notice_mark(&mut self, sha256: &str) -> Result<(), ReminderError> {
        let OpenedNoticeLedger {
            mut ledger,
            file,
            key,
            can_save,
            needs_save,
        } = self.open_notice_ledger();
        let removed = self.remove_notice_mark(&mut ledger, sha256);
        self.save_notice_ledger(&ledger, file, &key, can_save, needs_save || removed);
        Ok(())
    }

    fn active_due_key(&self, sha256: &str) -> Option<String> {
        let record = metadata::read_metadata(&self.vault, sha256)
            .ok()
            .flatten()?;
        if !matches!(record.state.as_str(), "pending" | "snoozed") {
            return None;
        }
        record
            .due_date
            .as_deref()
            .and_then(parse_date)
            .map(format_date)
    }

    /// Records the Undo time as the restored reminder's saved start time in
    /// this computer's notice mark. Later leads still announce; leads whose
    /// moment already passed stay silent, and the paper record stays untouched.
    pub(crate) fn note_undo_origin(&mut self, sha256: &str, now: DateTime<FixedOffset>) {
        let Some(due_key) = self.active_due_key(sha256) else {
            return;
        };
        let now_us = timestamp_us(now);
        let OpenedNoticeLedger {
            mut ledger,
            file,
            key,
            can_save,
            needs_save,
        } = self.open_notice_ledger();
        let mut mark = ledger.announced.get(sha256).cloned().unwrap_or_default();
        if mark.due_date.as_deref() != Some(due_key.as_str()) {
            mark = NoticeMark {
                due_date: Some(due_key),
                ..NoticeMark::default()
            };
        }
        mark.undo_origin_us = Some(now_us);
        if ledger.announced.get(sha256) != Some(&mark) {
            self.put_notice_mark(&mut ledger, sha256.to_string(), mark);
            self.save_notice_ledger(&ledger, file, &key, can_save, true);
        } else if needs_save {
            self.save_notice_ledger(&ledger, file, &key, can_save, true);
        }
    }

    fn reset_mark_for_undo(&mut self, sha256: &str, now: DateTime<FixedOffset>) {
        let Some(due_key) = self.active_due_key(sha256) else {
            let _ = self.clear_notice_mark(sha256);
            return;
        };
        let mark = NoticeMark {
            due_date: Some(due_key),
            undo_origin_us: Some(timestamp_us(now)),
            ..NoticeMark::default()
        };
        let OpenedNoticeLedger {
            mut ledger,
            file,
            key,
            can_save,
            needs_save,
        } = self.open_notice_ledger();
        let changed = ledger.announced.get(sha256) != Some(&mark);
        if changed {
            self.put_notice_mark(&mut ledger, sha256.to_string(), mark);
        }
        if changed || needs_save {
            self.save_notice_ledger(&ledger, file, &key, can_save, true);
        }
    }
}

#[derive(Clone)]
struct PaperCheck {
    due_key: String,
    state: String,
    snoozed_until: Option<String>,
}

struct TickBatch {
    notice: Notice,
    marks: Vec<(String, NoticeMark, PaperCheck)>,
}

struct PreparedTick {
    today: NaiveDate,
    utc: DateTime<Utc>,
    batches: Vec<TickBatch>,
    quiet_marks: Vec<(String, NoticeMark, PaperCheck)>,
    ledger: FolderLedger,
    file: NoticeLedgerFile,
    key: String,
    can_save: bool,
    ledger_changed: bool,
}

fn reminder_kind(paper: &LivePaper) -> ReminderKind {
    let is_shelf = |name: &str| {
        paper.shelf.as_deref() == Some(name) || shelf_for_path(&paper.path).as_deref() == Some(name)
    };
    if is_shelf("Bills") {
        return ReminderKind::Bills;
    }
    if is_shelf("Warranties") {
        return ReminderKind::Warranties;
    }
    if is_shelf("IDs") {
        let item = paper
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.item.as_deref())
            .unwrap_or("");
        return if item.to_lowercase().contains("passport") {
            ReminderKind::Passports
        } else {
            ReminderKind::Ids
        };
    }
    if is_shelf("Medical") {
        return ReminderKind::Medical;
    }
    ReminderKind::Important
}

fn lead_key(lead: Lead) -> String {
    match lead {
        Lead::Days(days) => format!("days:{days}"),
        Lead::Months(months) => format!("months:{months}"),
    }
}

fn local_notice_moment(date: NaiveDate, offset: &FixedOffset) -> DateTime<FixedOffset> {
    let naive = date
        .and_hms_opt(NOTICE_HOUR, 0, 0)
        .unwrap_or_else(|| date.and_hms_opt(0, 0, 0).expect("midnight"));
    offset
        .from_local_datetime(&naive)
        .single()
        .unwrap_or_else(|| offset.from_utc_datetime(&naive))
}

struct DecisionPaper<'a> {
    due_date: NaiveDate,
    state: &'a str,
    snoozed_until: Option<NaiveDate>,
    saved_origin_us: Option<i64>,
    leads: &'a [Lead],
}

#[derive(Clone)]
struct PaperDecision {
    notice_mark: Option<NoticeMark>,
    quiet_mark: Option<NoticeMark>,
    next_moment: Option<DateTime<FixedOffset>>,
}

fn earlier_moment(earliest: &mut Option<DateTime<FixedOffset>>, candidate: DateTime<FixedOffset>) {
    *earliest = Some(match *earliest {
        Some(previous) => previous.min(candidate),
        None => candidate,
    });
}

/// The one place that decides whether a paper is announced now, whether its
/// saved mark changed without a notice, and when it can next need attention.
/// Both `prepare_tick` and `next_due_moment` call this, so the timer and the
/// tick can never disagree about a snooze, a pass or a lead.
fn decide_paper(
    paper: &DecisionPaper<'_>,
    saved_mark: &NoticeMark,
    now: DateTime<FixedOffset>,
) -> PaperDecision {
    let today = now.date_naive();
    let time = (now.hour(), now.minute(), now.second());
    let due_date = paper.due_date;
    let due_key = format_date(due_date);
    let mut mark = saved_mark.clone();
    // A clock set ahead, then corrected to the due date (or by more than a
    // month), must not use up the reminder. A short backward jump, such as
    // crossing time zones, keeps the mark.
    let reset_mark = mark.due_date.as_deref() != Some(due_key.as_str())
        || mark
            .announced_on
            .as_deref()
            .and_then(parse_date)
            .is_some_and(|announced_on| {
                announced_on > today
                    && (announced_on.signed_duration_since(today).num_days() > 30
                        || today == due_date)
            });
    if reset_mark {
        mark = NoticeMark {
            due_date: Some(due_key.clone()),
            ..NoticeMark::default()
        };
    }
    if mark.due_announced
        && mark.announced_leads.is_empty()
        && !mark.legacy_all_leads
        && mark.snooze_announced.is_none()
        && mark.fallback_origin_us.is_none()
        && mark.undo_origin_us.is_none()
    {
        mark.legacy_all_leads = true;
    }

    let now_us = timestamp_us(now);
    let mut origin_changed = false;
    let mut origin_us = match sanitize_origin_us(mark.undo_origin_us) {
        Some(origin) => origin,
        None => match sanitize_origin_us(paper.saved_origin_us) {
            Some(origin) => origin,
            None => match sanitize_origin_us(mark.fallback_origin_us) {
                Some(origin) => origin,
                None => {
                    mark.fallback_origin_us = Some(now_us);
                    if mark.due_date.as_deref() != Some(due_key.as_str()) {
                        mark.due_date = Some(due_key.clone());
                    }
                    origin_changed = true;
                    now_us
                }
            },
        },
    };
    // A clock that was set more than a day ahead leaves a saved, fallback or
    // Undo start time in the future. Replace it once in the notice mark with
    // the present time so earlier leads are not silenced forever. The paper
    // record stays untouched.
    if origin_us > now_us.saturating_add(MAX_FUTURE_ORIGIN_US) {
        origin_us = now_us;
        mark.undo_origin_us = Some(now_us);
        origin_changed = true;
    }
    // Save the origin learned or corrected even when no notice is shown now,
    // so a later late tick cannot announce old leads or correct it again.
    let quiet_mark = if origin_changed {
        Some(mark.clone())
    } else {
        None
    };

    if paper.state == "snoozed" {
        if let Some(until) = paper.snoozed_until {
            let until_key = format_date(until);
            if mark.snooze_announced.as_deref() != Some(until_key.as_str()) {
                let event = local_notice_moment(until, now.offset());
                if now < event {
                    return PaperDecision {
                        notice_mark: None,
                        quiet_mark,
                        next_moment: Some(event),
                    };
                }
                mark.due_announced = true;
                mark.announced_on = Some(format_date(today));
                mark.snooze_announced = Some(until_key);
                mark.legacy_all_leads = false;
                for lead in paper.leads {
                    let key = lead_key(*lead);
                    if mark.announced_leads.contains(&key) {
                        continue;
                    }
                    let announce_date = lead_date(due_date, *lead);
                    let moment = local_notice_moment(announce_date, now.offset());
                    let reached = today > announce_date
                        || (today == announce_date && time >= (NOTICE_HOUR, 0, 0));
                    if reached || moment.timestamp_micros() < origin_us {
                        mark.announced_leads.push(key);
                    }
                }
                mark.announced_leads.sort();
                return PaperDecision {
                    notice_mark: Some(mark),
                    quiet_mark,
                    next_moment: None,
                };
            }
            let snooze_active = until > today || (until == today && time < (NOTICE_HOUR, 0, 0));
            if snooze_active {
                return PaperDecision {
                    notice_mark: None,
                    quiet_mark,
                    next_moment: None,
                };
            }
        }
    }

    if paper.leads.is_empty() || mark.legacy_all_leads {
        return PaperDecision {
            notice_mark: None,
            quiet_mark,
            next_moment: None,
        };
    }

    let mut new_leads = Vec::new();
    let mut silent_leads = Vec::new();
    let mut earliest_future = None;
    for lead in paper.leads {
        let key = lead_key(*lead);
        if mark.announced_leads.contains(&key) {
            continue;
        }
        let announce_date = lead_date(due_date, *lead);
        let moment = local_notice_moment(announce_date, now.offset());
        // A lead whose moment was already before the reminder came into being
        // stays silent forever, even across restarts or index rebuilds. It is
        // recorded as accounted for so first turn-on still writes the mark.
        if moment.timestamp_micros() < origin_us {
            silent_leads.push(key);
            continue;
        }
        let reached =
            today > announce_date || (today == announce_date && time >= (NOTICE_HOUR, 0, 0));
        if reached {
            new_leads.push(key);
        } else if moment > now {
            earlier_moment(&mut earliest_future, moment);
        }
    }
    if !new_leads.is_empty() {
        mark.due_announced = true;
        mark.announced_on = Some(format_date(today));
        for key in silent_leads.into_iter().chain(new_leads) {
            if !mark.announced_leads.contains(&key) {
                mark.announced_leads.push(key);
            }
        }
        mark.announced_leads.sort();
        return PaperDecision {
            notice_mark: Some(mark),
            quiet_mark,
            next_moment: None,
        };
    }
    if !silent_leads.is_empty() {
        mark.due_announced = true;
        mark.announced_on = Some(format_date(today));
        for key in silent_leads {
            if !mark.announced_leads.contains(&key) {
                mark.announced_leads.push(key);
            }
        }
        mark.announced_leads.sort();
        return PaperDecision {
            notice_mark: None,
            quiet_mark: Some(mark),
            next_moment: earliest_future,
        };
    }
    PaperDecision {
        notice_mark: None,
        quiet_mark,
        next_moment: earliest_future,
    }
}

/// Runs a tick while releasing the reminders lock around the notifier call,
/// so folder switches and settings changes never wait on a notification and a
/// stopped timer stops after the notice in flight.
pub(crate) fn tick_shared<F>(
    reminders: &Mutex<Reminders>,
    now: DateTime<FixedOffset>,
    cancel: Option<&AtomicBool>,
    mut notify: F,
) -> Result<TickReport, ReminderError>
where
    F: FnMut(&Notice) -> bool,
{
    let plan = {
        let mut guard = reminders.lock().unwrap_or_else(|p| p.into_inner());
        guard.prepare_tick(now)?
    };
    let mut delivered = vec![false; plan.batches.len()];
    for (index, batch) in plan.batches.iter().enumerate() {
        if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            break;
        }
        let still_wanted = {
            let guard = reminders.lock().unwrap_or_else(|p| p.into_inner());
            guard.confirm_batch(batch)
        };
        if !still_wanted {
            continue;
        }
        if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            break;
        }
        delivered[index] = notify(&batch.notice);
    }
    let mut guard = reminders.lock().unwrap_or_else(|p| p.into_inner());
    guard.finish_tick(plan, &delivered, true)
}

impl Drop for Reminders {
    fn drop(&mut self) {
        self.stop_search();
    }
}

/// Lists reminders due within 30 days plus overdue ones, without keeping undo
/// or notice state.
pub fn coming_up(vault: &Path, today: NaiveDate) -> Result<Vec<ReminderRow>, ReminderError> {
    Reminders::new(vault).coming_up(today)
}

fn load_reminder_papers(
    vault: &Path,
    index: Option<&dyn Papers>,
    search: Option<&Arc<PathSearch>>,
) -> Result<BTreeMap<String, LivePaper>, ReminderError> {
    let dir = metadata::metadata_dir(vault);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(source) => return Err(MetadataError::Io { path: dir, source }.into()),
    };
    let mut names = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        if !metadata::is_valid_sha256(stem) {
            continue;
        }
        names.push(stem.to_string());
    }
    names.sort();
    let mut papers = BTreeMap::new();
    let mut collector = SearchCollector::default();
    for sha256 in names {
        let record = match metadata::read_metadata(vault, &sha256) {
            Ok(Some(record)) => record,
            Ok(None) | Err(_) => continue,
        };
        if !matches!(record.state.as_str(), "pending" | "snoozed") || record.due_date.is_none() {
            continue;
        }
        let Some(rel_path) = resolve_metadata_path(
            vault,
            index,
            &sha256,
            record.last_known_rel_path.as_str(),
            &mut collector,
        ) else {
            continue;
        };
        let mut record = record;
        record.last_known_rel_path = rel_path.clone();
        papers.insert(
            sha256,
            LivePaper {
                title: display_title(&record, &rel_path),
                shelf: shelf_for_path(&rel_path),
                path: rel_path,
                metadata: Some(record),
            },
        );
    }
    if let Some(search) = search {
        search.enqueue(collector.items);
    }
    Ok(papers)
}

fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_file())
        .unwrap_or(false)
}

fn shelf_for_path(rel_path: &str) -> Option<String> {
    let parts: Vec<&str> = rel_path.split('/').collect();
    if parts.len() < 2 {
        return None;
    }
    let first_key = paths::collision_key(parts[0]);
    paths::shelves()
        .into_iter()
        .find(|shelf| paths::collision_key(shelf.folder_name()) == first_key)
        .map(|shelf| shelf.folder_name().to_string())
}

fn year_for_path(rel_path: &str) -> Option<i32> {
    let mut parts = rel_path.split('/');
    let first = parts.next()?;
    let second = parts.next()?;
    shelf_for_path(&format!("{first}/{second}"))?;
    if second.len() == 4 && second.bytes().all(|byte| byte.is_ascii_digit()) {
        second.parse().ok()
    } else {
        None
    }
}

fn resolve_metadata_path(
    vault: &Path,
    index: Option<&dyn Papers>,
    sha256: &str,
    metadata_path: &str,
    collector: &mut SearchCollector,
) -> Option<String> {
    match index {
        Some(index) => {
            resolve_indexed_path(vault, index, sha256, Some(metadata_path), Some(collector))
        }
        None => Some(metadata_path.to_string()).filter(|path| is_regular_file(&vault.join(path))),
    }
}

fn resolve_indexed_path(
    vault: &Path,
    index: &dyn Papers,
    sha256: &str,
    metadata_path: Option<&str>,
    collector: Option<&mut SearchCollector>,
) -> Option<String> {
    let indexed_path = index.path_for(sha256);
    if let Some(path) = indexed_path.as_deref() {
        if index.is_at(path, sha256) && is_regular_file(&vault.join(path)) {
            return Some(path.to_string());
        }
    }
    if let Some(path) = metadata_path {
        if index.is_at(path, sha256) && is_regular_file(&vault.join(path)) {
            return Some(path.to_string());
        }
    }
    if let (Some(indexed_path), Some(collector)) = (indexed_path.as_deref(), collector) {
        let sizes = index.sizes_for(sha256);
        if !sizes.is_empty() {
            let mut old_paths = vec![indexed_path.to_string()];
            if let Some(path) = metadata_path {
                if !old_paths
                    .iter()
                    .any(|old| metadata::same_rel_path(old, path))
                {
                    old_paths.push(path.to_string());
                }
            }
            collector.add(sha256, sizes, old_paths);
        }
    }
    None
}

#[derive(Clone)]
struct SearchItem {
    sizes: BTreeSet<u64>,
    old_paths: Vec<String>,
}

#[derive(Default)]
struct SearchCollector {
    items: BTreeMap<String, SearchItem>,
}

impl SearchCollector {
    fn add(&mut self, sha256: &str, sizes: BTreeSet<u64>, old_paths: Vec<String>) {
        let item = self
            .items
            .entry(sha256.to_string())
            .or_insert_with(|| SearchItem {
                sizes: BTreeSet::new(),
                old_paths: Vec::new(),
            });
        item.sizes.extend(sizes);
        for path in old_paths {
            if !item.old_paths.iter().any(|old| old == &path) {
                item.old_paths.push(path);
            }
        }
    }
}

const SHORT_LOCK_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(20),
    Duration::from_millis(40),
    Duration::from_millis(80),
];
const SEARCH_RETRY_MAX: Duration = Duration::from_secs(5 * 60);

struct RetryItem {
    item: SearchItem,
    attempts: u32,
}

struct SearchInner {
    batch: BTreeMap<String, SearchItem>,
    searching: BTreeSet<String>,
    negative: BTreeSet<String>,
    retry: BTreeMap<String, RetryItem>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WalkOutcome {
    Complete,
    Cancelled,
    Uncertain,
}

enum RetryResult<T, E> {
    Done(T),
    Cancelled,
    Failed(E),
}

type FoundPaper = (String, String, SearchItem);

fn search_retry_delay(attempts: u32) -> Duration {
    let mut delay = crate::reminder_timer::SEARCH_RETRY_DELAY;
    for _ in 0..attempts.min(8) {
        delay = delay.saturating_mul(2).min(SEARCH_RETRY_MAX);
    }
    delay.min(SEARCH_RETRY_MAX)
}

fn sleep_unless_cancelled(cancel: &AtomicBool, delay: Duration) -> bool {
    let deadline = Instant::now() + delay;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(10)));
    }
}

fn retry_short_with<T, E>(
    cancel: &AtomicBool,
    mut retryable: impl FnMut(&E) -> bool,
    mut op: impl FnMut() -> Result<T, E>,
) -> RetryResult<T, E> {
    let mut retry = 0usize;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return RetryResult::Cancelled;
        }
        match op() {
            Ok(value) => return RetryResult::Done(value),
            Err(error) => {
                if retry >= SHORT_LOCK_RETRY_DELAYS.len() || !retryable(&error) {
                    if cancel.load(Ordering::SeqCst) {
                        return RetryResult::Cancelled;
                    }
                    return RetryResult::Failed(error);
                }
                let delay = SHORT_LOCK_RETRY_DELAYS[retry];
                retry += 1;
                if !sleep_unless_cancelled(cancel, delay) {
                    return RetryResult::Cancelled;
                }
            }
        }
    }
}

fn retry_short<T, E>(cancel: &AtomicBool, op: impl FnMut() -> Result<T, E>) -> RetryResult<T, E> {
    retry_short_with(cancel, |_| true, op)
}

fn retry_short_io<T>(
    cancel: &AtomicBool,
    op: impl FnMut() -> io::Result<T>,
) -> RetryResult<T, io::Error> {
    retry_short_with(
        cancel,
        |error: &io::Error| error.kind() != io::ErrorKind::NotFound,
        op,
    )
}

fn merge_retry(retry: &mut BTreeMap<String, RetryItem>, sha256: String, item: SearchItem) {
    match retry.get_mut(&sha256) {
        Some(existing) => {
            existing.item.sizes.extend(item.sizes);
            for path in item.old_paths {
                if !existing.item.old_paths.iter().any(|old| old == &path) {
                    existing.item.old_paths.push(path);
                }
            }
        }
        None => {
            retry.insert(sha256, RetryItem { item, attempts: 0 });
        }
    }
}

pub(crate) struct PathSearch {
    vault: PathBuf,
    papers: Arc<dyn Papers>,
    gates: Arc<Gates>,
    inner: Mutex<SearchInner>,
    cv: Condvar,
    cancel: AtomicBool,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl PathSearch {
    fn new(vault: PathBuf, papers: Arc<dyn Papers>, gates: Arc<Gates>) -> Self {
        Self {
            vault,
            papers,
            gates,
            inner: Mutex::new(SearchInner {
                batch: BTreeMap::new(),
                searching: BTreeSet::new(),
                negative: BTreeSet::new(),
                retry: BTreeMap::new(),
            }),
            cv: Condvar::new(),
            cancel: AtomicBool::new(false),
            worker: Mutex::new(None),
        }
    }

    pub(crate) fn stop(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.cv.notify_all();
        let handle = self
            .worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    pub fn forget_missing(&self) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.negative.clear();
        inner.retry.clear();
    }

    pub(crate) fn retry_wait(&self) -> Option<Duration> {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let fresh = inner
            .batch
            .keys()
            .any(|sha256| !inner.retry.contains_key(sha256))
            || inner
                .searching
                .iter()
                .any(|sha256| !inner.retry.contains_key(sha256));
        if fresh {
            return Some(crate::reminder_timer::SEARCH_RETRY_DELAY);
        }
        if let Some(attempts) = inner.retry.values().map(|retry| retry.attempts).min() {
            return Some(search_retry_delay(attempts));
        }
        if !inner.batch.is_empty() || !inner.searching.is_empty() {
            return Some(crate::reminder_timer::SEARCH_RETRY_DELAY);
        }
        None
    }

    fn start_pending_retry(self: &Arc<Self>) {
        if self.cancel.load(Ordering::SeqCst) {
            return;
        }
        let mut started = false;
        {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if self.cancel.load(Ordering::SeqCst) {
                return;
            }
            let has_fresh = inner
                .batch
                .keys()
                .any(|sha256| !inner.retry.contains_key(sha256))
                || inner
                    .searching
                    .iter()
                    .any(|sha256| !inner.retry.contains_key(sha256));
            if has_fresh {
                return;
            }
            let Some(min_attempts) = inner.retry.values().map(|retry| retry.attempts).min() else {
                return;
            };
            let waiting: Vec<String> = inner
                .retry
                .iter()
                .filter(|(sha256, retry)| {
                    retry.attempts == min_attempts
                        && !inner.searching.contains((*sha256).as_str())
                        && !inner.batch.contains_key((*sha256).as_str())
                })
                .map(|(sha256, _)| sha256.clone())
                .collect();
            for sha256 in waiting {
                let item = match inner.retry.get_mut(&sha256) {
                    Some(retry) => {
                        retry.attempts = retry.attempts.saturating_add(1);
                        retry.item.clone()
                    }
                    None => continue,
                };
                inner.batch.insert(sha256, item);
                started = true;
            }
        }
        if started {
            self.cv.notify_all();
            self.ensure_worker();
        }
    }

    fn enqueue(self: &Arc<Self>, items: BTreeMap<String, SearchItem>) {
        if items.is_empty() {
            return;
        }
        if self.cancel.load(Ordering::SeqCst) {
            return;
        }
        let mut added = false;
        {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if self.cancel.load(Ordering::SeqCst) {
                return;
            }
            for (sha256, item) in items {
                if inner.negative.contains(&sha256) || inner.searching.contains(&sha256) {
                    continue;
                }
                if let Some(retry) = inner.retry.get_mut(&sha256) {
                    retry.item.sizes.extend(item.sizes);
                    for path in item.old_paths {
                        if !retry.item.old_paths.iter().any(|old| old == &path) {
                            retry.item.old_paths.push(path);
                        }
                    }
                    continue;
                }
                let entry = inner.batch.entry(sha256).or_insert_with(|| SearchItem {
                    sizes: BTreeSet::new(),
                    old_paths: Vec::new(),
                });
                entry.sizes.extend(item.sizes);
                for path in item.old_paths {
                    if !entry.old_paths.iter().any(|old| old == &path) {
                        entry.old_paths.push(path);
                    }
                }
                added = true;
            }
        }
        if added {
            self.cv.notify_all();
            self.ensure_worker();
        }
    }

    fn ensure_worker(self: &Arc<Self>) {
        let mut guard = self
            .worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.is_some() || self.cancel.load(Ordering::SeqCst) {
            return;
        }
        let shared = Arc::clone(self);
        *guard = std::thread::Builder::new()
            .name("ligpit-reminder-search".to_string())
            .spawn(move || shared.worker_loop())
            .ok();
    }

    fn worker_loop(self: Arc<Self>) {
        loop {
            let batch = {
                let mut inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                while inner.batch.is_empty() && !self.cancel.load(Ordering::SeqCst) {
                    inner = self
                        .cv
                        .wait(inner)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                if self.cancel.load(Ordering::SeqCst) {
                    break;
                }
                let taken = std::mem::take(&mut inner.batch);
                for sha256 in taken.keys() {
                    inner.searching.insert(sha256.clone());
                }
                taken
            };
            #[cfg(debug_assertions)]
            let active = testing::ActiveGuard::start_walk();
            let mut remaining = batch;
            let mut found = Vec::new();
            let outcome = self.walk_all(&mut remaining, &mut found);
            if outcome == WalkOutcome::Cancelled {
                let mut inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                inner.searching.clear();
            } else {
                let mut apply_failed = Vec::new();
                for (sha256, path, item) in found {
                    if self.cancel.load(Ordering::SeqCst) {
                        break;
                    }
                    if self.apply_found(&sha256, &path, &item.old_paths) {
                        let mut inner = self
                            .inner
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        inner.retry.remove(&sha256);
                    } else if !self.cancel.load(Ordering::SeqCst) {
                        apply_failed.push((sha256, item));
                    }
                }
                let mut inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                inner.searching.clear();
                if !self.cancel.load(Ordering::SeqCst) {
                    if outcome == WalkOutcome::Complete {
                        for (sha256, _item) in remaining {
                            inner.negative.insert(sha256.clone());
                            inner.retry.remove(&sha256);
                        }
                    } else {
                        for (sha256, item) in remaining {
                            merge_retry(&mut inner.retry, sha256, item);
                        }
                    }
                    for (sha256, item) in apply_failed {
                        merge_retry(&mut inner.retry, sha256, item);
                    }
                }
            }
            #[cfg(debug_assertions)]
            drop(active);
        }
    }

    fn find_one(
        self: &Arc<Self>,
        sha256: &str,
        sizes: BTreeSet<u64>,
        old_paths: Vec<String>,
    ) -> Option<String> {
        if self.cancel.load(Ordering::SeqCst) || sizes.is_empty() {
            return None;
        }
        {
            let inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if inner.negative.contains(sha256) {
                return None;
            }
        }
        let mut remaining = BTreeMap::new();
        remaining.insert(sha256.to_string(), SearchItem { sizes, old_paths });
        let mut found: Vec<FoundPaper> = Vec::new();
        #[cfg(debug_assertions)]
        let _active = testing::ActiveGuard::start_walk();
        let outcome = self.walk_all(&mut remaining, &mut found);
        if outcome == WalkOutcome::Cancelled {
            return None;
        }
        if let Some((_, path, _)) = found.into_iter().next() {
            return Some(path);
        }
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match outcome {
            WalkOutcome::Complete => {
                inner.negative.insert(sha256.to_string());
                inner.retry.remove(sha256);
            }
            WalkOutcome::Uncertain => {
                for (found_sha, item) in remaining {
                    merge_retry(&mut inner.retry, found_sha, item);
                }
            }
            WalkOutcome::Cancelled => {}
        }
        None
    }

    pub(crate) fn locate_one(
        self: &Arc<Self>,
        sha256: &str,
        sizes: BTreeSet<u64>,
        old_paths: Vec<String>,
    ) -> Option<String> {
        let found = self.find_one(sha256, sizes.clone(), old_paths.clone())?;
        if self.apply_found(sha256, &found, &old_paths) {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner.retry.remove(sha256);
            Some(found)
        } else {
            if !self.cancel.load(Ordering::SeqCst) {
                let mut inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                merge_retry(
                    &mut inner.retry,
                    sha256.to_string(),
                    SearchItem { sizes, old_paths },
                );
            }
            None
        }
    }

    fn apply_found(&self, sha256: &str, new_path: &str, old_paths: &[String]) -> bool {
        if self.cancel.load(Ordering::SeqCst) {
            return false;
        }
        let _gates = if let Some(db) = self.papers.db() {
            match self.gates.acquire_sha_until(db, sha256, &self.cancel) {
                Ok(Some(gates)) => Some(gates),
                _ => return false,
            }
        } else {
            None
        };
        if self.cancel.load(Ordering::SeqCst) {
            return false;
        }
        let mut record = match retry_short(&self.cancel, || {
            metadata::read_metadata(&self.vault, sha256)
        }) {
            RetryResult::Done(Some(record)) => Some(record),
            RetryResult::Done(None) => None,
            RetryResult::Cancelled | RetryResult::Failed(_) => return false,
        };
        if let Some(record) = record.as_mut() {
            if record.last_known_rel_path != new_path {
                record.last_known_rel_path = new_path.to_string();
                match retry_short(&self.cancel, || {
                    metadata::write_metadata(&self.vault, record)
                }) {
                    RetryResult::Done(()) => {}
                    RetryResult::Cancelled | RetryResult::Failed(_) => return false,
                }
            }
        }
        let shelf = shelf_for_path(new_path);
        let year = year_for_path(new_path);
        self.papers
            .relocate_path(sha256, old_paths, new_path, shelf.as_deref(), year);
        true
    }

    fn walk_all(
        &self,
        remaining: &mut BTreeMap<String, SearchItem>,
        found: &mut Vec<FoundPaper>,
    ) -> WalkOutcome {
        if self.cancel.load(Ordering::SeqCst) {
            return WalkOutcome::Cancelled;
        }
        // A folder that is away for a moment must not mark its papers as gone
        // for the rest of the session; the next check searches again.
        if !vault_folder_is_present(&self.vault) {
            return WalkOutcome::Uncertain;
        }
        let mut roots = vec![("Inbox".to_string(), self.vault.join("Inbox"))];
        for shelf in paths::shelves() {
            roots.push((
                shelf.folder_name().to_string(),
                paths::shelf_dir(&self.vault, shelf),
            ));
        }
        let mut uncertain = false;
        for (rel_prefix, dir) in roots {
            if self.cancel.load(Ordering::SeqCst) {
                return WalkOutcome::Cancelled;
            }
            match self.walk_dir(&dir, &rel_prefix, false, remaining, found) {
                WalkOutcome::Complete => {}
                WalkOutcome::Uncertain => uncertain = true,
                WalkOutcome::Cancelled => return WalkOutcome::Cancelled,
            }
            if remaining.is_empty() {
                return WalkOutcome::Complete;
            }
        }
        if !vault_folder_is_present(&self.vault) || uncertain {
            return WalkOutcome::Uncertain;
        }
        WalkOutcome::Complete
    }

    fn walk_dir(
        &self,
        dir: &Path,
        rel_prefix: &str,
        listed: bool,
        remaining: &mut BTreeMap<String, SearchItem>,
        found: &mut Vec<FoundPaper>,
    ) -> WalkOutcome {
        if self.cancel.load(Ordering::SeqCst) {
            return WalkOutcome::Cancelled;
        }
        let entries = match retry_short_io(&self.cancel, || search_read_dir(dir)) {
            RetryResult::Done(entries) => entries,
            RetryResult::Cancelled => return WalkOutcome::Cancelled,
            RetryResult::Failed(error) if error.kind() == io::ErrorKind::NotFound => {
                return if listed {
                    WalkOutcome::Uncertain
                } else {
                    WalkOutcome::Complete
                };
            }
            RetryResult::Failed(_) => return WalkOutcome::Uncertain,
        };
        let mut found_entries = Vec::new();
        let mut uncertain = false;
        for entry in entries {
            if self.cancel.load(Ordering::SeqCst) {
                return WalkOutcome::Cancelled;
            }
            match entry {
                Ok(entry) => found_entries.push(entry),
                Err(_) => uncertain = true,
            }
        }
        found_entries.sort_by_key(|entry| entry.file_name());
        for entry in found_entries {
            if self.cancel.load(Ordering::SeqCst) {
                return WalkOutcome::Cancelled;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let rel_path = format!("{rel_prefix}/{name}");
            if !metadata::is_valid_rel_path(&rel_path) {
                continue;
            }
            let path = entry.path();
            let kind = match retry_short_io(&self.cancel, || search_entry_kind(&path)) {
                RetryResult::Done(Some(kind)) => kind,
                RetryResult::Done(None) => {
                    uncertain = true;
                    continue;
                }
                RetryResult::Cancelled => return WalkOutcome::Cancelled,
                RetryResult::Failed(_) => {
                    uncertain = true;
                    continue;
                }
            };
            match kind {
                fsops::EntryKind::Dir => {
                    match self.walk_dir(&path, &rel_path, true, remaining, found) {
                        WalkOutcome::Complete => {}
                        WalkOutcome::Uncertain => uncertain = true,
                        WalkOutcome::Cancelled => return WalkOutcome::Cancelled,
                    }
                    if remaining.is_empty() {
                        return WalkOutcome::Complete;
                    }
                }
                fsops::EntryKind::File => {
                    let meta = match retry_short_io(&self.cancel, || search_symlink_metadata(&path))
                    {
                        RetryResult::Done(meta) => meta,
                        RetryResult::Cancelled => return WalkOutcome::Cancelled,
                        RetryResult::Failed(_) => {
                            uncertain = true;
                            continue;
                        }
                    };
                    if !meta.is_file() {
                        continue;
                    }
                    if fsops::is_cloud_placeholder_metadata(&path, &meta) {
                        continue;
                    }
                    let size = meta.len();
                    if !remaining.values().any(|item| item.sizes.contains(&size)) {
                        continue;
                    }
                    let digest = match hash_file_for_search(&path, &self.cancel) {
                        HashOutcome::Found(digest) => digest,
                        HashOutcome::Cancelled => return WalkOutcome::Cancelled,
                        HashOutcome::Unreadable => {
                            uncertain = true;
                            continue;
                        }
                    };
                    if let Some(item) = remaining.remove(&digest) {
                        found.push((digest, rel_path, item));
                        if remaining.is_empty() {
                            return WalkOutcome::Complete;
                        }
                    }
                }
                _ => {}
            }
        }
        if uncertain {
            WalkOutcome::Uncertain
        } else {
            WalkOutcome::Complete
        }
    }
}

fn vault_folder_is_present(vault: &Path) -> bool {
    fs::symlink_metadata(vault).is_ok_and(|meta| meta.file_type().is_dir())
}

fn hex_digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(debug_assertions)]
fn search_read_dir(dir: &Path) -> io::Result<fs::ReadDir> {
    if let Some(kind) = testing::take_walk_failure("read_dir", dir) {
        return Err(io::Error::new(kind, "injected search read failure"));
    }
    fs::read_dir(dir)
}

#[cfg(not(debug_assertions))]
fn search_read_dir(dir: &Path) -> io::Result<fs::ReadDir> {
    fs::read_dir(dir)
}

#[cfg(debug_assertions)]
fn search_entry_kind(path: &Path) -> io::Result<Option<fsops::EntryKind>> {
    if let Some(kind) = testing::take_walk_failure("entry_kind", path) {
        return Err(io::Error::new(kind, "injected search read failure"));
    }
    fsops::entry_kind_no_follow(path)
}

#[cfg(not(debug_assertions))]
fn search_entry_kind(path: &Path) -> io::Result<Option<fsops::EntryKind>> {
    fsops::entry_kind_no_follow(path)
}

#[cfg(debug_assertions)]
fn search_symlink_metadata(path: &Path) -> io::Result<fs::Metadata> {
    if let Some(kind) = testing::take_walk_failure("symlink_metadata", path) {
        return Err(io::Error::new(kind, "injected search read failure"));
    }
    fs::symlink_metadata(path)
}

#[cfg(not(debug_assertions))]
fn search_symlink_metadata(path: &Path) -> io::Result<fs::Metadata> {
    fs::symlink_metadata(path)
}

#[cfg(debug_assertions)]
fn search_open_file(path: &Path) -> io::Result<fs::File> {
    if let Some(kind) = testing::take_walk_failure("hash_open", path) {
        return Err(io::Error::new(kind, "injected search read failure"));
    }
    fs::File::open(path)
}

#[cfg(not(debug_assertions))]
fn search_open_file(path: &Path) -> io::Result<fs::File> {
    fs::File::open(path)
}

#[cfg(debug_assertions)]
fn search_read_file(path: &Path, file: &mut fs::File, buffer: &mut [u8]) -> io::Result<usize> {
    if let Some(kind) = testing::take_walk_failure("hash_read", path) {
        return Err(io::Error::new(kind, "injected search read failure"));
    }
    file.read(buffer)
}

#[cfg(not(debug_assertions))]
fn search_read_file(path: &Path, file: &mut fs::File, buffer: &mut [u8]) -> io::Result<usize> {
    let _ = path;
    file.read(buffer)
}

enum HashOutcome {
    Found(String),
    Cancelled,
    Unreadable,
}

fn hash_file_once(path: &Path, cancel: &AtomicBool) -> io::Result<String> {
    if cancel.load(Ordering::SeqCst) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "search cancelled",
        ));
    }
    let mut file = search_open_file(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "search cancelled",
            ));
        }
        let read = search_read_file(path, &mut file, &mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_digest(hasher.finalize().as_slice()))
}

fn hash_file_for_search(path: &Path, cancel: &AtomicBool) -> HashOutcome {
    #[cfg(debug_assertions)]
    {
        testing::record_hash_started();
        testing::run_hash_hook(cancel);
    }
    match retry_short_io(cancel, || hash_file_once(path, cancel)) {
        RetryResult::Done(digest) => HashOutcome::Found(digest),
        RetryResult::Cancelled => HashOutcome::Cancelled,
        RetryResult::Failed(_) => HashOutcome::Unreadable,
    }
}

fn load_papers_for_coming_up(
    vault: &Path,
    index: Option<&dyn Papers>,
    search: Option<&Arc<PathSearch>>,
    today: NaiveDate,
    horizon: Option<NaiveDate>,
) -> Result<BTreeMap<String, LivePaper>, ReminderError> {
    if let Some(index) = index {
        if let Some(rows) = index.open_reminders() {
            let candidates: Vec<&IndexReminder> = rows
                .iter()
                .filter(|row| index_row_in_window(row, today, horizon))
                .collect();
            return load_index_papers(vault, index, search, &candidates);
        }
    }
    load_reminder_papers(vault, index, search)
}

fn index_row_in_window(row: &IndexReminder, today: NaiveDate, horizon: Option<NaiveDate>) -> bool {
    if !matches!(row.state.as_str(), "pending" | "snoozed") {
        return false;
    }
    let Some(due_date) = parse_date(&row.due_date) else {
        return false;
    };
    let snoozed_until = row.snoozed_until.as_deref().and_then(parse_date);
    if row.state == "snoozed" {
        if let Some(until) = snoozed_until {
            if until > today {
                return false;
            }
        }
    }
    match horizon {
        Some(horizon) => {
            due_date <= horizon
                || (row.state == "snoozed" && snoozed_until.is_some_and(|until| until <= horizon))
        }
        None => true,
    }
}

fn index_row_could_fire(
    row: &IndexReminder,
    today: NaiveDate,
    time: (u32, u32, u32),
    widest_days: i64,
) -> bool {
    if !matches!(row.state.as_str(), "pending" | "snoozed") {
        return false;
    }
    let Some(due_date) = parse_date(&row.due_date) else {
        return false;
    };
    if row.state == "snoozed" {
        return match row.snoozed_until.as_deref().and_then(parse_date) {
            Some(until) => until != today || time >= (NOTICE_HOUR, 0, 0),
            None => true,
        };
    }
    let horizon = today
        .checked_add_days(Days::new(u64::try_from(widest_days + 2).unwrap_or(0)))
        .unwrap_or(NaiveDate::MAX);
    due_date <= horizon
}

fn load_index_papers(
    vault: &Path,
    index: &dyn Papers,
    search: Option<&Arc<PathSearch>>,
    rows: &[&IndexReminder],
) -> Result<BTreeMap<String, LivePaper>, ReminderError> {
    let mut papers = BTreeMap::new();
    let mut collector = SearchCollector::default();
    for row in rows {
        if papers.contains_key(&row.sha256) {
            continue;
        }
        let record = match metadata::read_metadata(vault, &row.sha256) {
            Ok(Some(record)) => record,
            Ok(None) | Err(_) => continue,
        };
        if !matches!(record.state.as_str(), "pending" | "snoozed") || record.due_date.is_none() {
            continue;
        }
        let Some(rel_path) = resolve_index_row_path(
            vault,
            index,
            row,
            record.last_known_rel_path.as_str(),
            &mut collector,
        ) else {
            continue;
        };
        let mut record = record;
        record.last_known_rel_path = rel_path.clone();
        papers.insert(
            row.sha256.clone(),
            LivePaper {
                title: display_title(&record, &rel_path),
                shelf: shelf_for_path(&rel_path),
                path: rel_path,
                metadata: Some(record),
            },
        );
    }
    if let Some(search) = search {
        search.enqueue(collector.items);
    }
    Ok(papers)
}

fn resolve_index_row_path(
    vault: &Path,
    index: &dyn Papers,
    row: &IndexReminder,
    metadata_path: &str,
    collector: &mut SearchCollector,
) -> Option<String> {
    if index.is_at(&row.path, &row.sha256) && is_regular_file(&vault.join(&row.path)) {
        return Some(row.path.clone());
    }
    if let Some(path) =
        resolve_metadata_path(vault, Some(index), &row.sha256, metadata_path, collector)
    {
        return Some(path);
    }
    if !collector.items.contains_key(&row.sha256) {
        let mut paths = vec![row.path.clone()];
        if !paths
            .iter()
            .any(|old| metadata::same_rel_path(old, metadata_path))
        {
            paths.push(metadata_path.to_string());
        }
        let sizes = BTreeSet::from([row.bytes]);
        collector.add(&row.sha256, sizes, paths);
    }
    None
}

fn load_live_papers(vault: &Path) -> Result<BTreeMap<String, LivePaper>, ReminderError> {
    let scan = vault::scan_vault(vault)?;
    let mut grouped: BTreeMap<String, Vec<vault::ScannedFile>> = BTreeMap::new();
    for file in scan.files {
        grouped.entry(file.sha256.clone()).or_default().push(file);
    }
    let mut papers = BTreeMap::new();
    for (sha256, files) in grouped {
        let metadata_record = files.iter().find_map(|file| file.metadata.clone());
        let chosen = metadata_record
            .as_ref()
            .and_then(|metadata| {
                files.iter().find(|file| {
                    metadata::same_rel_path(&file.rel_path, &metadata.last_known_rel_path)
                })
            })
            .or_else(|| files.first())
            .expect("grouped files are never empty");
        let title = match &metadata_record {
            Some(metadata) => display_title(metadata, &chosen.rel_path),
            None => safe_name(basename(&chosen.rel_path)),
        };
        papers.insert(
            sha256,
            LivePaper {
                path: chosen.rel_path.clone(),
                title,
                shelf: chosen.shelf.clone(),
                metadata: metadata_record,
            },
        );
    }
    Ok(papers)
}

fn display_title(metadata: &Metadata, path: &str) -> String {
    let item = metadata
        .item
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let store = metadata
        .store
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let raw = match (item, store) {
        (Some(item), Some(store)) if item.eq_ignore_ascii_case(store) => item.to_string(),
        (Some(item), Some(store)) => format!("{item}, {store}"),
        (Some(item), None) => item.to_string(),
        (None, Some(store)) => store.to_string(),
        (None, None) => basename(path).to_string(),
    };
    let safe = paths::display_safe(&raw).trim().to_string();
    if !safe.is_empty() {
        return safe;
    }
    safe_name(basename(path))
}

fn safe_name(name: &str) -> String {
    let safe = paths::display_safe(name).trim().to_string();
    if safe.is_empty() {
        "Untitled paper".to_string()
    } else {
        safe
    }
}

fn basename(rel_path: &str) -> &str {
    rel_path.rsplit('/').next().unwrap_or(rel_path)
}

fn parse_date(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()
}

fn format_date(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

fn pretty_date(date: NaiveDate) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!("{} {}", date.day(), MONTHS[(date.month() - 1) as usize])
}

fn date_label(date: NaiveDate, today: NaiveDate) -> String {
    let short = pretty_date(date);
    if date.year() == today.year() {
        short
    } else {
        format!("{short} {}", date.year())
    }
}

fn single_notice(item: NoticeItem, today: NaiveDate) -> Notice {
    let body = if item.overdue {
        format!(
            "{} was due {}.",
            item.title,
            date_label(item.due_date, today)
        )
    } else if item.due_date > today {
        format!(
            "{} is due {}.",
            item.title,
            date_label(item.due_date, today)
        )
    } else {
        format!("{} is due today.", item.title)
    };
    Notice {
        title: NOTICE_TITLE.to_string(),
        body,
        items: vec![item],
    }
}

fn summary_notice(items: &[NoticeItem], today: NaiveDate) -> Notice {
    let count = items.len();
    let mut parts = Vec::new();
    for item in items.iter().take(SUMMARY_ITEMS) {
        let when = if item.due_date < today {
            format!("was due {}", date_label(item.due_date, today))
        } else if item.due_date > today {
            format!("is due {}", date_label(item.due_date, today))
        } else {
            "is due today".to_string()
        };
        parts.push(format!("{} {}", item.title, when));
    }
    if count > SUMMARY_ITEMS {
        parts.push(format!("and {} more", count - SUMMARY_ITEMS));
    }
    let body = if count == 1 {
        format!("1 reminder needs your attention: {}.", parts.join("; "))
    } else {
        format!(
            "{count} reminders need your attention: {}.",
            parts.join("; ")
        )
    };
    Notice {
        title: NOTICE_TITLE.to_string(),
        body,
        items: items.to_vec(),
    }
}

#[cfg(debug_assertions)]
pub mod testing {
    use std::cell::Cell;
    use std::io;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    static SEARCH_WALKS: AtomicUsize = AtomicUsize::new(0);
    static SEARCH_HASHES: AtomicUsize = AtomicUsize::new(0);
    static ACTIVE_SEARCHES: AtomicUsize = AtomicUsize::new(0);

    thread_local! {
        static THREAD_HASHES: Cell<usize> = const { Cell::new(0) };
    }

    pub fn reset_search_stats() {
        SEARCH_WALKS.store(0, Ordering::SeqCst);
        SEARCH_HASHES.store(0, Ordering::SeqCst);
    }

    pub fn search_walks() -> usize {
        SEARCH_WALKS.load(Ordering::SeqCst)
    }

    pub fn search_hashes() -> usize {
        SEARCH_HASHES.load(Ordering::SeqCst)
    }

    pub fn active_searches() -> usize {
        ACTIVE_SEARCHES.load(Ordering::SeqCst)
    }

    pub fn reset_thread_hashes() {
        THREAD_HASHES.with(|count| count.set(0));
    }

    pub fn thread_hashes() -> usize {
        THREAD_HASHES.with(Cell::get)
    }

    pub(super) fn record_hash_started() {
        SEARCH_HASHES.fetch_add(1, Ordering::SeqCst);
        THREAD_HASHES.with(|count| count.set(count.get().saturating_add(1)));
    }

    pub(super) struct ActiveGuard;

    impl ActiveGuard {
        pub(super) fn start_walk() -> Self {
            // Active first: a test waits for "started and no longer active".
            ACTIVE_SEARCHES.fetch_add(1, Ordering::SeqCst);
            SEARCH_WALKS.fetch_add(1, Ordering::SeqCst);
            Self
        }
    }

    impl Drop for ActiveGuard {
        fn drop(&mut self) {
            ACTIVE_SEARCHES.fetch_sub(1, Ordering::SeqCst);
        }
    }

    pub struct HashPause {
        started: Mutex<bool>,
        started_cv: Condvar,
        released: AtomicBool,
    }

    impl HashPause {
        fn new() -> Self {
            Self {
                started: Mutex::new(false),
                started_cv: Condvar::new(),
                released: AtomicBool::new(false),
            }
        }

        pub fn wait_started(&self, timeout: Duration) -> bool {
            let started = Instant::now();
            let mut state = self
                .started
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            while !*state {
                let elapsed = started.elapsed();
                if elapsed >= timeout {
                    return false;
                }
                let remaining = timeout.saturating_sub(elapsed);
                let (next, _) = self
                    .started_cv
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state = next;
            }
            true
        }

        pub fn release(&self) {
            self.released.store(true, Ordering::SeqCst);
        }

        fn wait(&self, cancel: &AtomicBool) {
            {
                let mut started = self
                    .started
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                *started = true;
                self.started_cv.notify_all();
            }
            while !self.released.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    static NEXT_PAUSE: OnceLock<Mutex<Option<Arc<HashPause>>>> = OnceLock::new();

    type WalkFailure = (&'static str, std::path::PathBuf, io::ErrorKind);
    static WALK_FAILURES: OnceLock<Mutex<Vec<WalkFailure>>> = OnceLock::new();
    static WALK_ALWAYS_FAILURES: OnceLock<Mutex<Vec<WalkFailure>>> = OnceLock::new();

    fn fail_always_walk(point: &'static str, path: &std::path::Path, kind: io::ErrorKind) {
        WALK_ALWAYS_FAILURES
            .get_or_init(|| Mutex::new(Vec::new()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((point, path.to_path_buf(), kind));
    }

    fn fail_next_walk(point: &'static str, path: &std::path::Path, kind: io::ErrorKind) {
        WALK_FAILURES
            .get_or_init(|| Mutex::new(Vec::new()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((point, path.to_path_buf(), kind));
    }

    pub fn fail_next_read_dir(path: &std::path::Path, kind: io::ErrorKind) {
        fail_next_walk("read_dir", path, kind);
    }

    pub fn fail_next_entry_kind(path: &std::path::Path, kind: io::ErrorKind) {
        fail_next_walk("entry_kind", path, kind);
    }

    pub fn fail_next_symlink_metadata(path: &std::path::Path, kind: io::ErrorKind) {
        fail_next_walk("symlink_metadata", path, kind);
    }

    pub fn fail_next_hash_open(path: &std::path::Path, kind: io::ErrorKind) {
        fail_next_walk("hash_open", path, kind);
    }

    pub fn fail_next_hash_read(path: &std::path::Path, kind: io::ErrorKind) {
        fail_next_walk("hash_read", path, kind);
    }

    pub fn fail_always_hash_open(path: &std::path::Path, kind: io::ErrorKind) {
        fail_always_walk("hash_open", path, kind);
    }

    pub fn clear_walk_failures() {
        for failures in [WALK_FAILURES.get(), WALK_ALWAYS_FAILURES.get()]
            .into_iter()
            .flatten()
        {
            failures
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clear();
        }
    }

    pub(super) fn take_walk_failure(
        point: &'static str,
        path: &std::path::Path,
    ) -> Option<io::ErrorKind> {
        let always = WALK_ALWAYS_FAILURES.get_or_init(|| Mutex::new(Vec::new()));
        if let Some(kind) = always
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .find(|(candidate, target, _)| *candidate == point && target == path)
            .map(|(_, _, kind)| *kind)
        {
            return Some(kind);
        }
        let failures = WALK_FAILURES.get_or_init(|| Mutex::new(Vec::new()));
        let mut failures = failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let position = failures
            .iter()
            .position(|(candidate, target, _)| *candidate == point && target == path)?;
        Some(failures.remove(position).2)
    }

    pub fn pause_next_hash() -> Arc<HashPause> {
        let pause = Arc::new(HashPause::new());
        let slot = NEXT_PAUSE.get_or_init(|| Mutex::new(None));
        *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::clone(&pause));
        pause
    }

    pub(super) fn run_hash_hook(cancel: &AtomicBool) {
        let pause = NEXT_PAUSE
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(pause) = pause {
            pause.wait(cancel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;

    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0
        }

        fn range(&mut self, low: i64, high: i64) -> i64 {
            let span = (high - low + 1) as u64;
            low + (self.next() % span) as i64
        }
    }

    fn timestamp_us(date: NaiveDate, hour: u32, minute: u32, offset: &FixedOffset) -> i64 {
        offset
            .from_local_datetime(&date.and_hms_opt(hour, minute, 0).expect("time"))
            .single()
            .expect("local")
            .timestamp_micros()
    }

    fn settle_at(
        paper: &DecisionPaper<'_>,
        start_mark: &NoticeMark,
        now: DateTime<FixedOffset>,
    ) -> (
        Vec<(i64, NoticeMark)>,
        NoticeMark,
        Option<DateTime<FixedOffset>>,
    ) {
        let mut mark = start_mark.clone();
        let mut events = Vec::new();
        for _ in 0..8 {
            let decision = decide_paper(paper, &mark, now);
            if let Some(notice_mark) = decision.notice_mark {
                assert_ne!(notice_mark, mark, "a notice must change the mark");
                events.push((now.timestamp_micros(), notice_mark.clone()));
                mark = notice_mark;
                continue;
            }
            if let Some(quiet_mark) = decision.quiet_mark {
                if quiet_mark != mark {
                    mark = quiet_mark;
                    continue;
                }
            }
            return (events, mark, decision.next_moment);
        }
        panic!("decision did not settle at {now}");
    }

    fn minute_walk(
        paper: &DecisionPaper<'_>,
        initial: &NoticeMark,
        start: DateTime<FixedOffset>,
        end: DateTime<FixedOffset>,
    ) -> Vec<(i64, NoticeMark)> {
        let mut mark = initial.clone();
        let mut out = Vec::new();
        let mut now = start;
        while now <= end {
            let (events, next_mark, _) = settle_at(paper, &mark, now);
            out.extend(events);
            mark = next_mark;
            now += ChronoDuration::minutes(1);
        }
        out
    }

    fn stepping_walk(
        paper: &DecisionPaper<'_>,
        initial: &NoticeMark,
        mut now: DateTime<FixedOffset>,
        end: DateTime<FixedOffset>,
    ) -> Vec<(i64, NoticeMark)> {
        let mut mark = initial.clone();
        let mut out = Vec::new();
        let mut steps = 0usize;
        loop {
            steps += 1;
            assert!(steps < 5000, "stepping walk did not finish");
            let decision = decide_paper(paper, &mark, now);
            if let Some(notice_mark) = decision.notice_mark {
                assert_ne!(notice_mark, mark, "a notice must change the mark");
                out.push((now.timestamp_micros(), notice_mark.clone()));
                mark = notice_mark;
                continue;
            }
            if let Some(quiet_mark) = decision.quiet_mark {
                if quiet_mark != mark {
                    mark = quiet_mark;
                    continue;
                }
            }
            let Some(next) = decision.next_moment else {
                break;
            };
            assert!(
                next > now,
                "timer woke for something the tick ignores at {now}: {next}"
            );
            if next > end {
                break;
            }
            now = next;
        }
        out
    }

    #[test]
    fn origin_more_than_one_day_ahead_is_replaced_but_exactly_one_day_is_kept() {
        let offset = FixedOffset::east_opt(0).expect("offset");
        let now = offset
            .with_ymd_and_hms(2026, 3, 1, 9, 0, 0)
            .single()
            .expect("now");
        let now_us = timestamp_us(now.date_naive(), 9, 0, &offset);
        let due = NaiveDate::from_ymd_opt(2026, 3, 4).expect("due");
        let leads = [Lead::Days(3)];
        let mark = NoticeMark {
            due_date: Some(format_date(due)),
            ..NoticeMark::default()
        };
        let paper_at = |origin_us: i64| DecisionPaper {
            due_date: due,
            state: "pending",
            snoozed_until: None,
            saved_origin_us: Some(origin_us),
            leads: &leads,
        };
        let exact = decide_paper(&paper_at(now_us + MAX_FUTURE_ORIGIN_US), &mark, now);
        assert!(
            exact.notice_mark.is_none(),
            "exactly one day ahead is not more than a day"
        );
        let more = decide_paper(
            &paper_at(now_us + MAX_FUTURE_ORIGIN_US + 1_000_000),
            &mark,
            now,
        );
        let corrected = more
            .notice_mark
            .expect("more than one day is corrected now");
        assert_eq!(corrected.undo_origin_us, Some(now_us));
    }

    // The 400 cases do not depend on each other. Four tests share them so they
    // run side by side.
    #[test]
    fn random_reminders_match_the_minute_walk_cases_0_to_99() {
        random_reminders_match_the_minute_walk(0..100);
    }

    #[test]
    fn random_reminders_match_the_minute_walk_cases_100_to_199() {
        random_reminders_match_the_minute_walk(100..200);
    }

    #[test]
    fn random_reminders_match_the_minute_walk_cases_200_to_299() {
        random_reminders_match_the_minute_walk(200..300);
    }

    #[test]
    fn random_reminders_match_the_minute_walk_cases_300_to_399() {
        random_reminders_match_the_minute_walk(300..400);
    }

    fn random_reminders_match_the_minute_walk(cases: std::ops::Range<u64>) {
        let offset = FixedOffset::east_opt(0).expect("offset");
        let base = NaiveDate::from_ymd_opt(2026, 3, 1).expect("base");
        let day_leads = [
            Lead::Days(0),
            Lead::Days(1),
            Lead::Days(2),
            Lead::Days(3),
            Lead::Days(7),
        ];
        let mut future_cases = 0usize;
        for case in cases {
            let mut rng =
                Rng::new(0x9E37_79B9_7F4A_7C15 ^ (case + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9));
            let due = base + ChronoDuration::days(rng.range(-4, 10));
            let mut leads = Vec::new();
            for lead in day_leads {
                if !rng.next().is_multiple_of(3) {
                    leads.push(lead);
                }
            }
            if rng.next().is_multiple_of(8) {
                leads.push(Lead::Months(1));
            }
            if leads.is_empty() {
                leads.push(Lead::Days(0));
            }
            let snoozed = rng.next() % 100 < 35;
            let snoozed_until = if snoozed {
                if rng.next().is_multiple_of(10) {
                    None
                } else {
                    Some(due + ChronoDuration::days(rng.range(-3, 9)))
                }
            } else {
                None
            };
            // Half of the cases put the origin more than a day ahead of the
            // first observation. The origin can come from the paper record
            // (saved) or from the notice mark (fallback or Undo).
            let mode = case % 5;
            let future = (case / 5) % 2 == 0;
            let origin_date = if future {
                due + ChronoDuration::days(rng.range(2, 12))
            } else {
                due + ChronoDuration::days(rng.range(-8, 9))
            };
            let hour = rng.range(0, 23) as u32;
            let minute = rng.range(0, 59) as u32;
            let origin_us = timestamp_us(origin_date, hour, minute, &offset);
            let due_mark = || NoticeMark {
                due_date: Some(format_date(due)),
                ..NoticeMark::default()
            };
            let (saved_origin_us, initial, effective_future) = match mode {
                0 => (Some(origin_us), NoticeMark::default(), future),
                1 => (None, NoticeMark::default(), false),
                2 => {
                    let mut mark = due_mark();
                    mark.fallback_origin_us = Some(origin_us);
                    (None, mark, future)
                }
                3 => {
                    let mut mark = due_mark();
                    mark.undo_origin_us = Some(origin_us);
                    (Some(origin_us), mark, future)
                }
                _ => {
                    let mut mark = due_mark();
                    mark.undo_origin_us = Some(origin_us);
                    (None, mark, future)
                }
            };
            let state = if snoozed { "snoozed" } else { "pending" };
            let paper = DecisionPaper {
                due_date: due,
                state,
                snoozed_until,
                saved_origin_us,
                leads: &leads,
            };
            let mut key_dates: Vec<NaiveDate> =
                leads.iter().map(|lead| lead_date(due, *lead)).collect();
            key_dates.push(due);
            if let Some(until) = snoozed_until {
                key_dates.push(until);
            }
            if mode != 1 {
                key_dates.push(origin_date);
            }
            let first_date = key_dates.iter().copied().min().expect("date");
            let last_date = key_dates.iter().copied().max().expect("date");
            let start_date = first_date - ChronoDuration::days(1);
            let end_date = last_date + ChronoDuration::days(1);
            let start = offset
                .from_local_datetime(&start_date.and_hms_opt(0, 0, 0).expect("start"))
                .single()
                .expect("local start");
            let end = offset
                .from_local_datetime(&end_date.and_hms_opt(23, 59, 0).expect("end"))
                .single()
                .expect("local end");
            let minute = minute_walk(&paper, &initial, start, end);
            let stepped = stepping_walk(&paper, &initial, start, end);
            assert_eq!(
                stepped, minute,
                "case {case}: mode={mode} due={due} state={state} snoozed_until={snoozed_until:?} origin={origin_date} leads={leads:?}"
            );
            if effective_future {
                future_cases += 1;
                // Replacing the future origin with the first observation
                // time must behave the same as correcting it there.
                let start_us = timestamp_us(start.date_naive(), 0, 0, &offset);
                let reference_paper = DecisionPaper {
                    due_date: due,
                    state,
                    snoozed_until,
                    saved_origin_us: Some(start_us),
                    leads: &leads,
                };
                let mut reference_initial = initial.clone();
                reference_initial.due_date = Some(format_date(due));
                reference_initial.fallback_origin_us = Some(start_us);
                reference_initial.undo_origin_us = Some(start_us);
                let reference = minute_walk(&reference_paper, &reference_initial, start, end);
                let got_times: Vec<i64> = minute.iter().map(|(when, _)| *when).collect();
                let want_times: Vec<i64> = reference.iter().map(|(when, _)| *when).collect();
                assert_eq!(
                    got_times, want_times,
                    "case {case}: mode={mode} future origin={origin_date} due={due} state={state} snoozed_until={snoozed_until:?} leads={leads:?}"
                );
            }
        }
        assert_eq!(future_cases, 40, "future-origin cases covered");
    }
}
