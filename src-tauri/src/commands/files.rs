//! Intake, waiting-pile, suggestion, filing and preview commands.

use super::{
    AppState, CommandError, ImportProgressPayload, ImportProgressSink, OcrState, VaultSession,
};
use crate::db::FileRow;
use crate::decode::{self, DecodeError};
use crate::fsops::{self, EntryKind};
use crate::intake::{self, ImportStatus, ImportedFile};
use crate::metadata::{self, Metadata};
use crate::money::{self, DocKind as MoneyDocKind, MoneyDirection, MoneyRecord, MoneySource};
use crate::paths::{self, ShelfKind};
use crate::pdf::{self, PdfError, PdfOpen};
use crate::reminders::{ensure_reminder_origin_us, timestamp_us};
use crate::rules::{
    self, DocKind, ReminderCandidate, ReminderKind, ReminderSource, SuggestInput, Suggestion,
};
use chrono::{Datelike, Local, NaiveDate, TimeZone};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};
use tauri::State;

const MAX_EXIF_READ_BYTES: u64 = 8 * 1024 * 1024;
const IMPORT_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const CANDIDATE_READ_TIMEOUT: Duration = Duration::from_secs(3);

struct CandidateReadGuard<'a> {
    queue: &'a crate::ocr::queue::OcrQueue,
    sha256: String,
    keep: bool,
}

impl Drop for CandidateReadGuard<'_> {
    fn drop(&mut self) {
        if !self.keep {
            self.queue.discard_candidate_reading(&self.sha256);
        }
    }
}

struct QrRecordWrite {
    wrote: bool,
    previous: Option<Vec<u8>>,
    written: Option<Vec<u8>>,
}

fn qr_record_before_move(
    root: &Path,
    sha256: &str,
    current_rel_path: &str,
) -> Option<(Vec<u8>, crate::qr::QrRecord)> {
    let record = match crate::qr::read_record(root, sha256) {
        Ok(Some(record)) => record,
        _ => return None,
    };
    if !metadata::same_rel_path(&record.last_known_rel_path, current_rel_path) {
        return None;
    }
    let previous = fs::read(crate::qr::record_path(root, sha256)).ok()?;
    Some((previous, record))
}

fn write_qr_record_path(
    root: &Path,
    record: &crate::qr::QrRecord,
    new_rel_path: &str,
) -> Option<Vec<u8>> {
    if metadata::same_rel_path(&record.last_known_rel_path, new_rel_path) {
        return None;
    }
    let mut updated = record.clone();
    updated.last_known_rel_path = new_rel_path.to_string();
    let mut bytes = serde_json::to_vec_pretty(&updated).ok()?;
    bytes.push(b'\n');
    crate::qr::write_record(root, &updated).ok()?;
    Some(bytes)
}

/// Sends adding progress at most about ten times a second and always once at
/// the end. Counts only.
struct ImportProgress<'a> {
    sink: &'a ImportProgressSink,
    total: usize,
    started: Instant,
    last_sent: Option<Instant>,
}

impl<'a> ImportProgress<'a> {
    fn new(sink: &'a ImportProgressSink, total: usize) -> Self {
        Self {
            sink,
            total,
            started: Instant::now(),
            last_sent: None,
        }
    }

    fn send(&mut self, done: usize) {
        (self.sink)(ImportProgressPayload {
            done,
            total: self.total,
        });
        self.last_sent = Some(Instant::now());
    }

    fn update(&mut self, done: usize) {
        if done == 0 {
            return;
        }
        let waited = match self.last_sent {
            Some(last) => last.elapsed(),
            None => self.started.elapsed(),
        };
        if waited < IMPORT_PROGRESS_INTERVAL {
            return;
        }
        self.send(done);
    }

    fn finish(&mut self, done: usize) {
        if let Some(last) = self.last_sent {
            let waited = last.elapsed();
            if waited < IMPORT_PROGRESS_INTERVAL {
                std::thread::sleep(IMPORT_PROGRESS_INTERVAL - waited);
            }
        }
        self.send(done);
    }

    fn heartbeat(&mut self, done: usize) {
        let waited = match self.last_sent {
            Some(last) => last.elapsed(),
            None => self.started.elapsed(),
        };
        if waited >= IMPORT_PROGRESS_INTERVAL {
            self.send(done);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    pub id: i64,
    pub path: String,
    pub filename: String,
    pub sha256: String,
    pub bytes: u64,
    pub ext: String,
    pub shelf: Option<String>,
    pub year: Option<i32>,
    pub date: Option<String>,
    pub store: Option<String>,
    pub item: Option<String>,
    pub due_date: Option<String>,
    pub reminder_note: Option<String>,
    pub state: Option<String>,
    pub snoozed_until: Option<String>,
    pub ocr_state: OcrState,
    pub ocr_engine: Option<String>,
    pub ocr_detail: Option<String>,
    pub rotated_deg: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FileEdits {
    pub shelf: Option<String>,
    pub date: Option<String>,
    pub store: Option<String>,
    pub item: Option<String>,
    pub filename: Option<String>,
    pub due_date: Option<String>,
    pub reminder_note: Option<String>,
    pub total_minor: Option<String>,
    pub currency: Option<String>,
    pub money_direction: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileResult {
    pub file: FileView,
    pub from: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoResult {
    pub file: FileView,
    pub restored_name: String,
}

/// Result of one Undo for a whole drop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportUndoResult {
    pub removed: Vec<i64>,
    pub stayed: Vec<i64>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderView {
    pub date: String,
    pub kind: String,
    pub source: String,
    pub is_past: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneyView {
    pub total_minor: Option<String>,
    pub currency: Option<String>,
    pub money_direction: Option<MoneyDirection>,
    pub amount_needs_check: bool,
    pub currency_is_guess: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionView {
    pub date: String,
    pub date_needs_check: bool,
    pub store: Option<String>,
    pub item: Option<String>,
    pub shelf: Option<String>,
    pub filename: String,
    pub base_filename: String,
    pub reminder: Option<ReminderView>,
    pub doc_kind: String,
    pub doubtful_fields: Vec<String>,
    pub alt_date: Option<String>,
    pub money: Option<MoneyView>,
    /// True when the core's own code check found a readable code on this picture.
    #[serde(default)]
    pub has_qr_code: bool,
}

/// One answer from describing a list of papers. A paper that fails has an error
/// and does not stop the others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DescribedFile {
    pub id: i64,
    pub suggestion: Option<SuggestionView>,
    pub error: Option<CommandError>,
}

/// Most papers one describe list call may ask about.
pub const DESCRIBE_FILES_LIMIT: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewText {
    pub id: i64,
    pub state: OcrState,
    pub text: String,
    pub engine: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageImage {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfSummary {
    pub shelf: String,
    pub key: u8,
    pub count: usize,
    pub last_filed_title: Option<String>,
}

pub(crate) fn basename(rel_path: &str) -> &str {
    rel_path.rsplit('/').next().unwrap_or(rel_path)
}

/// Why copies stayed after Undo, in the words this computer uses.
fn no_bin_reason(count: usize, noun: &str, windows: bool) -> String {
    let bin = if windows { "Recycle Bin" } else { "Trash" };
    format!("{count} {noun} couldn't be taken back because there is no {bin}")
}

fn original_matches_copy(source: &Path, copy: &Path, expected_sha: &str) -> bool {
    let Ok(meta) = fs::metadata(source) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    let distinct = match (fs::canonicalize(source), fs::canonicalize(copy)) {
        (Ok(original), Ok(copy_path)) => original != copy_path,
        _ => source != copy,
    };
    if !distinct {
        return false;
    }
    fsops::sha256_file(source)
        .map(|sha| sha == expected_sha)
        .unwrap_or(false)
}

pub(crate) fn rel_path_to_abs(root: &Path, rel_path: &str) -> PathBuf {
    rel_path
        .split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

/// Makes sure every folder below the Vault is a real folder, creating missing
/// ones, and refuses a link or junction at any step.
pub(crate) fn ensure_real_folders(root: &Path, rel_path: &str) -> Result<(), fsops::FsError> {
    let mut current = root.to_path_buf();
    for part in rel_path.split('/').filter(|part| !part.is_empty()) {
        current.push(part);
        fsops::ensure_dir(&current)?;
    }
    Ok(())
}

/// Tries to keep a name exactly as the person made it, falling back to the
/// safe numbered name only when the exact name is refused or already taken.
pub(crate) fn move_trying_exact_name(
    source: &Path,
    dest_dir: &Path,
    name: &str,
) -> Result<fsops::PublishedFile, fsops::FsError> {
    match fsops::move_into_dir_exact(source, dest_dir, name) {
        Ok(published) => Ok(published),
        Err(error) => {
            let fall_back = matches!(
                &error,
                fsops::FsError::NameTaken { .. } | fsops::FsError::PathTooLong { .. }
            ) || matches!(
                &error,
                fsops::FsError::Publish { source, .. }
                    if source.kind() == std::io::ErrorKind::InvalidInput
            );
            if fall_back {
                fsops::move_into_dir(source, dest_dir, name)
            } else {
                Err(error)
            }
        }
    }
}

fn format_date(date: NaiveDate) -> String {
    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
}

fn parse_chosen_date(value: &str) -> Result<NaiveDate, CommandError> {
    let trimmed = value.trim();
    if !metadata::is_valid_date(trimmed) {
        return Err(CommandError::new(
            "invalidDate",
            "Enter a date as YYYY-MM-DD.",
        ));
    }
    NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        .map_err(|_| CommandError::new("invalidDate", "Enter a date as YYYY-MM-DD."))
}

fn shelf_from_str(value: &str) -> Option<ShelfKind> {
    let trimmed = value.trim();
    paths::shelves()
        .into_iter()
        .find(|shelf| shelf.folder_name().eq_ignore_ascii_case(trimmed))
}

fn path_components_join(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    metadata::normalize_rel_path(&parts.join("/"))
}

fn validate_row_rel_path(row: &FileRow) -> Result<(), CommandError> {
    if metadata::is_valid_rel_path(&row.vault_rel_path) {
        Ok(())
    } else {
        Err(CommandError::outside_vault())
    }
}

fn read_pdf_capped(path: &Path) -> Result<Vec<u8>, CommandError> {
    let meta = fs::symlink_metadata(path)
        .map_err(|_| CommandError::new("unreadable", "This file couldn't be opened."))?;
    if !meta.is_file() {
        return Err(CommandError::new(
            "unreadable",
            "This file couldn't be opened.",
        ));
    }
    if meta.len() > crate::ocr::MAX_INPUT_BYTES {
        return Err(CommandError::new(
            "tooLarge",
            "This file is too large to show.",
        ));
    }
    let file = fs::File::open(path)
        .map_err(|_| CommandError::new("unreadable", "This file couldn't be opened."))?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(crate::ocr::MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| CommandError::new("unreadable", "This file couldn't be opened."))?;
    if bytes.len() as u64 > crate::ocr::MAX_INPUT_BYTES {
        return Err(CommandError::new(
            "tooLarge",
            "This file is too large to show.",
        ));
    }
    Ok(bytes)
}

fn canonical_vault_root(session: &VaultSession) -> Result<PathBuf, CommandError> {
    let root = session.root.as_path();
    match fsops::entry_kind_no_follow(root) {
        Ok(Some(EntryKind::Dir)) => {
            fs::canonicalize(root).map_err(|_| CommandError::vault_missing())
        }
        _ => Err(CommandError::vault_missing()),
    }
}

pub(crate) fn ensure_row_path_inside_vault(
    session: &VaultSession,
    row: &FileRow,
) -> Result<(), CommandError> {
    validate_row_rel_path(row)?;
    let root = canonical_vault_root(session)?;
    let path = session.root.join(&row.vault_rel_path);
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(CommandError::outside_vault());
            }
            let canon = fs::canonicalize(&path).map_err(|_| CommandError::file_missing())?;
            if !canon.starts_with(&root) {
                return Err(CommandError::outside_vault());
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Ok(()),
    }
}

pub(crate) fn existing_vault_file(
    session: &VaultSession,
    rel_path: &str,
) -> Result<PathBuf, CommandError> {
    if !metadata::is_valid_rel_path(rel_path) {
        return Err(CommandError::outside_vault());
    }
    let root = canonical_vault_root(session)?;
    let path = session.root.join(rel_path);
    match fsops::entry_kind_no_follow(&path) {
        Ok(Some(EntryKind::File)) => {}
        Ok(Some(EntryKind::Link)) => return Err(CommandError::outside_vault()),
        Ok(Some(_)) => {
            return Err(CommandError::new(
                "notFile",
                "This isn't a file that can be opened.",
            ))
        }
        Ok(None) => return Err(CommandError::file_missing()),
        Err(_) => {
            return Err(CommandError::new(
                "unreadable",
                "This file couldn't be opened.",
            ))
        }
    }
    let canon = fs::canonicalize(&path).map_err(|_| CommandError::file_missing())?;
    if !canon.starts_with(&root) {
        return Err(CommandError::outside_vault());
    }
    Ok(path)
}

pub(crate) fn resolve_row(session: &VaultSession, id: i64) -> Result<FileRow, CommandError> {
    let row = session
        .db
        .file_by_id(id)
        .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?
        .ok_or_else(CommandError::not_found)?;
    validate_row_rel_path(&row)?;
    Ok(row)
}

struct OcrLookup {
    live: HashMap<String, (OcrState, Option<String>)>,
    waiting: HashMap<String, String>,
}

impl OcrLookup {
    fn build(session: &VaultSession) -> Self {
        let snapshot = session.queue.progress();
        let mut live = HashMap::with_capacity(snapshot.files.len());
        for entry in &snapshot.files {
            live.insert(
                metadata::normalize_rel_path(&entry.rel_path),
                (OcrState::from_queue(entry.state), entry.detail.clone()),
            );
        }
        let waiting_guard = session
            .waiting_details
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let waiting = waiting_guard
            .iter()
            .map(|(rel_path, detail)| (metadata::normalize_rel_path(rel_path), detail.clone()))
            .collect();
        Self { live, waiting }
    }

    fn for_row(session: &VaultSession, row: &FileRow) -> Self {
        let key = metadata::normalize_rel_path(&row.vault_rel_path);
        let mut live = HashMap::new();
        if let Some(entry) = session.queue.progress_for(&row.vault_rel_path) {
            live.insert(
                metadata::normalize_rel_path(&entry.rel_path),
                (OcrState::from_queue(entry.state), entry.detail),
            );
        }
        let mut waiting = HashMap::new();
        let waiting_guard = session
            .waiting_details
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(detail) = waiting_guard
            .get(&row.vault_rel_path)
            .or_else(|| waiting_guard.get(&key))
        {
            waiting.insert(key, detail.clone());
        }
        Self { live, waiting }
    }

    fn state_for(&self, row: &FileRow) -> (OcrState, Option<String>) {
        let row_state = OcrState::from_db(&row.ocr_state);
        let key = metadata::normalize_rel_path(&row.vault_rel_path);
        if let Some((live, detail)) = self.live.get(&key) {
            if matches!(row_state, OcrState::Queued | OcrState::Running) {
                return (*live, detail.clone());
            }
        }
        if row_state == OcrState::Queued {
            if let Some(detail) = self.waiting.get(&key) {
                return (OcrState::Waiting, Some(detail.clone()));
            }
        }
        let detail = match row_state {
            OcrState::NeedsPassword => Some("This PDF needs its password.".to_string()),
            OcrState::Failed => Some("This file couldn't be read.".to_string()),
            OcrState::Unsupported => Some("Ligpit can't read this type of file.".to_string()),
            _ => None,
        };
        (row_state, detail)
    }
}

fn file_view_with_lookup(row: &FileRow, lookup: &OcrLookup) -> FileView {
    let (ocr_state, ocr_detail) = lookup.state_for(row);
    FileView {
        id: row.id,
        path: row.vault_rel_path.clone(),
        filename: paths::display_safe(basename(&row.vault_rel_path)),
        sha256: row.sha256.clone(),
        bytes: row.bytes.max(0) as u64,
        ext: row.ext.clone(),
        shelf: row.shelf.clone(),
        year: row.year,
        date: row.date_text.clone(),
        store: row.store_text.clone(),
        item: row.item_text.clone(),
        due_date: row.due_date.clone(),
        reminder_note: row.reminder_note.clone(),
        state: row.state.clone(),
        snoozed_until: row.snoozed_until.clone(),
        ocr_state,
        ocr_engine: row.ocr_engine.clone(),
        ocr_detail,
        rotated_deg: row.rotated_deg,
    }
}

pub(crate) fn file_view(session: &VaultSession, row: &FileRow) -> FileView {
    let lookup = OcrLookup::for_row(session, row);
    file_view_with_lookup(row, &lookup)
}

fn file_views(session: &VaultSession, rows: &[FileRow]) -> Vec<FileView> {
    let lookup = OcrLookup::build(session);
    rows.iter()
        .map(|row| file_view_with_lookup(row, &lookup))
        .collect()
}

fn exif_date_from_file(path: &Path) -> Option<NaiveDate> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_EXIF_READ_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    let mut cursor = Cursor::new(bytes.as_slice());
    let exif = exif::Reader::new().read_from_container(&mut cursor).ok()?;
    for tag in [exif::Tag::DateTimeOriginal, exif::Tag::DateTime] {
        if let Some(field) = exif.get_field(tag, exif::In::PRIMARY) {
            if let exif::Value::Ascii(values) = &field.value {
                for value in values {
                    if let Ok(text) = std::str::from_utf8(value) {
                        if let Some(date) = rules::parse_exif_date(text) {
                            return Some(date);
                        }
                    }
                }
            }
        }
    }
    None
}

fn modified_date_from_ms(mtime_ms: i64) -> Option<NaiveDate> {
    if mtime_ms <= 0 {
        return None;
    }
    Local
        .timestamp_millis_opt(mtime_ms)
        .single()
        .map(|time| time.date_naive())
}

fn ocr_text_for_row(root: &Path, row: &FileRow) -> String {
    metadata::read_ocr_record(root, &row.sha256)
        .ok()
        .flatten()
        .map(|record| record.text.replace("\r\n", "\n").replace('\r', "\n"))
        .unwrap_or_default()
}

fn raw_suggestion_for_row_with_text(
    session: &VaultSession,
    row: &FileRow,
    text: &str,
) -> Suggestion {
    let filename = basename(&row.vault_rel_path);
    let ext = row.ext.to_ascii_lowercase();
    let exif_date = if crate::intake::is_image_extension(&ext) && ext != "png" {
        existing_vault_file(session, &row.vault_rel_path)
            .ok()
            .and_then(|path| exif_date_from_file(&path))
    } else {
        None
    };
    let modified_date = modified_date_from_ms(row.mtime_ms);
    rules::suggest(SuggestInput {
        filename,
        text,
        today: Local::now().date_naive(),
        date_order: rules::system_date_order(),
        exif_date,
        modified_date,
    })
}

fn suggestion_for_row_with_text(
    session: &VaultSession,
    row: &FileRow,
    text: &str,
) -> (Suggestion, String) {
    let mut suggestion = raw_suggestion_for_row_with_text(session, row, text);
    let base_filename = suggestion.filename.clone();
    let saved = metadata::read_metadata(&session.root, &row.sha256)
        .ok()
        .flatten();
    let Some(saved) = saved.filter(Metadata::has_filed_details) else {
        return (suggestion, base_filename);
    };
    let saved_date = saved
        .date
        .as_deref()
        .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        .is_some();
    let details = resolve_filing_details(Some(&saved), &suggestion, &PreparedEdits::default());
    let filename =
        filename_for_details(&details, suggestion.doc_kind, basename(&row.vault_rel_path));
    let today = Local::now().date_naive();
    let reminder = match details.due_date.as_deref() {
        Some(value) => NaiveDate::parse_from_str(value, "%Y-%m-%d")
            .ok()
            .map(|date| {
                let (kind, source) = match &suggestion.reminder {
                    Some(existing) => (existing.kind, existing.source),
                    None => (
                        reminder_kind_for_doc_kind(suggestion.doc_kind),
                        ReminderSource::ExplicitDate,
                    ),
                };
                ReminderCandidate {
                    date,
                    kind,
                    source,
                    is_past: date < today,
                }
            }),
        None => None,
    };
    suggestion.date = details.date;
    suggestion.store = details.store;
    suggestion.item = details.item;
    suggestion.filename = filename;
    suggestion.reminder = reminder;
    if saved_date {
        suggestion.date_needs_check = false;
        suggestion.alt_date = None;
        suggestion.doubtful_fields.retain(|field| field != "date");
    }
    suggestion
        .doubtful_fields
        .retain(|field| field != "store" && field != "item");
    let base_filename = suggestion.filename.clone();
    (suggestion, base_filename)
}

fn suggestion_for_row(session: &VaultSession, row: &FileRow) -> (Suggestion, String) {
    let text = ocr_text_for_row(&session.root, row);
    suggestion_for_row_with_text(session, row, &text)
}

fn shown_name_for(
    session: &VaultSession,
    shelf: Option<ShelfKind>,
    date: NaiveDate,
    base_filename: &str,
) -> String {
    match shelf {
        Some(shelf) => {
            let dir = paths::filing_dir(&session.root, shelf, date.year());
            fsops::next_available_name(&dir, base_filename)
                .unwrap_or_else(|_| base_filename.to_string())
        }
        None => base_filename.to_string(),
    }
}

fn row_has_qr_code(root: &Path, row: &FileRow) -> bool {
    let ext = row.ext.to_ascii_lowercase();
    if !crate::intake::is_image_extension(&ext) || ext == "pdf" {
        return false;
    }
    metadata::read_ocr_has_code(root, &row.sha256)
        .ok()
        .flatten()
        .unwrap_or(false)
}

fn suggestion_view(
    suggestion: Suggestion,
    base_filename: &str,
    money: Option<MoneyView>,
    has_qr_code: bool,
) -> SuggestionView {
    SuggestionView {
        date: format_date(suggestion.date),
        date_needs_check: suggestion.date_needs_check,
        store: suggestion.store,
        item: suggestion.item,
        shelf: suggestion
            .shelf
            .map(|shelf| shelf.folder_name().to_string()),
        filename: paths::display_safe(&suggestion.filename),
        base_filename: paths::display_safe(base_filename),
        reminder: suggestion.reminder.map(|reminder| ReminderView {
            date: format_date(reminder.date),
            kind: match reminder.kind {
                ReminderKind::Warranty => "warranty",
                ReminderKind::Bill => "bill",
                ReminderKind::Id => "id",
                ReminderKind::Other => "other",
            }
            .to_string(),
            source: match reminder.source {
                ReminderSource::ExplicitDate => "explicitDate",
                ReminderSource::Duration => "duration",
            }
            .to_string(),
            is_past: reminder.is_past,
        }),
        doc_kind: suggestion.doc_kind.as_str().to_string(),
        doubtful_fields: suggestion.doubtful_fields,
        alt_date: suggestion.alt_date.map(format_date),
        money,
        has_qr_code,
    }
}

#[derive(Default)]
struct PreparedEdits {
    date: Option<String>,
    store: Option<Option<String>>,
    item: Option<Option<String>>,
    due_date: Option<Option<String>>,
    reminder_note: Option<Option<String>>,
    money_total: Option<Option<String>>,
    money_currency: Option<String>,
    money_direction: Option<MoneyDirection>,
}

impl PreparedEdits {
    fn has_any(&self) -> bool {
        self.date.is_some()
            || self.store.is_some()
            || self.item.is_some()
            || self.due_date.is_some()
            || self.reminder_note.is_some()
            || self.has_money()
    }

    fn has_money(&self) -> bool {
        self.money_total.is_some()
            || self.money_currency.is_some()
            || self.money_direction.is_some()
    }
}

fn invalid_amount() -> CommandError {
    CommandError::new("invalidAmount", "That amount isn't valid.")
}

fn invalid_currency() -> CommandError {
    CommandError::new("invalidAmount", "That currency isn't valid.")
}

fn invalid_direction() -> CommandError {
    CommandError::new("invalidAmount", "That money direction isn't valid.")
}

fn prepare_edits(edits: &FileEdits) -> Result<PreparedEdits, CommandError> {
    let date = match edits.date.as_deref().map(str::trim) {
        Some(value) if !value.is_empty() => Some(format_date(parse_chosen_date(value)?)),
        _ => None,
    };
    let due_date = match edits.due_date.as_deref() {
        None => None,
        Some(value) if value.trim().is_empty() => Some(None),
        Some(value) => Some(Some(format_date(parse_chosen_date(value)?))),
    };
    let store = edits.store.as_deref().map(|value| {
        if value.trim().is_empty() {
            None
        } else {
            Some(value.trim().to_string())
        }
    });
    let item = edits.item.as_deref().map(|value| {
        if value.trim().is_empty() {
            None
        } else {
            Some(value.trim().to_string())
        }
    });
    let reminder_note = edits.reminder_note.as_deref().map(|value| {
        if value.trim().is_empty() {
            None
        } else {
            Some(value.trim().to_string())
        }
    });
    let money_total = match edits.total_minor.as_deref() {
        None => None,
        Some("") => Some(None),
        Some(raw) => {
            let Some(value) = money::parse_total_minor_text(raw) else {
                return Err(invalid_amount());
            };
            Some(Some(value.to_string()))
        }
    };
    let money_currency = match edits.currency.as_deref() {
        None => None,
        Some(raw) => {
            if raw.len() != 3 || !raw.bytes().all(|byte| byte.is_ascii_alphabetic()) {
                return Err(invalid_currency());
            }
            let code = raw.to_ascii_uppercase();
            if crate::amounts::decimal_places(&code).is_none() {
                return Err(invalid_currency());
            }
            Some(code)
        }
    };
    let money_direction = match edits.money_direction.as_deref() {
        None => None,
        Some("out") => Some(MoneyDirection::Out),
        Some("in") => Some(MoneyDirection::In),
        Some("notPayment") | Some("not_payment") => Some(MoneyDirection::NotPayment),
        Some(_) => return Err(invalid_direction()),
    };
    Ok(PreparedEdits {
        date,
        store,
        item,
        due_date,
        reminder_note,
        money_total,
        money_currency,
        money_direction,
    })
}

struct FilingDetails {
    date: NaiveDate,
    store: Option<String>,
    item: Option<String>,
    due_date: Option<String>,
    reminder_note: Option<String>,
    state: String,
}

fn resolve_filing_details(
    saved: Option<&Metadata>,
    suggestion: &Suggestion,
    prepared: &PreparedEdits,
) -> FilingDetails {
    let saved_details = saved.is_some_and(Metadata::has_filed_details);
    let date = prepared
        .date
        .as_deref()
        .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        .or_else(|| {
            saved
                .and_then(|record| record.date.as_deref())
                .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        })
        .unwrap_or(suggestion.date);
    let store = match &prepared.store {
        Some(value) => value.clone(),
        None if saved_details => saved.and_then(|record| record.store.clone()),
        None => suggestion.store.clone(),
    };
    let item = match &prepared.item {
        Some(value) => value.clone(),
        None if saved_details => saved.and_then(|record| record.item.clone()),
        None => suggestion.item.clone(),
    };
    let due_date = match &prepared.due_date {
        Some(value) => value.clone(),
        None if saved_details => saved.and_then(|record| record.due_date.clone()),
        None => suggestion
            .reminder
            .as_ref()
            .filter(|reminder| !reminder.is_past)
            .map(|reminder| format_date(reminder.date)),
    };
    let reminder_note = match &prepared.reminder_note {
        Some(value) => value.clone(),
        None if saved_details => saved.and_then(|record| record.reminder_note.clone()),
        None => None,
    };
    let base_state = saved
        .map(|record| record.state.clone())
        .unwrap_or_else(|| "none".to_string());
    let state = if due_date.is_some() && base_state == "none" {
        "pending".to_string()
    } else if due_date.is_none() && base_state == "pending" {
        "none".to_string()
    } else {
        base_state
    };
    FilingDetails {
        date,
        store,
        item,
        due_date,
        reminder_note,
        state,
    }
}

fn filename_for_details(
    details: &FilingDetails,
    doc_kind: DocKind,
    original_filename: &str,
) -> String {
    rules::filename_for(
        details.date,
        details.store.as_deref(),
        details.item.as_deref(),
        doc_kind,
        original_filename,
    )
}

fn reminder_kind_for_doc_kind(doc_kind: DocKind) -> ReminderKind {
    match doc_kind {
        DocKind::Warranty => ReminderKind::Warranty,
        DocKind::Bill => ReminderKind::Bill,
        DocKind::Id => ReminderKind::Id,
        _ => ReminderKind::Other,
    }
}

fn apply_prepared_edits(record: &mut Metadata, prepared: &PreparedEdits) {
    if let Some(date) = &prepared.date {
        record.date = Some(date.clone());
    }
    if let Some(store) = &prepared.store {
        record.store = store.clone();
    }
    if let Some(item) = &prepared.item {
        record.item = item.clone();
    }
    if let Some(due_date) = &prepared.due_date {
        record.due_date = due_date.clone();
    }
    if let Some(reminder_note) = &prepared.reminder_note {
        record.reminder_note = reminder_note.clone();
    }
    if record.due_date.is_some() && record.state == "none" {
        record.state = "pending".to_string();
    } else if record.due_date.is_none() && record.state == "pending" {
        record.state = "none".to_string();
    }
}

fn shop_for_row(session: &VaultSession, row: &FileRow) -> Option<String> {
    metadata::read_metadata(&session.root, &row.sha256)
        .ok()
        .flatten()
        .and_then(|record| record.store)
        .or_else(|| row.store_text.clone())
}

fn apply_money_edits_to_record(
    record: &mut MoneyRecord,
    prepared: &PreparedEdits,
) -> Result<(), CommandError> {
    if !prepared.has_money() {
        return Ok(());
    }
    let old_total_typed = record.total_is_typed();
    let old_currency_typed = record.currency_is_typed();
    record.source = MoneySource::Typed;
    record.total_typed = Some(old_total_typed || prepared.money_total.is_some());
    record.currency_typed = Some(old_currency_typed || prepared.money_currency.is_some());
    let total_edited = prepared.money_total.is_some();
    if prepared.money_currency.is_some() {
        record.currency_from = None;
    }
    if let Some(currency) = prepared.money_currency.as_deref() {
        if total_edited {
            let places = crate::amounts::decimal_places(currency).ok_or_else(invalid_currency)?;
            record.currency = Some(currency.to_string());
            record.places = places;
        } else {
            money::set_currency(record, Some(currency)).map_err(|error| match error {
                money::MoneyError::InvalidCurrency => invalid_currency(),
                _ => invalid_amount(),
            })?;
        }
    }
    if let Some(total) = &prepared.money_total {
        match total {
            Some(value) => {
                record.total_minor = Some(value.clone());
                record.amount_needs_check = false;
                if prepared.money_currency.is_none() {
                    record.places = record
                        .currency
                        .as_deref()
                        .and_then(crate::amounts::decimal_places)
                        .unwrap_or(2);
                }
            }
            None => {
                record.total_minor = None;
                record.amount_needs_check = false;
            }
        }
    }
    if let Some(direction) = prepared.money_direction {
        record.money_direction = Some(direction);
    }
    Ok(())
}

fn money_doc_kind(doc_kind: DocKind) -> MoneyDocKind {
    crate::money_backfill::money_doc_kind(doc_kind)
}

#[derive(Clone)]
pub(crate) struct CachedMoneyReading {
    text_hash: [u8; 32],
    doc_kind: DocKind,
    shop_currency: Option<String>,
    usual_currency: Option<String>,
    shop_direction: Option<MoneyDirection>,
    reading: Option<crate::amounts::AmountReading>,
    currency_from_shop: bool,
}

#[derive(Clone)]
struct TextMoneyReading {
    reading: crate::amounts::AmountReading,
    currency_from_shop: bool,
}

pub(crate) struct MoneyReadingCache {
    entries: HashMap<String, CachedMoneyReading>,
    order: VecDeque<String>,
}

impl MoneyReadingCache {
    pub(crate) fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    fn insert(&mut self, sha256: String, entry: CachedMoneyReading) {
        if !self.entries.contains_key(&sha256) {
            while self.entries.len() >= 32 {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                self.entries.remove(&oldest);
            }
            self.order.push_back(sha256.clone());
        }
        self.entries.insert(sha256, entry);
    }
}

fn reading_text_hash(text: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    let digest = hasher.finalize();
    let mut hash = [0u8; 32];
    hash.copy_from_slice(digest.as_slice());
    hash
}

fn money_reading_from_text(
    session: &VaultSession,
    row: &FileRow,
    doc_kind: DocKind,
    text: &str,
    saved_store: Option<Option<String>>,
    remember_direction: bool,
) -> Option<TextMoneyReading> {
    let root = &session.root;
    let saved_store = match saved_store {
        Some(store) => store,
        None => metadata::read_metadata(root, &row.sha256)
            .ok()
            .flatten()
            .and_then(|record| record.store),
    };
    let saved_shop = saved_store.or_else(|| row.store_text.clone());
    let (shop_currency, usual_currency) =
        crate::money_backfill::typed_currency_choices(root, saved_shop.as_deref());
    let shop_direction = if remember_direction {
        saved_shop
            .as_deref()
            .and_then(money::shop_key)
            .and_then(|key| money::remembered_shop_direction(root, &key))
    } else {
        None
    };
    let text_hash = reading_text_hash(text);
    {
        let guard = session
            .money_reading_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = guard.entries.get(&row.sha256) {
            if cached.doc_kind == doc_kind
                && cached.text_hash == text_hash
                && cached.shop_currency == shop_currency
                && cached.usual_currency == usual_currency
                && cached.shop_direction == shop_direction
            {
                return cached.reading.clone().map(|reading| TextMoneyReading {
                    reading,
                    currency_from_shop: cached.currency_from_shop,
                });
            }
        }
    }
    let choices = crate::amounts::CurrencyChoices {
        shop_currency: shop_currency.as_deref(),
        usual_currency: usual_currency.as_deref(),
    };
    let mut reading = crate::money_backfill::read_money_from_text(text, doc_kind, &choices);
    if let Some(found) = reading.as_mut() {
        money::apply_remembered_direction(found, text, shop_direction);
    }
    let currency_from_shop = reading.as_ref().is_some_and(|reading| {
        crate::money_backfill::reading_uses_shop_currency(text, &choices, reading)
    });
    {
        let mut guard = session
            .money_reading_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.insert(
            row.sha256.clone(),
            CachedMoneyReading {
                text_hash,
                doc_kind,
                shop_currency,
                usual_currency,
                shop_direction,
                reading: reading.clone(),
                currency_from_shop,
            },
        );
    }
    reading.map(|reading| TextMoneyReading {
        reading,
        currency_from_shop,
    })
}

fn money_view_from_reading(reading: &crate::amounts::AmountReading) -> MoneyView {
    // A guessed currency is shown in hundredths, exactly as its record will hold it.
    let (total_minor, amount_needs_check) = if reading.currency_is_guess {
        let record =
            MoneyRecord::from_reading(String::new(), String::new(), MoneyDocKind::Other, reading);
        (record.total_minor, record.amount_needs_check)
    } else {
        (
            reading.total_minor.map(|value| value.to_string()),
            reading.amount_needs_check,
        )
    };
    MoneyView {
        total_minor,
        currency: reading.currency.clone(),
        money_direction: reading.money_direction.map(MoneyDirection::from),
        amount_needs_check,
        currency_is_guess: reading.currency_is_guess,
    }
}

fn money_view_from_record(
    record: &MoneyRecord,
    reading: Option<&crate::amounts::AmountReading>,
) -> MoneyView {
    let guess = if record.currency.is_none() && record.source != MoneySource::Typed {
        reading
            .filter(|reading| reading.currency_is_guess)
            .and_then(|reading| reading.currency.clone())
    } else {
        None
    };
    // The window puts the point where the sure currency puts it, or in hundredths. A record
    // can hold other places, as when 12.50 is later called yen; only the view is moved.
    let places = record
        .currency
        .as_deref()
        .and_then(crate::amounts::decimal_places)
        .unwrap_or(2);
    let total = record
        .total_minor
        .as_deref()
        .and_then(money::parse_total_minor_text);
    let (total_minor, lossy) = match total {
        Some(total) if record.places != places => {
            money::rescaled_total(total, record.places, places)
        }
        _ => (record.total_minor.clone(), false),
    };
    MoneyView {
        total_minor,
        currency: record.currency.clone().or(guess.clone()),
        money_direction: record.money_direction,
        amount_needs_check: record.amount_needs_check || lossy,
        currency_is_guess: guess.is_some(),
    }
}

fn money_view_for_row(
    session: &VaultSession,
    row: &FileRow,
    doc_kind: DocKind,
    prepared: Option<&PreparedEdits>,
    text: &str,
    saved_store: Option<Option<String>>,
) -> Result<Option<MoneyView>, CommandError> {
    let existing = money::suggestion_record(&session.root, &row.sha256);
    let needs_reading = prepared.is_some_and(|prepared| prepared.has_money())
        || match &existing {
            None => true,
            Some(record) => record.currency.is_none() && record.source != MoneySource::Typed,
        };
    let reading = if needs_reading {
        money_reading_from_text(
            session,
            row,
            doc_kind,
            text,
            saved_store,
            filed_shelf_kind(row).is_none(),
        )
    } else {
        None
    };
    if let Some(prepared) = prepared.filter(|prepared| prepared.has_money()) {
        let mut record = existing.clone().unwrap_or_else(|| {
            reading
                .as_ref()
                .map(|reading| {
                    let mut record = MoneyRecord::from_reading(
                        row.sha256.clone(),
                        row.vault_rel_path.clone(),
                        money_doc_kind(doc_kind),
                        &reading.reading,
                    );
                    if reading.currency_from_shop {
                        record.mark_currency_from_shop();
                    }
                    record
                })
                .unwrap_or_else(|| {
                    MoneyRecord::new(
                        row.sha256.clone(),
                        row.vault_rel_path.clone(),
                        money_doc_kind(doc_kind),
                        MoneySource::Read,
                    )
                })
        });
        apply_money_edits_to_record(&mut record, prepared)?;
        return Ok(Some(money_view_from_record(
            &record,
            reading.as_ref().map(|reading| &reading.reading),
        )));
    }
    if let Some(record) = existing {
        if record.doc_kind == MoneyDocKind::Other && record.total_minor.is_none() {
            return Ok(None);
        }
        return Ok(Some(money_view_from_record(
            &record,
            reading.as_ref().map(|reading| &reading.reading),
        )));
    }
    let Some(reading) = reading else {
        return Ok(None);
    };
    if matches!(doc_kind, DocKind::Unknown)
        && reading.reading.total_minor.is_none()
        && !reading.reading.currency_is_guess
    {
        return Ok(None);
    }
    Ok(Some(money_view_from_reading(&reading.reading)))
}

pub(crate) fn normalize_requested_filename(raw: &str, original_ext: &str) -> String {
    let trimmed = raw.trim().trim_end_matches([' ', '.']);
    if original_ext.is_empty() {
        return paths::sanitize_component(trimmed);
    }
    let suffix = format!(".{original_ext}");
    if trimmed
        .to_ascii_lowercase()
        .ends_with(&suffix.to_ascii_lowercase())
    {
        let kept = paths::sanitize_full_component(trimmed);
        return if kept
            .to_ascii_lowercase()
            .ends_with(&suffix.to_ascii_lowercase())
        {
            kept
        } else {
            format!("untitled.{original_ext}")
        };
    }
    let sanitized = paths::sanitize_component(trimmed);
    let combined = format!("{sanitized}.{original_ext}");
    let sanitized_again = paths::sanitize_full_component(&combined);
    if sanitized_again == paths::FALLBACK_COMPONENT {
        format!("untitled.{original_ext}")
    } else {
        sanitized_again
    }
}

pub(crate) fn apply_rotation(mut image: DynamicImage, rotated_deg: i32) -> DynamicImage {
    match rotated_deg.rem_euclid(360) {
        90 => image = image.rotate90(),
        180 => image = image.rotate180(),
        270 => image = image.rotate270(),
        _ => {}
    }
    image
}

pub(crate) fn capped_image(image: DynamicImage, max_px: u32) -> DynamicImage {
    let width = image.width();
    let height = image.height();
    let longest = width.max(height);
    if longest == 0 || longest <= max_px {
        return image;
    }
    let width_new = ((u64::from(width) * u64::from(max_px)) / u64::from(longest)).max(1) as u32;
    let height_new = ((u64::from(height) * u64::from(max_px)) / u64::from(longest)).max(1) as u32;
    image.resize_exact(width_new, height_new, FilterType::CatmullRom)
}

pub(crate) fn encode_png(image: &DynamicImage) -> Result<Vec<u8>, CommandError> {
    let mut bytes = Vec::new();
    let mut cursor = Cursor::new(&mut bytes);
    image
        .write_to(&mut cursor, ImageFormat::Png)
        .map_err(|_| CommandError::new("unreadable", "This page couldn't be shown."))?;
    Ok(bytes)
}

fn is_image_ext(ext: &str) -> bool {
    crate::intake::is_image_extension(ext)
}

pub(crate) fn is_image_ext_for_qr(ext: &str) -> bool {
    is_image_ext(ext)
}

pub(crate) fn filed_shelf_kind(row: &FileRow) -> Option<ShelfKind> {
    if let Some(name) = row.shelf.as_deref() {
        if let Some(shelf) = shelf_from_str(name) {
            return Some(shelf);
        }
    }
    let first = row.vault_rel_path.split('/').next()?;
    if first.eq_ignore_ascii_case("Inbox") {
        return None;
    }
    shelf_from_str(first)
}

fn metadata_from_row(row: &FileRow) -> Metadata {
    let mut record = Metadata::new(row.sha256.clone(), row.vault_rel_path.clone());
    record.store = row.store_text.clone();
    record.item = row.item_text.clone();
    record.date = row.date_text.clone();
    record.due_date = row.due_date.clone();
    record.reminder_note = row.reminder_note.clone();
    record.state = row.state.clone().unwrap_or_else(|| "none".to_string());
    record.snoozed_until = row.snoozed_until.clone();
    record.filed_at_us = row.filed_at_us;
    if row.rotated_deg.rem_euclid(360) != 0 {
        record.set_rotation_deg(row.rotated_deg);
    }
    record
}

const NEWER_LIGPIT_MESSAGE: &str =
    "A newer Ligpit saved this paper's details. Update Ligpit to change it.";

fn map_metadata_read_error(error: metadata::MetadataError) -> CommandError {
    match error {
        metadata::MetadataError::UnsupportedVersion { .. } => {
            CommandError::new("newerLigpit", NEWER_LIGPIT_MESSAGE)
        }
        _ => CommandError::new("metadataFailed", "This file's details couldn't be saved."),
    }
}

fn map_money_read_error_ref(error: &money::MoneyError) -> CommandError {
    match error {
        money::MoneyError::UnsupportedVersion { .. } => {
            CommandError::new("newerLigpit", NEWER_LIGPIT_MESSAGE)
        }
        _ => CommandError::new(
            "moneyFailed",
            "This paper's amount couldn't be read, so the amount you typed wasn't saved. Nothing was changed.",
        ),
    }
}

pub(crate) fn map_money_read_error(error: money::MoneyError) -> CommandError {
    map_money_read_error_ref(&error)
}

pub(crate) fn map_move_error(error: &fsops::FsError) -> CommandError {
    if matches!(error, fsops::FsError::CaseRenameUnsupported { .. }) {
        CommandError::new(
            "moveFailed",
            "This file system can't change only the capitals of a name. Choose a different name.",
        )
    } else if error.is_sharing_violation() {
        CommandError::new(
            "fileInUse",
            "This file is open in another app. Close it and try again.",
        )
    } else if error.is_permission_denied() {
        CommandError::new(
            "moveFailed",
            "This file couldn't be moved. The folder can't be written to.",
        )
    } else {
        CommandError::new(
            "moveFailed",
            "This file couldn't be moved. Nothing was changed.",
        )
    }
}

pub(crate) fn enqueue_after_move(session: &VaultSession, old_rel_path: &str, new_rel_path: &str) {
    let old_path = session.root.join(old_rel_path);
    let new_path = session.root.join(new_rel_path);
    if session.queue.take_force(&old_path) {
        session.queue.reread_path(&new_path);
    } else {
        session.queue.enqueue(vec![new_path]);
    }
}

enum PaperEdit {
    Move {
        shelf: ShelfKind,
        date: Option<NaiveDate>,
    },
    Rename {
        name: String,
    },
}

fn metadata_changed_apart_from_turn(written: &Metadata, current: Option<&Metadata>) -> bool {
    match current {
        Some(current) => {
            let mut expected = written.clone();
            expected.rotated_deg = None;
            expected.last_known_rel_path.clear();
            expected.filed_at_us = None;
            let mut actual = current.clone();
            actual.rotated_deg = None;
            actual.last_known_rel_path.clear();
            actual.filed_at_us = None;
            expected != actual
        }
        // A missing record file (deleted or not yet synced) is treated as the
        // filing's own record unchanged, so Undo restores what was there before.
        None => false,
    }
}

fn metadata_unchanged_apart_from_turn(written: &Metadata, current: Option<&Metadata>) -> bool {
    match current {
        Some(current) => {
            let mut expected = written.clone();
            expected.rotated_deg = None;
            expected.last_known_rel_path.clear();
            let mut actual = current.clone();
            actual.rotated_deg = None;
            actual.last_known_rel_path.clear();
            expected == actual
        }
        None => true,
    }
}

fn map_money_write_error(_error: money::MoneyError) -> CommandError {
    CommandError::new("moneyFailed", "This paper's amount couldn't be saved.")
}

pub(crate) fn write_money_record(root: &Path, record: &MoneyRecord) -> Result<(), CommandError> {
    if super::take_fail_next_money_write() {
        return Err(map_money_write_error(money::MoneyError::Io {
            path: root.to_path_buf(),
            source: std::io::Error::other("injected money write stop"),
        }));
    }
    money::write(root, record).map_err(map_money_write_error)
}

/// Puts metadata and (when asked) the money record back as they were before a
/// filing attempt. Used by every failure path of filing so no half state stays.
fn restore_previous_details(
    session: &VaultSession,
    sha256: &str,
    previous_metadata: Option<&Metadata>,
    previous_money: Option<Option<&MoneyRecord>>,
) -> Result<(), CommandError> {
    let metadata_result = match previous_metadata {
        Some(metadata) => metadata::write_metadata(&session.root, metadata),
        None => metadata::remove_metadata(&session.root, sha256).map(|_| ()),
    }
    .map_err(|_| CommandError::new("metadataFailed", "This file's details couldn't be saved."));
    if metadata_result.is_ok() {
        match previous_metadata {
            Some(metadata) => money::note_paper_metadata(
                &session.root,
                sha256,
                metadata.filed_at_us,
                metadata.store.clone(),
            ),
            None => money::note_paper_metadata(&session.root, sha256, None, None),
        }
    }
    let money_result = match previous_money {
        None => Ok(()),
        Some(previous) => match money::read(&session.root, sha256) {
            Ok(current) => match previous {
                Some(previous) if current.as_ref() != Some(previous) => {
                    money::restore(&session.root, previous).map_err(map_money_write_error)
                }
                Some(_) => Ok(()),
                None => money::remove(&session.root, sha256)
                    .map(|_| ())
                    .map_err(map_money_write_error),
            },
            Err(_) => Ok(()),
        },
    };
    metadata_result.and(money_result)
}

fn restore_previous_money(
    root: &Path,
    previous: Option<&MoneyRecord>,
    sha256: &str,
) -> Result<(), money::MoneyError> {
    match previous {
        Some(record) => money::restore(root, record),
        None => money::remove(root, sha256).map(|_| ()),
    }
}

/// Turns a Windows verbatim path into the ordinary form Explorer accepts:
/// `\\?\C:\...` becomes `C:\...` and `\\?\UNC\server\share`
/// becomes `\\server\share`. Other paths are returned unchanged.
pub fn explorer_display_path(path: &str) -> String {
    if path
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r"\\?\UNC\"))
    {
        format!(r"\\{}", &path[8..])
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        path.to_string()
    }
}

/// The single raw argument Explorer expects to select one file, in the form
/// Microsoft documents: `/select,"C:\path with spaces\file.pdf"`. Pure so
/// the same tests run on every platform.
pub fn explorer_select_arg(path: &str) -> String {
    format!("/select,\"{}\"", explorer_display_path(path))
}

/// Program and separate arguments used to show a file selected in Finder or
/// Explorer. The program is started directly, never through a shell.
pub fn reveal_command_for(path: &Path) -> (String, Vec<String>) {
    #[cfg(target_os = "macos")]
    {
        (
            "/usr/bin/open".to_string(),
            vec!["-R".to_string(), path.to_string_lossy().into_owned()],
        )
    }
    #[cfg(windows)]
    {
        (
            "explorer.exe".to_string(),
            vec![explorer_select_arg(&path.to_string_lossy())],
        )
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let folder = path.parent().unwrap_or(path);
        (
            "xdg-open".to_string(),
            vec![folder.to_string_lossy().into_owned()],
        )
    }
}

/// Starts a program directly with separate arguments and waits for it on a
/// background thread, so finished programs are reaped without holding up the
/// command.
pub fn spawn_and_wait_in_background(program: &str, args: &[String]) -> Result<u32, String> {
    use std::process::{Command, Stdio};
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        for arg in args {
            command.raw_arg(arg);
        }
    }
    #[cfg(not(windows))]
    {
        command.args(args);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let pid = child.id();
    std::thread::Builder::new()
        .name("ligpit-reveal-wait".to_string())
        .spawn(move || {
            let _ = child.wait();
        })
        .map_err(|error| error.to_string())?;
    Ok(pid)
}

fn default_reveal_launcher(program: &str, args: &[String]) -> Result<(), String> {
    spawn_and_wait_in_background(program, args).map(|_| ())
}

fn remove_empty_created_year_dir(session: &VaultSession, app: &AppState, year_dir_rel: &str) {
    if crate::vault::is_year_dir_rel(year_dir_rel)
        && app.is_session_created_year_dir(year_dir_rel)
        && crate::vault::remove_created_year_dir_if_empty(&session.root, year_dir_rel)
    {
        app.forget_session_created_year_dir(session, year_dir_rel);
    }
}

impl AppState {
    pub fn import_paths<T: AsRef<Path>>(
        &self,
        paths: Vec<T>,
    ) -> Result<Vec<ImportedFile>, CommandError> {
        let session = self.session()?;
        let _import_guard = self
            .import_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _apply_guard = self.lock_apply();
        #[cfg(debug_assertions)]
        let after_pause = {
            let path_strings = paths
                .iter()
                .map(|path| path.as_ref().to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            if let Some(pause) = super::testing::take_import_pause_for(path_strings.iter().cloned())
            {
                pause.enter_and_wait();
            }
            super::testing::take_import_after_pause_for(path_strings.into_iter())
        };
        canonical_vault_root(&session)?;
        let inbox_dir = session.root.join("Inbox");
        fsops::ensure_dir(&inbox_dir).map_err(|_| CommandError::vault_unavailable())?;
        let root_canon =
            fs::canonicalize(&session.root).map_err(|_| CommandError::vault_missing())?;
        let total = paths.len();
        let mut results = Vec::with_capacity(total);
        let mut changed_storage = false;
        let mut progress = ImportProgress::new(&self.import_sink, total);

        for (processed, raw) in paths.into_iter().enumerate() {
            #[cfg(debug_assertions)]
            if let Some((gate, after)) = after_pause.as_ref() {
                if processed == *after {
                    gate.enter_and_wait();
                }
            }
            progress.update(processed);
            let source = raw.as_ref().to_path_buf();
            let check = match intake::check_import_source(&source) {
                Ok(check) => check,
                Err(result) => {
                    results.push(*result);
                    continue;
                }
            };

            if let Ok(source_canon) = fs::canonicalize(&source) {
                if source_canon.starts_with(&root_canon) {
                    let relative = source_canon
                        .strip_prefix(&root_canon)
                        .map(path_components_join)
                        .unwrap_or_default();
                    results.push(ImportedFile::already_in_vault(check.source_name, relative));
                    continue;
                }
            }

            let pre_hash = match fsops::sha256_file(&source) {
                Ok(hash) => hash,
                Err(_) => {
                    results.push(ImportedFile::not_added(
                        check.source_name,
                        "readFailed",
                        "This file couldn't be read.",
                    ));
                    continue;
                }
            };
            let _content_guard = self.acquire_content_gate(&pre_hash);

            match session.db.find_file_by_sha(&pre_hash) {
                Ok(Some(existing)) => {
                    let existing_path = session.root.join(&existing.vault_rel_path);
                    let source_len = fs::symlink_metadata(&source)
                        .ok()
                        .filter(|meta| meta.is_file())
                        .map(|meta| meta.len());
                    let existing_meta = fs::symlink_metadata(&existing_path)
                        .ok()
                        .filter(|meta| meta.is_file());
                    let same_bytes_now = metadata::is_valid_rel_path(&existing.vault_rel_path)
                        && match (existing_meta, source_len) {
                            (Some(meta), Some(source_len)) => {
                                if fsops::is_cloud_placeholder(&existing_path).unwrap_or(false) {
                                    source_len == existing.bytes.max(0) as u64
                                } else {
                                    source_len == meta.len()
                                        && fsops::sha256_file(&existing_path)
                                            .map(|hash| hash == pre_hash)
                                            .unwrap_or(false)
                                }
                            }
                            _ => false,
                        };
                    if same_bytes_now {
                        results.push(ImportedFile::duplicate(
                            check.source_name,
                            existing.vault_rel_path,
                            existing.sha256,
                            existing.bytes.max(0) as u64,
                            existing.id,
                        ));
                        continue;
                    }
                }
                Ok(None) => {}
                Err(crate::db::DbError::Closed) => {
                    results.push(ImportedFile::not_added(
                        check.source_name,
                        "vaultChanged",
                        "The Vault changed. Add the file again.",
                    ));
                    continue;
                }
                Err(_) => {
                    results.push(ImportedFile::not_added(
                        check.source_name,
                        "indexFailed",
                        "This file couldn't be added to the index.",
                    ));
                    continue;
                }
            }

            let ext_for_name = Path::new(&check.source_name)
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let mut created_dirs: Vec<String> = Vec::new();
            let mut qr_record_details: Option<QrRecordWrite> = None;
            let candidate = crate::qr::find_qr_candidate(&source);
            let mut candidate_guard = None;
            let wants_qr = if let Some(candidate) = candidate.as_ref() {
                candidate_guard = Some(CandidateReadGuard {
                    queue: &session.queue,
                    sha256: pre_hash.clone(),
                    keep: false,
                });
                let words = session.queue.read_candidate_words(
                    &pre_hash,
                    Arc::clone(&candidate.image),
                    candidate.codes.clone(),
                    CANDIDATE_READ_TIMEOUT,
                    &mut || progress.heartbeat(processed),
                );
                words.is_some_and(|words| {
                    crate::qr::words_allow_code(candidate.understanding.kind, &words)
                })
            } else {
                false
            };
            let (mut result, published, qr_understanding) = if let (true, Some(candidate)) =
                (wants_qr, candidate.as_ref())
            {
                let understanding = &candidate.understanding;
                let kind_folder = crate::qr::kind_folder_name(understanding.kind);
                let folder_rel = format!("{}/{}", crate::qr::QR_CODES_FOLDER, kind_folder);
                let root_dir = session.root.join(crate::qr::QR_CODES_FOLDER);
                let kind_dir = root_dir.join(&kind_folder);
                let root_was_missing = matches!(fsops::entry_kind_no_follow(&root_dir), Ok(None));
                let kind_was_missing = matches!(fsops::entry_kind_no_follow(&kind_dir), Ok(None));
                if let Err(error) = ensure_real_folders(&session.root, &folder_rel) {
                    results.push(intake::copy_failure(check.source_name.clone(), &error));
                    continue;
                }
                let proposed_name = understanding.suggested_file_name(&ext_for_name);
                let dest_dir = session.root.join(&folder_rel);
                let published = match fsops::copy_into_dir(&source, &dest_dir, &proposed_name) {
                    Ok(published) => published,
                    Err(error) => {
                        if root_was_missing && kind_was_missing {
                            let _ = fs::remove_dir(&kind_dir);
                        }
                        if root_was_missing {
                            let _ = fs::remove_dir(&root_dir);
                        }
                        results.push(intake::copy_failure(check.source_name.clone(), &error));
                        continue;
                    }
                };
                if root_was_missing {
                    created_dirs.push(crate::qr::QR_CODES_FOLDER.to_string());
                }
                if kind_was_missing {
                    created_dirs.push(folder_rel.clone());
                }
                let rel_path = path_components_join(
                    published
                        .path
                        .strip_prefix(&session.root)
                        .unwrap_or(&published.path),
                );
                let mut result = ImportedFile::imported(check.source_name.clone());
                result.path = Some(rel_path);
                result.sha256 = Some(published.sha256.clone());
                result.bytes = Some(published.bytes);
                result.in_qr_codes = true;
                (result, published, Some(understanding.clone()))
            } else {
                let (result, published) = intake::import_local_file_detailed(&source, &inbox_dir);
                let Some(published) = published else {
                    results.push(result);
                    continue;
                };
                (result, published, None)
            };
            let Some(rel_path) = result.path.clone() else {
                results.push(ImportedFile::not_added(
                    result.source_name.clone(),
                    "copyFailed",
                    "This file couldn't be copied. Your original is unchanged.",
                ));
                continue;
            };
            changed_storage = true;
            let sha = published.sha256.clone();
            let bytes = published.bytes;

            if let Some(understanding) = qr_understanding.as_ref() {
                let record_file = crate::qr::record_path(&session.root, &sha);
                let record_dir_was_missing = matches!(
                    fsops::entry_kind_no_follow(&crate::qr::qr_dir(&session.root)),
                    Ok(None)
                );
                match crate::qr::read_record(&session.root, &sha) {
                    Ok(None) => {
                        let mut record = understanding.record(&sha, &rel_path);
                        // The quick look cannot say "no" for the whole picture;
                        // only a full check that worked can fill false later.
                        record.contains_sign_in_code = candidate.as_ref().and_then(|found| {
                            crate::qr::codes_contain_sign_in(&found.codes).then_some(true)
                        });
                        if crate::qr::write_record(&session.root, &record).is_err() {
                            let _ = fs::remove_file(&published.path);
                            for dir in created_dirs.iter().rev() {
                                let _ = fs::remove_dir(rel_path_to_abs(&session.root, dir));
                            }
                            if record_dir_was_missing {
                                let _ = fs::remove_dir(crate::qr::qr_dir(&session.root));
                            }
                            results.push(ImportedFile::not_added(
                                result.source_name.clone(),
                                "copyFailed",
                                "This file couldn't be copied. Your original is unchanged.",
                            ));
                            continue;
                        }
                        if record_dir_was_missing {
                            created_dirs.push(".ligpit/qr".to_string());
                        }
                        qr_record_details = Some(QrRecordWrite {
                            wrote: true,
                            previous: None,
                            written: fs::read(&record_file).ok(),
                        });
                    }
                    Ok(Some(mut existing)) => {
                        if !metadata::same_rel_path(&existing.last_known_rel_path, &rel_path) {
                            let previous = fs::read(&record_file).ok();
                            existing.last_known_rel_path = rel_path.clone();
                            if crate::qr::write_record(&session.root, &existing).is_ok() {
                                qr_record_details = Some(QrRecordWrite {
                                    wrote: true,
                                    previous,
                                    written: fs::read(&record_file).ok(),
                                });
                            }
                        }
                    }
                    Err(_) => {}
                }
            }

            let (wrote_qr_record, previous_qr_record, written_qr_record) = match qr_record_details {
                Some(details) => (details.wrote, details.previous, details.written),
                None => (false, None, None),
            };
            let ext = Path::new(&rel_path)
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let _ = super::remove::record_copied_in(&session.root, &sha);
            self.mark_copied_in(&sha);

            let mut ocr_state = "queued".to_string();
            if ext == "pdf" {
                if let Ok(file_bytes) = read_pdf_capped(&published.path) {
                    if matches!(
                        pdf::open_in_folder(&file_bytes, &session.root),
                        Ok(PdfOpen::NeedsPassword)
                    ) {
                        ocr_state = "needs_password".to_string();
                        let _ = metadata::write_ocr_state(
                            &session.root,
                            &sha,
                            "needs_password",
                            None,
                            "",
                        );
                    }
                }
            }
            let mtime_ms = fs::symlink_metadata(&published.path)
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as i64)
                .unwrap_or(0);
            let row = FileRow {
                id: 0,
                vault_rel_path: rel_path.clone(),
                sha256: sha.clone(),
                bytes: bytes as i64,
                mtime_ms,
                ext,
                shelf: None,
                year: None,
                date_text: None,
                store_text: None,
                item_text: None,
                due_date: None,
                reminder_note: None,
                state: Some("none".to_string()),
                snoozed_until: None,
                ocr_state: ocr_state.clone(),
                ocr_engine: None,
                rotated_deg: 0,
                filed_at_us: None,
            };
            let insert_result = if super::take_fail_next_import_index_insert() {
                Err(crate::db::DbError::Sqlite(rusqlite::Error::InvalidQuery))
            } else {
                session.db.insert_file_row(&row)
            };
            match insert_result {
                Ok(id) => {
                    result.id = Some(id);
                    result.path = Some(rel_path.clone());
                    result.sha256 = Some(sha.clone());
                    result.bytes = Some(bytes);
                    let _ = crate::search::refresh_qr_search_row(&session.root, &session.db, id);
                    if ocr_state == "queued"
                        && matches!(
                            fsops::entry_kind_no_follow(&metadata::ocr_dir(&session.root)),
                            Ok(None)
                        )
                    {
                        created_dirs.push(".ligpit/ocr".to_string());
                    }
                    self.record_import_undo(super::ImportUndoEntry {
                        id,
                        vault_root: session.root.clone(),
                        source_path: source.clone(),
                        rel_path: rel_path.clone(),
                        sha256: sha.clone(),
                        wrote_qr_record,
                        previous_qr_record,
                        written_qr_record,
                        created_dirs,
                    });
                    results.push(result);
                    if ocr_state == "queued" {
                        if let Some(guard) = candidate_guard.as_mut() {
                            guard.keep = true;
                        }
                        session.queue.enqueue(vec![published.path.clone()]);
                    }
                }
                Err(error) => {
                    let code = if matches!(error, crate::db::DbError::Closed) {
                        "vaultChanged"
                    } else {
                        "indexFailed"
                    };
                    let in_qr_codes = result.in_qr_codes;
                    let message = if in_qr_codes {
                        "This file is in QR Codes and will be indexed when the index is rebuilt."
                    } else {
                        "This file is in Inbox and will be indexed when the index is rebuilt."
                    };
                    results.push(ImportedFile {
                        source_name: result.source_name.clone(),
                        status: ImportStatus::Imported,
                        path: Some(rel_path),
                        duplicate_of: None,
                        sha256: Some(sha),
                        bytes: Some(bytes),
                        id: None,
                        code: Some(code.to_string()),
                        message: Some(message.to_string()),
                        in_qr_codes,
                    });
                }
            }
        }
        if changed_storage {
            self.storage_revision.fetch_add(1, Ordering::SeqCst);
        }
        progress.finish(total);
        Ok(results)
    }

    pub fn list_inbox(&self) -> Result<Vec<FileView>, CommandError> {
        let session = self.session()?;
        let mut rows: Vec<FileRow> = session
            .db
            .files_for_inbox()
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?
            .into_iter()
            .filter(|row| metadata::is_valid_rel_path(&row.vault_rel_path))
            .collect();
        rows.sort_by_key(|row| row.id);
        Ok(file_views(&session, &rows))
    }

    pub fn get_file(&self, id: i64) -> Result<FileView, CommandError> {
        let session = self.session()?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        Ok(file_view(&session, &row))
    }

    fn remember_shown(&self, id: i64, base: &str, shown: &str, shelf: Option<String>) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .shown_names
            .insert(
                id,
                super::ShownName {
                    base: base.to_string(),
                    shown: shown.to_string(),
                    shelf,
                },
            );
    }

    pub fn describe_files(&self, ids: &[i64]) -> Result<Vec<DescribedFile>, CommandError> {
        if ids.len() > DESCRIBE_FILES_LIMIT {
            return Err(CommandError::new(
                "tooMany",
                "Ask about at most 100 papers at once.",
            ));
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let _session = self.session()?;
        let mut described = Vec::with_capacity(ids.len());
        for &id in ids {
            match self.suggest_file(id) {
                Ok(suggestion) => described.push(DescribedFile {
                    id,
                    suggestion: Some(suggestion),
                    error: None,
                }),
                Err(error) => described.push(DescribedFile {
                    id,
                    suggestion: None,
                    error: Some(error),
                }),
            }
        }
        Ok(described)
    }

    pub fn suggest_file(&self, id: i64) -> Result<SuggestionView, CommandError> {
        let session = self.session()?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        let text = ocr_text_for_row(&session.root, &row);
        let (mut suggestion, base_filename) = suggestion_for_row_with_text(&session, &row, &text);
        let shelf = suggestion.shelf;
        let money = money_view_for_row(
            &session,
            &row,
            suggestion.doc_kind,
            None,
            &text,
            Some(suggestion.store.clone()),
        )?;
        let shown = shown_name_for(&session, shelf, suggestion.date, &base_filename);
        suggestion.filename = shown.clone();
        self.remember_shown(
            id,
            &base_filename,
            &shown,
            shelf.map(|shelf| shelf.folder_name().to_string()),
        );
        Ok(suggestion_view(
            suggestion,
            &base_filename,
            money,
            row_has_qr_code(&session.root, &row),
        ))
    }

    pub fn suggest_file_with_edits(
        &self,
        id: i64,
        edits: &FileEdits,
    ) -> Result<SuggestionView, CommandError> {
        let session = self.session()?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        let text = ocr_text_for_row(&session.root, &row);
        let raw = raw_suggestion_for_row_with_text(&session, &row, &text);
        let saved = metadata::read_metadata(&session.root, &row.sha256)
            .ok()
            .flatten();
        let saved_details = saved.as_ref().filter(|record| record.has_filed_details());
        let prepared = prepare_edits(edits)?;
        let details = resolve_filing_details(saved_details, &raw, &prepared);
        let original_filename = basename(&row.vault_rel_path).to_string();
        let original_ext = Path::new(&original_filename)
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let base_filename = match edits.filename.as_deref().map(str::trim) {
            Some(value) if !value.is_empty() => normalize_requested_filename(value, &original_ext),
            _ => filename_for_details(&details, raw.doc_kind, &original_filename),
        };
        let chosen_shelf = edits
            .shelf
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .and_then(shelf_from_str)
            .or(raw.shelf);
        let today = Local::now().date_naive();
        let reminder = match details.due_date.as_deref() {
            Some(value) => NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .ok()
                .map(|date| {
                    let (kind, source) = match &raw.reminder {
                        Some(existing) => (existing.kind, existing.source),
                        None => (
                            reminder_kind_for_doc_kind(raw.doc_kind),
                            ReminderSource::ExplicitDate,
                        ),
                    };
                    ReminderCandidate {
                        date,
                        kind,
                        source,
                        is_past: date < today,
                    }
                }),
            None => None,
        };
        let saved_date = saved_details
            .and_then(|record| record.date.as_deref())
            .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
            .is_some();
        let mut suggestion = raw;
        suggestion.date = details.date;
        suggestion.store = details.store;
        suggestion.item = details.item;
        suggestion.shelf = chosen_shelf;
        suggestion.reminder = reminder;
        if saved_date {
            suggestion.date_needs_check = false;
            suggestion.alt_date = None;
            suggestion.doubtful_fields.retain(|field| field != "date");
        }
        suggestion
            .doubtful_fields
            .retain(|field| field != "store" && field != "item");
        let money = money_view_for_row(
            &session,
            &row,
            suggestion.doc_kind,
            Some(&prepared),
            &text,
            Some(suggestion.store.clone()),
        )?;
        let shown = shown_name_for(&session, chosen_shelf, details.date, &base_filename);
        suggestion.filename = shown.clone();
        self.remember_shown(
            id,
            &base_filename,
            &shown,
            chosen_shelf.map(|shelf| shelf.folder_name().to_string()),
        );
        Ok(suggestion_view(
            suggestion,
            &base_filename,
            money,
            row_has_qr_code(&session.root, &row),
        ))
    }

    fn ingest_changed_inbox_file(
        &self,
        session: &Arc<VaultSession>,
        row: &FileRow,
        source_path: &Path,
        actual_sha: &str,
        edits: &FileEdits,
    ) -> Result<(bool, bool), CommandError> {
        let prepared = prepare_edits(edits)?;
        let _content_gate = self.acquire_content_gate(actual_sha);
        self.ensure_session_current(session)?;
        let meta = fs::symlink_metadata(source_path).map_err(|_| {
            CommandError::new(
                "fileChanged",
                "This file changed again while it was being taken in.",
            )
        })?;
        if !meta.is_file() {
            return Err(CommandError::new(
                "fileChanged",
                "This file changed again while it was being taken in.",
            ));
        }
        let bytes = meta.len() as i64;
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as i64)
            .unwrap_or(0);
        let ext = Path::new(&row.vault_rel_path)
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let old_money = match money::read(&session.root, &row.sha256) {
            Ok(record) => record,
            Err(error) => {
                if prepared.has_money() {
                    return Err(map_money_read_error(error));
                }
                None
            }
        };
        let (existing_new_money, new_money_unreadable) =
            match money::read(&session.root, actual_sha) {
                Ok(record) => (record, false),
                Err(error) => {
                    if prepared.has_money() {
                        return Err(map_money_read_error(error));
                    }
                    (None, true)
                }
            };
        let old_holder = super::remove::another_copy_may_need_records(
            session,
            &row.vault_rel_path,
            row.bytes.max(0) as u64,
            &row.sha256,
        );
        let old_metadata =
            metadata::read_metadata(&session.root, &row.sha256).map_err(map_metadata_read_error)?;
        let existing_new =
            metadata::read_metadata(&session.root, actual_sha).map_err(map_metadata_read_error)?;
        let previous_new_money = existing_new_money.clone();
        let mut new_money = existing_new_money.clone();
        if !new_money_unreadable {
            if let Some(old_typed) = old_money
                .as_ref()
                .filter(|record| record.source == MoneySource::Typed)
            {
                let replace = new_money
                    .as_ref()
                    .is_none_or(|record| record.source != MoneySource::Typed);
                if replace {
                    let mut copied = old_typed.clone();
                    copied.sha256 = actual_sha.to_string();
                    copied.last_known_rel_path = row.vault_rel_path.clone();
                    new_money = Some(copied);
                }
            }
        }
        let mut write_new_money = false;
        if prepared.has_money() {
            let mut record = match new_money.clone() {
                Some(record) => record,
                None => {
                    let text = crate::money_backfill::read_text(&session.root, actual_sha);
                    let suggestion = crate::money_backfill::suggestion_for_parts(
                        basename(&row.vault_rel_path),
                        &text,
                        mtime_ms,
                    );
                    let saved_shop = existing_new
                        .as_ref()
                        .and_then(|record| record.store.clone())
                        .or_else(|| {
                            old_metadata
                                .as_ref()
                                .and_then(|record| record.store.clone())
                        })
                        .or_else(|| row.store_text.clone());
                    let (shop_currency, usual_currency) =
                        crate::money_backfill::typed_currency_choices(
                            &session.root,
                            saved_shop.as_deref(),
                        );
                    let shop_direction = saved_shop
                        .as_deref()
                        .and_then(money::shop_key)
                        .and_then(|key| money::remembered_shop_direction(&session.root, &key));
                    let choices = crate::amounts::CurrencyChoices {
                        shop_currency: shop_currency.as_deref(),
                        usual_currency: usual_currency.as_deref(),
                    };
                    match crate::money_backfill::read_money_from_text(
                        &text,
                        suggestion.doc_kind,
                        &choices,
                    ) {
                        Some(mut reading) => {
                            money::apply_remembered_direction(&mut reading, &text, shop_direction);
                            let from_shop = crate::money_backfill::reading_uses_shop_currency(
                                &text, &choices, &reading,
                            );
                            let mut record = MoneyRecord::from_reading(
                                actual_sha,
                                row.vault_rel_path.clone(),
                                money_doc_kind(suggestion.doc_kind),
                                &reading,
                            );
                            if from_shop {
                                record.mark_currency_from_shop();
                            }
                            record
                        }
                        None => MoneyRecord::new(
                            actual_sha,
                            row.vault_rel_path.clone(),
                            money_doc_kind(suggestion.doc_kind),
                            MoneySource::Read,
                        ),
                    }
                }
            };
            apply_money_edits_to_record(&mut record, &prepared)?;
            new_money = Some(record);
            write_new_money = true;
        } else if !new_money_unreadable && new_money.is_some() && new_money != existing_new_money {
            write_new_money = true;
        }
        let now_us = timestamp_us(self.reminder_clock.now());
        let shared_existing = existing_new
            .as_ref()
            .is_some_and(Metadata::has_filed_details);
        let (record, write_metadata) =
            if let Some(mut existing) = existing_new.clone().filter(Metadata::has_filed_details) {
                let previous_due = existing.due_date.clone();
                let previous_active = matches!(existing.state.as_str(), "pending" | "snoozed")
                    && previous_due.is_some();
                apply_prepared_edits(&mut existing, &prepared);
                let active_same_due = previous_active && existing.due_date == previous_due;
                ensure_reminder_origin_us(&mut existing, active_same_due, now_us);
                let changed = prepared.has_any();
                (existing, changed)
            } else {
                let mut record = old_metadata
                    .clone()
                    .unwrap_or_else(|| Metadata::new(actual_sha, row.vault_rel_path.clone()));
                record.sha256 = actual_sha.to_string();
                record.last_known_rel_path = row.vault_rel_path.clone();
                if let Some(rotation) = existing_new
                    .as_ref()
                    .and_then(|existing| existing.rotated_deg)
                {
                    record.rotated_deg = Some(rotation);
                }
                if let Some(existing) = existing_new.as_ref() {
                    for (key, value) in &existing.extra {
                        record
                            .extra
                            .entry(key.clone())
                            .or_insert_with(|| value.clone());
                    }
                }
                let previous_snapshot = old_metadata.as_ref().or(existing_new.as_ref());
                apply_prepared_edits(&mut record, &prepared);
                let previous_active_same_due = previous_snapshot.is_some_and(|previous| {
                    matches!(previous.state.as_str(), "pending" | "snoozed")
                        && previous.due_date == record.due_date
                });
                ensure_reminder_origin_us(&mut record, previous_active_same_due, now_us);
                let write =
                    old_metadata.is_some() || record.has_user_values() || existing_new.is_some();
                (record, write)
            };
        {
            let _rotation = metadata::lock_rotation_gate();
            if write_new_money {
                if let Some(record) = new_money.as_ref() {
                    if let Err(error) = write_money_record(&session.root, record) {
                        let _ = restore_previous_money(
                            &session.root,
                            previous_new_money.as_ref(),
                            actual_sha,
                        );
                        return Err(error);
                    }
                }
            }
            if write_metadata && metadata::write_metadata(&session.root, &record).is_err() {
                let _ =
                    restore_previous_money(&session.root, previous_new_money.as_ref(), actual_sha);
                return Err(CommandError::new(
                    "metadataFailed",
                    "This file's details couldn't be saved.",
                ));
            }
            if write_metadata {
                money::note_paper_metadata(
                    &session.root,
                    actual_sha,
                    record.filed_at_us,
                    record.store.clone(),
                );
            }
            if old_metadata.is_some()
                && !old_holder
                && metadata::remove_metadata(&session.root, &row.sha256).is_err()
            {
                let _ =
                    restore_previous_money(&session.root, previous_new_money.as_ref(), actual_sha);
                return Err(CommandError::new(
                    "metadataFailed",
                    "This file's details couldn't be saved.",
                ));
            }
            if old_metadata.is_some() && !old_holder {
                money::note_paper_metadata(&session.root, &row.sha256, None, None);
            }
        }
        let changed = session
            .db
            .replace_inbox_content(
                row.id,
                &row.sha256,
                actual_sha,
                bytes,
                mtime_ms,
                &ext,
                &row.vault_rel_path,
                &record,
            )
            .map_err(|error| {
                CommandError::from_db(error, "This file's index entry couldn't be updated.")
            })?;
        if !changed {
            return Err(CommandError::not_found());
        }
        session
            .db
            .update_shared_metadata_fields(actual_sha, row.id, &record)
            .map_err(|error| {
                CommandError::from_db(error, "This file's index entry couldn't be updated.")
            })?;
        session.queue.reread_path(source_path);
        Ok((shared_existing, shared_existing && prepared.has_any()))
    }

    pub fn file_file(&self, id: i64, edits: FileEdits) -> Result<FileResult, CommandError> {
        let session = self.session()?;
        let initial = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &initial)?;
        let mut sha_gates = self
            .acquire_sha_gates(&session.db, &initial.sha256)
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        if row.sha256 != initial.sha256 {
            return Err(CommandError::new(
                "fileChanged",
                "This file changed, so it was read again. Press File again.",
            ));
        }
        #[cfg(debug_assertions)]
        if let Some(pause) = super::testing::take_filing_pause_for(&row.vault_rel_path) {
            pause.enter_and_wait();
        }
        self.ensure_session_current(&session)?;

        let in_inbox = row
            .vault_rel_path
            .split('/')
            .next()
            .is_some_and(|first| first.eq_ignore_ascii_case("Inbox"));
        if !in_inbox && row.shelf.is_some() {
            return Ok(FileResult {
                file: file_view(&session, &row),
                from: row.vault_rel_path.clone(),
            });
        }

        let shelf_raw = edits
            .shelf
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                CommandError::new("shelfRequired", "Choose a drawer first, keys 1 to 6.")
            })?;
        let shelf = shelf_from_str(shelf_raw)
            .ok_or_else(|| CommandError::new("invalidShelf", "Choose one of the six drawers."))?;
        let prepared = prepare_edits(&edits)?;

        let previous_row = row.clone();
        let source_path = match existing_vault_file(&session, &row.vault_rel_path) {
            Ok(path) => path,
            Err(error) if error.code == "fileMissing" => {
                session.db.remove_file_row(row.id).map_err(|error| {
                    CommandError::from_db(error, "The index couldn't be updated.")
                })?;
                return Err(CommandError::file_missing());
            }
            Err(error) => return Err(error),
        };
        if fsops::is_cloud_placeholder(&source_path).unwrap_or(false) {
            return Err(CommandError::new(
                "notDownloaded",
                "This file isn't downloaded yet. Download it and try again.",
            ));
        }
        let actual_sha =
            fsops::sha256_file(&source_path).map_err(|error| map_move_error(&error))?;
        if actual_sha != row.sha256 {
            // Release only the old content gate before taking the new one, so
            // swapped papers can never deadlock while two filings of the same
            // changed paper still wait on the paper's own file gate.
            sha_gates.release_content();
            #[cfg(debug_assertions)]
            if let Some(pause) = super::testing::take_changed_filing_pause_for(&row.vault_rel_path)
            {
                pause.enter_and_wait();
            }
            self.ensure_session_current(&session)?;
            let (shared_existing, changed_shared) =
                self.ingest_changed_inbox_file(&session, &row, &source_path, &actual_sha, &edits)?;
            let message = if changed_shared {
                "This file changed and matches another paper. The details you changed are saved for both papers. Press File again to file it."
            } else if shared_existing {
                "This file changed and matches another paper that already has saved details. Press File again to file it."
            } else {
                "This file changed, so it was read again. Press File again."
            };
            return Err(CommandError::new("fileChanged", message));
        }
        let previous_metadata =
            metadata::read_metadata(&session.root, &row.sha256).map_err(map_metadata_read_error)?;
        let (previous_money, money_unreadable) = match money::read(&session.root, &row.sha256) {
            Ok(record) => (record, false),
            Err(error) => {
                if prepared.has_money() {
                    return Err(map_money_read_error(error));
                }
                (None, true)
            }
        };
        let (ocr_text, reading_finished) =
            crate::money_backfill::read_ocr_text_for_money(&session.root, &row.sha256);
        #[cfg(debug_assertions)]
        if let Some(pause) =
            super::testing::take_filing_after_reading_pause_for(&row.vault_rel_path)
        {
            pause.enter_and_wait();
        }
        self.ensure_session_current(&session)?;
        let suggestion = raw_suggestion_for_row_with_text(&session, &row, &ocr_text);
        let details = resolve_filing_details(previous_metadata.as_ref(), &suggestion, &prepared);
        let auto_record_allowed = !matches!(suggestion.doc_kind, DocKind::Id | DocKind::Letter);
        let mut written_money: Option<MoneyRecord> = if money_unreadable {
            None
        } else if let Some(mut record) = previous_money.clone() {
            if reading_finished && auto_record_allowed && record.has_read_fields() {
                if let Some(reading) = money_reading_from_text(
                    &session,
                    &row,
                    suggestion.doc_kind,
                    &ocr_text,
                    Some(details.store.clone()),
                    true,
                ) {
                    let (shop_currency, _) = crate::money_backfill::typed_currency_choices(
                        &session.root,
                        details.store.as_deref(),
                    );
                    money::apply_new_reading(
                        &mut record,
                        &reading.reading,
                        money_doc_kind(suggestion.doc_kind),
                        shop_currency.as_deref(),
                        reading.currency_from_shop,
                    );
                }
            }
            Some(record)
        } else if reading_finished && auto_record_allowed {
            let reading = money_reading_from_text(
                &session,
                &row,
                suggestion.doc_kind,
                &ocr_text,
                Some(details.store.clone()),
                true,
            );
            match reading {
                Some(reading) => {
                    let mut record = MoneyRecord::from_reading(
                        row.sha256.clone(),
                        row.vault_rel_path.clone(),
                        money_doc_kind(suggestion.doc_kind),
                        &reading.reading,
                    );
                    if reading.currency_from_shop {
                        record.mark_currency_from_shop();
                    }
                    Some(record)
                }
                None => Some(MoneyRecord::new(
                    row.sha256.clone(),
                    row.vault_rel_path.clone(),
                    money_doc_kind(suggestion.doc_kind),
                    MoneySource::Read,
                )),
            }
        } else {
            None
        };
        if let Some(record) = written_money.as_mut() {
            apply_money_edits_to_record(record, &prepared)?;
        } else if prepared.has_money() {
            let mut record = MoneyRecord::new(
                row.sha256.clone(),
                row.vault_rel_path.clone(),
                money_doc_kind(suggestion.doc_kind),
                MoneySource::Read,
            );
            apply_money_edits_to_record(&mut record, &prepared)?;
            written_money = Some(record);
        }
        let qr_record_before =
            qr_record_before_move(&session.root, &row.sha256, &row.vault_rel_path);
        let original_filename = basename(&row.vault_rel_path).to_string();
        let original_ext = Path::new(&original_filename)
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let typed_name = match edits.filename.as_deref().map(str::trim) {
            Some(value) if !value.is_empty() => {
                Some(normalize_requested_filename(value, &original_ext))
            }
            _ => None,
        };
        let base_name = match &typed_name {
            Some(name) => name.clone(),
            None => filename_for_details(&details, suggestion.doc_kind, &original_filename),
        };
        let stored_shown = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .shown_names
            .get(&id)
            .cloned()
            .filter(|shown| {
                shown.shelf.as_deref() == Some(shelf.folder_name())
                    && (shown.base == base_name || shown.shown == base_name)
            });
        let numbering_base = stored_shown
            .as_ref()
            .map(|shown| shown.base.clone())
            .unwrap_or_else(|| base_name.clone());
        let expected_name = typed_name.or_else(|| stored_shown.map(|shown| shown.shown));
        let preferred_name = expected_name.clone().unwrap_or_else(|| base_name.clone());

        let mut metadata_record = previous_metadata
            .clone()
            .unwrap_or_else(|| Metadata::new(row.sha256.clone(), row.vault_rel_path.clone()));

        metadata_record.last_known_rel_path = row.vault_rel_path.clone();
        metadata_record.store = details.store.clone();
        metadata_record.item = details.item.clone();
        metadata_record.date = Some(format_date(details.date));
        metadata_record.due_date = details.due_date.clone();
        metadata_record.reminder_note = details.reminder_note.clone();
        metadata_record.state = details.state.clone();
        let previous_active_same_due = previous_metadata.as_ref().is_some_and(|previous| {
            matches!(previous.state.as_str(), "pending" | "snoozed")
                && previous.due_date == metadata_record.due_date
        });
        ensure_reminder_origin_us(
            &mut metadata_record,
            previous_active_same_due,
            timestamp_us(self.reminder_clock.now()),
        );
        let filed_at_us = self.next_filed_at_us();
        let mut chosen_currency: Option<String> = None;
        if prepared.money_currency.is_some() {
            if let Some(record) = written_money.as_mut() {
                if record.source == MoneySource::Typed {
                    if let Some(currency) = record.currency.clone() {
                        money::mark_typed_answer(record, filed_at_us);
                        chosen_currency = Some(currency);
                    }
                }
            }
        }
        if let Some(direction) = prepared.money_direction {
            if matches!(direction, MoneyDirection::In | MoneyDirection::Out)
                && money::direction_answer_remembered(suggestion.doc_kind.as_str(), &ocr_text)
                && details.store.as_deref().and_then(money::shop_key).is_some()
            {
                if let Some(record) = written_money.as_mut() {
                    if record.source == MoneySource::Typed {
                        money::mark_direction_answer(record, direction, filed_at_us);
                    }
                }
            }
        }
        metadata_record.filed_at_us = Some(filed_at_us);
        metadata::write_metadata(&session.root, &metadata_record).map_err(|_| {
            CommandError::new("metadataFailed", "This file's details couldn't be saved.")
        })?;
        money::note_paper_metadata(
            &session.root,
            &row.sha256,
            metadata_record.filed_at_us,
            metadata_record.store.clone(),
        );
        let defer_new_read_write = previous_money.is_none()
            && !money_unreadable
            && written_money
                .as_ref()
                .is_some_and(|record| record.source == MoneySource::Read && !prepared.has_money());
        let write_money_pre = match written_money.as_ref() {
            None => false,
            Some(record) => match previous_money.as_ref() {
                Some(previous) => previous != record,
                None => !defer_new_read_write,
            },
        };
        if write_money_pre {
            if let Some(record) = written_money.as_ref() {
                if let Err(error) = write_money_record(&session.root, record) {
                    let _ = restore_previous_details(
                        &session,
                        &row.sha256,
                        previous_metadata.as_ref(),
                        Some(previous_money.as_ref()),
                    );
                    return Err(error);
                }
            }
        }

        let year = details.date.year();
        let year_dir_rel = format!("{}/{}", shelf.folder_name(), year);
        let move_result = (|| -> Result<fsops::PublishedFile, CommandError> {
            let _storage = self.lock_storage();
            let year_path = paths::filing_dir(&session.root, shelf, year);
            let year_existed = matches!(
                fsops::entry_kind_no_follow(&year_path),
                Ok(Some(EntryKind::Dir))
            );
            let filing_dir = match fsops::ensure_filing_dir(&session.root, shelf, year) {
                Ok(dir) => dir,
                Err(error) => {
                    let _ = restore_previous_details(
                        &session,
                        &row.sha256,
                        previous_metadata.as_ref(),
                        Some(previous_money.as_ref()),
                    );
                    if error.is_sharing_violation() {
                        return Err(map_move_error(&error));
                    }
                    return Err(CommandError::new(
                        "moveFailed",
                        "This file couldn't be moved and is still in Inbox.",
                    ));
                }
            };
            if !year_existed {
                self.mark_session_created_year_dir(&session, &year_dir_rel);
            }
            let moved = match expected_name.as_deref() {
                Some(first_name) => {
                    let mut name = first_name.to_string();
                    let mut attempts = 0usize;
                    loop {
                        match fsops::move_into_dir_exact(&source_path, &filing_dir, &name) {
                            Err(fsops::FsError::NameTaken { .. })
                                if attempts < 8
                                    && self.own_filing_taken(shelf.folder_name(), year, &name) =>
                            {
                                let next = match fsops::next_available_name(
                                    &filing_dir,
                                    &numbering_base,
                                ) {
                                    Ok(next) => next,
                                    Err(_) => {
                                        break fsops::move_into_dir_exact(
                                            &source_path,
                                            &filing_dir,
                                            &name,
                                        )
                                    }
                                };
                                if next == name {
                                    break fsops::move_into_dir_exact(
                                        &source_path,
                                        &filing_dir,
                                        &name,
                                    );
                                }
                                name = next;
                                attempts += 1;
                            }
                            other => break other,
                        }
                    }
                }
                None => fsops::move_into_dir(&source_path, &filing_dir, &preferred_name),
            };
            match moved {
                Ok(published) => {
                    if let Some(name) = published.path.file_name() {
                        self.remember_own_filing(
                            shelf.folder_name(),
                            year,
                            &name.to_string_lossy(),
                        );
                    }
                    Ok(published)
                }
                Err(error) => {
                    let source_still_there = matches!(
                        fsops::entry_kind_no_follow(&source_path),
                        Ok(Some(EntryKind::File))
                    );
                    let mut moved_back = source_still_there;
                    let mut kept_at_published = None;
                    if let Some(published_path) = error.published_path() {
                        if matches!(error, fsops::FsError::PublishedChanged { .. }) {
                            // The source is still kept when a published copy changed.
                        } else if source_still_there {
                            let _ = fsops::discard_published_file(published_path, &row.sha256);
                        } else if matches!(
                            fsops::entry_kind_no_follow(published_path),
                            Ok(Some(EntryKind::File))
                        ) {
                            let restored = source_path.parent().and_then(|parent| {
                                fsops::move_into_dir(published_path, parent, &original_filename)
                                    .ok()
                            });
                            if restored.is_some() {
                                moved_back = true;
                            } else {
                                kept_at_published = Some(published_path.to_path_buf());
                            }
                        }
                    }
                    if let Some(published_path) = kept_at_published.as_ref() {
                        let published_rel = published_path
                            .strip_prefix(&session.root)
                            .map(path_components_join)
                            .unwrap_or_else(|_| metadata_record.last_known_rel_path.clone());
                        metadata_record.last_known_rel_path = published_rel.clone();
                        if metadata::write_metadata(&session.root, &metadata_record).is_ok() {
                            money::note_paper_metadata(
                                &session.root,
                                &row.sha256,
                                metadata_record.filed_at_us,
                                metadata_record.store.clone(),
                            );
                        }
                        if let Some(mut moved_money) = written_money.clone() {
                            if moved_money.last_known_rel_path == row.vault_rel_path {
                                moved_money.last_known_rel_path = published_rel.clone();
                                let _ = money::restore(&session.root, &moved_money);
                            }
                        }
                        return Err(CommandError::new(
                            "moveFailed",
                            "This file moved, but Ligpit couldn't finish checking it. Its details are saved.",
                        ));
                    }
                    if moved_back {
                        remove_empty_created_year_dir(&session, self, &year_dir_rel);
                    }
                    let _ = restore_previous_details(
                        &session,
                        &row.sha256,
                        previous_metadata.as_ref(),
                        Some(previous_money.as_ref()),
                    );
                    if error.is_sharing_violation() {
                        Err(map_move_error(&error))
                    } else if matches!(error, fsops::FsError::NameTaken { .. }) {
                        Err(CommandError::new(
                            "filenameTaken",
                            "That name was taken while you waited. Press File again to use the new name.",
                        ))
                    } else if !moved_back && !source_still_there {
                        Err(CommandError::new(
                            "moveFailed",
                            "This file moved, but Ligpit couldn't finish checking it.",
                        ))
                    } else {
                        Err(CommandError::new(
                            "moveFailed",
                            "This file couldn't be moved and is still in Inbox.",
                        ))
                    }
                }
            }
        })();
        let published = move_result?;
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .shown_names
            .remove(&id);
        let new_rel_path = published
            .path
            .strip_prefix(&session.root)
            .map(path_components_join)
            .unwrap_or_else(|_| {
                format!(
                    "{}/{}/{}",
                    shelf.folder_name(),
                    year,
                    published
                        .path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "untitled".to_string())
                )
            });
        let filed_filename = basename(&new_rel_path).to_string();
        if published.sha256 != row.sha256 {
            self.forget_own_filing(shelf.folder_name(), year, &filed_filename);
            let moved_back = source_path.parent().is_some_and(|parent| {
                fsops::move_into_dir(&published.path, parent, &original_filename).is_ok()
            });
            if !moved_back {
                return Err(CommandError::new(
                    "moveFailed",
                    "This file moved, but Ligpit couldn't finish checking it.",
                ));
            }
            remove_empty_created_year_dir(&session, self, &year_dir_rel);
            let _ = restore_previous_details(
                &session,
                &row.sha256,
                previous_metadata.as_ref(),
                Some(previous_money.as_ref()),
            );
            return Err(CommandError::new(
                "fileChanged",
                "This file changed while it was being filed. Nothing was filed.",
            ));
        }
        metadata_record.last_known_rel_path = new_rel_path.clone();
        let update_money_path = written_money.as_mut().is_some_and(|record| {
            if record.last_known_rel_path == row.vault_rel_path
                && record.last_known_rel_path != new_rel_path
            {
                record.last_known_rel_path = new_rel_path.clone();
                true
            } else {
                false
            }
        });
        let self_read_record = written_money
            .as_ref()
            .is_some_and(|record| record.source == MoneySource::Read);
        let (previous_qr_record, written_qr_record) = match qr_record_before {
            Some((previous, record)) => {
                match write_qr_record_path(&session.root, &record, &new_rel_path) {
                    Some(written) => (Some(previous), Some(written)),
                    None => (None, None),
                }
            }
            None => (None, None),
        };
        self.record_filing(super::FilingUndoRecord {
            vault_root: session.root.clone(),
            id,
            sequence: 0,
            kind: super::UndoKind::Filing,
            shelf: shelf.folder_name().to_string(),
            original_filename,
            filed_rel_path: new_rel_path.clone(),
            filed_filename,
            sha256: row.sha256.clone(),
            previous_row,
            previous_metadata,
            written_metadata: Some(metadata_record.clone()),
            previous_money: previous_money.clone(),
            written_money: written_money.clone(),
            previous_qr_record,
            written_qr_record,
            year_dir_rel,
            filing_completed: false,
        });

        let metadata_saved = !super::take_fail_next_post_move_metadata_write()
            && metadata::write_metadata(&session.root, &metadata_record).is_ok();
        if metadata_saved {
            money::note_paper_metadata(
                &session.root,
                &row.sha256,
                metadata_record.filed_at_us,
                metadata_record.store.clone(),
            );
        }
        let money_post_saved = if update_money_path {
            let saved = !super::take_fail_next_post_move_money_write()
                && written_money
                    .as_ref()
                    .is_some_and(|record| write_money_record(&session.root, record).is_ok());
            saved || self_read_record
        } else {
            true
        };
        let details_saved = metadata_saved && money_post_saved;

        let mut updated = row.clone();
        updated.vault_rel_path = new_rel_path.clone();
        updated.shelf = Some(shelf.folder_name().to_string());
        updated.year = Some(year);
        updated.date_text = metadata_record.date.clone();
        updated.store_text = metadata_record.store.clone();
        updated.item_text = metadata_record.item.clone();
        updated.due_date = metadata_record.due_date.clone();
        updated.reminder_note = metadata_record.reminder_note.clone();
        updated.state = Some(metadata_record.state.clone());
        updated.snoozed_until = metadata_record.snoozed_until.clone();
        updated.filed_at_us = Some(filed_at_us);

        let listed = !super::take_fail_next_index_update()
            && matches!(session.db.update_filed_row(id, &updated), Ok(true))
            && session
                .db
                .update_shared_metadata_fields(&row.sha256, id, &metadata_record)
                .is_ok();
        if matches!(row.ocr_state.as_str(), "queued" | "running") {
            enqueue_after_move(&session, &row.vault_rel_path, &new_rel_path);
        }
        let fresh = session.db.file_by_id(id).ok().flatten().unwrap_or(updated);
        let view = file_view(&session, &fresh);
        if listed {
            self.mark_filing_completed(id, shelf.folder_name(), &view.filename);
        }
        if !listed {
            return Err(CommandError::new(
                "moveFailed",
                "This file moved, but Ligpit couldn't update its list of your papers. Your files are safe in your folder.",
            ));
        }
        if !details_saved {
            return Err(CommandError::new(
                "moveFailed",
                "This file moved, but Ligpit couldn't save all its details. It will repair this when it next starts.",
            ));
        }
        if let Some(currency) = chosen_currency.as_deref() {
            crate::money_backfill::notify_shop_answer(
                &session.root,
                metadata_record.store.as_deref(),
                Some(currency),
            );
        }
        let has_amount_record = written_money
            .as_ref()
            .is_some_and(|record| record.total_minor.is_some());
        if !has_amount_record {
            let (_, finished_now) =
                crate::money_backfill::read_ocr_text_for_money(&session.root, &row.sha256);
            if finished_now {
                crate::money_backfill::notify_reading_finished(&session.root, &row.sha256);
            }
        }
        self.clear_older_undo_for_action(id);
        Ok(FileResult {
            file: view,
            from: row.vault_rel_path,
        })
    }

    pub fn move_file(
        &self,
        id: i64,
        shelf: impl AsRef<str>,
        date: Option<&str>,
    ) -> Result<FileResult, CommandError> {
        let shelf = shelf_from_str(shelf.as_ref())
            .ok_or_else(|| CommandError::new("invalidShelf", "Choose one of the six drawers."))?;
        let chosen_date = match date.map(str::trim) {
            None | Some("") => None,
            Some(value) => Some(parse_chosen_date(value)?),
        };
        self.edit_filed_paper(
            id,
            PaperEdit::Move {
                shelf,
                date: chosen_date,
            },
        )
    }

    pub fn rename_file(&self, id: i64, name: impl AsRef<str>) -> Result<FileResult, CommandError> {
        let name = name.as_ref().trim();
        if name.is_empty() {
            return Err(CommandError::new(
                "invalidName",
                "Enter a name for this file.",
            ));
        }
        self.edit_filed_paper(
            id,
            PaperEdit::Rename {
                name: name.to_string(),
            },
        )
    }

    fn edit_filed_paper(&self, id: i64, edit: PaperEdit) -> Result<FileResult, CommandError> {
        let session = self.session()?;
        let initial = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &initial)?;
        let _gates = self
            .acquire_sha_gates(&session.db, &initial.sha256)
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        if crate::qr::is_qr_rel_path(&row.vault_rel_path) {
            return Err(CommandError::new(
                "notPaper",
                "This is a QR code picture. Use QR codes to change its name or kind.",
            ));
        }
        let current_shelf = filed_shelf_kind(&row).ok_or_else(|| {
            CommandError::new("notFiled", "File this paper first, then move or rename it.")
        })?;
        let original_rel_path = row.vault_rel_path.clone();
        let original_filename = basename(&original_rel_path).to_string();
        let original_ext = Path::new(&original_filename)
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let is_rename = matches!(edit, PaperEdit::Rename { .. });
        let (target_shelf, requested_date, undo_kind) = match &edit {
            PaperEdit::Move { shelf, date } => (*shelf, *date, super::UndoKind::Move),
            PaperEdit::Rename { .. } => (current_shelf, None, super::UndoKind::Rename),
        };

        let source_path = existing_vault_file(&session, &row.vault_rel_path)?;
        if fsops::is_cloud_placeholder(&source_path).unwrap_or(false) {
            return Err(CommandError::new(
                "notDownloaded",
                "This file isn't downloaded yet. Download it and try again.",
            ));
        }
        let actual_sha =
            fsops::sha256_file(&source_path).map_err(|error| map_move_error(&error))?;
        if actual_sha != row.sha256 {
            return Err(CommandError::new(
                "fileChanged",
                "This file changed, so nothing was moved.",
            ));
        }

        let previous_metadata =
            metadata::read_metadata(&session.root, &row.sha256).map_err(map_metadata_read_error)?;
        let qr_record_before =
            qr_record_before_move(&session.root, &row.sha256, &row.vault_rel_path);
        if previous_metadata.is_none()
            && metadata::has_record_for_path(&session.root, &row.vault_rel_path, &row.sha256)
                .map_err(|_| {
                    CommandError::new("metadataFailed", "This file's details couldn't be saved.")
                })?
        {
            return Err(CommandError::new(
                "detailsWaiting",
                "This paper's details are still being matched. Try again after Ligpit checks the folder.",
            ));
        }
        #[cfg(debug_assertions)]
        if let Some(pause) = super::testing::take_edit_pause_for(&row.vault_rel_path) {
            pause.enter_and_wait();
        }
        self.ensure_session_current(&session)?;
        let mut metadata_record = previous_metadata
            .clone()
            .unwrap_or_else(|| metadata_from_row(&row));
        if metadata_record.date.is_none() {
            metadata_record.date = row.date_text.clone();
        }
        let previous_date_text = metadata_record.date.clone();
        let date_changed = match requested_date {
            Some(date) => previous_date_text.as_deref() != Some(format_date(date).as_str()),
            None => false,
        };
        let target_name = match &edit {
            PaperEdit::Rename { name } => normalize_requested_filename(name, &original_ext),
            PaperEdit::Move { .. } => {
                let mut candidate = original_filename.clone();
                if date_changed {
                    if let (Some(new_date), Some(previous_date)) =
                        (requested_date, previous_date_text.as_deref())
                    {
                        let prefix = format!("{previous_date}_");
                        if original_filename.starts_with(&prefix) {
                            candidate = format!(
                                "{}_{}",
                                format_date(new_date),
                                &original_filename[prefix.len()..]
                            );
                        }
                    }
                }
                candidate
            }
        };
        if let Some(date) = requested_date {
            metadata_record.date = Some(format_date(date));
        }
        let target_year = requested_date
            .map(|date| date.year())
            .or_else(|| {
                metadata_record
                    .date
                    .as_deref()
                    .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
                    .map(|date| date.year())
            })
            .or(row.year)
            .or_else(|| {
                row.date_text
                    .as_deref()
                    .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
                    .map(|date| date.year())
            })
            .unwrap_or_else(|| suggestion_for_row(&session, &row).0.date.year());
        let target_dir_rel = if is_rename {
            original_rel_path
                .rsplit_once('/')
                .map(|(parent, _)| parent.to_string())
                .unwrap_or_default()
        } else {
            format!("{}/{}", target_shelf.folder_name(), target_year)
        };
        let target_rel_path = format!("{target_dir_rel}/{target_name}");
        if target_rel_path == original_rel_path && !date_changed {
            return Ok(FileResult {
                file: file_view(&session, &row),
                from: original_rel_path,
            });
        }

        let prewrite_metadata = date_changed || previous_metadata.is_none();
        if prewrite_metadata {
            metadata_record.last_known_rel_path = original_rel_path.clone();
            metadata::write_metadata(&session.root, &metadata_record).map_err(|_| {
                CommandError::new("metadataFailed", "This file's details couldn't be saved.")
            })?;
        }

        let move_result = (|| -> Result<fsops::PublishedFile, CommandError> {
            let _storage = self.lock_storage();
            let (filing_dir, year_existed) = if is_rename {
                let parent = source_path.parent().map(Path::to_path_buf).ok_or_else(|| {
                    CommandError::new(
                        "moveFailed",
                        "This file couldn't be moved. Nothing was changed.",
                    )
                })?;
                (parent, true)
            } else {
                let target_dir_path = paths::filing_dir(&session.root, target_shelf, target_year);
                let year_existed = matches!(
                    fsops::entry_kind_no_follow(&target_dir_path),
                    Ok(Some(EntryKind::Dir))
                );
                let filing_dir = fsops::ensure_filing_dir(&session.root, target_shelf, target_year)
                    .map_err(|error| {
                        let _ = restore_previous_details(
                            &session,
                            &row.sha256,
                            previous_metadata.as_ref(),
                            None,
                        );
                        map_move_error(&error)
                    })?;
                if !year_existed {
                    self.mark_session_created_year_dir(&session, &target_dir_rel);
                }
                (filing_dir, year_existed)
            };
            match move_trying_exact_name(&source_path, &filing_dir, &target_name) {
                Ok(published) => Ok(published),
                Err(error) => {
                    let source_still_there = matches!(
                        fsops::entry_kind_no_follow(&source_path),
                        Ok(Some(EntryKind::File))
                    );
                    let mut moved_to: Option<PathBuf> = None;
                    if let Some(published_path) = error.published_path() {
                        if !matches!(error, fsops::FsError::PublishedChanged { .. }) {
                            if source_still_there {
                                let _ = fsops::discard_published_file(published_path, &row.sha256);
                            } else if matches!(
                                fsops::entry_kind_no_follow(published_path),
                                Ok(Some(EntryKind::File))
                            ) {
                                if let Some(parent) = source_path.parent() {
                                    match fsops::move_into_dir(
                                        published_path,
                                        parent,
                                        &original_filename,
                                    ) {
                                        Ok(restored) => {
                                            if restored.path != source_path {
                                                moved_to = Some(restored.path);
                                            }
                                        }
                                        Err(_) => {
                                            if matches!(
                                                fsops::entry_kind_no_follow(published_path),
                                                Ok(Some(EntryKind::File))
                                            ) {
                                                moved_to = Some(published_path.to_path_buf());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if !year_existed {
                        remove_empty_created_year_dir(&session, self, &target_dir_rel);
                    }
                    if let Some(final_path) = moved_to {
                        let final_rel = final_path
                            .strip_prefix(&session.root)
                            .map(path_components_join)
                            .unwrap_or_else(|_| metadata_record.last_known_rel_path.clone());
                        metadata_record.last_known_rel_path = final_rel.clone();
                        let _ = metadata::write_metadata(&session.root, &metadata_record);
                        let mut moved_row = row.clone();
                        moved_row.vault_rel_path = final_rel.clone();
                        moved_row.date_text = metadata_record.date.clone();
                        moved_row.store_text = metadata_record.store.clone();
                        moved_row.item_text = metadata_record.item.clone();
                        moved_row.due_date = metadata_record.due_date.clone();
                        moved_row.reminder_note = metadata_record.reminder_note.clone();
                        moved_row.state = Some(metadata_record.state.clone());
                        moved_row.snoozed_until = metadata_record.snoozed_until.clone();
                        if final_rel
                            .rsplit_once('/')
                            .is_some_and(|(parent, _)| parent == target_dir_rel)
                        {
                            moved_row.shelf = Some(target_shelf.folder_name().to_string());
                            moved_row.year = Some(target_year);
                        }
                        let _ = session.db.update_filed_row(id, &moved_row);
                        return Err(CommandError::new(
                            "moveFailed",
                            "This file moved, but Ligpit couldn't finish checking it.",
                        ));
                    }
                    let file_at_source = matches!(
                        fsops::entry_kind_no_follow(&source_path),
                        Ok(Some(EntryKind::File))
                    );
                    let _ = restore_previous_details(
                        &session,
                        &row.sha256,
                        previous_metadata.as_ref(),
                        None,
                    );
                    if !file_at_source && !source_still_there {
                        return Err(CommandError::new(
                            "moveFailed",
                            "This file moved, but Ligpit couldn't finish checking it.",
                        ));
                    }
                    Err(map_move_error(&error))
                }
            }
        })()?;

        let new_rel_path = move_result
            .path
            .strip_prefix(&session.root)
            .map(path_components_join)
            .unwrap_or_else(|_| {
                format!(
                    "{}/{}",
                    target_dir_rel,
                    move_result
                        .path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| target_name.clone())
                )
            });
        let new_filename = basename(&new_rel_path).to_string();
        if move_result.sha256 != row.sha256 {
            let moved_back = source_path.parent().is_some_and(|parent| {
                fsops::move_into_dir(&move_result.path, parent, &original_filename).is_ok()
            });
            if !moved_back {
                return Err(CommandError::new(
                    "moveFailed",
                    "This file moved, but Ligpit couldn't finish checking it.",
                ));
            }
            remove_empty_created_year_dir(&session, self, &target_dir_rel);
            let _ =
                restore_previous_details(&session, &row.sha256, previous_metadata.as_ref(), None);
            return Err(CommandError::new(
                "fileChanged",
                "This file changed while it was being moved. Nothing was moved.",
            ));
        }
        if target_dir_rel == format!("{}/{}", target_shelf.folder_name(), target_year) {
            self.remember_own_filing(target_shelf.folder_name(), target_year, &new_filename);
        }
        let old_year_dir_rel = original_rel_path
            .rsplit_once('/')
            .map(|(parent, _)| parent.to_string())
            .filter(|parent| crate::vault::is_year_dir_rel(parent));
        if let Some(old_year_dir_rel) = old_year_dir_rel {
            if !metadata::same_rel_path(&old_year_dir_rel, &target_dir_rel) {
                remove_empty_created_year_dir(&session, self, &old_year_dir_rel);
            }
        }

        metadata_record.last_known_rel_path = new_rel_path.clone();
        let (previous_qr_record, written_qr_record) = match qr_record_before {
            Some((previous, record)) => {
                match write_qr_record_path(&session.root, &record, &new_rel_path) {
                    Some(written) => (Some(previous), Some(written)),
                    None => (None, None),
                }
            }
            None => (None, None),
        };
        self.record_filing(super::FilingUndoRecord {
            vault_root: session.root.clone(),
            id,
            sequence: 0,
            kind: undo_kind,
            shelf: target_shelf.folder_name().to_string(),
            original_filename: original_filename.clone(),
            filed_rel_path: new_rel_path.clone(),
            filed_filename: new_filename.clone(),
            sha256: row.sha256.clone(),
            previous_row: row.clone(),
            previous_metadata: previous_metadata.clone(),
            written_metadata: Some(metadata_record.clone()),
            previous_money: None,
            written_money: None,
            previous_qr_record,
            written_qr_record,
            year_dir_rel: target_dir_rel.clone(),
            filing_completed: false,
        });

        let details_saved = !super::take_fail_next_post_move_metadata_write()
            && metadata::write_metadata(&session.root, &metadata_record).is_ok();

        let mut updated = row.clone();
        updated.vault_rel_path = new_rel_path.clone();
        updated.shelf = Some(target_shelf.folder_name().to_string());
        updated.year = if is_rename {
            row.year
        } else {
            Some(target_year)
        };
        updated.date_text = metadata_record.date.clone();
        updated.store_text = metadata_record.store.clone();
        updated.item_text = metadata_record.item.clone();
        updated.due_date = metadata_record.due_date.clone();
        updated.reminder_note = metadata_record.reminder_note.clone();
        updated.state = Some(metadata_record.state.clone());
        updated.snoozed_until = metadata_record.snoozed_until.clone();
        updated.filed_at_us = metadata_record.filed_at_us;

        let listed = !super::take_fail_next_index_update()
            && matches!(session.db.update_filed_row(id, &updated), Ok(true))
            && session
                .db
                .update_shared_metadata_fields(&row.sha256, id, &metadata_record)
                .is_ok();
        if matches!(row.ocr_state.as_str(), "queued" | "running") {
            enqueue_after_move(&session, &original_rel_path, &new_rel_path);
        }
        let fresh = session.db.file_by_id(id).ok().flatten().unwrap_or(updated);
        let view = file_view(&session, &fresh);
        if !listed {
            return Err(CommandError::new(
                "moveFailed",
                "This file moved, but Ligpit couldn't update its list of your papers. Your files are safe in your folder.",
            ));
        }
        if !details_saved {
            return Err(CommandError::new(
                "moveFailed",
                "This file moved, but Ligpit couldn't save all its details. It will repair this when it next starts.",
            ));
        }
        self.clear_older_undo_for_action(id);
        Ok(FileResult {
            file: view,
            from: original_rel_path,
        })
    }

    pub fn show_in_folder(&self, id: i64) -> Result<(), CommandError> {
        self.show_in_folder_with(id, default_reveal_launcher)
    }

    pub fn show_in_folder_with<F>(&self, id: i64, launch: F) -> Result<(), CommandError>
    where
        F: FnOnce(&str, &[String]) -> Result<(), String>,
    {
        let session = self.session()?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        let path = existing_vault_file(&session, &row.vault_rel_path)?;
        let root = canonical_vault_root(&session)?;
        let canonical = fs::canonicalize(&path).map_err(|_| CommandError::file_missing())?;
        if !canonical.starts_with(&root) {
            return Err(CommandError::outside_vault());
        }
        let (program, args) = reveal_command_for(&canonical);
        launch(&program, &args)
            .map_err(|_| CommandError::new("showFailed", "Couldn't show this file in its folder."))
    }

    pub fn money_set_currency(&self, id: i64, currency: Option<&str>) -> Result<(), CommandError> {
        let session = self.session()?;
        let initial = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &initial)?;
        let _gates = self
            .acquire_sha_gates(&session.db, &initial.sha256)
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        if row.sha256 != initial.sha256 {
            return Err(CommandError::new(
                "fileChanged",
                "This file changed, so nothing was changed.",
            ));
        }
        #[cfg(debug_assertions)]
        if let Some(pause) = super::testing::take_money_set_currency_pause_for(&row.vault_rel_path)
        {
            pause.enter_and_wait();
        }
        let _storage = self.lock_storage();
        self.ensure_session_current(&session)?;
        let existing = money::read(&session.root, &row.sha256).map_err(map_money_read_error)?;
        let mut record = match existing {
            Some(record) => record,
            None => {
                if filed_shelf_kind(&row).is_none() && row.shelf.is_none() {
                    return Err(CommandError::new(
                        "notFiled",
                        "File this paper first, then change its amount.",
                    ));
                }
                if currency.is_none() {
                    return Ok(());
                }
                let (text, finished) =
                    crate::money_backfill::read_ocr_text_for_money(&session.root, &row.sha256);
                let doc_kind = raw_suggestion_for_row_with_text(&session, &row, &text).doc_kind;
                if finished {
                    let reading =
                        money_reading_from_text(&session, &row, doc_kind, &text, None, false);
                    match reading {
                        Some(reading) => {
                            let mut record = MoneyRecord::from_reading(
                                row.sha256.clone(),
                                row.vault_rel_path.clone(),
                                money_doc_kind(doc_kind),
                                &reading.reading,
                            );
                            if reading.currency_from_shop {
                                record.mark_currency_from_shop();
                            }
                            record
                        }
                        None => MoneyRecord::new(
                            row.sha256.clone(),
                            row.vault_rel_path.clone(),
                            money_doc_kind(doc_kind),
                            MoneySource::Read,
                        ),
                    }
                } else {
                    MoneyRecord::new(
                        row.sha256.clone(),
                        row.vault_rel_path.clone(),
                        money_doc_kind(doc_kind),
                        MoneySource::Read,
                    )
                }
            }
        };
        let before = record.clone();
        let shop = shop_for_row(&session, &row);
        let shop_key = shop.as_deref().and_then(money::shop_key);
        let answer_before = shop_key
            .as_deref()
            .and_then(|key| money::remembered_shop_currency(&session.root, key));
        money::set_currency(&mut record, currency).map_err(|error| match error {
            money::MoneyError::InvalidCurrency => invalid_currency(),
            _ => invalid_amount(),
        })?;
        let chose_currency =
            currency.is_some() && record.source == MoneySource::Typed && record.currency.is_some();
        if chose_currency {
            money::mark_typed_answer(&mut record, self.next_filed_at_us());
        }
        if record == before {
            return Ok(());
        }
        write_money_record(&session.root, &record)?;
        if let Some(key) = shop_key.as_deref() {
            let answer_after = money::remembered_shop_currency(&session.root, key);
            if chose_currency || answer_before != answer_after {
                let current = answer_after.as_deref().or_else(|| {
                    chose_currency
                        .then_some(record.currency.as_deref())
                        .flatten()
                });
                crate::money_backfill::notify_shop_answer(&session.root, shop.as_deref(), current);
            }
        }
        Ok(())
    }

    pub fn rotate_file(&self, id: i64, clockwise: bool) -> Result<FileView, CommandError> {
        let _gate = self.acquire_file_gate(id);
        let session = self.session()?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        let path = existing_vault_file(&session, &row.vault_rel_path)?;
        let _content_gate = self.acquire_content_gate(&row.sha256);
        self.ensure_session_current(&session)?;
        let step = if clockwise { 90 } else { 270 };
        let new_degrees = (row.rotated_deg.rem_euclid(360) + step).rem_euclid(360);

        let previous_metadata =
            metadata::read_metadata(&session.root, &row.sha256).map_err(map_metadata_read_error)?;
        let mut record = previous_metadata.unwrap_or_else(|| metadata_from_row(&row));
        record.set_rotation_deg(new_degrees);
        {
            let _rotation = metadata::lock_rotation_gate();
            metadata::write_metadata(&session.root, &record).map_err(|_| {
                CommandError::new("metadataFailed", "This file's details couldn't be saved.")
            })?;
        }
        if super::take_fail_next_index_update() {
            return Err(CommandError::new(
                "indexFailed",
                "This file's index entry couldn't be updated.",
            ));
        }
        let changed = session
            .db
            .set_rotation_for_sha(&row.sha256, new_degrees)
            .map_err(|error| {
                CommandError::from_db(error, "This file's index entry couldn't be updated.")
            })?;
        if changed == 0 {
            return Err(CommandError::new(
                "indexFailed",
                "This file's index entry couldn't be updated.",
            ));
        }

        let state = OcrState::from_db(&row.ocr_state);
        let should_read_again = !matches!(state, OcrState::NeedsPassword | OcrState::Unsupported);
        if should_read_again {
            session
                .db
                .requeue_for_reading(&row.sha256)
                .map_err(|error| {
                    CommandError::from_db(error, "This file's index entry couldn't be updated.")
                })?;
            session.queue.reread_path(&path);
        }
        let fresh = session.db.file_by_id(id).ok().flatten().unwrap_or_else(|| {
            let mut copy = row.clone();
            copy.rotated_deg = new_degrees;
            copy
        });
        Ok(file_view(&session, &fresh))
    }

    pub fn read_again(&self, id: i64) -> Result<FileView, CommandError> {
        let _gate = self.acquire_file_gate(id);
        let session = self.session()?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        let path = existing_vault_file(&session, &row.vault_rel_path)?;
        if let Err(error) = metadata::read_metadata(&session.root, &row.sha256) {
            if matches!(error, metadata::MetadataError::UnsupportedVersion { .. }) {
                return Err(map_metadata_read_error(error));
            }
        }
        let state = OcrState::from_db(&row.ocr_state);
        if state == OcrState::NeedsPassword {
            return Err(CommandError::new(
                "needsPassword",
                "This PDF needs its password.",
            ));
        }
        if state == OcrState::Unsupported {
            return Err(CommandError::new(
                "unsupported",
                "Ligpit can't read this type of file.",
            ));
        }
        if session.queue.is_active_for(&path) && session.queue.is_reading_for(&path) {
            return Ok(file_view(&session, &row));
        }
        if row
            .vault_rel_path
            .split('/')
            .next()
            .is_some_and(|p| p.eq_ignore_ascii_case("Inbox"))
            && !fsops::is_cloud_placeholder(&path).unwrap_or(false)
        {
            let actual = fsops::sha256_file(&path).map_err(|error| map_move_error(&error))?;
            if actual != row.sha256 {
                self.ingest_changed_inbox_file(
                    &session,
                    &row,
                    &path,
                    &actual,
                    &FileEdits::default(),
                )?;
                let fresh = session.db.file_by_id(id).ok().flatten().unwrap_or(row);
                return Ok(file_view(&session, &fresh));
            }
        }
        self.ensure_session_current(&session)?;
        let changed = session
            .db
            .requeue_for_reading(&row.sha256)
            .map_err(|error| {
                CommandError::from_db(error, "This file's index entry couldn't be updated.")
            })?;
        if changed == 0 {
            return Ok(file_view(&session, &row));
        }
        session.queue.reread_path(&path);
        let fresh = session.db.file_by_id(id).ok().flatten().unwrap_or(row);
        Ok(file_view(&session, &fresh))
    }

    pub fn undo_filing(&self, id: i64) -> Result<UndoResult, CommandError> {
        let _gate = self.acquire_file_gate(id);
        let session = self.session()?;
        let qr_record = self.qr_undo_record(id);
        let filing_record = self.undo_record(id);
        let use_qr = match (&qr_record, &filing_record) {
            (Some(qr), Some(filing)) => qr.sequence > filing.sequence,
            (Some(_), None) => true,
            _ => false,
        };
        if use_qr {
            let record = qr_record.expect("checked above");
            if record.vault_root != session.root {
                return Err(CommandError::undo_unavailable());
            }
            return super::qr::undo_qr_action(self, &session, id, &record);
        }
        let record = filing_record.ok_or_else(CommandError::undo_unavailable)?;
        if record.vault_root != session.root {
            return Err(CommandError::undo_unavailable());
        }
        let _content_gate = self.acquire_content_gate(&record.sha256);
        let row = session
            .db
            .file_by_id(id)
            .map_err(|error| {
                CommandError::from_db(error, "This file's index entry couldn't be updated.")
            })?
            .ok_or_else(CommandError::undo_unavailable)?;
        let row_at_filed_path =
            metadata::same_rel_path(&row.vault_rel_path, &record.filed_rel_path);
        let row_at_original_path =
            metadata::same_rel_path(&row.vault_rel_path, &record.previous_row.vault_rel_path);
        if !(row_at_filed_path || row_at_original_path) || row.sha256 != record.sha256 {
            return Err(CommandError::undo_unavailable());
        }
        let source_path =
            existing_vault_file(&session, &record.filed_rel_path).map_err(|error| {
                if error.code == "vaultMissing" {
                    error
                } else {
                    CommandError::undo_unavailable()
                }
            })?;
        if fsops::is_cloud_placeholder(&source_path).unwrap_or(false) {
            return Err(CommandError::new(
                "notDownloaded",
                "This file isn't downloaded yet. Download it and try again.",
            ));
        }
        let digest = match fsops::sha256_file(&source_path) {
            Ok(digest) => digest,
            Err(error) if error.is_sharing_violation() => return Err(map_move_error(&error)),
            Err(_) => return Err(CommandError::undo_unavailable()),
        };
        if digest != record.sha256 {
            return Err(CommandError::undo_unavailable());
        }
        let undo_now = self.reminder_clock.now();

        let restore_parent_rel = record
            .previous_row
            .vault_rel_path
            .rsplit_once('/')
            .map(|(parent, _)| parent.to_string())
            .unwrap_or_default();
        let restore_error_message = if record.kind == super::UndoKind::Filing {
            "This file couldn't be moved back to Inbox."
        } else {
            "This file couldn't be moved back."
        };
        let other_holder = session
            .db
            .has_other_row_with_sha(&record.sha256, id)
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        let current_metadata = metadata::read_metadata(&session.root, &record.sha256)
            .map_err(map_metadata_read_error)?;
        let undo_shop = current_metadata
            .as_ref()
            .and_then(|metadata| metadata.store.clone())
            .or_else(|| row.store_text.clone());
        let undo_shop_key = undo_shop.as_deref().and_then(money::shop_key);
        let undo_answer_before = undo_shop_key
            .as_deref()
            .and_then(|key| money::remembered_shop_currency(&session.root, key));
        let current_money_result = money::read(&session.root, &record.sha256);
        let current_money_unreadable = current_money_result.is_err();
        let current_money = current_money_result.ok().flatten();
        let filed_path_held_elsewhere = session
            .db
            .files_by_sha(&record.sha256)
            .map(|rows| {
                rows.iter().any(|other| {
                    other.id != id
                        && other.sha256 == record.sha256
                        && metadata::same_rel_path(&other.vault_rel_path, &record.filed_rel_path)
                })
            })
            .unwrap_or(false);
        #[cfg(debug_assertions)]
        if let Some(pause) = super::testing::take_undo_pause_for(&record.filed_rel_path) {
            pause.enter_and_wait();
        }
        self.ensure_session_current(&session)?;
        let (restored_rel_path, restored_filename) = {
            let _storage = self.lock_storage();
            let restore_year_rel = crate::vault::is_year_dir_rel(&restore_parent_rel)
                .then_some(restore_parent_rel.clone());
            let restore_year_existed = restore_year_rel
                .as_deref()
                .map(|rel| {
                    matches!(
                        fsops::entry_kind_no_follow(&rel_path_to_abs(&session.root, rel)),
                        Ok(Some(EntryKind::Dir))
                    )
                })
                .unwrap_or(true);
            let restore_dir = if restore_parent_rel.is_empty() {
                session.root.clone()
            } else {
                rel_path_to_abs(&session.root, &restore_parent_rel)
            };
            ensure_real_folders(&session.root, &restore_parent_rel)
                .map_err(|_| CommandError::new("moveFailed", restore_error_message))?;
            if !restore_year_existed {
                if let Some(rel) = restore_year_rel.as_deref() {
                    self.mark_session_created_year_dir(&session, rel);
                }
            }
            let published =
                move_trying_exact_name(&source_path, &restore_dir, &record.original_filename)
                    .map_err(|error| {
                        if error.is_sharing_violation() {
                            map_move_error(&error)
                        } else {
                            CommandError::new("moveFailed", restore_error_message)
                        }
                    })?;
            let restored_rel_path = published
                .path
                .strip_prefix(&session.root)
                .map(path_components_join)
                .unwrap_or_else(|_| {
                    format!(
                        "{}/{}",
                        restore_parent_rel,
                        published
                            .path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| record.original_filename.clone())
                    )
                });
            let restored_filename = basename(&restored_rel_path).to_string();
            remove_empty_created_year_dir(&session, self, &record.year_dir_rel);
            (restored_rel_path, restored_filename)
        };

        let restored_name = if restored_filename == record.original_filename {
            "original"
        } else {
            "changed"
        }
        .to_string();
        self.finish_undo_record(id, &record.shelf, &record.filed_filename);
        let metadata_writable = !super::take_fail_next_post_move_metadata_write();
        let mut details_saved = metadata_writable;
        let mut shared_ok = true;
        let mut pending_restore: Option<Option<Metadata>> = None;

        if let Some(written) = record.written_money.as_ref() {
            if !current_money_unreadable {
                let changed_apart = match current_money.as_ref() {
                    Some(current) => {
                        let mut expected = written.clone();
                        expected.last_known_rel_path.clear();
                        let mut actual = current.clone();
                        actual.last_known_rel_path.clear();
                        expected != actual
                            && !money::automatic_reading_change_only(written, current)
                    }
                    None => false,
                };
                if !changed_apart {
                    let money_saved = if other_holder {
                        let unchanged = current_money.as_ref().is_none_or(|current| {
                            current == written
                                || money::automatic_reading_change_only(written, current)
                        });
                        if unchanged {
                            match &record.previous_money {
                                Some(previous) => money::restore(&session.root, previous).is_ok(),
                                None => money::remove(&session.root, &record.sha256).is_ok(),
                            }
                        } else {
                            true
                        }
                    } else {
                        match &record.previous_money {
                            Some(previous) => {
                                let mut restored_money = previous.clone();
                                restored_money.last_known_rel_path = restored_rel_path.clone();
                                money::restore(&session.root, &restored_money).is_ok()
                            }
                            None => money::remove(&session.root, &record.sha256).is_ok(),
                        }
                    };
                    details_saved &= money_saved;
                } else if !filed_path_held_elsewhere {
                    // A later typed change is kept, but a record that was
                    // pointing at the filing's moved path must follow the row
                    // back to where Undo put it.
                    if let Some(mut kept) = current_money.clone() {
                        if metadata::same_rel_path(
                            &kept.last_known_rel_path,
                            &record.filed_rel_path,
                        ) {
                            kept.last_known_rel_path = restored_rel_path.clone();
                            details_saved &= write_money_record(&session.root, &kept).is_ok();
                        }
                    }
                }
            }
        } else if !current_money_unreadable {
            if let Some(current) = current_money.as_ref() {
                if current.source != MoneySource::Typed {
                    let restored = match &record.previous_money {
                        Some(previous) => {
                            let mut restored_money = previous.clone();
                            restored_money.last_known_rel_path = restored_rel_path.clone();
                            money::restore(&session.root, &restored_money).is_ok()
                        }
                        None => money::remove(&session.root, &record.sha256).is_ok(),
                    };
                    details_saved &= restored;
                } else if !filed_path_held_elsewhere
                    && metadata::same_rel_path(&current.last_known_rel_path, &record.filed_rel_path)
                {
                    let mut kept = current.clone();
                    kept.last_known_rel_path = restored_rel_path.clone();
                    details_saved &= write_money_record(&session.root, &kept).is_ok();
                }
            }
        }
        if let Some(written) = record.written_qr_record.as_deref() {
            let record_file = crate::qr::record_path(&session.root, &record.sha256);
            let current = fs::read(&record_file).ok();
            let untouched = match current.as_deref() {
                Some(current) => {
                    written == current
                        || crate::qr::records_unchanged_apart_from_sign_in(written, current)
                }
                None => false,
            };
            if untouched {
                let restored = super::qr::restore_record_bytes_for_path(
                    &session.root,
                    &record.sha256,
                    record.previous_qr_record.as_deref(),
                    Some(&record.previous_row.vault_rel_path),
                    Some(&restored_rel_path),
                )
                .is_ok();
                details_saved &= restored;
            }
        }
        let changed_apart_from_turn = record.written_metadata.as_ref().is_some_and(|written| {
            metadata_changed_apart_from_turn(written, current_metadata.as_ref())
        });
        let current_for_restore = current_metadata
            .clone()
            .unwrap_or_else(|| Metadata::new(&record.sha256, &restored_rel_path));
        let shared_restore = if changed_apart_from_turn {
            let mut kept = current_for_restore;
            if !filed_path_held_elsewhere
                && current_metadata.is_some()
                && metadata::same_rel_path(&kept.last_known_rel_path, &record.filed_rel_path)
            {
                kept.last_known_rel_path = restored_rel_path.clone();
                let saved =
                    metadata_writable && metadata::write_metadata(&session.root, &kept).is_ok();
                details_saved &= saved;
                if !details_saved {
                    pending_restore = Some(Some(kept.clone()));
                }
            }
            Some(kept)
        } else if other_holder {
            let unchanged = record.written_metadata.as_ref().is_some_and(|written| {
                metadata_unchanged_apart_from_turn(written, current_metadata.as_ref())
            });
            if unchanged {
                let current_rotation = current_metadata
                    .as_ref()
                    .and_then(|current| current.rotated_deg);
                let restored = match &record.previous_metadata {
                    Some(previous) => {
                        let mut restored_metadata = previous.clone();
                        let previous_path_held_elsewhere = session
                            .db
                            .files()
                            .map(|rows| {
                                rows.iter().any(|other| {
                                    other.id != id
                                        && other.sha256 == record.sha256
                                        && metadata::same_rel_path(
                                            &other.vault_rel_path,
                                            &restored_metadata.last_known_rel_path,
                                        )
                                })
                            })
                            .unwrap_or(false);
                        if !previous_path_held_elsewhere {
                            restored_metadata.last_known_rel_path = restored_rel_path.clone();
                        }
                        if current_rotation.is_some() {
                            restored_metadata.rotated_deg = current_rotation;
                        }
                        let saved = metadata_writable
                            && metadata::write_metadata(&session.root, &restored_metadata).is_ok();
                        details_saved &= saved;
                        if !details_saved {
                            pending_restore = Some(Some(restored_metadata.clone()));
                        }
                        restored_metadata
                    }
                    None => {
                        if let Some(rotation) = current_rotation {
                            let mut kept = Metadata::new(&record.sha256, &restored_rel_path);
                            kept.set_rotation_deg(rotation);
                            let saved = metadata_writable
                                && metadata::write_metadata(&session.root, &kept).is_ok();
                            details_saved &= saved;
                            if !details_saved {
                                pending_restore = Some(Some(kept.clone()));
                            }
                            kept
                        } else {
                            let saved = metadata_writable
                                && metadata::remove_metadata(&session.root, &record.sha256).is_ok();
                            details_saved &= saved;
                            if !details_saved {
                                pending_restore = Some(None);
                            }
                            Metadata::new(&record.sha256, &restored_rel_path)
                        }
                    }
                };
                shared_ok = session
                    .db
                    .update_shared_metadata_fields(&record.sha256, id, &restored)
                    .is_ok();
                Some(restored)
            } else {
                Some(current_for_restore)
            }
        } else {
            match &record.previous_metadata {
                Some(previous) => {
                    let mut restored_metadata = previous.clone();
                    restored_metadata.last_known_rel_path = restored_rel_path.clone();
                    let current_rotation = current_metadata
                        .as_ref()
                        .and_then(|current| current.rotated_deg);
                    if current_rotation.is_some() {
                        restored_metadata.rotated_deg = current_rotation;
                    }
                    let saved = metadata_writable
                        && metadata::write_metadata(&session.root, &restored_metadata).is_ok();
                    details_saved &= saved;
                    if !details_saved {
                        pending_restore = Some(Some(restored_metadata));
                    }
                }
                None => {
                    let current_rotation = current_metadata
                        .as_ref()
                        .and_then(|current| current.rotated_deg);
                    if let Some(rotation) = current_rotation {
                        let mut kept = Metadata::new(&record.sha256, &restored_rel_path);
                        kept.set_rotation_deg(rotation);
                        let saved = metadata_writable
                            && metadata::write_metadata(&session.root, &kept).is_ok();
                        details_saved &= saved;
                        if !details_saved {
                            pending_restore = Some(Some(kept));
                        }
                    } else {
                        let saved = metadata_writable
                            && metadata::remove_metadata(&session.root, &record.sha256).is_ok();
                        details_saved &= saved;
                        if !details_saved {
                            pending_restore = Some(None);
                        }
                    }
                }
            }
            None
        };

        let pending_saved = if details_saved {
            true
        } else {
            match pending_restore.as_ref() {
                Some(metadata) => metadata::write_pending_restore(
                    &session.root,
                    &record.sha256,
                    metadata.as_ref(),
                ),
                None => false,
            }
        };

        let mut restored_row = row.clone();
        restored_row.vault_rel_path = restored_rel_path;
        restored_row.shelf = record.previous_row.shelf.clone();
        restored_row.year = record.previous_row.year;
        if let Some(restored) = &shared_restore {
            restored_row.date_text = restored.date.clone();
            restored_row.store_text = restored.store.clone();
            restored_row.item_text = restored.item.clone();
            restored_row.due_date = restored.due_date.clone();
            restored_row.reminder_note = restored.reminder_note.clone();
            restored_row.state = Some(restored.state.clone());
            restored_row.snoozed_until = restored.snoozed_until.clone();
            restored_row.filed_at_us = if record.previous_row.shelf.is_some() {
                restored.filed_at_us
            } else {
                None
            };
        } else {
            restored_row.date_text = record.previous_row.date_text.clone();
            restored_row.store_text = record.previous_row.store_text.clone();
            restored_row.item_text = record.previous_row.item_text.clone();
            restored_row.due_date = record.previous_row.due_date.clone();
            restored_row.reminder_note = record.previous_row.reminder_note.clone();
            restored_row.state = record.previous_row.state.clone();
            restored_row.snoozed_until = record.previous_row.snoozed_until.clone();
            restored_row.filed_at_us = record.previous_row.filed_at_us;
        }

        let index_ok = !super::take_fail_next_index_update()
            && matches!(session.db.update_filed_row(id, &restored_row), Ok(true));
        if index_ok {
            let _ = crate::search::refresh_qr_search_row(&session.root, &session.db, id);
        }
        let listed = shared_ok && index_ok;
        if matches!(row.ocr_state.as_str(), "queued" | "running") {
            enqueue_after_move(&session, &row.vault_rel_path, &restored_row.vault_rel_path);
        }
        if !listed {
            return Err(CommandError::new(
                "moveFailed",
                "This file moved back, but Ligpit couldn't update its list of your papers. Your files are safe in your folder.",
            ));
        }
        if !details_saved {
            return Err(CommandError::new(
                "moveFailed",
                if pending_saved {
                    "This file moved back, but Ligpit couldn't undo all its details. It will finish undoing them when it next starts."
                } else {
                    "This file moved back, but Ligpit couldn't undo all its details. Check them."
                },
            ));
        }
        money::refresh_cached_choices(&session.root, &record.sha256);
        if let Some(key) = undo_shop_key.as_deref() {
            let answer_after = money::remembered_shop_currency(&session.root, key);
            if undo_answer_before != answer_after {
                crate::money_backfill::notify_shop_answer(
                    &session.root,
                    undo_shop.as_deref(),
                    answer_after.as_deref(),
                );
            }
        }
        {
            let mut reminders = session
                .reminders
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            reminders.note_undo_origin(&record.sha256, undo_now);
        }
        let fresh = session
            .db
            .file_by_id(id)
            .ok()
            .flatten()
            .unwrap_or(restored_row);
        Ok(UndoResult {
            file: file_view(&session, &fresh),
            restored_name,
        })
    }

    pub fn get_preview_text(&self, id: i64) -> Result<PreviewText, CommandError> {
        let session = self.session()?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        if !metadata::is_valid_sha256(&row.sha256) {
            return Err(CommandError::new(
                "readFailed",
                "This file's text couldn't be read.",
            ));
        }
        let record = metadata::read_ocr_record(&session.root, &row.sha256)
            .map_err(|_| CommandError::new("readFailed", "This file's text couldn't be read."))?;
        let lookup = OcrLookup::for_row(&session, &row);
        let (live_state, live_detail) = lookup.state_for(&row);
        if let Some(record) = record {
            let state = OcrState::from_db(&record.state);
            let detail = match state {
                OcrState::NeedsPassword => Some("This PDF needs its password.".to_string()),
                OcrState::Failed => Some("This file couldn't be read.".to_string()),
                OcrState::Unsupported => Some("Ligpit can't read this type of file.".to_string()),
                OcrState::Waiting | OcrState::Partial if state == live_state => live_detail,
                _ => None,
            };
            return Ok(PreviewText {
                id,
                state,
                text: record.text,
                engine: record.engine.or(row.ocr_engine),
                detail,
            });
        }
        Ok(PreviewText {
            id,
            state: live_state,
            text: String::new(),
            engine: row.ocr_engine,
            detail: live_detail,
        })
    }

    pub fn get_page_image(
        &self,
        id: i64,
        page: usize,
        max_px: u32,
    ) -> Result<PageImage, CommandError> {
        if max_px == 0 {
            return Err(CommandError::new(
                "invalidSize",
                "Choose a size between 1 and 3500 pixels.",
            ));
        }
        let cap = max_px.min(pdf::MAX_RENDER_EDGE_PX);
        let session = self.session()?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        let path = existing_vault_file(&session, &row.vault_rel_path)?;
        #[cfg(debug_assertions)]
        if let Some(pause) = super::testing::take_page_image_pause_for(&path) {
            pause.enter_and_wait();
        }
        let ext = row.ext.to_ascii_lowercase();
        let image = if ext == "pdf" {
            let bytes = read_pdf_capped(&path)?;
            pdf::render_page_fitted_in_folder(&bytes, page, cap, &session.root).map_err(
                |error| match error {
                    PdfError::NeedsPassword => {
                        CommandError::new("needsPassword", "This PDF needs its password.")
                    }
                    PdfError::PageOutOfRange { .. } => {
                        CommandError::new("pageOutOfRange", "This page isn't in the file.")
                    }
                    PdfError::DocumentTooLarge | PdfError::InvalidDpi => {
                        CommandError::new("tooLarge", "This file is too large to show.")
                    }
                    PdfError::LibraryNotFound(_) | PdfError::LibraryUnavailable(_) => {
                        CommandError::new("pdfUnavailable", "This copy of Ligpit can't open PDFs.")
                    }
                    PdfError::Invalid
                    | PdfError::RenderFailed
                    | PdfError::TimedOut
                    | PdfError::HelperLost => {
                        CommandError::new("unreadable", "This page couldn't be shown.")
                    }
                },
            )?
        } else if is_image_ext(&ext) {
            if page != 0 {
                return Err(CommandError::new(
                    "pageOutOfRange",
                    "This page isn't in the file.",
                ));
            }
            decode::decode_image(&path).map_err(|error| match error {
                DecodeError::HeicUnavailable => {
                    CommandError::new("heicUnavailable", &DecodeError::HeicUnavailable.to_string())
                }
                DecodeError::TooLarge | DecodeError::TooManyPixels => {
                    CommandError::new("tooLarge", "This file is too large to show.")
                }
                DecodeError::Io
                | DecodeError::UnsupportedFormat
                | DecodeError::InvalidImage
                | DecodeError::ZeroSize => {
                    CommandError::new("unreadable", "This file couldn't be opened.")
                }
            })?
        } else {
            return Err(CommandError::new(
                "unreadable",
                "This file couldn't be opened.",
            ));
        };
        let rotated = apply_rotation(image, row.rotated_deg);
        let resized = capped_image(rotated, cap);
        let width = resized.width();
        let height = resized.height();
        let bytes = encode_png(&resized)?;
        Ok(PageImage {
            bytes,
            width,
            height,
        })
    }

    pub fn get_page_count(&self, id: i64) -> Result<u32, CommandError> {
        let session = self.session()?;
        let row = resolve_row(&session, id)?;
        ensure_row_path_inside_vault(&session, &row)?;
        let path = existing_vault_file(&session, &row.vault_rel_path)?;
        let ext = row.ext.to_ascii_lowercase();
        if ext == "pdf" {
            let bytes = read_pdf_capped(&path)?;
            match pdf::open_in_folder(&bytes, &session.root) {
                Ok(PdfOpen::Ok(info)) => Ok(u32::try_from(info.pages).unwrap_or(u32::MAX)),
                Ok(PdfOpen::NeedsPassword) => Err(CommandError::new(
                    "needsPassword",
                    "This PDF needs its password.",
                )),
                Ok(PdfOpen::Invalid) => Err(CommandError::new(
                    "unreadable",
                    "This file couldn't be opened.",
                )),
                Err(PdfError::LibraryNotFound(_)) | Err(PdfError::LibraryUnavailable(_)) => Err(
                    CommandError::new("pdfUnavailable", "This copy of Ligpit can't open PDFs."),
                ),
                Err(PdfError::DocumentTooLarge) => Err(CommandError::new(
                    "tooLarge",
                    "This file is too large to show.",
                )),
                Err(PdfError::Invalid) => Err(CommandError::new(
                    "unreadable",
                    "This file couldn't be opened.",
                )),
                Err(_) => Err(CommandError::new(
                    "unreadable",
                    "This file couldn't be opened.",
                )),
            }
        } else if is_image_ext(&ext) {
            Ok(1)
        } else {
            Err(CommandError::new(
                "unreadable",
                "This file couldn't be opened.",
            ))
        }
    }

    /// Takes back every copy made by one drop, in one call. A copy changed
    /// since the drop stays, and the answer says so. Originals outside the
    /// Vault are never touched.
    pub fn undo_import<I, T>(&self, ids: I) -> Result<ImportUndoResult, CommandError>
    where
        I: IntoIterator<Item = T>,
        T: std::borrow::Borrow<i64>,
    {
        let session = self.session()?;
        let _import_guard = self
            .import_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut removed = Vec::new();
        let mut stayed = Vec::new();
        let mut changed_count = 0usize;
        let mut no_trash_count = 0usize;
        let mut cleanup_dirs: Vec<String> = Vec::new();
        for borrowed in ids {
            let id = *borrowed.borrow();
            let Some(entry) = self.import_undo_record(id) else {
                stayed.push(id);
                continue;
            };
            let _file_gate = self.acquire_file_gate(id);
            if entry.vault_root != session.root {
                stayed.push(id);
                continue;
            }
            let _content_gate = self.acquire_content_gate(&entry.sha256);
            self.ensure_session_current(&session)?;
            let Ok(Some(row)) = session.db.file_by_id(id) else {
                stayed.push(id);
                continue;
            };
            if row.sha256 != entry.sha256
                || !metadata::same_rel_path(&row.vault_rel_path, &entry.rel_path)
            {
                stayed.push(id);
                continue;
            }
            let path = match existing_vault_file(&session, &entry.rel_path) {
                Ok(path) => path,
                Err(_) => {
                    stayed.push(id);
                    continue;
                }
            };
            let actual_sha = match fsops::sha256_file(&path) {
                Ok(sha) => sha,
                Err(_) => {
                    stayed.push(id);
                    continue;
                }
            };
            if actual_sha != entry.sha256 {
                changed_count += 1;
                stayed.push(id);
                continue;
            }
            let other_copy = super::remove::another_copy_may_need_records(
                &session,
                &entry.rel_path,
                row.bytes.max(0) as u64,
                &entry.sha256,
            );
            let original_same = original_matches_copy(&entry.source_path, &path, &entry.sha256);
            if !original_same && !self.trash.can_trash(&path) {
                no_trash_count += 1;
                stayed.push(id);
                continue;
            }
            self.ensure_session_current(&session)?;
            let was_active = session.queue.is_active_for(&path);
            if original_same {
                if was_active {
                    session.queue.cancel_path(&path);
                }
                let deleted = {
                    let _storage = self.lock_storage();
                    fs::remove_file(&path)
                };
                if deleted.is_err() {
                    if was_active && !session.queue.is_active_for(&path) {
                        session.queue.enqueue(vec![path.clone()]);
                    }
                    stayed.push(id);
                    continue;
                }
            } else {
                if was_active {
                    session.queue.cancel_path(&path);
                }
                let trashed = {
                    let _storage = self.lock_storage();
                    self.trash.trash(&path)
                };
                if let Err(error) = trashed {
                    if was_active && !session.queue.is_active_for(&path) {
                        session.queue.enqueue(vec![path.clone()]);
                    }
                    if matches!(error, crate::trash::TrashError::Unavailable) {
                        no_trash_count += 1;
                    }
                    stayed.push(id);
                    continue;
                }
            }
            if !other_copy {
                if entry.wrote_qr_record {
                    let record_file = crate::qr::record_path(&session.root, &entry.sha256);
                    let current = fs::read(&record_file).ok();
                    let untouched = match (&entry.written_qr_record, &current) {
                        (Some(written), Some(current)) => {
                            crate::qr::records_unchanged_apart_from_sign_in(written, current)
                        }
                        (None, None) => entry.previous_qr_record.is_none(),
                        _ => false,
                    };
                    if untouched {
                        if let Some(previous) = entry.previous_qr_record.as_deref() {
                            let _ = metadata::atomic_replace_file(&record_file, previous);
                        } else {
                            let _ = fs::remove_file(&record_file);
                        }
                    }
                }
                let _ = metadata::remove_ocr_record(&session.root, &entry.sha256);
            }
            if !super::take_fail_next_index_update() {
                let _ = session.db.remove_file_row(id);
            }
            cleanup_dirs.extend(entry.created_dirs);
            self.clear_filing_undo(id);
            self.clear_older_undo_for_action(id);
            removed.push(id);
            self.forget_import_undo(id);
        }
        cleanup_dirs.sort_by_key(|rel| std::cmp::Reverse(rel.matches('/').count()));
        if !cleanup_dirs.is_empty() {
            self.ensure_session_current(&session)?;
        }
        for rel in &cleanup_dirs {
            let path = rel_path_to_abs(&session.root, rel);
            let _ = fs::remove_dir(&path);
        }
        if removed.is_empty() && stayed.is_empty() {
            return Err(CommandError::undo_unavailable());
        }
        let message = if stayed.is_empty() {
            None
        } else {
            let failed_count = stayed
                .len()
                .saturating_sub(changed_count)
                .saturating_sub(no_trash_count);
            let mut reasons = Vec::new();
            if changed_count > 0 {
                let noun = if changed_count == 1 { "copy" } else { "copies" };
                reasons.push(format!("{changed_count} {noun} changed since the drop"));
            }
            if no_trash_count > 0 {
                let noun = if no_trash_count == 1 {
                    "copy"
                } else {
                    "copies"
                };
                reasons.push(no_bin_reason(no_trash_count, noun, cfg!(windows)));
            }
            if failed_count > 0 {
                let noun = if failed_count == 1 { "copy" } else { "copies" };
                reasons.push(format!("{failed_count} {noun} couldn't be taken back"));
            }
            let joined = match reasons.len() {
                0 => String::new(),
                1 => reasons[0].clone(),
                2 => format!("{} and {}", reasons[0], reasons[1]),
                _ => format!(
                    "{}, and {}",
                    reasons[..reasons.len() - 1].join(", "),
                    reasons[reasons.len() - 1]
                ),
            };
            let count = stayed.len();
            let tail = if count == 1 {
                "it stays where it is"
            } else {
                "they stay where they are"
            };
            Some(format!("{joined}, so {tail}."))
        };
        Ok(ImportUndoResult {
            removed,
            stayed,
            message,
        })
    }

    /// Lists saved QR records whose picture is still in the Vault, in path
    /// order. Newer and damaged records and records without a picture are
    /// left out.
    pub fn qr_list(&self) -> Result<Vec<crate::qr::QrRecord>, CommandError> {
        let session = self.session()?;
        let rows = session
            .db
            .files_for_qr_prefix()
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        let mut seen = std::collections::HashSet::new();
        let mut records = Vec::new();
        for row in rows {
            if !crate::qr::is_qr_rel_path(&row.vault_rel_path) {
                continue;
            }
            if !metadata::is_valid_rel_path(&row.vault_rel_path) {
                continue;
            }
            if !seen.insert(row.sha256.clone()) {
                continue;
            }
            let path = rel_path_to_abs(&session.root, &row.vault_rel_path);
            if !matches!(
                fsops::entry_kind_no_follow(&path),
                Ok(Some(EntryKind::File))
            ) {
                continue;
            }
            if let Ok(Some(record)) = crate::qr::read_record(&session.root, &row.sha256) {
                records.push(record);
            }
        }
        Ok(records)
    }

    pub fn shelf_summary(&self) -> Result<Vec<ShelfSummary>, CommandError> {
        let session = self.session()?;
        let rows = session
            .db
            .shelf_summary_rows()
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        let last_filed: HashMap<String, String> = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .last_filed
            .clone();
        let names: [&str; 6] = [
            "Receipts",
            "Warranties",
            "Bills",
            "IDs",
            "Medical",
            "Important",
        ];
        let mut counts = [0usize; 6];
        let mut newest: [Option<&crate::db::ShelfSummaryRow>; 6] = [None; 6];
        let mut last_filed_present = [false; 6];
        for row in &rows {
            if !metadata::is_valid_rel_path(&row.vault_rel_path) {
                continue;
            }
            let Some(shelf) = row.shelf.as_deref() else {
                continue;
            };
            let Some(index) = names.iter().position(|name| *name == shelf) else {
                continue;
            };
            counts[index] += 1;
            if let Some(title) = last_filed.get(names[index]) {
                if basename(&row.vault_rel_path) == title.as_str() {
                    last_filed_present[index] = true;
                }
            }
            let better = match newest[index] {
                None => true,
                Some(current) => {
                    let row_key = (
                        row.year.unwrap_or(0),
                        row.date_text.as_deref().unwrap_or(""),
                        row.vault_rel_path.as_str(),
                    );
                    let current_key = (
                        current.year.unwrap_or(0),
                        current.date_text.as_deref().unwrap_or(""),
                        current.vault_rel_path.as_str(),
                    );
                    row_key > current_key
                }
            };
            if better {
                newest[index] = Some(row);
            }
        }
        let mut summary = Vec::new();
        for shelf in paths::shelves() {
            let name = shelf.folder_name().to_string();
            let index = names
                .iter()
                .position(|candidate| *candidate == name)
                .unwrap_or(0);
            let last_filed_title = last_filed
                .get(&name)
                .filter(|_| last_filed_present[index])
                .map(|title| paths::display_safe(title))
                .or_else(|| {
                    newest[index].map(|row| paths::display_safe(basename(&row.vault_rel_path)))
                });
            summary.push(ShelfSummary {
                shelf: name,
                key: shelf.key(),
                count: counts[index],
                last_filed_title,
            });
        }
        Ok(summary)
    }

    /// The most recently filed papers that are still on disk, newest first,
    /// capped at 20. Filing times live in the index (`filed_at_us`) and come
    /// from each paper's `.ligpit` metadata on startup, rebuild and sync.
    pub fn recent_filings(&self, limit: usize) -> Result<Vec<FileView>, CommandError> {
        let session = self.session()?;
        let limit = limit.min(20);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut selected = Vec::new();
        let mut offset = 0usize;
        while selected.len() < limit {
            let remaining = limit - selected.len();
            let batch = session
                .db
                .recent_filed_rows(remaining, offset)
                .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
            if batch.is_empty() {
                break;
            }
            let fetched = batch.len();
            for row in batch {
                if selected.len() >= limit {
                    break;
                }
                if existing_vault_file(&session, &row.vault_rel_path).is_ok() {
                    selected.push(row);
                }
            }
            offset += fetched;
            if fetched < remaining {
                break;
            }
        }
        Ok(file_views(&session, &selected))
    }

    pub fn list_shelf(&self, shelf: impl AsRef<str>) -> Result<Vec<FileView>, CommandError> {
        let chosen = shelf_from_str(shelf.as_ref())
            .ok_or_else(|| CommandError::new("invalidShelf", "Choose one of the six drawers."))?;
        let session = self.session()?;
        let name = chosen.folder_name();
        let mut rows: Vec<FileRow> = session
            .db
            .files_for_shelf(name)
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?
            .into_iter()
            .filter(|row| metadata::is_valid_rel_path(&row.vault_rel_path))
            .collect();
        rows.sort_by(|left, right| {
            right
                .year
                .unwrap_or(0)
                .cmp(&left.year.unwrap_or(0))
                .then_with(|| {
                    right
                        .date_text
                        .as_deref()
                        .unwrap_or("")
                        .cmp(left.date_text.as_deref().unwrap_or(""))
                })
                .then_with(|| left.vault_rel_path.cmp(&right.vault_rel_path))
        });
        Ok(file_views(&session, &rows))
    }
}

fn shared(state: &State<'_, Arc<AppState>>) -> Arc<AppState> {
    Arc::clone(state.inner())
}

#[tauri::command]
pub async fn import_paths(
    state: State<'_, Arc<AppState>>,
    paths: Vec<String>,
) -> Result<Vec<ImportedFile>, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.import_paths(paths))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn list_inbox(state: State<'_, Arc<AppState>>) -> Result<Vec<FileView>, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.list_inbox())
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn get_file(state: State<'_, Arc<AppState>>, id: i64) -> Result<FileView, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.get_file(id))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn suggest_file(
    state: State<'_, Arc<AppState>>,
    id: i64,
    edits: Option<FileEdits>,
) -> Result<SuggestionView, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || match edits {
        Some(edits) => state.suggest_file_with_edits(id, &edits),
        None => state.suggest_file(id),
    })
    .await
    .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn describe_files(
    state: State<'_, Arc<AppState>>,
    ids: Vec<i64>,
) -> Result<Vec<DescribedFile>, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.describe_files(&ids))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn file_file(
    state: State<'_, Arc<AppState>>,
    id: i64,
    edits: FileEdits,
) -> Result<FileResult, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.file_file(id, edits))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn move_file(
    state: State<'_, Arc<AppState>>,
    id: i64,
    shelf: String,
    date: Option<String>,
) -> Result<FileResult, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.move_file(id, shelf, date.as_deref()))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn rename_file(
    state: State<'_, Arc<AppState>>,
    id: i64,
    name: String,
) -> Result<FileResult, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.rename_file(id, name))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn rotate_file(
    state: State<'_, Arc<AppState>>,
    id: i64,
    clockwise: bool,
) -> Result<FileView, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.rotate_file(id, clockwise))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn read_again(
    state: State<'_, Arc<AppState>>,
    id: i64,
) -> Result<FileView, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.read_again(id))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn show_in_folder(state: State<'_, Arc<AppState>>, id: i64) -> Result<(), CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.show_in_folder(id))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn undo_filing(
    state: State<'_, Arc<AppState>>,
    id: i64,
) -> Result<UndoResult, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.undo_filing(id))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn get_preview_text(
    state: State<'_, Arc<AppState>>,
    id: i64,
) -> Result<PreviewText, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.get_preview_text(id))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn get_page_image(
    state: State<'_, Arc<AppState>>,
    id: i64,
    page: usize,
    max_px: u32,
) -> Result<tauri::ipc::Response, CommandError> {
    let state = shared(&state);
    let image =
        tauri::async_runtime::spawn_blocking(move || state.get_page_image(id, page, max_px))
            .await
            .map_err(|_| CommandError::internal())??;
    Ok(tauri::ipc::Response::new(image.bytes))
}

#[tauri::command]
pub async fn get_page_count(state: State<'_, Arc<AppState>>, id: i64) -> Result<u32, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.get_page_count(id))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn undo_import(
    state: State<'_, Arc<AppState>>,
    ids: Vec<i64>,
) -> Result<ImportUndoResult, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.undo_import(ids))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn qr_list(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<crate::qr::QrRecord>, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.qr_list())
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn shelf_summary(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ShelfSummary>, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.shelf_summary())
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn list_shelf(
    state: State<'_, Arc<AppState>>,
    shelf: String,
) -> Result<Vec<FileView>, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.list_shelf(&shelf))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn recent_filings(
    state: State<'_, Arc<AppState>>,
    limit: i64,
) -> Result<Vec<FileView>, CommandError> {
    let state = shared(&state);
    let limit = limit.clamp(0, 20) as usize;
    tauri::async_runtime::spawn_blocking(move || state.recent_filings(limit))
        .await
        .map_err(|_| CommandError::internal())?
}

#[cfg(debug_assertions)]
pub mod testing {
    use crate::commands::AppState;
    use std::path::Path;

    pub fn money_reading_cache_stats(state: &AppState, root: &Path) -> (usize, usize) {
        let Some(session) = state.session_opt() else {
            return (0, 0);
        };
        if session.root != root {
            return (0, 0);
        }
        let guard = session
            .money_reading_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (guard.entries.len(), 0)
    }
}

#[cfg(test)]
mod no_bin_tests {
    use super::no_bin_reason;

    #[test]
    fn windows_is_told_about_the_recycle_bin() {
        assert_eq!(
            no_bin_reason(1, "copy", true),
            "1 copy couldn't be taken back because there is no Recycle Bin"
        );
        assert_eq!(
            no_bin_reason(2, "copies", false),
            "2 copies couldn't be taken back because there is no Trash"
        );
    }
}
