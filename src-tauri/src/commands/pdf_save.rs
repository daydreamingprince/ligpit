//! Saving new PDF files from chosen pages.
//!
//! Every new file is built and checked aside first, then placed without
//! overwriting. A save writes all its files or none: a journal lists the
//! files and folders it is about to make, so a failure or crash can remove
//! only what the save itself wrote. Source files are only read through the
//! checked reader.

use super::files::{ensure_real_folders, normalize_requested_filename};
use super::pdftools::{
    compare_stamp, lock_opened, open_row, read_unchanged_pdf_cancellable,
    recheck_unchanged_pdf_cancellable, FileStamp, PdfLoss, SecretBytes, StampChange,
};
use super::{AppState, CommandError, PdfSaveProgressPayload, PdfSaveProgressSink, VaultSession};
use crate::db::FileRow;
use crate::fsops::{self, EntryKind, FsError};
use crate::metadata;
use crate::pdf::clean::{
    clean_pdf_join_to_file_cancellable, CleanCheckpoint, CleanRefusal, CleanRefusalCode,
    JobControl, JoinPage, PageTurn, PdfLoss as CleanLoss, PdfSource,
};
use crate::trash::TrashError;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::State;

const SAVE_JOURNAL_VERSION: u32 = 1;
const MAX_SAVE_JOURNAL_BYTES: u64 = 256 * 1024;
const MAX_PENDING_PDF_SAVE_CANCELS: usize = 64;

/// One chosen page in a new PDF file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPdfPage {
    pub paper: String,
    pub index: usize,
    pub turn: u16,
}

/// One new PDF file to make from chosen pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPdfFile {
    pub name: String,
    pub folder: String,
    pub pages: Vec<NewPdfPage>,
}

#[derive(Debug, Clone)]
pub(crate) struct PdfSaveUndoFile {
    pub(crate) id: i64,
    pub(crate) rel_path: String,
    pub(crate) name: String,
    pub(crate) sha256: String,
    pub(crate) identity: Option<String>,
    pub(crate) bytes: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct PdfSaveUndoRecord {
    pub(crate) vault_root: PathBuf,
    pub(crate) files: Vec<PdfSaveUndoFile>,
    pub(crate) created_folders: Vec<String>,
}

#[derive(Default)]
pub(crate) struct PdfSaveJobs {
    state: Mutex<PdfSaveJobsState>,
}

#[derive(Default)]
struct PdfSaveJobsState {
    active: HashMap<String, Arc<AtomicBool>>,
    pending_cancelled: Vec<String>,
    pending: HashMap<String, PreparedPdfSave>,
}

pub(crate) struct PdfSaveJobGuard<'a> {
    jobs: &'a PdfSaveJobs,
    job_id: String,
}

impl Drop for PdfSaveJobGuard<'_> {
    fn drop(&mut self) {
        let mut state = self
            .jobs
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.active.remove(&self.job_id);
    }
}

struct PreparedPdfSave {
    vault_root: PathBuf,
    prepared: Vec<PreparedFile>,
    temps: Vec<TempOutput>,
    temp_rels: Vec<String>,
    journal: SaveJournal,
    sources: Vec<LoadedSource>,
}

impl PreparedPdfSave {
    fn rollback(&mut self, published: &[PublishedRecord], created_folders: &[PathBuf]) {
        if !rollback_placement(&mut self.journal, published, created_folders) {
            for temp in &mut self.temps {
                temp.keep = true;
            }
        }
    }
}

impl Drop for PreparedPdfSave {
    fn drop(&mut self) {
        if !self.journal.keep {
            let _ = self.journal.remove();
        }
    }
}

impl PdfSaveJobs {
    fn begin(
        &self,
        job_id: &str,
    ) -> Result<
        (
            Arc<AtomicBool>,
            PdfSaveJobGuard<'_>,
            Option<PreparedPdfSave>,
        ),
        CommandError,
    > {
        if job_id.is_empty() {
            return Err(save_failed());
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.active.contains_key(job_id) {
            return Err(save_failed());
        }
        let old_pending = state.pending.remove(job_id);
        let cancelled = match state
            .pending_cancelled
            .iter()
            .position(|pending| pending == job_id)
        {
            Some(index) => {
                state.pending_cancelled.remove(index);
                true
            }
            None => false,
        };
        let flag = Arc::new(AtomicBool::new(cancelled));
        state.active.insert(job_id.to_string(), Arc::clone(&flag));
        drop(state);
        Ok((
            flag,
            PdfSaveJobGuard {
                jobs: self,
                job_id: job_id.to_string(),
            },
            old_pending,
        ))
    }

    fn begin_place(
        &self,
        job_id: &str,
    ) -> Result<(PreparedPdfSave, Arc<AtomicBool>, PdfSaveJobGuard<'_>), CommandError> {
        if job_id.is_empty() {
            return Err(save_failed());
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.active.contains_key(job_id) {
            return Err(save_failed());
        }
        let Some(pending) = state.pending.remove(job_id) else {
            let was_cancelled = match state
                .pending_cancelled
                .iter()
                .position(|pending| pending == job_id)
            {
                Some(index) => {
                    state.pending_cancelled.remove(index);
                    true
                }
                None => false,
            };
            return Err(if was_cancelled {
                cancelled()
            } else {
                save_failed()
            });
        };
        if let Some(index) = state
            .pending_cancelled
            .iter()
            .position(|candidate| candidate == job_id)
        {
            state.pending_cancelled.remove(index);
            return Err(cancelled());
        }
        let flag = Arc::new(AtomicBool::new(false));
        state.active.insert(job_id.to_string(), Arc::clone(&flag));
        drop(state);
        Ok((
            pending,
            flag,
            PdfSaveJobGuard {
                jobs: self,
                job_id: job_id.to_string(),
            },
        ))
    }

    fn stash(&self, job_id: &str, pending: PreparedPdfSave) -> Option<PreparedPdfSave> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.pending.insert(job_id.to_string(), pending)
    }

    fn take_pending(&self, job_id: &str) -> Option<PreparedPdfSave> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.pending.remove(job_id)
    }

    fn take_all_pending(&self) -> Vec<PreparedPdfSave> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.pending.drain().map(|(_, pending)| pending).collect()
    }

    fn cancel(&self, job_id: &str) -> Option<PreparedPdfSave> {
        if job_id.is_empty() {
            return None;
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(flag) = state.active.get(job_id) {
            flag.store(true, Ordering::SeqCst);
            return None;
        }
        let pending = state.pending.remove(job_id);
        if state
            .pending_cancelled
            .iter()
            .any(|pending| pending == job_id)
        {
            return pending;
        }
        if state.pending_cancelled.len() >= MAX_PENDING_PDF_SAVE_CANCELS {
            state.pending_cancelled.remove(0);
        }
        state.pending_cancelled.push(job_id.to_string());
        pending
    }
}

#[cfg(debug_assertions)]
use super::testing::PdfSaveStage as SaveStage;
#[cfg(not(debug_assertions))]
#[derive(Clone, Copy)]
enum SaveStage {
    Checking,
    Writing,
    Placing,
    Rechecking,
    Finishing,
}

fn save_stage_reached(job_id: &str, stage: SaveStage) {
    #[cfg(debug_assertions)]
    super::testing::pdf_save_stage_reached(job_id, stage);
    #[cfg(not(debug_assertions))]
    let _ = (job_id, stage);
}

fn save_failed() -> CommandError {
    CommandError::new("saveFailed", "It could not be saved. No new file was made.")
}

fn disk_full() -> CommandError {
    CommandError::new(
        "diskFull",
        "The disk is full, so nothing was saved. Free some space, then save again.",
    )
}

fn removed_content_remains() -> CommandError {
    CommandError::new(
        "removedContentRemains",
        "Part of a page you left out may still be inside the new file, so Ligpit did not hand it over.",
    )
}

fn cannot_remove_safely() -> CommandError {
    CommandError::new(
        "cannotRemoveSafely",
        "Ligpit cannot remove pages from this PDF safely. Nothing was saved. Your PDF has not changed.",
    )
}

fn file_moved() -> CommandError {
    CommandError::new(
        "fileMoved",
        "A file was moved or changed since you chose it. Nothing was saved. Choose the papers again.",
    )
}

fn page_damaged() -> CommandError {
    CommandError::new(
        "pageDamaged",
        "A damaged page could not be copied. Nothing was saved. Remove that page and save again.",
    )
}

fn page_out_of_range() -> CommandError {
    CommandError::new("pageOutOfRange", "This page isn't in the file.")
}

fn cancelled() -> CommandError {
    CommandError::new("cancelled", "Cancelled. No new file was saved.")
}

fn undo_partial_error() -> CommandError {
    CommandError::new(
        "undoPartial",
        "Some new files were moved to the Trash, but not all. Try Undo again for the rest.",
    )
}

fn needs_font_warning() -> CommandError {
    CommandError::new("needsFontWarning", "Some letter shapes stay in the file.")
}

fn map_clean_refusal(error: CleanRefusal) -> CommandError {
    match error.code {
        CleanRefusalCode::Cancelled => cancelled(),
        CleanRefusalCode::PageOutOfRange => page_out_of_range(),
        CleanRefusalCode::SharedHiddenContent
        | CleanRefusalCode::RemovedStreamContent
        | CleanRefusalCode::RemovedTextString => removed_content_remains(),
        CleanRefusalCode::Io | CleanRefusalCode::EmptySelection => save_failed(),
        CleanRefusalCode::UnreadableSource
        | CleanRefusalCode::EncryptedSource
        | CleanRefusalCode::DamagedSource
        | CleanRefusalCode::ContentUnreadable
        | CleanRefusalCode::ContentParse
        | CleanRefusalCode::MissingResource
        | CleanRefusalCode::UnsupportedOperator
        | CleanRefusalCode::UnsupportedStructure
        | CleanRefusalCode::SharedEmbeddedFont
        | CleanRefusalCode::TooDeepOrCyclic
        | CleanRefusalCode::UnexpectedObject
        | CleanRefusalCode::UnexpectedStructure
        | CleanRefusalCode::UnexpectedEntry
        | CleanRefusalCode::UnusedResource
        | CleanRefusalCode::OutputUnreadable
        | CleanRefusalCode::Verification => cannot_remove_safely(),
    }
}

fn clean_loss_to_screen(loss: CleanLoss) -> PdfLoss {
    match loss {
        CleanLoss::Signature => PdfLoss::Signature,
        CleanLoss::FilledFields => PdfLoss::FilledFields,
        CleanLoss::FormFields => PdfLoss::FormFields,
        CleanLoss::Attachments => PdfLoss::Attachments,
        CleanLoss::Notes => PdfLoss::Notes,
        CleanLoss::Bookmarks => PdfLoss::Bookmarks,
        CleanLoss::JumpLinks => PdfLoss::JumpLinks,
        CleanLoss::Tags => PdfLoss::Tags,
        CleanLoss::Password => PdfLoss::Password,
    }
}

/// Combines the reading helper's losses with the clean engine's own report,
/// keeping whichever reader was more cautious about each kind of loss.
pub(crate) fn merge_pdf_losses(
    pdfium: Vec<PdfLoss>,
    engine: Result<Vec<CleanLoss>, CleanRefusal>,
) -> Vec<PdfLoss> {
    let mut found = pdfium;
    if let Ok(losses) = engine {
        for loss in losses {
            let loss = clean_loss_to_screen(loss);
            if !found.contains(&loss) {
                found.push(loss);
            }
        }
    }
    let canonical = [
        PdfLoss::Signature,
        PdfLoss::FilledFields,
        PdfLoss::FormFields,
        PdfLoss::Attachments,
        PdfLoss::Notes,
        PdfLoss::Bookmarks,
        PdfLoss::JumpLinks,
        PdfLoss::Tags,
        PdfLoss::Password,
    ];
    canonical
        .into_iter()
        .filter(|loss| found.contains(loss))
        .collect()
}

fn is_storage_full(error: &std::io::Error) -> bool {
    if matches!(error.kind(), std::io::ErrorKind::StorageFull) {
        return true;
    }
    matches!(error.raw_os_error(), Some(28) | Some(112))
}

fn map_io_error(error: &std::io::Error) -> CommandError {
    if is_storage_full(error) {
        disk_full()
    } else {
        save_failed()
    }
}

fn fs_error_io_source(error: &FsError) -> Option<&std::io::Error> {
    match error {
        FsError::SourceRead { source, .. }
        | FsError::SourceDelete { source, .. }
        | FsError::DestinationWrite { source, .. }
        | FsError::Flush { source, .. }
        | FsError::Publish { source, .. }
        | FsError::PartialCleanup { source, .. }
        | FsError::Discard { source, .. }
        | FsError::CaseRenameUnsupported { source, .. }
        | FsError::SyncDirectory { source, .. }
        | FsError::VerifyIo { source, .. }
        | FsError::Hash { source, .. } => Some(source),
        FsError::SourceSymlink { .. }
        | FsError::SourceNotRegular { .. }
        | FsError::SourceUnstable { .. }
        | FsError::SourceChanged { .. }
        | FsError::SourceCheck { .. }
        | FsError::MovePublished { .. }
        | FsError::PublishedChanged { .. }
        | FsError::Verify { .. }
        | FsError::PathTooLong { .. }
        | FsError::DestinationLink { .. }
        | FsError::DestinationNotDir { .. }
        | FsError::NameTaken { .. }
        | FsError::Cancelled { .. } => None,
    }
}

fn map_fs_error(error: &FsError) -> CommandError {
    if matches!(error, FsError::Cancelled { .. }) {
        return cancelled();
    }
    match fs_error_io_source(error) {
        Some(source) if is_storage_full(source) => disk_full(),
        _ => save_failed(),
    }
}

#[cfg(test)]
fn map_metadata_error(error: metadata::MetadataError) -> CommandError {
    match error {
        metadata::MetadataError::Io { source, .. } => map_io_error(&source),
        _ => save_failed(),
    }
}

struct LoadedSource {
    id_num: i64,
    row: FileRow,
    stamp: FileStamp,
    bytes: Vec<u8>,
    password: Option<Arc<SecretBytes>>,
    pages: usize,
    damaged: Vec<bool>,
}

impl LoadedSource {
    fn password_slice(&self) -> Option<&[u8]> {
        self.password.as_deref().map(SecretBytes::as_slice)
    }
}

#[cfg(test)]
fn load_checked_source(session: &VaultSession, id_num: i64) -> Result<LoadedSource, CommandError> {
    load_checked_source_cancellable(session, id_num, None)
}

fn load_checked_source_cancellable(
    session: &VaultSession,
    id_num: i64,
    cancel: Option<&AtomicBool>,
) -> Result<LoadedSource, CommandError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
        return Err(cancelled());
    }
    let row = open_row(session, id_num).map_err(|error| {
        if error.code == "fileMoved" {
            file_moved()
        } else {
            error
        }
    })?;
    if !row.ext.eq_ignore_ascii_case("pdf") {
        return Err(file_moved());
    }
    let entry = {
        let opened = lock_opened(session);
        opened.get(&id_num).cloned()
    }
    .ok_or_else(file_moved)?;
    if entry.rel_path != row.vault_rel_path
        || entry.sha256 != row.sha256
        || entry.bytes != row.bytes
    {
        return Err(file_moved());
    }
    let (bytes, stamp) =
        read_unchanged_pdf_cancellable(session, &row, cancel).map_err(|error| {
            if error.code == "fileMoved" {
                file_moved()
            } else {
                error
            }
        })?;
    if compare_stamp(&stamp, &entry.stamp) == StampChange::Changed {
        return Err(file_moved());
    }
    let password = entry.shared_secret();
    Ok(LoadedSource {
        id_num,
        row,
        stamp,
        bytes,
        password,
        pages: entry.pages,
        damaged: entry.damaged,
    })
}

fn recheck_sources(
    session: &VaultSession,
    sources: &[LoadedSource],
    cancel: &AtomicBool,
) -> Result<(), CommandError> {
    for source in sources {
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        let row = open_row(session, source.id_num).map_err(|error| {
            if error.code == "fileMoved" {
                file_moved()
            } else {
                error
            }
        })?;
        if !row.ext.eq_ignore_ascii_case("pdf")
            || row.vault_rel_path != source.row.vault_rel_path
            || row.sha256 != source.row.sha256
            || row.bytes != source.row.bytes
        {
            return Err(file_moved());
        }
        recheck_unchanged_pdf_cancellable(session, &source.row, &source.stamp, Some(cancel))
            .map_err(|error| {
                if error.code == "fileMoved" {
                    file_moved()
                } else {
                    error
                }
            })?;
    }
    Ok(())
}

struct PreparedFile {
    name: String,
    folder: String,
    join_pages: Vec<JoinPage>,
}

struct TempOutput {
    path: PathBuf,
    keep: bool,
}

impl Drop for TempOutput {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn relative_in_vault(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str()?.to_string()),
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn allocate_temp_paths(session: &VaultSession, count: usize) -> Result<Vec<PathBuf>, CommandError> {
    let stash = session.root.join(".ligpit");
    fsops::ensure_dir(&stash).map_err(|error| map_fs_error(&error))?;
    let mut chosen = Vec::with_capacity(count);
    for _ in 0..count {
        let mut found = None;
        for _ in 0..64 {
            let nonce: u64 = rand::random();
            let path = stash.join(format!(".ligpit-tmp-{}-{nonce:016x}", std::process::id()));
            if chosen.iter().any(|existing| existing == &path) {
                continue;
            }
            if fs::symlink_metadata(&path).is_err() {
                found = Some(path);
                break;
            }
        }
        chosen.push(found.ok_or_else(save_failed)?);
    }
    Ok(chosen)
}

fn validate_folder(session: &VaultSession, folder: &str) -> Result<(), CommandError> {
    if folder.contains('\\')
        || (!folder.is_empty()
            && !metadata::is_valid_rel_path(&format!("{folder}/placeholder.pdf")))
    {
        return Err(save_failed());
    }
    if !matches!(
        fsops::entry_kind_no_follow(&session.root),
        Ok(Some(EntryKind::Dir))
    ) {
        return Err(save_failed());
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SaveJournalFile {
    path: String,
    sha256: String,
    identity: Option<String>,
    temp: String,
    #[serde(default)]
    reserved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SaveJournalRecord {
    version: u32,
    host: String,
    pid: u32,
    job_id: String,
    temps: Vec<String>,
    folders: Vec<String>,
    files: Vec<SaveJournalFile>,
}

struct SaveJournal {
    path: PathBuf,
    root: PathBuf,
    record: SaveJournalRecord,
    keep: bool,
}

impl SaveJournal {
    fn create(root: &Path, job_id: &str, temps: Vec<String>) -> Result<Self, CommandError> {
        let stash = root.join(".ligpit");
        fsops::ensure_dir(&stash).map_err(|error| map_fs_error(&error))?;
        let mut journal_path = None;
        for _ in 0..32 {
            let nonce: u64 = rand::random();
            let path = stash.join(format!("save-{}-{nonce:016x}.json", std::process::id()));
            if fs::symlink_metadata(&path).is_err() {
                journal_path = Some(path);
                break;
            }
        }
        let journal = Self {
            path: journal_path.ok_or_else(save_failed)?,
            root: root.to_path_buf(),
            record: SaveJournalRecord {
                version: SAVE_JOURNAL_VERSION,
                host: fsops::current_host_name().to_string(),
                pid: std::process::id(),
                job_id: job_id.to_string(),
                temps,
                folders: Vec::new(),
                files: Vec::new(),
            },
            keep: false,
        };
        journal.write()?;
        Ok(journal)
    }

    fn write_io(&self) -> Result<(), std::io::Error> {
        let bytes = serde_json::to_vec(&self.record)
            .map_err(|_| std::io::Error::other("cannot encode save journal"))?;
        metadata::atomic_replace_file(&self.path, &bytes).map_err(|error| match error {
            metadata::MetadataError::Io { source, .. } => source,
            _ => std::io::Error::other("cannot write save journal"),
        })?;
        #[cfg(debug_assertions)]
        super::testing::note_pdf_save_journal_write();
        Ok(())
    }

    fn write(&self) -> Result<(), CommandError> {
        self.write_io().map_err(|error| map_io_error(&error))
    }

    fn remove(&self) -> bool {
        match fs::remove_file(&self.path) {
            Ok(()) => {
                sync_directory(&self.root.join(".ligpit"));
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => false,
        }
    }
}

fn sync_directory(path: &Path) {
    #[cfg(unix)]
    {
        if let Ok(dir) = fs::File::open(path) {
            let _ = dir.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn remove_created_folder(path: &Path) -> std::io::Result<()> {
    #[cfg(debug_assertions)]
    if let Some(error) = super::testing::pdf_save_remove_dir_error(path) {
        return Err(error);
    }
    fs::remove_dir(path)
}

fn unique_folders(prepared: &[PreparedFile]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut folders = Vec::new();
    for item in prepared {
        if seen.insert(item.folder.clone()) {
            folders.push(item.folder.clone());
        }
    }
    folders
}

fn plan_missing_folders(root: &Path, folders: &[String]) -> Result<Vec<String>, CommandError> {
    let mut planned: Vec<String> = Vec::new();
    let mut planned_set: HashSet<String> = HashSet::new();
    for folder in folders {
        if folder.is_empty() {
            continue;
        }
        let mut rel = String::new();
        let mut missing = false;
        for part in folder.split('/') {
            if !rel.is_empty() {
                rel.push('/');
            }
            rel.push_str(part);
            if missing || planned_set.contains(&rel) {
                missing = true;
                if planned_set.insert(rel.clone()) {
                    planned.push(rel.clone());
                }
                continue;
            }
            match fsops::entry_kind_no_follow(&root.join(&rel)) {
                Ok(Some(EntryKind::Dir)) => {}
                Ok(None) => {
                    missing = true;
                    if planned_set.insert(rel.clone()) {
                        planned.push(rel.clone());
                    }
                }
                Ok(Some(_)) | Err(_) => return Err(save_failed()),
            }
        }
    }
    planned.sort_by(|left, right| {
        let left_depth = left.split('/').count();
        let right_depth = right.split('/').count();
        left_depth.cmp(&right_depth).then_with(|| left.cmp(right))
    });
    Ok(planned)
}

struct PublishedRecord {
    path: PathBuf,
    rel_path: String,
    sha256: String,
    identity: Option<String>,
    bytes: u64,
}

enum OwnedRemoval {
    Removed,
    Missing,
    NotOurs,
    Failed,
}

fn remove_owned_file(path: &Path, sha256: &str, identity: Option<&str>) -> OwnedRemoval {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return OwnedRemoval::Missing,
        Err(_) => return OwnedRemoval::Failed,
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return OwnedRemoval::NotOurs;
    }
    if let Some(expected) = identity {
        if fsops::identity_token(path).as_deref() != Some(expected) {
            return OwnedRemoval::NotOurs;
        }
    }
    match fsops::sha256_file(path) {
        Ok(actual) if actual == sha256 => {}
        Ok(_) => return OwnedRemoval::NotOurs,
        Err(_) => return OwnedRemoval::Failed,
    }
    match fs::remove_file(path) {
        Ok(()) => {
            if let Some(parent) = path.parent() {
                sync_directory(parent);
            }
            OwnedRemoval::Removed
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => OwnedRemoval::Missing,
        Err(_) => OwnedRemoval::Failed,
    }
}

fn rollback_last_reserved_file(journal: &SaveJournal) -> bool {
    let Some(entry) = journal
        .record
        .files
        .iter()
        .rev()
        .find(|entry| entry.reserved)
    else {
        return true;
    };
    if !metadata::is_valid_rel_path(&entry.path) || !metadata::is_valid_sha256(&entry.sha256) {
        return false;
    }
    let path = match vault_regular_file(&journal.root, &entry.path) {
        VaultFile::Missing => return true,
        VaultFile::Refused => return false,
        VaultFile::File(path) => path,
    };
    if !reserved_entry_matches(&journal.root, &journal.record, entry, &path) {
        return false;
    }
    match fsops::remove_file_checked(&path) {
        Ok(()) => {
            if let Some(parent) = path.parent() {
                sync_directory(parent);
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(_) => false,
    }
}

fn rollback_placement(
    journal: &mut SaveJournal,
    published: &[PublishedRecord],
    created_folders: &[PathBuf],
) -> bool {
    let mut complete = true;
    for record in published.iter().rev() {
        match remove_owned_file(&record.path, &record.sha256, record.identity.as_deref()) {
            OwnedRemoval::Removed | OwnedRemoval::Missing => {}
            OwnedRemoval::NotOurs | OwnedRemoval::Failed => complete = false,
        }
    }
    if !rollback_last_reserved_file(journal) {
        complete = false;
    }
    for folder in created_folders.iter().rev() {
        match remove_created_folder(folder) {
            Ok(()) => {
                if let Some(parent) = folder.parent() {
                    sync_directory(parent);
                }
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    || error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
            Err(_) => complete = false,
        }
    }
    if complete && !journal.remove() {
        complete = false;
    }
    if !complete {
        journal.keep = true;
    }
    complete
}

fn saved_mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn saved_file_rows(
    root: &Path,
    published: &[PublishedRecord],
) -> Result<Vec<FileRow>, CommandError> {
    let mut rows = Vec::with_capacity(published.len());
    for record in published {
        let meta = fs::symlink_metadata(&record.path).map_err(|_| save_failed())?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(save_failed());
        }
        let rel = relative_in_vault(root, &record.path).ok_or_else(save_failed)?;
        let (shelf, year) = crate::vault::shelf_and_year_for_path(&rel);
        rows.push(FileRow {
            id: 0,
            vault_rel_path: rel,
            sha256: record.sha256.clone(),
            bytes: i64::try_from(meta.len()).map_err(|_| save_failed())?,
            mtime_ms: saved_mtime_ms(&meta),
            ext: "pdf".to_string(),
            shelf,
            year,
            date_text: None,
            store_text: None,
            item_text: None,
            due_date: None,
            reminder_note: None,
            state: Some("none".to_string()),
            snoozed_until: None,
            ocr_state: "queued".to_string(),
            ocr_engine: None,
            rotated_deg: 0,
            filed_at_us: None,
        });
    }
    Ok(rows)
}

fn index_saved_files(
    session: &VaultSession,
    published: &[PublishedRecord],
) -> Result<Vec<i64>, CommandError> {
    let rows = saved_file_rows(&session.root, published)?;
    if super::take_fail_next_pdf_save_index_insert() {
        return Err(save_failed());
    }
    let ids = session
        .db
        .insert_file_rows_with_ids(&rows)
        .map_err(|_| save_failed())?;
    for id in &ids {
        let _ = crate::search::refresh_qr_search_row(&session.root, &session.db, *id);
    }
    Ok(ids)
}

fn pause_after_publish(job_id: &str) {
    #[cfg(debug_assertions)]
    {
        if let Some(gate) = super::testing::take_pdf_save_after_publish_pause_for(job_id) {
            gate.enter_and_wait();
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = job_id;
}

fn pause_before_source_check(job_id: &str) {
    #[cfg(debug_assertions)]
    {
        if let Some(gate) = super::testing::take_pdf_save_before_source_check_pause_for(job_id) {
            gate.enter_and_wait();
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = job_id;
}

#[allow(clippy::too_many_arguments)]
fn place_files(
    session: &VaultSession,
    prepared: &[PreparedFile],
    temps: &[TempOutput],
    temp_rels: &[String],
    job_id: &str,
    cancel: &AtomicBool,
    journal: &mut SaveJournal,
    created_folders: &mut Vec<PathBuf>,
    published: &mut Vec<PublishedRecord>,
) -> Result<Vec<String>, CommandError> {
    let root = &session.root;
    if cancel.load(Ordering::SeqCst) {
        return Err(cancelled());
    }
    if !matches!(fsops::entry_kind_no_follow(root), Ok(Some(EntryKind::Dir))) {
        return Err(save_failed());
    }
    let folders = unique_folders(prepared);
    let planned = plan_missing_folders(root, &folders)?;
    journal.record.folders = Vec::new();
    journal.write()?;
    for rel in &planned {
        let path = root.join(rel);
        match fs::create_dir(&path) {
            Ok(()) => created_folders.push(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(source) => return Err(map_fs_error(&FsError::DestinationWrite { path, source })),
        }
    }
    let mut actual_folders = Vec::with_capacity(created_folders.len());
    for path in created_folders.iter() {
        actual_folders.push(relative_in_vault(root, path).ok_or_else(save_failed)?);
    }
    journal.record.folders = actual_folders;
    journal.write()?;
    for folder in &folders {
        if folder.is_empty() {
            continue;
        }
        if let Err(error) = ensure_real_folders(root, folder) {
            return Err(map_fs_error(&error));
        }
    }

    let mut names = Vec::with_capacity(prepared.len());
    for (index, item) in prepared.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        let temp = &temps[index].path;
        let temp_rel = &temp_rels[index];
        let dir = if item.folder.is_empty() {
            root.clone()
        } else {
            root.join(&item.folder)
        };
        let mut attempts = 0usize;
        let mut done = false;
        while attempts < 8 {
            attempts += 1;
            if cancel.load(Ordering::SeqCst) {
                return Err(cancelled());
            }
            let candidate = fsops::next_available_name(&dir, &item.name)
                .map_err(|error| map_fs_error(&error))?;
            let sha256 = fsops::sha256_file_cancellable(temp, Some(cancel))
                .map_err(|error| map_fs_error(&error))?;
            let planned_rel = if item.folder.is_empty() {
                candidate.clone()
            } else {
                format!("{}/{}", item.folder, candidate)
            };
            journal.record.files.push(SaveJournalFile {
                path: planned_rel,
                sha256: sha256.clone(),
                identity: None,
                temp: temp_rel.clone(),
                reserved: false,
            });
            if let Err(error) = journal.write() {
                journal.record.files.pop();
                return Err(error);
            }
            let copy_result = {
                let mut observer = |path: &Path| -> std::io::Result<()> {
                    if let Some(entry) = journal.record.files.last_mut() {
                        entry.identity = fsops::identity_token(path);
                        entry.reserved = true;
                    }
                    journal.write_io()
                };
                fsops::copy_into_dir_exact_cancellable(
                    temp,
                    &dir,
                    &candidate,
                    Some(&mut observer),
                    Some(cancel),
                )
            };
            match copy_result {
                Ok(result) => {
                    let identity = fsops::identity_token(&result.path);
                    let rel = relative_in_vault(root, &result.path).ok_or_else(save_failed)?;
                    published.push(PublishedRecord {
                        path: result.path.clone(),
                        rel_path: rel.clone(),
                        sha256: result.sha256.clone(),
                        identity: identity.clone(),
                        bytes: result.bytes,
                    });
                    if let Some(entry) = journal.record.files.last_mut() {
                        entry.path = rel;
                        entry.sha256 = result.sha256;
                        entry.identity = identity;
                        entry.reserved = false;
                    }
                    journal.write()?;
                    pause_after_publish(job_id);
                    let name = result
                        .path
                        .file_name()
                        .map(|value| value.to_string_lossy().into_owned())
                        .ok_or_else(save_failed)?;
                    names.push(name);
                    done = true;
                    break;
                }
                Err(FsError::NameTaken { .. }) => {
                    journal.record.files.pop();
                    journal.write()?;
                }
                Err(error) => {
                    if let Some(path) = error.published_path() {
                        let identity = fsops::identity_token(path);
                        published.push(PublishedRecord {
                            path: path.to_path_buf(),
                            rel_path: relative_in_vault(root, path).unwrap_or_default(),
                            sha256: sha256.clone(),
                            identity,
                            bytes: fs::symlink_metadata(path)
                                .map(|meta| meta.len())
                                .unwrap_or(0),
                        });
                    }
                    return Err(map_fs_error(&error));
                }
            }
        }
        if !done {
            return Err(save_failed());
        }
    }
    Ok(names)
}

impl AppState {
    fn report_pdf_save_progress(
        &self,
        sink: &PdfSaveProgressSink,
        job_id: &str,
        done: usize,
        total: usize,
    ) {
        sink(PdfSaveProgressPayload {
            job_id: job_id.to_string(),
            done,
            total,
        });
    }

    /// Asks a running save to stop after its current step.
    pub fn cancel_pdf_job(&self, job_id: &str) {
        let pending = self.pdf_save_jobs.cancel(job_id);
        drop(pending);
    }

    /// Removes every checked file kept aside for a font warning.
    pub(crate) fn discard_pending_pdf_saves(&self) {
        let pending = self.pdf_save_jobs.take_all_pending();
        drop(pending);
    }

    fn discard_pending_pdf_save(&self, job_id: &str) {
        let pending = self.pdf_save_jobs.take_pending(job_id);
        drop(pending);
    }

    fn place_prepared_pdf_save(
        &self,
        session: &Arc<VaultSession>,
        save: &mut PreparedPdfSave,
        job_id: &str,
        cancel: &AtomicBool,
    ) -> Result<Vec<String>, CommandError> {
        let root = &session.root;
        if save.vault_root != *root {
            return Err(CommandError::vault_changed());
        }
        let _storage = self.lock_storage();
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        self.ensure_session_current(session)?;
        save_stage_reached(job_id, SaveStage::Placing);
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        let mut created_folders = Vec::new();
        let mut published = Vec::new();
        match place_files(
            session,
            &save.prepared,
            &save.temps,
            &save.temp_rels,
            job_id,
            cancel,
            &mut save.journal,
            &mut created_folders,
            &mut published,
        ) {
            Ok(names) => {
                pause_before_source_check(job_id);
                if cancel.load(Ordering::SeqCst) {
                    save.rollback(&published, &created_folders);
                    return Err(cancelled());
                }
                save_stage_reached(job_id, SaveStage::Rechecking);
                if cancel.load(Ordering::SeqCst) {
                    save.rollback(&published, &created_folders);
                    return Err(cancelled());
                }
                if let Err(error) = recheck_sources(session, &save.sources, cancel) {
                    save.rollback(&published, &created_folders);
                    return Err(error);
                }
                if cancel.load(Ordering::SeqCst) {
                    save.rollback(&published, &created_folders);
                    return Err(cancelled());
                }
                save_stage_reached(job_id, SaveStage::Finishing);
                if cancel.load(Ordering::SeqCst) {
                    save.rollback(&published, &created_folders);
                    return Err(cancelled());
                }
                let ids = match index_saved_files(session, &published) {
                    Ok(ids) => ids,
                    Err(error) => {
                        save.rollback(&published, &created_folders);
                        return Err(error);
                    }
                };
                if cancel.load(Ordering::SeqCst) {
                    for id in ids {
                        let _ = session.db.remove_file_row(id);
                    }
                    save.rollback(&published, &created_folders);
                    return Err(cancelled());
                }
                if !save.journal.remove() {
                    for id in ids {
                        let _ = session.db.remove_file_row(id);
                    }
                    save.rollback(&published, &created_folders);
                    return Err(save_failed());
                }
                let undo_files = published
                    .iter()
                    .zip(names.iter())
                    .zip(ids.iter())
                    .map(|((published, name), id)| PdfSaveUndoFile {
                        id: *id,
                        rel_path: published.rel_path.clone(),
                        name: name.clone(),
                        sha256: published.sha256.clone(),
                        identity: published.identity.clone(),
                        bytes: published.bytes,
                    })
                    .collect();
                self.store_pdf_save_undo(
                    job_id.to_string(),
                    PdfSaveUndoRecord {
                        vault_root: root.clone(),
                        files: undo_files,
                        created_folders: save.journal.record.folders.clone(),
                    },
                );
                // The saved files are already committed, so a source record
                // that cannot be written never undoes the save. Without it
                // the new file simply counts on its own as it does today.
                for (saved, prepared) in published.iter().zip(save.prepared.iter()) {
                    let direct: Vec<String> = prepared
                        .join_pages
                        .iter()
                        .map(|page| save.sources[page.source].row.sha256.clone())
                        .collect();
                    let _ = crate::money_sources::write(root, &saved.sha256, &direct);
                }
                session
                    .queue
                    .enqueue(published.iter().map(|record| record.path.clone()).collect());
                Ok(names)
            }
            Err(error) => {
                save.rollback(&published, &created_folders);
                Err(error)
            }
        }
    }

    /// Saves new PDF files from chosen pages and answers the names written.
    pub fn save_pdfs(
        &self,
        files: &[NewPdfFile],
        job_id: &str,
    ) -> Result<Vec<String>, CommandError> {
        let (cancel, job_guard, old_pending) = self.pdf_save_jobs.begin(job_id)?;
        drop(old_pending);
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        if files.is_empty() {
            return Err(save_failed());
        }
        let session = self.session()?;
        let root = session.root.clone();
        let mut prepared: Vec<PreparedFile> = Vec::with_capacity(files.len());
        let mut sources: Vec<LoadedSource> = Vec::new();
        let mut source_index: HashMap<String, usize> = HashMap::new();
        for request in files {
            let name = normalize_requested_filename(&request.name, "pdf");
            if name.is_empty()
                || !metadata::is_valid_rel_path(&name)
                || !name.to_ascii_lowercase().ends_with(".pdf")
            {
                return Err(save_failed());
            }
            let folder = request.folder.clone();
            validate_folder(&session, &folder)?;
            if request.pages.is_empty() {
                return Err(save_failed());
            }
            let mut join_pages: Vec<JoinPage> = Vec::with_capacity(request.pages.len());
            for page in &request.pages {
                let turn = PageTurn::from_degrees(page.turn).ok_or_else(save_failed)?;
                let id_num = page.paper.parse::<i64>().map_err(|_| file_moved())?;
                let index = if let Some(&existing) = source_index.get(&page.paper) {
                    existing
                } else {
                    let loaded =
                        load_checked_source_cancellable(&session, id_num, Some(cancel.as_ref()))?;
                    let at = sources.len();
                    sources.push(loaded);
                    source_index.insert(page.paper.clone(), at);
                    at
                };
                let source = &sources[index];
                if page.index >= source.pages {
                    return Err(page_out_of_range());
                }
                if source.damaged.get(page.index).copied().unwrap_or(true) {
                    return Err(page_damaged());
                }
                join_pages.push(JoinPage::turned(index, page.index, turn));
            }
            prepared.push(PreparedFile {
                name,
                folder,
                join_pages,
            });
        }

        self.ensure_session_current(&session)?;
        let temp_paths = allocate_temp_paths(&session, prepared.len())?;
        let temps: Vec<TempOutput> = temp_paths
            .into_iter()
            .map(|path| TempOutput { path, keep: false })
            .collect();
        let mut temp_rels = Vec::with_capacity(temps.len());
        for temp in &temps {
            temp_rels.push(relative_in_vault(&root, &temp.path).ok_or_else(save_failed)?);
        }
        let journal = SaveJournal::create(&root, job_id, temp_rels.clone())?;
        let mut save = PreparedPdfSave {
            vault_root: root.clone(),
            prepared,
            temps,
            temp_rels,
            journal,
            sources,
        };
        let pdf_sources: Vec<PdfSource<'_>> = save
            .sources
            .iter()
            .map(|source| PdfSource {
                bytes: &source.bytes,
                password: source
                    .password_slice()
                    .and_then(|bytes| std::str::from_utf8(bytes).ok()),
            })
            .collect();
        let total_pages: usize = save.prepared.iter().map(|item| item.join_pages.len()).sum();
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        let sink = Arc::clone(&self.pdf_save_sink);
        self.report_pdf_save_progress(&sink, job_id, 0, total_pages);
        let mut completed_pages = 0usize;
        let mut kept_shared_font = false;
        for (index, item) in save.prepared.iter().enumerate() {
            let temp = &save.temps[index];
            let base = completed_pages;
            let result = clean_pdf_join_to_file_cancellable(
                &pdf_sources,
                &item.join_pages,
                &temp.path,
                &mut |local_done, _| {
                    if local_done > 0 {
                        completed_pages = base + local_done;
                        self.report_pdf_save_progress(&sink, job_id, completed_pages, total_pages);
                    }
                    if cancel.load(Ordering::SeqCst) {
                        JobControl::Stop
                    } else {
                        JobControl::Continue
                    }
                },
                Some(cancel.as_ref()),
                &mut |checkpoint| {
                    let stage = match checkpoint {
                        CleanCheckpoint::Checking => SaveStage::Checking,
                        CleanCheckpoint::Writing => SaveStage::Writing,
                    };
                    save_stage_reached(job_id, stage);
                },
            );
            match result {
                Ok(output) => {
                    if output.kept_shared_font {
                        kept_shared_font = true;
                    }
                }
                Err(error) => return Err(map_clean_refusal(error)),
            }
        }
        drop(pdf_sources);
        for source in &mut save.sources {
            source.bytes = Vec::new();
        }
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        if kept_shared_font {
            self.ensure_session_current(&session)?;
            let old = self.pdf_save_jobs.stash(job_id, save);
            drop(old);
            drop(job_guard);
            if cancel.load(Ordering::SeqCst) {
                self.discard_pending_pdf_save(job_id);
                return Err(cancelled());
            }
            return Err(needs_font_warning());
        }
        let result = self.place_prepared_pdf_save(&session, &mut save, job_id, cancel.as_ref());
        drop(job_guard);
        result
    }

    /// Places the checked files kept aside for a font warning, exactly as
    /// they were checked. Answers the names written.
    pub fn place_pdf_save(&self, job_id: &str) -> Result<Vec<String>, CommandError> {
        let (mut save, cancel, _job_guard) = self.pdf_save_jobs.begin_place(job_id)?;
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        let session = self.session()?;
        if save.vault_root.as_path() != session.root.as_path() {
            return Err(CommandError::vault_changed());
        }
        self.ensure_session_current(&session)?;
        self.place_prepared_pdf_save(&session, &mut save, job_id, cancel.as_ref())
    }

    /// Takes every file of one save to the Trash and removes it from the
    /// index. Answers the names written, in order. Nothing is moved when a
    /// file has moved or changed since it was saved.
    pub fn undo_pdf_save(&self, job_id: &str) -> Result<Vec<String>, CommandError> {
        let session = self.session()?;
        let record = self
            .pdf_save_undo_record(job_id)
            .ok_or_else(CommandError::undo_unavailable)?;
        if record.vault_root != session.root || record.files.is_empty() {
            return Err(CommandError::undo_unavailable());
        }
        let mut file_ids: Vec<i64> = record.files.iter().map(|file| file.id).collect();
        file_ids.sort_unstable();
        file_ids.dedup();
        let _file_gates: Vec<_> = file_ids
            .into_iter()
            .map(|id| self.acquire_file_gate(id))
            .collect();
        let mut shas: Vec<&str> = record
            .files
            .iter()
            .map(|file| file.sha256.as_str())
            .collect();
        shas.sort_unstable();
        shas.dedup();
        let _content_gates: Vec<_> = shas
            .into_iter()
            .map(|sha| self.acquire_content_gate(sha))
            .collect();
        self.ensure_session_current(&session)?;

        let _storage = self.lock_storage();
        self.ensure_session_current(&session)?;

        let mut targets = Vec::with_capacity(record.files.len());
        for file in &record.files {
            let path = match vault_regular_file(&session.root, &file.rel_path) {
                VaultFile::File(path) => path,
                VaultFile::Missing | VaultFile::Refused => {
                    return Err(CommandError::undo_unavailable());
                }
            };
            if file
                .identity
                .as_deref()
                .is_some_and(|expected| fsops::identity_token(&path).as_deref() != Some(expected))
            {
                return Err(CommandError::undo_unavailable());
            }
            match fsops::sha256_file(&path) {
                Ok(actual) if actual == file.sha256 => {}
                Ok(_) => return Err(CommandError::undo_unavailable()),
                Err(error) if error.is_sharing_violation() => {
                    return Err(super::remove::in_use_error());
                }
                Err(_) => return Err(CommandError::undo_unavailable()),
            }
            if !self.trash.can_trash(&path) {
                return Err(super::remove::no_trash_error());
            }
            targets.push(path);
        }

        let mut remaining_files = record.files.clone();
        let mut undone_names = Vec::with_capacity(remaining_files.len());
        let mut trashed_any = false;
        let mut index_update_decided = false;
        let mut allow_index_update = false;
        let mut failure = None;

        for (index, file) in record.files.iter().enumerate() {
            let path = &targets[index];
            let was_reading = session.queue.is_active_for(path);
            if was_reading {
                session.queue.cancel_path(path);
            }
            match self.trash.trash(path) {
                Ok(_) => {}
                Err(TrashError::Failed)
                    if cfg!(windows) && super::remove::trash_failed_file_is_gone(path) => {}
                Err(error) => {
                    if was_reading {
                        session.queue.enqueue(vec![path.clone()]);
                    }
                    let refusal = match error {
                        TrashError::InUse => super::remove::in_use_error(),
                        TrashError::Unavailable => super::remove::no_trash_error(),
                        TrashError::Failed => super::remove::remove_unchanged_error(),
                    };
                    failure = Some(if trashed_any {
                        undo_partial_error()
                    } else {
                        refusal
                    });
                    break;
                }
            }

            trashed_any = true;
            undone_names.push(file.name.clone());
            remaining_files.remove(0);
            if remaining_files.is_empty() {
                self.forget_pdf_save_undo(job_id);
            } else {
                self.store_pdf_save_undo(
                    job_id.to_string(),
                    PdfSaveUndoRecord {
                        vault_root: record.vault_root.clone(),
                        files: remaining_files.clone(),
                        created_folders: record.created_folders.clone(),
                    },
                );
            }

            if !index_update_decided {
                allow_index_update = !super::take_fail_next_index_update();
                index_update_decided = true;
            }
            if allow_index_update {
                let matches_row =
                    session
                        .db
                        .file_by_id(file.id)
                        .ok()
                        .flatten()
                        .is_some_and(|row| {
                            row.sha256 == file.sha256
                                && metadata::same_rel_path(&row.vault_rel_path, &file.rel_path)
                        });
                if matches_row {
                    let _ = session.db.remove_file_row(file.id);
                }
            }
            self.clear_filing_undo(file.id);
            self.clear_older_undo_for_action(file.id);

            if !super::remove::another_copy_may_need_records(
                &session,
                &file.rel_path,
                file.bytes,
                &file.sha256,
            ) {
                let _ = metadata::remove_ocr_record(&session.root, &file.sha256);
                let _ = crate::money_sources::remove(&session.root, &file.sha256);
            }
        }

        if trashed_any {
            let mut folders: Vec<&String> = record.created_folders.iter().collect();
            folders.sort_by(|left, right| {
                let left_depth = left.split('/').count();
                let right_depth = right.split('/').count();
                right_depth.cmp(&left_depth).then_with(|| right.cmp(left))
            });
            for rel in folders {
                if let Some(dir) = vault_real_dir(&session.root, rel) {
                    if fs::remove_dir(&dir).is_ok() {
                        if let Some(parent) = dir.parent() {
                            sync_directory(parent);
                        }
                    }
                }
            }
        }

        if let Some(error) = failure {
            return Err(error);
        }
        Ok(undone_names)
    }
}

#[tauri::command]
pub async fn save_pdfs(
    state: State<'_, Arc<AppState>>,
    files: Vec<NewPdfFile>,
    job_id: String,
) -> Result<Vec<String>, CommandError> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.save_pdfs(&files, &job_id))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn place_pdf_save(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> Result<Vec<String>, CommandError> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.place_pdf_save(&job_id))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn cancel_pdf_job(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> Result<(), CommandError> {
    state.cancel_pdf_job(&job_id);
    Ok(())
}

#[tauri::command]
pub async fn undo_pdf_save(
    state: State<'_, Arc<AppState>>,
    job_id: String,
) -> Result<Vec<String>, CommandError> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.undo_pdf_save(&job_id))
        .await
        .map_err(|_| CommandError::internal())?
}

enum VaultFile {
    Missing,
    Refused,
    File(PathBuf),
}

fn vault_regular_file(root: &Path, rel: &str) -> VaultFile {
    if rel.is_empty() || rel.contains('\\') || !metadata::is_valid_rel_path(rel) {
        return VaultFile::Refused;
    }
    let parts: Vec<&str> = rel.split('/').collect();
    let mut current = root.to_path_buf();
    for (index, part) in parts.iter().enumerate() {
        current.push(part);
        let last = index + 1 == parts.len();
        match fsops::entry_kind_no_follow(&current) {
            Ok(Some(EntryKind::Dir)) if !last => {}
            Ok(Some(EntryKind::File)) if last => {
                let Ok(meta) = fs::symlink_metadata(&current) else {
                    return VaultFile::Refused;
                };
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return VaultFile::Refused;
                }
                return VaultFile::File(current);
            }
            Ok(None) => return VaultFile::Missing,
            _ => return VaultFile::Refused,
        }
    }
    VaultFile::Refused
}

fn vault_real_dir(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() {
        return matches!(fsops::entry_kind_no_follow(root), Ok(Some(EntryKind::Dir)))
            .then(|| root.to_path_buf());
    }
    if rel.contains('\\') || !metadata::is_valid_rel_path(rel) {
        return None;
    }
    let mut current = root.to_path_buf();
    for part in rel.split('/') {
        current.push(part);
        if !matches!(
            fsops::entry_kind_no_follow(&current),
            Ok(Some(EntryKind::Dir))
        ) {
            return None;
        }
    }
    Some(current)
}

fn is_lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn safe_temp_path(root: &Path, rel: &str, pid: u32) -> Option<PathBuf> {
    let name = rel.strip_prefix(".ligpit/")?;
    let nonce = name.strip_prefix(&format!(".ligpit-tmp-{pid}-"))?;
    if nonce.len() != 16 || !is_lower_hex(nonce) {
        return None;
    }
    Some(root.join(".ligpit").join(name))
}

fn journal_matches_pid(name: &str, pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let Some(rest) = name
        .strip_prefix("save-")
        .and_then(|value| value.strip_suffix(".json"))
    else {
        return false;
    };
    let Some((pid_text, nonce)) = rest.split_once('-') else {
        return false;
    };
    pid_text == pid.to_string() && nonce.len() == 16 && is_lower_hex(nonce)
}

fn is_owned_partial_name(name: &str, pid: u32) -> bool {
    const MARKER: &str = ".ligpit-partial-";
    let Some(rest) = name.strip_prefix('.') else {
        return false;
    };
    let Some((short, suffix)) = rest.rsplit_once(MARKER) else {
        return false;
    };
    if short.is_empty() || short.chars().count() > 48 {
        return false;
    }
    let Some(hex) = suffix.strip_prefix(&format!("{pid}-")) else {
        return false;
    };
    matches!(hex.len(), 2 | 4 | 6 | 8 | 12 | 16) && is_lower_hex(hex)
}

fn read_journal_capped(path: &Path, meta: &fs::Metadata) -> Option<Vec<u8>> {
    if meta.len() > MAX_SAVE_JOURNAL_BYTES {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_SAVE_JOURNAL_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_SAVE_JOURNAL_BYTES {
        return None;
    }
    Some(bytes)
}

fn destination_is_prefix(destination: &Path, source: &Path) -> bool {
    let (Ok(mut destination_file), Ok(mut source_file)) =
        (fs::File::open(destination), fs::File::open(source))
    else {
        return false;
    };
    let (Ok(destination_meta), Ok(source_meta)) =
        (destination_file.metadata(), source_file.metadata())
    else {
        return false;
    };
    if !destination_meta.is_file() || destination_meta.len() > source_meta.len() {
        return false;
    }
    let mut remaining = destination_meta.len();
    let mut destination_buffer = [0u8; 64 * 1024];
    let mut source_buffer = [0u8; 64 * 1024];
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

/// Whether a reserved journal entry still names the unfinished file this save
/// created there and still has its listed temp that proves it was only partly
/// placed.
fn reserved_entry_matches(
    root: &Path,
    record: &SaveJournalRecord,
    entry: &SaveJournalFile,
    path: &Path,
) -> bool {
    if !entry.reserved
        || !metadata::is_valid_rel_path(&entry.path)
        || !metadata::is_valid_sha256(&entry.sha256)
    {
        return false;
    }
    let Some(identity) = entry.identity.as_deref() else {
        return false;
    };
    if fsops::identity_token(path).as_deref() != Some(identity) {
        return false;
    }
    let listed_temp = record.temps.iter().any(|listed| listed == &entry.temp);
    let temp_path = if listed_temp {
        safe_temp_path(root, &entry.temp, record.pid)
    } else {
        None
    };
    let temp_exists = temp_path.as_ref().is_some_and(|temp| {
        fs::symlink_metadata(temp)
            .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_file())
    });
    temp_exists
        && temp_path
            .as_deref()
            .is_some_and(|temp| destination_is_prefix(path, temp))
}

fn recover_save_journal(root: &Path, record: &SaveJournalRecord) -> bool {
    let mut ok = true;
    let mut entry_folders: Vec<String> = Vec::new();
    for entry in &record.files {
        if !metadata::is_valid_rel_path(&entry.path) || !metadata::is_valid_sha256(&entry.sha256) {
            continue;
        }
        match entry.path.rsplit_once('/') {
            Some((folder, _)) => entry_folders.push(folder.to_string()),
            None => entry_folders.push(String::new()),
        }
        let path = match vault_regular_file(root, &entry.path) {
            VaultFile::Missing | VaultFile::Refused => continue,
            VaultFile::File(path) => path,
        };
        let matches = match entry.identity.as_deref() {
            Some(_) if entry.reserved => reserved_entry_matches(root, record, entry, &path),
            Some(identity) => {
                fsops::identity_token(&path).as_deref() == Some(identity)
                    && fsops::sha256_file(&path).is_ok_and(|sha| sha == entry.sha256)
            }
            None => fsops::sha256_file(&path).is_ok_and(|sha| sha == entry.sha256),
        };
        if matches {
            match fs::remove_file(&path) {
                Ok(()) => {
                    if let Some(parent) = path.parent() {
                        sync_directory(parent);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => ok = false,
            }
        }
    }

    let mut seen_folders = HashSet::new();
    for folder in entry_folders {
        if !seen_folders.insert(folder.clone()) {
            continue;
        }
        let Some(dir) = vault_real_dir(root, &folder) else {
            continue;
        };
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for item in entries.flatten() {
            let name = item.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !is_owned_partial_name(name, record.pid) {
                continue;
            }
            let path = item.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => sync_directory(&dir),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => ok = false,
            }
        }
    }

    for rel in &record.temps {
        let Some(path) = safe_temp_path(root, rel, record.pid) else {
            continue;
        };
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_file() {
                    continue;
                }
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => ok = false,
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => ok = false,
        }
    }
    sync_directory(&root.join(".ligpit"));

    let mut folders: Vec<&String> = record.folders.iter().collect();
    folders.sort_by(|left, right| {
        let left_depth = left.split('/').count();
        let right_depth = right.split('/').count();
        right_depth.cmp(&left_depth).then_with(|| right.cmp(left))
    });
    for rel in folders {
        if rel.contains('\\') || !metadata::is_valid_rel_path(rel) {
            continue;
        }
        let Some(path) = vault_real_dir(root, rel) else {
            continue;
        };
        match remove_created_folder(&path) {
            Ok(()) => {
                if let Some(parent) = path.parent() {
                    sync_directory(parent);
                }
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    || error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
            Err(_) => ok = false,
        }
    }
    ok
}

/// Removes files and folders left by a save whose process died, using only
/// what its journal says it wrote. Runs when a Vault opens, under the storage
/// lock, before the index is reconciled.
pub(crate) fn recover_pdf_save_journals(root: &Path) {
    if !matches!(fsops::entry_kind_no_follow(root), Ok(Some(EntryKind::Dir))) {
        return;
    }
    let dir = root.join(".ligpit");
    if !matches!(fsops::entry_kind_no_follow(&dir), Ok(Some(EntryKind::Dir))) {
        return;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !(name.starts_with("save-") && name.ends_with(".json")) {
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
        let Ok(record) = serde_json::from_slice::<SaveJournalRecord>(&bytes) else {
            continue;
        };
        if record.pid == 0 || !journal_matches_pid(name, record.pid) {
            continue;
        }
        if record.files.len() > 4096 || record.temps.len() > 4096 || record.folders.len() > 4096 {
            continue;
        }
        if record.version != SAVE_JOURNAL_VERSION {
            continue;
        }
        if record.host != fsops::current_host_name() || fsops::process_is_alive(record.pid) {
            continue;
        }
        if recover_save_journal(root, &record) {
            let _ = fs::remove_file(&journal_path);
            sync_directory(&dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    const SAVE_FAILED: &str = "It could not be saved. No new file was made.";
    const REMOVED_CONTENT: &str =
        "Part of a page you left out may still be inside the new file, so Ligpit did not hand it over.";
    const CANNOT_REMOVE_SAFELY: &str =
        "Ligpit cannot remove pages from this PDF safely. Nothing was saved. Your PDF has not changed.";
    const DISK_FULL: &str =
        "The disk is full, so nothing was saved. Free some space, then save again.";

    fn assert_error(error: CommandError, code: &str, message: &str, context: &str) {
        assert_eq!(error.code, code, "{context}");
        assert_eq!(error.message, message, "{context}");
    }

    #[test]
    fn every_engine_refusal_maps_to_a_code_and_sentence() {
        let cases = [
            (
                CleanRefusalCode::Cancelled,
                "cancelled",
                "Cancelled. No new file was saved.",
            ),
            (
                CleanRefusalCode::PageOutOfRange,
                "pageOutOfRange",
                "This page isn't in the file.",
            ),
            (
                CleanRefusalCode::SharedHiddenContent,
                "removedContentRemains",
                REMOVED_CONTENT,
            ),
            (
                CleanRefusalCode::RemovedStreamContent,
                "removedContentRemains",
                REMOVED_CONTENT,
            ),
            (
                CleanRefusalCode::RemovedTextString,
                "removedContentRemains",
                REMOVED_CONTENT,
            ),
            (CleanRefusalCode::Io, "saveFailed", SAVE_FAILED),
            (CleanRefusalCode::EmptySelection, "saveFailed", SAVE_FAILED),
            (
                CleanRefusalCode::UnreadableSource,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::EncryptedSource,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::DamagedSource,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::ContentUnreadable,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::ContentParse,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::MissingResource,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::UnsupportedOperator,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::UnsupportedStructure,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::SharedEmbeddedFont,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::TooDeepOrCyclic,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::UnexpectedObject,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::UnexpectedStructure,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::UnexpectedEntry,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::UnusedResource,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::OutputUnreadable,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
            (
                CleanRefusalCode::Verification,
                "cannotRemoveSafely",
                CANNOT_REMOVE_SAFELY,
            ),
        ];
        assert_eq!(cases.len(), 23);
        for (code, expected_code, expected_message) in cases {
            assert_error(
                map_clean_refusal(CleanRefusal::new(code, "detail")),
                expected_code,
                expected_message,
                code.as_str(),
            );
        }
    }

    struct QuietEngine;

    impl crate::ocr::OcrEngine for QuietEngine {
        fn ocr_image(
            &self,
            _image: &image::DynamicImage,
        ) -> crate::ocr::Result<crate::ocr::OcrOutput> {
            Ok(crate::ocr::OcrOutput {
                text: String::new(),
                lines: Vec::new(),
                engine: "mock".to_string(),
                duration_ms: 0,
            })
        }
    }

    #[test]
    fn loaded_source_shares_the_open_papers_secret_bytes() {
        let temp = tempfile::tempdir().expect("temp folder");
        let state = AppState::new(temp.path().join("app-data"), Arc::new(QuietEngine));
        let vault = temp.path().join("Vault");
        state.vault_choose(&vault).expect("choose vault");
        fs::create_dir_all(vault.join("Inbox")).expect("inbox folder");
        fs::write(
            vault.join("Inbox/locked.pdf"),
            include_bytes!("../../tests/fixtures/locked.pdf"),
        )
        .expect("locked PDF");
        state.rebuild_index().expect("rebuild index");
        assert!(state.wait_until_ocr_idle(std::time::Duration::from_secs(30)));
        let session = state.session().expect("session");
        let row = session
            .db
            .files()
            .expect("files")
            .into_iter()
            .find(|row| row.vault_rel_path == "Inbox/locked.pdf")
            .expect("locked row");
        state
            .open_pdf(&row.id.to_string(), Some("ligpit-open"))
            .expect("open locked PDF");
        let entry = {
            let opened = lock_opened(&session);
            opened.get(&row.id).cloned().expect("opened paper stays")
        };
        let loaded = load_checked_source(&session, row.id).expect("load source");
        let loaded_password = loaded.password_slice().expect("password kept");
        let opened_secret = entry.shared_secret().expect("opened password");
        assert_eq!(
            loaded_password.as_ptr(),
            opened_secret.as_slice().as_ptr(),
            "the save should share the opened paper's wiped secret, not hold a plain copy"
        );
    }

    #[test]
    fn clean_file_write_stops_at_writing_checkpoint_before_opening_destination() {
        let temp = tempfile::tempdir().expect("temp folder");
        let destination = temp.path().join("missing/out.pdf");
        let bytes = include_bytes!("../../tests/fixtures/pdf_clean/synthetic_plain_text.pdf");
        let sources = [PdfSource::new(bytes)];
        let pages = [JoinPage::new(0, 0)];
        let cancel = AtomicBool::new(false);
        let result = crate::pdf::clean::clean_pdf_join_to_file_cancellable(
            &sources,
            &pages,
            &destination,
            &mut |_, _| JobControl::Continue,
            Some(&cancel),
            &mut |stage| {
                if stage == crate::pdf::clean::CleanCheckpoint::Writing {
                    cancel.store(true, Ordering::SeqCst);
                }
            },
        );
        let error = result.expect_err("write should stop before opening the destination");
        assert_eq!(error.code, CleanRefusalCode::Cancelled);
        assert!(!destination.exists());
        assert!(!destination.parent().expect("parent").exists());
    }

    #[test]
    fn storage_full_errors_become_disk_full_and_others_stay_generic() {
        let full = [
            io::Error::new(io::ErrorKind::StorageFull, "full"),
            io::Error::from_raw_os_error(28),
            io::Error::from_raw_os_error(112),
        ];
        for error in full {
            assert_error(
                map_io_error(&error),
                "diskFull",
                DISK_FULL,
                &format!("{error:?}"),
            );
        }
        let other = io::Error::other("other");
        assert_error(map_io_error(&other), "saveFailed", SAVE_FAILED, "other io");

        let fs_full = FsError::Publish {
            path: PathBuf::from("out.pdf"),
            source: io::Error::from_raw_os_error(28),
        };
        assert_error(
            map_fs_error(&fs_full),
            "diskFull",
            DISK_FULL,
            "fs publish full",
        );
        let fs_verify = FsError::Verify {
            path: PathBuf::from("out.pdf"),
            reason: "bad".to_string(),
        };
        assert_error(
            map_fs_error(&fs_verify),
            "saveFailed",
            SAVE_FAILED,
            "fs verify",
        );

        let metadata_full = metadata::MetadataError::Io {
            path: PathBuf::from("journal.json"),
            source: io::Error::from_raw_os_error(112),
        };
        assert_error(
            map_metadata_error(metadata_full),
            "diskFull",
            DISK_FULL,
            "metadata full",
        );
        assert_error(
            map_metadata_error(metadata::MetadataError::InvalidHash),
            "saveFailed",
            SAVE_FAILED,
            "metadata other",
        );
    }

    #[test]
    fn recovery_requires_reserved_identity_and_a_listed_temp_for_a_partial_file() {
        let temp = tempfile::tempdir().expect("temp folder");
        let root = temp.path().join("Vault");
        fs::create_dir_all(root.join(".ligpit")).expect("stash folder");
        fs::create_dir_all(root.join("Saved")).expect("saved folder");
        let pid = std::process::id();
        let full = b"INVENTED-RESERVED-FULL-BYTES-0123456789".to_vec();
        let partial = full[..12].to_vec();

        let make_temp = |name: &str| {
            let rel = format!(".ligpit/.ligpit-tmp-{pid}-{name}");
            fs::write(root.join(&rel), &full).expect("temp write");
            let sha = fsops::sha256_file(&root.join(&rel)).expect("temp sha");
            (rel, sha)
        };

        let (listed_temp, listed_sha) = make_temp("0123456789abcdef");
        let (unlisted_temp, unlisted_sha) = make_temp("1123456789abcdef");
        let (none_temp, none_sha) = make_temp("2123456789abcdef");
        let (published_temp, published_sha) = make_temp("3123456789abcdef");

        let partial_dest = root.join("Saved/with-identity.pdf");
        fs::write(&partial_dest, &partial).expect("partial destination");
        let partial_identity = fsops::identity_token(&partial_dest).expect("partial identity");
        let unlisted_dest = root.join("Saved/unlisted.pdf");
        fs::write(&unlisted_dest, &partial).expect("unlisted destination");
        let unlisted_identity = fsops::identity_token(&unlisted_dest).expect("unlisted identity");
        let none_dest = root.join("Saved/no-identity.pdf");
        fs::write(&none_dest, &partial).expect("no-identity destination");
        let published_dest = root.join("Saved/published-prefix.pdf");
        fs::write(&published_dest, &partial).expect("published destination");
        let published_identity =
            fsops::identity_token(&published_dest).expect("published identity");

        let record: SaveJournalRecord = serde_json::from_value(serde_json::json!({
            "version": SAVE_JOURNAL_VERSION,
            "host": fsops::current_host_name(),
            "pid": pid,
            "job_id": "reserved-unit",
            "temps": [
                listed_temp.clone(),
                none_temp.clone(),
                published_temp.clone(),
            ],
            "folders": [],
            "files": [
                {
                    "path": "Saved/with-identity.pdf",
                    "sha256": listed_sha,
                    "identity": partial_identity,
                    "temp": listed_temp,
                    "reserved": true,
                },
                {
                    "path": "Saved/unlisted.pdf",
                    "sha256": unlisted_sha,
                    "identity": unlisted_identity,
                    "temp": unlisted_temp,
                    "reserved": true,
                },
                {
                    "path": "Saved/no-identity.pdf",
                    "sha256": none_sha,
                    "identity": null,
                    "temp": none_temp,
                    "reserved": true,
                },
                {
                    "path": "Saved/published-prefix.pdf",
                    "sha256": published_sha,
                    "identity": published_identity,
                    "temp": published_temp,
                    "reserved": false,
                },
            ],
        }))
        .expect("journal record");

        assert!(recover_save_journal(&root, &record), "recovery finishes");
        assert!(
            !partial_dest.exists(),
            "a reserved partial with matching identity and listed temp is removed"
        );
        assert!(
            unlisted_dest.is_file(),
            "a reserved partial is kept when its temp is not listed"
        );
        assert_eq!(fs::read(&unlisted_dest).expect("unlisted kept"), partial);
        assert!(
            none_dest.is_file(),
            "a reserved entry without identity does not match by prefix"
        );
        assert_eq!(fs::read(&none_dest).expect("none kept"), partial);
        assert!(
            published_dest.is_file(),
            "a published entry needs the full hash even with matching identity"
        );
        assert_eq!(fs::read(&published_dest).expect("published kept"), partial);
        assert!(!root.join(&listed_temp).exists());
        assert!(!root.join(&none_temp).exists());
        assert!(!root.join(&published_temp).exists());
        assert!(
            root.join(&unlisted_temp).is_file(),
            "a temp not listed in the journal is not removed"
        );
    }
}
