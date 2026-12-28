//! Reading PDFs for the PDF pages screen.
//!
//! Papers are looked up by index id only. The file on disk must still be an
//! ordinary file inside the Vault and unchanged since it was opened: same
//! path, size, modified time and content hash. Passwords stay in memory and
//! are wiped when papers are closed, the Vault changes or the app exits.

use super::{AppState, CommandError, PageImage, VaultSession};
use crate::db::FileRow;
use crate::metadata;
use crate::paths;
use crate::pdf::{self, PdfError, PdfOpen};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, MutexGuard};
use tauri::State;

/// Most PDFs that may stay open for the pages screen at once.
pub const MAX_OPEN_PDFS: usize = 16;

/// Most bytes, in total, of PDFs that may stay open at once.
pub const MAX_OPEN_BYTES: u64 = 256 * 1024 * 1024;

/// One PDF paper shown in the pages list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPaper {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub pages: Option<usize>,
    pub locked: bool,
}

/// Page count and lock state for one PDF row, read after the row is shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPaperState {
    pub id: String,
    pub pages: Option<usize>,
    pub locked: bool,
}

/// One page of an opened PDF. Pages PDFium could not load are marked one by
/// one instead of refusing the whole paper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPage {
    pub paper: String,
    pub index: usize,
    pub damaged: bool,
}

/// Parts of a PDF that saving a new copy would lose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PdfLoss {
    Signature,
    FilledFields,
    FormFields,
    Attachments,
    Notes,
    Bookmarks,
    JumpLinks,
    Tags,
    Password,
}

/// Answer from opening a PDF: its pages and what would be lost on save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenPdf {
    pub pages: Vec<PdfPage>,
    pub losses: Vec<PdfLoss>,
}

pub(crate) struct SecretBytes(Vec<u8>);

impl SecretBytes {
    fn from_str(password: Option<&str>) -> Result<Self, CommandError> {
        let bytes = password
            .map(|text| text.as_bytes().to_vec())
            .unwrap_or_default();
        Self::from_bytes(bytes)
    }

    fn from_owned(password: Option<String>) -> Result<Self, CommandError> {
        let bytes = password.map(String::into_bytes).unwrap_or_default();
        Self::from_bytes(bytes)
    }

    fn from_bytes(bytes: Vec<u8>) -> Result<Self, CommandError> {
        let secret = Self(bytes);
        if secret.0.len() > crate::pdf::MAX_PASSWORD_BYTES || secret.0.contains(&0) {
            return Err(wrong_password());
        }
        Ok(secret)
    }

    pub(crate) fn as_slice(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for SecretBytes {
    fn drop(&mut self) {
        crate::pdf::wipe_secret(&mut self.0);
    }
}

pub use super::pdf_save::{NewPdfFile, NewPdfPage};

/// What the file on disk looked like when it was opened. Checking these
/// fields is cheap; the content hash is only checked on open or when this
/// stamp changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileStamp {
    identity: Option<String>,
    size: u64,
    #[cfg(unix)]
    modified_time: (i64, i64),
    #[cfg(unix)]
    changed_time: (i64, i64),
    #[cfg(windows)]
    created_time: u64,
    #[cfg(windows)]
    written_time: u64,
    #[cfg(windows)]
    changed_time: Option<u64>,
    #[cfg(windows)]
    attributes: u32,
    #[cfg(not(any(unix, windows)))]
    modified: Option<std::time::SystemTime>,
}

impl FileStamp {
    #[cfg(windows)]
    fn same_metadata(&self, other: &Self) -> bool {
        self.identity == other.identity
            && self.size == other.size
            && self.created_time == other.created_time
            && self.written_time == other.written_time
            && self.attributes == other.attributes
    }

    #[cfg(not(windows))]
    fn same_metadata(&self, other: &Self) -> bool {
        self == other
    }

    #[cfg(windows)]
    fn change_time_known(&self) -> bool {
        self.changed_time.is_some()
    }

    #[cfg(not(windows))]
    fn change_time_known(&self) -> bool {
        true
    }
}

/// How a fresh stamp compares with the one stored when the PDF was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StampChange {
    /// The stamp matches and can prove the file is unchanged.
    Unchanged,
    /// The file or its metadata changed.
    Changed,
    /// The rest of the stamp matches, but a Windows change time is missing
    /// (FAT or some network shares), so the content must be checked.
    CheckContent,
}

pub(crate) fn compare_stamp(current: &FileStamp, opened: &FileStamp) -> StampChange {
    if !current.same_metadata(opened) {
        return StampChange::Changed;
    }
    if current.change_time_known() && opened.change_time_known() {
        if current == opened {
            StampChange::Unchanged
        } else {
            StampChange::Changed
        }
    } else {
        StampChange::CheckContent
    }
}

/// One paper opened for the pages screen. The bytes stay in the folder's PDF
/// helper; only what is needed to check the file again is kept here.
#[derive(Clone)]
pub(crate) struct OpenedPdf {
    pub(crate) rel_path: String,
    pub(crate) sha256: String,
    pub(crate) bytes: i64,
    pub(crate) stamp: FileStamp,
    pub(crate) pages: usize,
    pub(crate) damaged: Vec<bool>,
    secret: Arc<SecretBytes>,
}

impl OpenedPdf {
    pub(crate) fn shared_secret(&self) -> Option<Arc<SecretBytes>> {
        if self.secret.as_slice().is_empty() {
            None
        } else {
            Some(Arc::clone(&self.secret))
        }
    }
}

fn wrong_password() -> CommandError {
    CommandError::new("wrongPassword", "That password didn't open this PDF.")
}

fn pdf_unreadable() -> CommandError {
    CommandError::new("pdfUnreadable", "This PDF couldn't be read.")
}

fn pdf_not_opened() -> CommandError {
    CommandError::new(
        "pdfNotOpened",
        "Ligpit could not open this PDF just now. Try again. The file has not changed.",
    )
}

fn pdf_too_large() -> CommandError {
    CommandError::new(
        "pdfTooLarge",
        "This PDF is bigger than 128 MB, so it cannot be opened here. The file has not changed.",
    )
}

fn pdf_too_many_pages() -> CommandError {
    CommandError::new(
        "pdfTooManyPages",
        "This PDF has more than 5,000 pages, so it cannot be opened here. The file has not changed.",
    )
}

fn too_many_pdfs_open() -> CommandError {
    CommandError::new(
        "tooManyPdfsOpen",
        "Too many PDFs are open here. Go back, choose fewer, and try again.",
    )
}

fn cancelled() -> CommandError {
    CommandError::new("cancelled", "Cancelled. No new file was saved.")
}

fn cancel_requested(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::SeqCst))
}

fn file_moved() -> CommandError {
    CommandError::new(
        "fileMoved",
        "This PDF has moved or changed since it was listed.",
    )
}

fn page_out_of_range() -> CommandError {
    CommandError::new("pageOutOfRange", "This page isn't in the file.")
}

fn mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn file_stamp(path: &Path, meta: &fs::Metadata) -> FileStamp {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        FileStamp {
            identity: crate::fsops::identity_token(path),
            size: meta.len(),
            modified_time: (meta.mtime(), meta.mtime_nsec()),
            changed_time: (meta.ctime(), meta.ctime_nsec()),
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        FileStamp {
            identity: crate::fsops::identity_token(path),
            size: meta.len(),
            created_time: meta.creation_time(),
            written_time: meta.last_write_time(),
            changed_time: crate::fsops::windows_change_time(path),
            attributes: meta.file_attributes(),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        FileStamp {
            identity: crate::fsops::identity_token(path),
            size: meta.len(),
            modified: meta.modified().ok(),
        }
    }
}

fn sha256_digest_hex(digest: &[u8]) -> String {
    let mut text = String::with_capacity(digest.len() * 2);
    for &byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut text, "{byte:02x}");
    }
    text
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    sha256_digest_hex(hasher.finalize().as_slice())
}

fn sha256_hex_cancellable(bytes: &[u8], cancel: Option<&AtomicBool>) -> Option<String> {
    let mut hasher = Sha256::new();
    for chunk in bytes.chunks(64 * 1024) {
        if cancel_requested(cancel) {
            return None;
        }
        hasher.update(chunk);
    }
    if cancel_requested(cancel) {
        return None;
    }
    Some(sha256_digest_hex(hasher.finalize().as_slice()))
}

enum CappedRead {
    Bytes(Vec<u8>),
    TooLarge,
    Failed,
    Cancelled,
}

fn read_capped(path: &Path, expected_len: u64) -> CappedRead {
    read_capped_cancellable(path, expected_len, None)
}

fn read_capped_cancellable(
    path: &Path,
    expected_len: u64,
    cancel: Option<&AtomicBool>,
) -> CappedRead {
    let Ok(mut file) = fs::File::open(path) else {
        return CappedRead::Failed;
    };
    let max = crate::ocr::MAX_INPUT_BYTES;
    let capacity = expected_len.min(max) as usize;
    let mut bytes = Vec::with_capacity(capacity);
    let mut buffer = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        if cancel_requested(cancel) {
            return CappedRead::Cancelled;
        }
        let remaining = (max + 1 - total) as usize;
        let want = remaining.min(buffer.len());
        let read = match file.read(&mut buffer[..want]) {
            Ok(read) => read,
            Err(_) => return CappedRead::Failed,
        };
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        if total > max {
            return CappedRead::TooLarge;
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
    if cancel_requested(cancel) {
        return CappedRead::Cancelled;
    }
    CappedRead::Bytes(bytes)
}

fn folder_of(rel_path: &str) -> String {
    match rel_path.rsplit_once('/') {
        Some((folder, _)) => paths::display_safe(folder),
        None => String::new(),
    }
}

pub(crate) fn lock_opened(session: &VaultSession) -> MutexGuard<'_, HashMap<i64, OpenedPdf>> {
    session
        .opened_pdfs
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn open_entry_current(session: &VaultSession, id_num: i64, entry: &OpenedPdf) -> bool {
    let opened = lock_opened(session);
    opened.get(&id_num).is_some_and(|current| {
        current.rel_path == entry.rel_path
            && current.sha256 == entry.sha256
            && current.bytes == entry.bytes
            && current.stamp == entry.stamp
    })
}

fn within_open_limits(opened: &HashMap<i64, OpenedPdf>, id: i64, new_bytes: u64) -> bool {
    let mut count = 0usize;
    let mut total = 0u64;
    for (key, entry) in opened {
        if *key == id {
            continue;
        }
        count += 1;
        total = total.saturating_add(entry.bytes.max(0) as u64);
    }
    count < MAX_OPEN_PDFS && total.saturating_add(new_bytes) <= MAX_OPEN_BYTES
}

fn probe_pdf(session: &VaultSession, row: &FileRow) -> (Option<usize>, bool) {
    let path = match super::files::existing_vault_file(session, &row.vault_rel_path) {
        Ok(path) => path,
        Err(_) => return (None, false),
    };
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => meta,
        _ => return (None, false),
    };
    if crate::fsops::is_cloud_placeholder_metadata(&path, &meta) {
        return (None, false);
    }
    if meta.len() > crate::ocr::MAX_INPUT_BYTES {
        return (None, false);
    }
    let bytes = match read_capped(&path, meta.len()) {
        CappedRead::Bytes(bytes) => bytes,
        CappedRead::TooLarge | CappedRead::Failed | CappedRead::Cancelled => return (None, false),
    };
    match pdf::open_in_folder(&bytes, &session.root) {
        Ok(PdfOpen::Ok(info)) => (Some(info.pages), false),
        Ok(PdfOpen::NeedsPassword) => (None, true),
        Ok(PdfOpen::Invalid) => (None, false),
        Err(_) => (None, false),
    }
}

pub(crate) fn open_row(session: &VaultSession, id: i64) -> Result<FileRow, CommandError> {
    let row = session
        .db
        .file_by_id(id)
        .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?
        .ok_or_else(file_moved)?;
    if !metadata::is_valid_rel_path(&row.vault_rel_path) {
        return Err(file_moved());
    }
    Ok(row)
}

fn row_file_matches(meta: &fs::Metadata, row: &FileRow) -> bool {
    meta.is_file()
        && i64::try_from(meta.len()).ok() == Some(row.bytes)
        && mtime_ms(meta) == row.mtime_ms
}

pub(crate) fn read_unchanged_pdf(
    session: &VaultSession,
    row: &FileRow,
) -> Result<(Vec<u8>, FileStamp), CommandError> {
    read_unchanged_pdf_cancellable(session, row, None)
}

pub(crate) fn read_unchanged_pdf_cancellable(
    session: &VaultSession,
    row: &FileRow,
    cancel: Option<&AtomicBool>,
) -> Result<(Vec<u8>, FileStamp), CommandError> {
    if cancel_requested(cancel) {
        return Err(cancelled());
    }
    let path = super::files::existing_vault_file(session, &row.vault_rel_path)
        .map_err(|_| file_moved())?;
    let meta = fs::symlink_metadata(&path).map_err(|_| file_moved())?;
    if !row_file_matches(&meta, row) {
        return Err(file_moved());
    }
    if meta.len() > crate::ocr::MAX_INPUT_BYTES {
        return Err(pdf_too_large());
    }
    let stamp = file_stamp(&path, &meta);
    let bytes = match read_capped_cancellable(&path, meta.len(), cancel) {
        CappedRead::Bytes(bytes) => bytes,
        CappedRead::TooLarge => return Err(pdf_too_large()),
        CappedRead::Failed => return Err(file_moved()),
        CappedRead::Cancelled => return Err(cancelled()),
    };
    let actual = match sha256_hex_cancellable(&bytes, cancel) {
        Some(actual) => actual,
        None => return Err(cancelled()),
    };
    crate::fsops::note_hash_file();
    if i64::try_from(bytes.len()).ok() != Some(row.bytes) || actual != row.sha256 {
        return Err(file_moved());
    }
    Ok((bytes, stamp))
}

/// Checks that a source PDF still has the same stamp and content without
/// keeping its bytes in memory.
pub(crate) fn recheck_unchanged_pdf_cancellable(
    session: &VaultSession,
    row: &FileRow,
    expected_stamp: &FileStamp,
    cancel: Option<&AtomicBool>,
) -> Result<(), CommandError> {
    if cancel_requested(cancel) {
        return Err(cancelled());
    }
    let path = super::files::existing_vault_file(session, &row.vault_rel_path)
        .map_err(|_| file_moved())?;
    let meta = fs::symlink_metadata(&path).map_err(|_| file_moved())?;
    if !row_file_matches(&meta, row) {
        return Err(file_moved());
    }
    if meta.len() > crate::ocr::MAX_INPUT_BYTES {
        return Err(pdf_too_large());
    }
    let stamp = file_stamp(&path, &meta);
    let mut file = fs::File::open(&path).map_err(|_| file_moved())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        if cancel_requested(cancel) {
            return Err(cancelled());
        }
        let read = file.read(&mut buffer).map_err(|_| file_moved())?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        if total > crate::ocr::MAX_INPUT_BYTES {
            return Err(pdf_too_large());
        }
        hasher.update(&buffer[..read]);
    }
    if cancel_requested(cancel) {
        return Err(cancelled());
    }
    crate::fsops::note_hash_file();
    let stamp_changed = compare_stamp(&stamp, expected_stamp) == StampChange::Changed;
    if i64::try_from(total).ok() != Some(row.bytes)
        || sha256_digest_hex(hasher.finalize().as_slice()) != row.sha256
        || stamp_changed
    {
        return Err(file_moved());
    }
    Ok(())
}

fn losses_from_pdf(losses: pdf::PdfLosses) -> Vec<PdfLoss> {
    let mut found = Vec::new();
    for (present, loss) in [
        (losses.signature, PdfLoss::Signature),
        (losses.filled_fields, PdfLoss::FilledFields),
        (losses.form_fields, PdfLoss::FormFields),
        (losses.attachments, PdfLoss::Attachments),
        (losses.notes, PdfLoss::Notes),
        (losses.bookmarks, PdfLoss::Bookmarks),
        (losses.jump_links, PdfLoss::JumpLinks),
        (losses.tags, PdfLoss::Tags),
        (losses.password, PdfLoss::Password),
    ] {
        if present {
            found.push(loss);
        }
    }
    found
}

fn map_open_error(error: PdfError) -> CommandError {
    match error {
        PdfError::NeedsPassword => wrong_password(),
        PdfError::DocumentTooLarge => pdf_too_many_pages(),
        PdfError::PageOutOfRange { .. } => page_out_of_range(),
        PdfError::Invalid | PdfError::InvalidDpi | PdfError::RenderFailed => pdf_unreadable(),
        PdfError::TimedOut
        | PdfError::HelperLost
        | PdfError::LibraryNotFound(_)
        | PdfError::LibraryUnavailable(_) => pdf_not_opened(),
    }
}

fn map_render_error(error: PdfError) -> CommandError {
    match error {
        PdfError::NeedsPassword => wrong_password(),
        PdfError::DocumentTooLarge => pdf_too_many_pages(),
        PdfError::PageOutOfRange { .. } => page_out_of_range(),
        PdfError::Invalid | PdfError::InvalidDpi | PdfError::RenderFailed => pdf_unreadable(),
        PdfError::TimedOut
        | PdfError::HelperLost
        | PdfError::LibraryNotFound(_)
        | PdfError::LibraryUnavailable(_) => pdf_not_opened(),
    }
}

impl AppState {
    pub fn list_pdfs(&self) -> Result<Vec<PdfPaper>, CommandError> {
        let session = self.session()?;
        let rows = session
            .db
            .files()
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        let mut papers = Vec::new();
        for row in rows {
            if !row.ext.eq_ignore_ascii_case("pdf") {
                continue;
            }
            if !metadata::is_valid_rel_path(&row.vault_rel_path) {
                continue;
            }
            papers.push(PdfPaper {
                id: row.id.to_string(),
                name: paths::display_safe(super::files::basename(&row.vault_rel_path)),
                folder: folder_of(&row.vault_rel_path),
                pages: None,
                locked: false,
            });
        }
        Ok(papers)
    }

    /// Looks at the files for the rows the screen shows now, one small group at a time.
    pub fn paper_states(&self, ids: &[String]) -> Result<Vec<PdfPaperState>, CommandError> {
        let session = self.session()?;
        let mut states = Vec::with_capacity(ids.len());
        for raw in ids {
            let mut pages = None;
            let mut locked = false;
            if let Ok(id) = raw.parse::<i64>() {
                if let Ok(Some(row)) = session.db.file_by_id(id) {
                    if row.ext.eq_ignore_ascii_case("pdf")
                        && metadata::is_valid_rel_path(&row.vault_rel_path)
                    {
                        (pages, locked) = probe_pdf(&session, &row);
                    }
                }
            }
            states.push(PdfPaperState {
                id: raw.clone(),
                pages,
                locked,
            });
        }
        Ok(states)
    }

    pub fn open_pdf(&self, id: &str, password: Option<&str>) -> Result<OpenPdf, CommandError> {
        let secret = SecretBytes::from_str(password)?;
        self.open_pdf_with_secret(id, secret)
    }

    fn open_pdf_with_secret(&self, id: &str, secret: SecretBytes) -> Result<OpenPdf, CommandError> {
        let session = self.session()?;
        let id_num = id.parse::<i64>().map_err(|_| file_moved())?;
        let row = open_row(&session, id_num)?;
        if !row.ext.eq_ignore_ascii_case("pdf") {
            return Err(pdf_unreadable());
        }
        let (bytes, stamp) = read_unchanged_pdf(&session, &row)?;
        {
            let opened = lock_opened(&session);
            if !within_open_limits(&opened, id_num, bytes.len() as u64) {
                return Err(too_many_pdfs_open());
            }
        }
        let info = pdf::read_open_in_folder_with_password(
            &row.sha256,
            &bytes,
            secret.as_slice(),
            &session.root,
        )
        .map_err(map_open_error)?;
        if info.damaged.len() != info.pages {
            return Err(pdf_unreadable());
        }
        let engine_losses = {
            let password = std::str::from_utf8(secret.as_slice())
                .ok()
                .filter(|password| !password.is_empty());
            crate::pdf::clean::pdf_losses(&crate::pdf::clean::PdfSource {
                bytes: &bytes,
                password,
            })
        };
        let paper_id = id_num.to_string();
        let pages: Vec<PdfPage> = (0..info.pages)
            .map(|index| PdfPage {
                paper: paper_id.clone(),
                index,
                damaged: info.damaged[index],
            })
            .collect();
        {
            let mut opened = lock_opened(&session);
            if !within_open_limits(&opened, id_num, bytes.len() as u64) {
                return Err(too_many_pdfs_open());
            }
            opened.insert(
                id_num,
                OpenedPdf {
                    rel_path: row.vault_rel_path,
                    sha256: row.sha256,
                    bytes: row.bytes,
                    stamp,
                    pages: info.pages,
                    damaged: info.damaged,
                    secret: Arc::new(secret),
                },
            );
        }
        Ok(OpenPdf {
            pages,
            losses: super::pdf_save::merge_pdf_losses(losses_from_pdf(info.losses), engine_losses),
        })
    }

    pub fn get_pdf_page_image(
        &self,
        id: &str,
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
        let id_num = id.parse::<i64>().map_err(|_| CommandError::not_found())?;
        // Take a short snapshot and release the open-papers lock before any
        // disk read, hashing or drawing so closing and other screens are not
        // held up by a slow page.
        let entry = {
            let opened = lock_opened(&session);
            opened
                .get(&id_num)
                .cloned()
                .ok_or_else(CommandError::not_found)?
        };
        if page >= entry.pages {
            return Err(page_out_of_range());
        }
        let row = open_row(&session, id_num)?;
        if row.vault_rel_path != entry.rel_path
            || row.sha256 != entry.sha256
            || row.bytes != entry.bytes
        {
            return Err(file_moved());
        }
        let path = super::files::existing_vault_file(&session, &row.vault_rel_path)
            .map_err(|_| file_moved())?;
        let meta = fs::symlink_metadata(&path).map_err(|_| file_moved())?;
        if !meta.is_file() || crate::fsops::is_cloud_placeholder_metadata(&path, &meta) {
            return Err(file_moved());
        }
        let stamp = file_stamp(&path, &meta);
        match compare_stamp(&stamp, &entry.stamp) {
            StampChange::Unchanged => {}
            StampChange::Changed => {
                // Only a changed file is read and hashed again. Even unchanged
                // content under a new stamp is refused because the file changed.
                if meta.len() > crate::ocr::MAX_INPUT_BYTES {
                    return Err(file_moved());
                }
                let bytes = match read_capped(&path, meta.len()) {
                    CappedRead::Bytes(bytes) => bytes,
                    CappedRead::TooLarge | CappedRead::Failed | CappedRead::Cancelled => {
                        return Err(file_moved())
                    }
                };
                crate::fsops::note_hash_file();
                let _ = sha256_hex(&bytes);
                return Err(file_moved());
            }
            StampChange::CheckContent => {
                // Without a Windows change time a same-size rewrite can keep
                // the written time, so compare the content instead.
                if meta.len() > crate::ocr::MAX_INPUT_BYTES {
                    return Err(file_moved());
                }
                let bytes = match read_capped(&path, meta.len()) {
                    CappedRead::Bytes(bytes) => bytes,
                    CappedRead::TooLarge | CappedRead::Failed | CappedRead::Cancelled => {
                        return Err(file_moved())
                    }
                };
                crate::fsops::note_hash_file();
                if i64::try_from(bytes.len()).ok() != Some(entry.bytes)
                    || sha256_hex(&bytes) != entry.sha256
                {
                    return Err(file_moved());
                }
            }
        }
        if !open_entry_current(&session, id_num, &entry) {
            return Err(CommandError::not_found());
        }
        let secret = entry.secret.as_slice();
        let image = match pdf::render_page_fitted_if_held_in_folder_with_password(
            &entry.sha256,
            page,
            cap,
            secret,
            &session.root,
        )
        .map_err(map_render_error)?
        {
            Some(image) => image,
            None => {
                // The helper holds another document now. Read the file again
                // for it without hashing, since the stamp above is unchanged.
                if meta.len() > crate::ocr::MAX_INPUT_BYTES {
                    return Err(file_moved());
                }
                let bytes = match read_capped(&path, meta.len()) {
                    CappedRead::Bytes(bytes) => bytes,
                    CappedRead::TooLarge | CappedRead::Failed | CappedRead::Cancelled => {
                        return Err(file_moved())
                    }
                };
                if i64::try_from(bytes.len()).ok() != Some(entry.bytes) {
                    return Err(file_moved());
                }
                if !open_entry_current(&session, id_num, &entry) {
                    return Err(CommandError::not_found());
                }
                pdf::render_page_fitted_cached_in_folder_with_password(
                    &entry.sha256,
                    &bytes,
                    page,
                    cap,
                    secret,
                    &session.root,
                )
                .map_err(map_render_error)?
            }
        };
        let image = super::files::capped_image(image, cap);
        let width = image.width();
        let height = image.height();
        let bytes = super::files::encode_png(&image)?;
        Ok(PageImage {
            bytes,
            width,
            height,
        })
    }

    pub fn close_pdfs(&self, ids: &[String]) -> Result<(), CommandError> {
        self.discard_pending_pdf_saves();
        let Some(session) = self.session_opt() else {
            return Ok(());
        };
        let mut removed = false;
        {
            let mut opened = lock_opened(&session);
            for id in ids {
                if let Ok(id_num) = id.parse::<i64>() {
                    if opened.remove(&id_num).is_some() {
                        removed = true;
                    }
                }
            }
        }
        if removed {
            crate::pdf::worker::end_cached_document_for_folder(&session.root);
        }
        Ok(())
    }
}

fn shared(state: &State<'_, Arc<AppState>>) -> Arc<AppState> {
    Arc::clone(state.inner())
}

#[tauri::command]
pub async fn list_pdfs(state: State<'_, Arc<AppState>>) -> Result<Vec<PdfPaper>, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.list_pdfs())
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn get_pdf_paper_states(
    state: State<'_, Arc<AppState>>,
    ids: Vec<String>,
) -> Result<Vec<PdfPaperState>, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.paper_states(&ids))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn open_pdf(
    state: State<'_, Arc<AppState>>,
    id: String,
    password: Option<String>,
) -> Result<OpenPdf, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let secret = SecretBytes::from_owned(password)?;
        state.open_pdf_with_secret(&id, secret)
    })
    .await
    .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn get_pdf_page_image(
    state: State<'_, Arc<AppState>>,
    id: String,
    page: usize,
    max_px: u32,
) -> Result<tauri::ipc::Response, CommandError> {
    let state = shared(&state);
    let image =
        tauri::async_runtime::spawn_blocking(move || state.get_pdf_page_image(&id, page, max_px))
            .await
            .map_err(|_| CommandError::internal())??;
    Ok(tauri::ipc::Response::new(image.bytes))
}

#[tauri::command]
pub async fn close_pdfs(
    state: State<'_, Arc<AppState>>,
    ids: Vec<String>,
) -> Result<(), CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.close_pdfs(&ids))
        .await
        .map_err(|_| CommandError::internal())?
}

#[cfg(test)]
mod stamp_tests {
    use super::*;

    #[cfg(unix)]
    fn sample_stamp() -> FileStamp {
        FileStamp {
            identity: Some("unix:1:2".to_string()),
            size: 10,
            modified_time: (1, 2),
            changed_time: (3, 4),
        }
    }

    #[cfg(windows)]
    fn sample_stamp() -> FileStamp {
        FileStamp {
            identity: Some("windows:1:2".to_string()),
            size: 10,
            created_time: 1,
            written_time: 2,
            changed_time: Some(3),
            attributes: 0x80,
        }
    }

    #[cfg(not(any(unix, windows)))]
    fn sample_stamp() -> FileStamp {
        FileStamp {
            identity: None,
            size: 10,
            modified: None,
        }
    }

    #[test]
    fn an_identical_stamp_proves_unchanged() {
        let stamp = sample_stamp();
        assert_eq!(compare_stamp(&stamp, &stamp), StampChange::Unchanged);
    }

    #[test]
    fn a_different_stamp_is_changed() {
        let opened = sample_stamp();
        let mut current = sample_stamp();
        current.size += 1;
        assert_eq!(compare_stamp(&current, &opened), StampChange::Changed);
    }

    #[cfg(windows)]
    #[test]
    fn a_missing_change_time_checks_content() {
        let opened = sample_stamp();
        let mut current = sample_stamp();
        current.changed_time = None;
        assert_eq!(compare_stamp(&current, &opened), StampChange::CheckContent);
        current.changed_time = Some(3);
        let mut without_change_time = sample_stamp();
        without_change_time.changed_time = None;
        assert_eq!(
            compare_stamp(&without_change_time, &current),
            StampChange::CheckContent
        );
        current.changed_time = Some(4);
        assert_eq!(compare_stamp(&current, &opened), StampChange::Changed);
        let mut rewritten = sample_stamp();
        rewritten.written_time += 1;
        assert_eq!(compare_stamp(&rewritten, &opened), StampChange::Changed);
    }
}
