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
use crate::vault::{self, VaultError};
use chrono::{DateTime, Datelike, Days, FixedOffset, NaiveDate, Timelike, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};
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
const NOTICE_LEDGER_VERSION: u32 = 1;
const MAX_NOTICE_LEDGER_BYTES: u64 = 32 * 1024 * 1024;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snooze_announced: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    announced_on: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct NoticeLedger {
    version: u32,
    #[serde(default)]
    announced: BTreeMap<String, NoticeMark>,
}

struct LoadedNoticeLedger {
    ledger: NoticeLedger,
    can_save: bool,
}

impl NoticeLedger {
    fn empty() -> Self {
        Self {
            version: NOTICE_LEDGER_VERSION,
            announced: BTreeMap::new(),
        }
    }

    /// Loads the ledger without letting a damaged or unavailable file stop
    /// reminders. A damaged or oversized regular file is moved aside so a new
    /// ledger can be written; newer versions, links, folders and read errors
    /// are left completely untouched and only disable saving for this pass.
    fn load_for_session(vault: &Path) -> LoadedNoticeLedger {
        let path = notice_ledger_path(vault);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return LoadedNoticeLedger {
                    ledger: Self::empty(),
                    can_save: true,
                };
            }
            Err(_) => {
                return LoadedNoticeLedger {
                    ledger: Self::empty(),
                    can_save: false,
                };
            }
        };
        if !meta.file_type().is_file() {
            return LoadedNoticeLedger {
                ledger: Self::empty(),
                can_save: false,
            };
        }
        if meta.len() > MAX_NOTICE_LEDGER_BYTES {
            return self::set_aside_damaged_ledger(vault, &path);
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(_) => {
                return LoadedNoticeLedger {
                    ledger: Self::empty(),
                    can_save: false,
                };
            }
        };
        let value: serde_json::Value = match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(_) => return self::set_aside_damaged_ledger(vault, &path),
        };
        if value
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|version| version > NOTICE_LEDGER_VERSION as u64)
        {
            return LoadedNoticeLedger {
                ledger: Self::empty(),
                can_save: false,
            };
        }
        let ledger: NoticeLedger = match serde_json::from_value(value) {
            Ok(ledger) => ledger,
            Err(_) => return self::set_aside_damaged_ledger(vault, &path),
        };
        if ledger.version != NOTICE_LEDGER_VERSION {
            return LoadedNoticeLedger {
                ledger: Self::empty(),
                can_save: false,
            };
        }
        LoadedNoticeLedger {
            ledger,
            can_save: true,
        }
    }

    fn save(&self, vault: &Path) -> Result<(), ReminderError> {
        let path = notice_ledger_path(vault);
        let mut bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| ReminderError::NoticeStore(error.to_string()))?;
        bytes.push(b'\n');
        metadata::atomic_replace_file(&path, &bytes)?;
        Ok(())
    }
}

fn set_aside_damaged_ledger(vault: &Path, path: &Path) -> LoadedNoticeLedger {
    if !set_aside_notice_ledger(path) {
        return LoadedNoticeLedger {
            ledger: NoticeLedger::empty(),
            can_save: false,
        };
    }
    let empty = NoticeLedger::empty();
    let can_save = empty.save(vault).is_ok();
    LoadedNoticeLedger {
        ledger: empty,
        can_save,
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

fn notice_ledger_path(vault: &Path) -> PathBuf {
    vault.join(".ligpit").join(NOTICE_LEDGER_FILE)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReminderSnapshot {
    due_date: Option<String>,
    reminder_note: Option<String>,
    state: String,
    snoozed_until: Option<String>,
}

impl ReminderSnapshot {
    fn from_metadata(metadata: &Metadata) -> Self {
        Self {
            due_date: metadata.due_date.clone(),
            reminder_note: metadata.reminder_note.clone(),
            state: metadata.state.clone(),
            snoozed_until: metadata.snoozed_until.clone(),
        }
    }

    fn apply(&self, metadata: &mut Metadata) {
        metadata.due_date = self.due_date.clone();
        metadata.reminder_note = self.reminder_note.clone();
        metadata.state = self.state.clone();
        metadata.snoozed_until = self.snoozed_until.clone();
    }
}

#[derive(Clone)]
struct SnoozeSnapshot {
    reminder: ReminderSnapshot,
    mark: Option<NoticeMark>,
}

struct OpenedNoticeLedger {
    ledger: NoticeLedger,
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
    papers: Option<Arc<dyn Papers>>,
    search: Option<Arc<PathSearch>>,
    done_undo: HashMap<String, ReminderSnapshot>,
    snooze_undo: HashMap<String, SnoozeSnapshot>,
    notice_marks: BTreeMap<String, NoticeMark>,
    cleared_notice_marks: BTreeSet<String>,
    last_tick_utc: Option<DateTime<Utc>>,
}

impl Reminders {
    pub fn new(vault: impl Into<PathBuf>) -> Self {
        Self {
            vault: vault.into(),
            papers: None,
            search: None,
            done_undo: HashMap::new(),
            snooze_undo: HashMap::new(),
            notice_marks: BTreeMap::new(),
            cleared_notice_marks: BTreeSet::new(),
            last_tick_utc: None,
        }
    }

    pub fn with_papers(vault: impl Into<PathBuf>, papers: impl Papers + 'static) -> Self {
        let gates = Arc::new(Gates::new());
        Self::with_papers_and_gates(vault, Arc::new(papers), gates)
    }

    pub(crate) fn with_papers_and_gates(
        vault: impl Into<PathBuf>,
        papers: Arc<dyn Papers>,
        gates: Arc<Gates>,
    ) -> Self {
        let vault = vault.into();
        let search = Arc::new(PathSearch::new(vault.clone(), Arc::clone(&papers), gates));
        Self {
            vault,
            papers: Some(papers),
            search: Some(search),
            done_undo: HashMap::new(),
            snooze_undo: HashMap::new(),
            notice_marks: BTreeMap::new(),
            cleared_notice_marks: BTreeSet::new(),
            last_tick_utc: None,
        }
    }

    pub(crate) fn search_handle(&self) -> Option<Arc<PathSearch>> {
        self.search.as_ref().map(Arc::clone)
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
        metadata::write_metadata(&self.vault, &record)?;
        self.done_undo.remove(sha256);
        self.snooze_undo.remove(sha256);
        if previous_due.as_deref() != Some(due_key.as_str()) || previous_state == "done" {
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
            can_save,
            needs_save,
        } = opened;
        if mark_changed {
            self.put_notice_mark(&mut ledger, sha256.to_string(), new_mark);
        }
        self.save_notice_ledger(&ledger, can_save, needs_save || mark_changed);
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
        metadata::write_metadata(&self.vault, &record)?;
        self.done_undo.insert(sha256.to_string(), snapshot);
        self.clear_notice_mark(sha256)?;
        Ok(())
    }

    pub fn undo_done(&mut self, sha256: &str) -> Result<(), ReminderError> {
        let record = self.load_reminder(sha256)?;
        if let Some(snapshot) = self.done_undo.get(sha256).cloned() {
            let mut restored = record;
            snapshot.apply(&mut restored);
            metadata::write_metadata(&self.vault, &restored)?;
            self.done_undo.remove(sha256);
            self.clear_notice_mark(sha256)?;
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
        metadata::write_metadata(&self.vault, &restored)?;
        self.clear_notice_mark(sha256)?;
        Ok(())
    }

    pub fn undo_snooze(&mut self, sha256: &str) -> Result<(), ReminderError> {
        let record = self.load_reminder(sha256)?;
        if record.state != "snoozed" {
            return Err(ReminderError::NothingToUndo);
        }
        let Some(snapshot) = self.snooze_undo.get(sha256).cloned() else {
            return Err(ReminderError::NothingToUndo);
        };
        let mut restored = record;
        snapshot.reminder.apply(&mut restored);
        metadata::write_metadata(&self.vault, &restored)?;

        let OpenedNoticeLedger {
            mut ledger,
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
            }
        }
        let restored_mark = if restored_mark.due_date.is_some()
            || restored_mark.due_announced
            || restored_mark.snooze_announced.is_some()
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
        self.save_notice_ledger(&ledger, can_save, needs_save || changed);
        self.snooze_undo.remove(sha256);
        Ok(())
    }

    /// Checks which reminders need a notice for `now` and hands them to
    /// `notifier`. A paper is announced once per due date and once per end of
    /// a snooze, remembered across restarts in `.ligpit/reminders-notices.json`.
    /// While the app is running, more than two notices due at once are sent as
    /// one summary notice, and two or more missed after a break longer than
    /// fifteen minutes are also summed up.
    pub fn tick(
        &mut self,
        now: DateTime<FixedOffset>,
        notifier: &mut dyn Notifier,
    ) -> Result<TickReport, ReminderError> {
        let today = now.date_naive();
        let time = (now.hour(), now.minute(), now.second());
        let utc = now.with_timezone(&Utc);
        let long_break = match self.last_tick_utc {
            Some(previous) => {
                utc.signed_duration_since(previous).num_seconds() > LONG_BREAK_SECONDS
            }
            None => false,
        };
        let (loaded, open_hashes) = match self.papers.as_deref() {
            Some(index) => match index.open_reminders() {
                Some(rows) => {
                    let open_hashes: BTreeSet<String> =
                        rows.iter().map(|row| row.sha256.clone()).collect();
                    let candidates: Vec<&IndexReminder> = rows
                        .iter()
                        .filter(|row| index_row_could_fire(row, today, time))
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
        let mut candidates: Vec<(NoticeItem, String, NoticeMark)> = Vec::new();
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
            let snoozed_until = if metadata.state == "snoozed" {
                metadata.snoozed_until.as_deref().and_then(parse_date)
            } else {
                None
            };
            if metadata.state == "snoozed" {
                if let Some(until) = snoozed_until {
                    if until > today {
                        continue;
                    }
                    if until == today && time < (NOTICE_HOUR, 0, 0) {
                        continue;
                    }
                }
            }
            let reached = today > due_date
                || (today == due_date && time >= (NOTICE_HOUR, 0, 0))
                || (metadata.state == "snoozed" && snoozed_until.is_some());
            if !reached {
                continue;
            }
            let due_key = format_date(due_date);
            let mut mark = ledger.announced.get(&sha256).cloned().unwrap_or_default();
            let future_announcement = mark
                .announced_on
                .as_deref()
                .and_then(parse_date)
                .is_some_and(|announced_on| announced_on > today);
            if future_announcement || mark.due_date.as_deref() != Some(due_key.as_str()) {
                mark = NoticeMark {
                    due_date: Some(due_key),
                    ..NoticeMark::default()
                };
            }
            let until_key = if metadata.state == "snoozed" {
                snoozed_until.map(format_date)
            } else {
                None
            };
            let snooze_due = until_key
                .as_deref()
                .is_some_and(|until| mark.snooze_announced.as_deref() != Some(until));
            if mark.due_announced && !snooze_due {
                continue;
            }
            mark.due_announced = true;
            mark.announced_on = Some(format_date(today));
            if let Some(until) = &until_key {
                mark.snooze_announced = Some(until.clone());
            }
            candidates.push((
                NoticeItem {
                    sha256: sha256.clone(),
                    title: paper.title,
                    due_date,
                    overdue: due_date < today,
                },
                sha256,
                mark,
            ));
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
        let mut report = TickReport::default();
        if !candidates.is_empty() {
            if summarize {
                let items: Vec<NoticeItem> =
                    candidates.iter().map(|(item, _, _)| item.clone()).collect();
                let notice = summary_notice(&items, today);
                if notifier.notify(&notice) {
                    for (_, sha256, mark) in &candidates {
                        self.put_notice_mark(&mut ledger, sha256.clone(), mark.clone());
                    }
                    ledger_changed = true;
                    report.notices = 1;
                    report.reminders = items.len();
                }
            } else {
                for (item, sha256, mark) in &candidates {
                    let notice = single_notice(item.clone(), today);
                    if notifier.notify(&notice) {
                        self.put_notice_mark(&mut ledger, sha256.clone(), mark.clone());
                        ledger_changed = true;
                        report.notices += 1;
                        report.reminders += 1;
                    }
                }
            }
        }
        self.save_notice_ledger(&ledger, can_save, ledger_changed);
        self.last_tick_utc = Some(utc);
        Ok(report)
    }

    fn load_reminder(&self, sha256: &str) -> Result<Metadata, ReminderError> {
        metadata::read_metadata(&self.vault, sha256)?.ok_or(ReminderError::NoReminder)
    }

    fn open_notice_ledger(&mut self) -> OpenedNoticeLedger {
        let loaded = NoticeLedger::load_for_session(&self.vault);
        let mut ledger = loaded.ledger;
        let mut needs_save = false;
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
        OpenedNoticeLedger {
            ledger,
            can_save: loaded.can_save,
            needs_save,
        }
    }

    fn put_notice_mark(&mut self, ledger: &mut NoticeLedger, sha256: String, mark: NoticeMark) {
        self.notice_marks.insert(sha256.clone(), mark.clone());
        self.cleared_notice_marks.remove(&sha256);
        ledger.announced.insert(sha256, mark);
    }

    fn remove_notice_mark(&mut self, ledger: &mut NoticeLedger, sha256: &str) -> bool {
        let removed_from_ledger = ledger.announced.remove(sha256).is_some();
        let removed_from_memory = self.notice_marks.remove(sha256).is_some();
        if removed_from_ledger || removed_from_memory {
            self.cleared_notice_marks.insert(sha256.to_string());
        }
        removed_from_ledger
    }

    fn save_notice_ledger(&self, ledger: &NoticeLedger, can_save: bool, changed: bool) {
        if changed && can_save {
            let _ = ledger.save(&self.vault);
        }
    }

    fn clear_notice_mark(&mut self, sha256: &str) -> Result<(), ReminderError> {
        let OpenedNoticeLedger {
            mut ledger,
            can_save,
            needs_save,
        } = self.open_notice_ledger();
        let removed = self.remove_notice_mark(&mut ledger, sha256);
        self.save_notice_ledger(&ledger, can_save, needs_save || removed);
        Ok(())
    }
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
    if shelf_for_path(&format!("{first}/{second}")).is_none() {
        return None;
    }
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

struct SearchInner {
    batch: BTreeMap<String, SearchItem>,
    searching: BTreeSet<String>,
    negative: BTreeSet<String>,
}

type FoundPaper = (String, String, Vec<String>);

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
            let cancelled = self.walk_all(&mut remaining, &mut found);
            if !cancelled {
                for (sha256, path, old_paths) in found {
                    if self.cancel.load(Ordering::SeqCst) {
                        break;
                    }
                    let _ = self.apply_found(&sha256, &path, &old_paths);
                }
                let mut inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                for sha256 in inner.searching.iter().cloned().collect::<Vec<_>>() {
                    inner.searching.remove(&sha256);
                }
                if !self.cancel.load(Ordering::SeqCst) {
                    for sha256 in remaining.keys() {
                        inner.negative.insert(sha256.clone());
                    }
                }
            } else {
                let mut inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                inner.searching.clear();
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
        if self.walk_all(&mut remaining, &mut found) {
            return None;
        }
        if let Some((_, path, _)) = found.into_iter().next() {
            return Some(path);
        }
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.negative.insert(sha256.to_string());
        None
    }

    pub(crate) fn locate_one(
        self: &Arc<Self>,
        sha256: &str,
        sizes: BTreeSet<u64>,
        old_paths: Vec<String>,
    ) -> Option<String> {
        let found = self.find_one(sha256, sizes, old_paths.clone())?;
        if self.apply_found(sha256, &found, &old_paths) {
            Some(found)
        } else {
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
        match metadata::read_metadata(&self.vault, sha256) {
            Ok(Some(mut record)) => {
                if record.last_known_rel_path != new_path {
                    record.last_known_rel_path = new_path.to_string();
                    if metadata::write_metadata(&self.vault, &record).is_err() {
                        return false;
                    }
                }
            }
            Ok(None) => {}
            Err(_) => return false,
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
    ) -> bool {
        let mut roots = vec![("Inbox".to_string(), self.vault.join("Inbox"))];
        for shelf in paths::shelves() {
            roots.push((
                shelf.folder_name().to_string(),
                paths::shelf_dir(&self.vault, shelf),
            ));
        }
        for (rel_prefix, dir) in roots {
            if self.cancel.load(Ordering::SeqCst) {
                return true;
            }
            if self.walk_dir(&dir, &rel_prefix, remaining, found) {
                return true;
            }
            if remaining.is_empty() {
                break;
            }
        }
        false
    }

    fn walk_dir(
        &self,
        dir: &Path,
        rel_prefix: &str,
        remaining: &mut BTreeMap<String, SearchItem>,
        found: &mut Vec<FoundPaper>,
    ) -> bool {
        if self.cancel.load(Ordering::SeqCst) {
            return true;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if self.cancel.load(Ordering::SeqCst) {
                return true;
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
            match fsops::entry_kind_no_follow(&path) {
                Ok(Some(fsops::EntryKind::Dir)) => {
                    if self.walk_dir(&path, &rel_path, remaining, found) {
                        return true;
                    }
                }
                Ok(Some(fsops::EntryKind::File)) => {
                    if fsops::is_cloud_placeholder(&path).unwrap_or(false) {
                        continue;
                    }
                    let Ok(meta) = fs::symlink_metadata(&path) else {
                        continue;
                    };
                    if !meta.is_file() {
                        continue;
                    }
                    let size = meta.len();
                    if !remaining.values().any(|item| item.sizes.contains(&size)) {
                        continue;
                    }
                    let digest = match hash_file_for_search(&path, &self.cancel) {
                        Some(digest) => digest,
                        None => {
                            if self.cancel.load(Ordering::SeqCst) {
                                return true;
                            }
                            continue;
                        }
                    };
                    if let Some(item) = remaining.remove(&digest) {
                        found.push((digest, rel_path, item.old_paths));
                        if remaining.is_empty() {
                            return false;
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn hash_file_for_search(path: &Path, cancel: &AtomicBool) -> Option<String> {
    #[cfg(debug_assertions)]
    {
        testing::record_hash_started();
        testing::run_hash_hook(cancel);
    }
    if cancel.load(Ordering::SeqCst) {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::SeqCst) {
            return None;
        }
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Some(hex_digest(hasher.finalize().as_slice()))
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

fn index_row_could_fire(row: &IndexReminder, today: NaiveDate, time: (u32, u32, u32)) -> bool {
    if !matches!(row.state.as_str(), "pending" | "snoozed") {
        return false;
    }
    let Some(due_date) = parse_date(&row.due_date) else {
        return false;
    };
    let due_reached = today > due_date || (today == due_date && time >= (NOTICE_HOUR, 0, 0));
    if row.state == "snoozed" {
        match row.snoozed_until.as_deref().and_then(parse_date) {
            Some(until) => {
                if until > today {
                    return false;
                }
                if until == today && time < (NOTICE_HOUR, 0, 0) {
                    return false;
                }
                true
            }
            None => due_reached,
        }
    } else {
        due_reached
    }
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
            SEARCH_WALKS.fetch_add(1, Ordering::SeqCst);
            ACTIVE_SEARCHES.fetch_add(1, Ordering::SeqCst);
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
