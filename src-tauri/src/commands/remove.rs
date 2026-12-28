//! Removing a paper and restoring it from the system Trash.

use super::{AppState, CommandError, FileView, UndoResult, VaultSession};
use crate::db::FileRow;
use crate::fsops::{self, EntryKind};
use crate::metadata;
use crate::paths;
use crate::trash::TrashError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use tauri::State;

const IMPORTED_DIR: &str = "imported";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalCheck {
    pub name: String,
    pub only_copy: bool,
    pub other_copies: usize,
    pub reading: bool,
    pub can_trash: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveResult {
    pub file: FileView,
}

#[derive(Debug, Clone)]
pub(crate) struct RemovalRecord {
    pub(crate) row: FileRow,
    pub(crate) vault_root: PathBuf,
    /// `None` when the system did not say where the Trash kept it.
    pub(crate) trashed_path: Option<PathBuf>,
    pub(crate) was_reading: bool,
    pub(crate) last_filed_title: Option<String>,
    /// Exact bytes of the removed money record, when this removal took it.
    pub(crate) removed_money: Option<Vec<u8>>,
    /// Exact bytes of the removed QR record, when this removal took it.
    pub(crate) removed_qr: Option<Vec<u8>>,
    /// Exact bytes of the removed source record, when this removal took it.
    pub(crate) removed_source: Option<Vec<u8>>,
}

pub(crate) fn no_trash_error() -> CommandError {
    CommandError::new(
        "noTrash",
        "There’s no Trash on this drive, so nothing was removed. The file is where it was.",
    )
}

pub(crate) fn remove_unchanged_error() -> CommandError {
    CommandError::new(
        "moveFailed",
        "Ligpit couldn’t remove this. Your file is unchanged.",
    )
}

pub(crate) fn in_use_error() -> CommandError {
    CommandError::new(
        "fileInUse",
        "This file is open in another app. Close it and try again.",
    )
}

fn restore_failed_error() -> CommandError {
    CommandError::new(
        "moveFailed",
        "Ligpit couldn’t put it back. Look for it in the Trash.",
    )
}

fn basename(rel_path: &str) -> &str {
    rel_path.rsplit('/').next().unwrap_or(rel_path)
}

fn join_rel(root: &Path, rel_path: &str) -> PathBuf {
    rel_path
        .split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn check_root(session: &VaultSession) -> Result<PathBuf, CommandError> {
    match fsops::entry_kind_no_follow(&session.root) {
        Ok(Some(EntryKind::Dir)) => Ok(session.root.clone()),
        Ok(Some(EntryKind::Link)) => Err(CommandError::outside_vault()),
        Ok(Some(_)) | Ok(None) | Err(_) => Err(CommandError::vault_missing()),
    }
}

pub(crate) fn trash_failed_file_is_gone(path: &Path) -> bool {
    matches!(
        fs::symlink_metadata(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

/// Checks every folder between the Vault root and the paper without following
/// links, so a linked parent folder can never move a file outside the Vault.
fn resolve_existing_vault_file(
    session: &VaultSession,
    rel_path: &str,
) -> Result<PathBuf, CommandError> {
    if !metadata::is_valid_rel_path(rel_path) {
        return Err(CommandError::outside_vault());
    }
    let root = check_root(session)?;
    let parts: Vec<&str> = rel_path.split('/').collect();
    if parts.is_empty() {
        return Err(CommandError::outside_vault());
    }
    let mut current = root;
    for (index, part) in parts.iter().enumerate() {
        current.push(part);
        let is_last = index + 1 == parts.len();
        match fsops::entry_kind_no_follow(&current) {
            Ok(Some(EntryKind::Dir)) if !is_last => {}
            Ok(Some(EntryKind::File)) if is_last => {}
            Ok(Some(EntryKind::Link)) => return Err(CommandError::outside_vault()),
            Ok(Some(EntryKind::File)) | Ok(Some(EntryKind::Other)) if !is_last => {
                return Err(CommandError::outside_vault())
            }
            Ok(Some(_)) => {
                return Err(CommandError::new(
                    "notFile",
                    "This isn't a file that can be opened.",
                ))
            }
            Ok(None) | Err(_) => return Err(CommandError::file_missing()),
        }
    }
    Ok(current)
}

/// Checks the folders for a restored paper without following links. Missing
/// real folders are created; a link or a file in the way is refused.
fn ensure_restore_dir(session: &VaultSession, parent_rel: &str) -> Result<PathBuf, CommandError> {
    let root = check_root(session)?;
    if parent_rel.is_empty() {
        return Ok(root);
    }
    if !metadata::is_valid_rel_path(&format!("{parent_rel}/placeholder")) {
        return Err(CommandError::outside_vault());
    }
    let mut current = root;
    for part in parent_rel.split('/') {
        current.push(part);
        match fsops::entry_kind_no_follow(&current) {
            Ok(Some(EntryKind::Dir)) => {}
            Ok(Some(EntryKind::Link)) => return Err(CommandError::outside_vault()),
            Ok(None) => {
                match fs::create_dir(&current) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(_) => return Err(restore_failed_error()),
                }
                match fsops::entry_kind_no_follow(&current) {
                    Ok(Some(EntryKind::Dir)) => {}
                    Ok(Some(EntryKind::Link)) => return Err(CommandError::outside_vault()),
                    Ok(_) => return Err(restore_failed_error()),
                    Err(_) => return Err(restore_failed_error()),
                }
            }
            Ok(Some(_)) | Err(_) => return Err(restore_failed_error()),
        }
    }
    Ok(current)
}

fn check_imported_dir(vault: &Path, create: bool) -> Result<Option<PathBuf>, ()> {
    if !matches!(fsops::entry_kind_no_follow(vault), Ok(Some(EntryKind::Dir))) {
        return Err(());
    }
    let ligpit = vault.join(".ligpit");
    match fsops::entry_kind_no_follow(&ligpit) {
        Ok(Some(EntryKind::Dir)) => {}
        Ok(None) if create => {
            match fs::create_dir(&ligpit) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(()),
            }
            if !matches!(
                fsops::entry_kind_no_follow(&ligpit),
                Ok(Some(EntryKind::Dir))
            ) {
                return Err(());
            }
        }
        Ok(_) | Err(_) => return Err(()),
    }
    let imported = ligpit.join(IMPORTED_DIR);
    match fsops::entry_kind_no_follow(&imported) {
        Ok(Some(EntryKind::Dir)) => Ok(Some(imported)),
        Ok(None) if create => {
            match fs::create_dir(&imported) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(()),
            }
            match fsops::entry_kind_no_follow(&imported) {
                Ok(Some(EntryKind::Dir)) => Ok(Some(imported)),
                _ => Err(()),
            }
        }
        Ok(None) => Ok(None),
        Ok(_) | Err(_) => Err(()),
    }
}

/// Records that Ligpit copied this file into the Vault. A missing or refused
/// mark simply leaves the paper answering `onlyCopy: true`, which is safe.
pub(crate) fn record_copied_in(vault: &Path, sha256: &str) -> bool {
    if !metadata::is_valid_sha256(sha256) {
        return false;
    }
    let Ok(Some(dir)) = check_imported_dir(vault, true) else {
        return false;
    };
    let path = dir.join(sha256);
    match fsops::entry_kind_no_follow(&path) {
        Ok(None) => {}
        Ok(Some(EntryKind::File)) => return true,
        _ => return false,
    }
    metadata::atomic_replace_file(&path, b"1\n").is_ok()
}

fn was_copied_in(vault: &Path, sha256: &str) -> bool {
    if !metadata::is_valid_sha256(sha256) {
        return false;
    }
    let Ok(Some(dir)) = check_imported_dir(vault, false) else {
        return false;
    };
    matches!(
        fsops::entry_kind_no_follow(&dir.join(sha256)),
        Ok(Some(EntryKind::File))
    )
}

pub(crate) fn count_other_vault_copies(
    session: &VaultSession,
    exclude_rel_path: &str,
    expected_bytes: u64,
    sha256: &str,
) -> usize {
    other_vault_copies(session, exclude_rel_path, expected_bytes, sha256)
}

/// Whether dropping saved records for this paper could lose details another
/// copy still needs. A doubt keeps the records: an index row with this hash is
/// kept unless the scan proves the file is gone or has other content now; an
/// unreadable candidate, an unlistable folder that may hold one, or a failed
/// index or root check also keeps them. It answers false only when every
/// candidate was read and is different, or there is none.
pub(crate) fn another_copy_may_need_records(
    session: &VaultSession,
    exclude_rel_path: &str,
    expected_bytes: u64,
    sha256: &str,
) -> bool {
    if check_root(session).is_err() {
        return true;
    }
    let fingerprints = match session.db.copy_fingerprints() {
        Ok(map) => map,
        Err(_) => return true,
    };

    // Rows in the index with this hash are candidates until the path itself
    // proves the file is gone or now holds different bytes.
    for (path, (known_sha, _known_bytes, _known_mtime)) in &fingerprints {
        if known_sha != sha256 || metadata::same_rel_path(path, exclude_rel_path) {
            continue;
        }
        if !metadata::is_valid_rel_path(path) {
            return true;
        }
        let full = join_rel(&session.root, path);
        match fsops::entry_kind_no_follow(&full) {
            Ok(None) => continue,
            Ok(Some(EntryKind::File)) => {
                let meta = match fs::symlink_metadata(&full) {
                    Ok(meta) => meta,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => return true,
                };
                if !meta.is_file() {
                    return true;
                }
                if meta.len() != expected_bytes {
                    continue;
                }
                match fsops::sha256_file(&full) {
                    Ok(actual) if actual == sha256 => return true,
                    Ok(_) => continue,
                    Err(fsops::FsError::Hash { source, .. })
                        if source.kind() == std::io::ErrorKind::NotFound =>
                    {
                        continue
                    }
                    Err(_) => return true,
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(Some(_)) | Err(_) => return true,
        }
    }

    let mut stack: Vec<(PathBuf, String)> = vec![(session.root.join("Inbox"), "Inbox".to_string())];
    for shelf in paths::shelves() {
        stack.push((
            paths::shelf_dir(&session.root, shelf),
            shelf.folder_name().to_string(),
        ));
    }
    let qr_root = session.root.join(crate::qr::QR_CODES_FOLDER);
    match fsops::entry_kind_no_follow(&qr_root) {
        Ok(Some(EntryKind::Dir)) => {
            stack.push((qr_root, crate::qr::QR_CODES_FOLDER.to_string()));
        }
        Ok(None) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(Some(_)) | Err(_) => return true,
    }

    while let Some((dir, prefix)) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return true,
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return true,
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name == ".DS_Store" || name.starts_with(".ligpit") {
                continue;
            }
            let rel_path = format!("{prefix}/{name}");
            if !metadata::is_valid_rel_path(&rel_path) {
                continue;
            }
            let path = entry.path();
            #[cfg(not(windows))]
            let kind = match entry.file_type() {
                Ok(file_type) if file_type.is_symlink() => continue,
                Ok(file_type) if file_type.is_dir() => EntryKind::Dir,
                Ok(file_type) if file_type.is_file() => EntryKind::File,
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return true,
            };
            #[cfg(windows)]
            let kind = match fsops::entry_kind_no_follow(&path) {
                Ok(Some(kind)) => kind,
                Ok(None) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return true,
            };
            if kind == EntryKind::Dir {
                if !metadata::same_rel_path(&rel_path, exclude_rel_path) {
                    stack.push((path, rel_path));
                }
                continue;
            }
            if kind != EntryKind::File || metadata::same_rel_path(&rel_path, exclude_rel_path) {
                continue;
            }
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return true,
            };
            if !meta.is_file() {
                return true;
            }
            if meta.len() != expected_bytes {
                continue;
            }
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as i64)
                .unwrap_or(0);
            let lookup = fingerprints.get(&rel_path).or_else(|| {
                if rel_path.is_ascii() {
                    None
                } else {
                    fingerprints.get(&metadata::normalize_rel_path(&rel_path))
                }
            });
            if let Some((known_sha, known_bytes, known_mtime)) = lookup {
                if known_sha != sha256 && *known_bytes == expected_bytes && *known_mtime == mtime_ms
                {
                    continue;
                }
            }
            match fsops::sha256_file(&path) {
                Ok(actual) if actual == sha256 => return true,
                Ok(_) => continue,
                Err(fsops::FsError::Hash { source, .. })
                    if source.kind() == std::io::ErrorKind::NotFound =>
                {
                    continue
                }
                Err(_) => return true,
            }
        }
    }
    false
}

fn other_vault_copies(
    session: &VaultSession,
    exclude_rel_path: &str,
    expected_bytes: u64,
    sha256: &str,
) -> usize {
    if check_root(session).is_err() {
        return 0;
    }
    // The index says which files of this byte size might be copies: rows
    // with this hash, or files whose size or time changed since indexing,
    // or unknown files. Every candidate is read and hashed before it counts;
    // unchanged rows with another hash are never opened.
    let fingerprints = session.db.copy_fingerprints().unwrap_or_default();
    let mut stack: Vec<(PathBuf, String)> = vec![(session.root.join("Inbox"), "Inbox".to_string())];
    for shelf in paths::shelves() {
        stack.push((
            paths::shelf_dir(&session.root, shelf),
            shelf.folder_name().to_string(),
        ));
    }
    let qr_root = session.root.join(crate::qr::QR_CODES_FOLDER);
    if matches!(
        fsops::entry_kind_no_follow(&qr_root),
        Ok(Some(EntryKind::Dir))
    ) {
        stack.push((qr_root, crate::qr::QR_CODES_FOLDER.to_string()));
    }
    let mut count = 0usize;
    while let Some((dir, prefix)) = stack.pop() {
        // A missing or unreadable folder has no proved copy to count.
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name == ".DS_Store" || name.starts_with(".ligpit") {
                continue;
            }
            let rel_path = format!("{prefix}/{name}");
            if !metadata::is_valid_rel_path(&rel_path) {
                continue;
            }
            let path = entry.path();
            #[cfg(not(windows))]
            let kind = match entry.file_type() {
                Ok(file_type) if file_type.is_symlink() => continue,
                Ok(file_type) if file_type.is_dir() => EntryKind::Dir,
                Ok(file_type) if file_type.is_file() => EntryKind::File,
                _ => continue,
            };
            #[cfg(windows)]
            let kind = match fsops::entry_kind_no_follow(&path) {
                Ok(Some(kind)) => kind,
                _ => continue,
            };
            if kind == EntryKind::Dir {
                if !metadata::same_rel_path(&rel_path, exclude_rel_path) {
                    stack.push((path, rel_path));
                }
                continue;
            }
            if kind != EntryKind::File || metadata::same_rel_path(&rel_path, exclude_rel_path) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() != expected_bytes {
                continue;
            }
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as i64)
                .unwrap_or(0);
            let lookup = fingerprints.get(&rel_path).or_else(|| {
                if rel_path.is_ascii() {
                    None
                } else {
                    fingerprints.get(&metadata::normalize_rel_path(&rel_path))
                }
            });
            if let Some((known_sha, known_bytes, known_mtime)) = lookup {
                let candidate = known_sha == sha256
                    || *known_bytes != expected_bytes
                    || *known_mtime != mtime_ms;
                if !candidate {
                    continue;
                }
            }
            if fsops::sha256_file(&path).ok().as_deref() == Some(sha256) {
                count += 1;
            }
        }
    }
    count
}

fn rel_from_vault(session: &VaultSession, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(&session.root).ok()?;
    let mut parts = Vec::new();
    for component in rel.components() {
        parts.push(component.as_os_str().to_str()?.to_string());
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

impl AppState {
    pub fn removal_check(&self, id: i64) -> Result<RemovalCheck, CommandError> {
        let session = self.session()?;
        let row = super::files::resolve_row(&session, id)?;
        let path = resolve_existing_vault_file(&session, &row.vault_rel_path)?;
        let other_copies = count_other_vault_copies(
            &session,
            &row.vault_rel_path,
            row.bytes.max(0) as u64,
            &row.sha256,
        );
        let only_copy =
            !(self.was_copied_in_session(&row.sha256) || was_copied_in(&session.root, &row.sha256));
        let reading = matches!(row.ocr_state.as_str(), "queued" | "running")
            || session.queue.is_active_for(&path);
        let can_trash = self.trash.can_trash(&path);
        Ok(RemovalCheck {
            name: paths::display_safe(basename(&row.vault_rel_path)),
            only_copy,
            other_copies,
            reading,
            can_trash,
        })
    }

    pub fn remove_file(&self, id: i64) -> Result<RemoveResult, CommandError> {
        let gate = self.acquire_file_gate(id);
        let session = self.session()?;
        let row = super::files::resolve_row(&session, id)?;
        let _content_gate = self.acquire_content_gate(&row.sha256);
        self.ensure_session_current(&session)?;
        let path = resolve_existing_vault_file(&session, &row.vault_rel_path)?;
        let actual_sha = match fsops::sha256_file(&path) {
            Ok(sha) => sha,
            Err(error) if error.is_sharing_violation() => return Err(in_use_error()),
            Err(_) => return Err(remove_unchanged_error()),
        };
        if actual_sha != row.sha256 {
            return Err(CommandError::new(
                "fileChanged",
                "Ligpit couldn’t remove this. Your file is unchanged.",
            ));
        }
        if !self.trash.can_trash(&path) {
            return Err(no_trash_error());
        }

        let view = super::files::file_view(&session, &row);
        let remove_shop = metadata::read_metadata(&session.root, &row.sha256)
            .ok()
            .flatten()
            .and_then(|saved| saved.store)
            .or_else(|| row.store_text.clone());
        let remove_shop_key = remove_shop.as_deref().and_then(crate::money::shop_key);
        let remove_answer_before = remove_shop_key
            .as_deref()
            .and_then(|key| crate::money::remembered_shop_currency(&session.root, key));
        let was_reading = matches!(row.ocr_state.as_str(), "queued" | "running")
            || session.queue.is_active_for(&path);
        if was_reading {
            let _rotation = metadata::lock_rotation_gate();
            session.queue.cancel_path(&path);
        }

        let has_other_copy = another_copy_may_need_records(
            &session,
            &row.vault_rel_path,
            row.bytes.max(0) as u64,
            &row.sha256,
        );
        // The file must already be in the Trash before any saved record is
        // taken, so a crash in between only leaves a record for a missing
        // picture, never a removed file whose details were lost first.
        let trashed_path = {
            let _storage = self.lock_storage();
            self.trash.trash(&path)
        };
        let (trashed_path, file_gone_for_good) = match trashed_path {
            Ok(trashed) => (trashed, false),
            Err(TrashError::Failed) if cfg!(windows) && trash_failed_file_is_gone(&path) => {
                // Windows can delete for good when it gives no new bin item.
                // The file is gone, so this is not a refusal with the file unchanged.
                (None, true)
            }
            Err(error) => {
                if was_reading {
                    session.queue.enqueue(vec![path.clone()]);
                }
                return Err(match error {
                    TrashError::InUse => in_use_error(),
                    TrashError::Unavailable => no_trash_error(),
                    TrashError::Failed => remove_unchanged_error(),
                });
            }
        };
        let mut removed_money: Option<Vec<u8>> = None;
        let mut removed_qr: Option<Vec<u8>> = None;
        let mut removed_source: Option<Vec<u8>> = None;
        if !has_other_copy {
            // The picture is already in the Trash, so a record that refuses to
            // go is harmless: leave it in place and let the removal succeed.
            if let Ok(bytes) = crate::money::take_for_trash(&session.root, &row.sha256) {
                removed_money = bytes;
            }
            if let Ok(qr) = crate::qr::take_for_trash(&session.root, &row.sha256) {
                removed_qr = qr;
            }
            if let Ok(source) = crate::money_sources::take_for_trash(&session.root, &row.sha256) {
                removed_source = source;
            }
        }

        let removed_money_was_taken = removed_money.is_some();
        let last_filed_title = row
            .shelf
            .as_deref()
            .and_then(|shelf| self.last_filed_title(shelf));
        // Removal is now the newest undoable action for this picture: older
        // per-picture undo entries must go, even when the picture was a QR code.
        self.clear_filing_undo(id);
        self.clear_older_undo_for_action(id);
        let record = RemovalRecord {
            row: row.clone(),
            vault_root: session.root.clone(),
            trashed_path,
            was_reading,
            last_filed_title,
            removed_money,
            removed_qr,
            removed_source,
        };
        if !file_gone_for_good {
            self.store_removed(record);
        }

        // Once the file is in the Trash, a failed index update is not an
        // error: the next start repairs the index from the folder.
        if !super::take_fail_next_index_update() {
            let _ = session.db.remove_file_row(id);
        }
        if removed_money_was_taken {
            if let Some(key) = remove_shop_key.as_deref() {
                let answer_after = crate::money::remembered_shop_currency(&session.root, key);
                if remove_answer_before != answer_after {
                    crate::money_backfill::notify_shop_answer(
                        &session.root,
                        remove_shop.as_deref(),
                        answer_after.as_deref(),
                    );
                }
            }
        }

        if let Some(shelf) = row.shelf.as_deref() {
            let filename = basename(&row.vault_rel_path).to_string();
            self.finish_undo_record(id, shelf, &filename);
            if let Some(year) = row.year {
                self.forget_own_filing(shelf, year, &filename);
            }
        }
        drop(_content_gate);
        drop(gate);
        if file_gone_for_good {
            return Err(CommandError::file_missing());
        }
        Ok(RemoveResult { file: view })
    }

    pub fn restore_removed(&self, id: i64) -> Result<UndoResult, CommandError> {
        let gate = self.acquire_file_gate(id);
        let session = self.session()?;
        let record = self
            .removed_record(id)
            .ok_or_else(CommandError::undo_unavailable)?;
        if record.vault_root != session.root {
            return Err(CommandError::undo_unavailable());
        }
        let _content_gate = self.acquire_content_gate(&record.row.sha256);
        self.ensure_session_current(&session)?;
        let _root = check_root(&session)?;

        let trashed_path = record
            .trashed_path
            .as_deref()
            .ok_or_else(CommandError::undo_unavailable)?;
        match fsops::entry_kind_no_follow(trashed_path) {
            Ok(Some(EntryKind::File)) => {}
            _ => return Err(CommandError::undo_unavailable()),
        }
        let trashed_sha =
            fsops::sha256_file(trashed_path).map_err(|_| CommandError::undo_unavailable())?;
        if trashed_sha != record.row.sha256 {
            return Err(CommandError::undo_unavailable());
        }

        let original_rel_path = record.row.vault_rel_path.clone();
        let original_filename = basename(&original_rel_path).to_string();
        let parent_rel = original_rel_path
            .rsplit_once('/')
            .map(|(parent, _)| parent.to_string())
            .unwrap_or_default();
        let parent_existed = !parent_rel.is_empty()
            && matches!(
                fsops::entry_kind_no_follow(&join_rel(&session.root, &parent_rel)),
                Ok(Some(EntryKind::Dir))
            );

        let (borrowed_money, borrowed_qr, borrowed_source) =
            self.borrow_removed_record_bytes(&session.root, &record.row.sha256, id);
        let borrowed_money = if record.removed_money.is_none() {
            borrowed_money
        } else {
            None
        };
        let borrowed_qr = if record.removed_qr.is_none() {
            borrowed_qr
        } else {
            None
        };
        let borrowed_source = if record.removed_source.is_none() {
            borrowed_source
        } else {
            None
        };
        let restored_borrowed_money = borrowed_money.is_some();
        let restored_borrowed_qr = borrowed_qr.is_some();
        let restored_borrowed_source = borrowed_source.is_some();
        let restored_money = record
            .removed_money
            .as_deref()
            .or(borrowed_money.as_deref());
        let restored_qr = record.removed_qr.as_deref().or(borrowed_qr.as_deref());
        let restored_source = record
            .removed_source
            .as_deref()
            .or(borrowed_source.as_deref());
        let money_file = crate::money::record_path(&session.root, &record.row.sha256);
        let qr_file = crate::qr::record_path(&session.root, &record.row.sha256);
        let source_file = crate::money_sources::record_path(&session.root, &record.row.sha256);
        let money_file_existed = fs::symlink_metadata(&money_file).is_ok();
        let qr_file_existed = fs::symlink_metadata(&qr_file).is_ok();
        let source_file_existed = fs::symlink_metadata(&source_file).is_ok();
        // A shared record that exists again (a new copy, newer labels or a
        // newer record from another Ligpit) is left alone and never rolled
        // back by restoring an older trashed copy.
        let restore_money_bytes = restored_money.is_some() && !money_file_existed;
        let restore_qr_bytes = restored_qr.is_some() && !qr_file_existed;
        let restore_source_bytes = restored_source.is_some() && !source_file_existed;
        let restore_shop = metadata::read_metadata(&session.root, &record.row.sha256)
            .ok()
            .flatten()
            .and_then(|saved| saved.store)
            .or_else(|| record.row.store_text.clone());
        let restore_shop_key = restore_shop.as_deref().and_then(crate::money::shop_key);
        let restore_answer_before = restore_shop_key
            .as_deref()
            .and_then(|key| crate::money::remembered_shop_currency(&session.root, key));

        // Save the shared records before leaving the Trash: a read-only or
        // full record folder then fails cleanly with the picture still safe
        // in the Trash and the removal Undo still usable.
        let mut money_written_before_move = false;
        if restore_money_bytes {
            if let Some(money_bytes) = restored_money {
                crate::money::restore_trashed_bytes(&session.root, &record.row.sha256, money_bytes)
                    .map_err(|_| restore_failed_error())?;
                money_written_before_move = true;
            }
        }
        if restore_qr_bytes {
            if let Some(qr_bytes) = restored_qr {
                if crate::qr::restore_trashed_bytes(&session.root, &record.row.sha256, qr_bytes)
                    .is_err()
                {
                    if money_written_before_move && !money_file_existed {
                        let _ = crate::money::remove(&session.root, &record.row.sha256);
                    }
                    return Err(restore_failed_error());
                }
            }
        }
        let mut source_written_before_move = false;
        if restore_source_bytes {
            if let Some(source_bytes) = restored_source {
                if crate::money_sources::restore_trashed_bytes(
                    &session.root,
                    &record.row.sha256,
                    source_bytes,
                )
                .is_err()
                {
                    if money_written_before_move && !money_file_existed {
                        let _ = crate::money::remove(&session.root, &record.row.sha256);
                    }
                    if restore_qr_bytes && !qr_file_existed {
                        let _ = fs::remove_file(&qr_file);
                    }
                    return Err(restore_failed_error());
                }
                source_written_before_move = true;
            }
        }

        #[cfg(windows)]
        let recycled_attrs = crate::trash::take_readonly_for_move(trashed_path);
        let moved = (|| -> Result<(String, String, i64, i64), CommandError> {
            let _storage = self.lock_storage();
            let dest_dir = ensure_restore_dir(&session, &parent_rel)?;
            let published = fsops::move_into_dir(trashed_path, &dest_dir, &original_filename)
                .map_err(|_| restore_failed_error())?;
            let restored_rel_path =
                rel_from_vault(&session, &published.path).ok_or_else(restore_failed_error)?;
            let restored_filename = basename(&restored_rel_path).to_string();
            let meta = fs::symlink_metadata(&published.path).map_err(|_| restore_failed_error())?;
            let restored_bytes = meta.len() as i64;
            let restored_mtime_ms = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as i64)
                .unwrap_or(record.row.mtime_ms);
            Ok((
                restored_rel_path,
                restored_filename,
                restored_bytes,
                restored_mtime_ms,
            ))
        })();
        let (restored_rel_path, restored_filename, restored_bytes, restored_mtime_ms) = match moved
        {
            Ok(moved) => moved,
            Err(error) => {
                #[cfg(windows)]
                crate::trash::put_attributes_back(trashed_path, recycled_attrs);
                if money_written_before_move && !money_file_existed {
                    let _ = crate::money::remove(&session.root, &record.row.sha256);
                }
                if restore_qr_bytes && !qr_file_existed {
                    let _ = fs::remove_file(&qr_file);
                }
                if source_written_before_move && !source_file_existed {
                    let _ = fs::remove_file(&source_file);
                }
                return Err(error);
            }
        };
        #[cfg(windows)]
        {
            let restored_path = join_rel(&session.root, &restored_rel_path);
            crate::trash::put_attributes_back(&restored_path, recycled_attrs);
            crate::trash::remove_recycle_metadata(trashed_path);
        }
        if !parent_existed && crate::vault::is_year_dir_rel(&parent_rel) {
            self.mark_session_created_year_dir(&session, &parent_rel);
        }

        let restored_name = if restored_filename == original_filename {
            "original"
        } else {
            "changed"
        }
        .to_string();
        let was_reading =
            record.was_reading || matches!(record.row.ocr_state.as_str(), "queued" | "running");
        let ocr_text = metadata::read_ocr_record(&session.root, &record.row.sha256)
            .ok()
            .flatten()
            .map(|saved| {
                if matches!(saved.state.as_str(), "done" | "partial") {
                    saved.text
                } else {
                    String::new()
                }
            })
            .unwrap_or_default();

        let mut restored_row = record.row.clone();
        restored_row.vault_rel_path = restored_rel_path.clone();
        restored_row.bytes = restored_bytes;
        restored_row.mtime_ms = restored_mtime_ms;
        restored_row.ext = Path::new(&restored_rel_path)
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if was_reading {
            restored_row.ocr_state = "queued".to_string();
            restored_row.ocr_engine = None;
        }
        if let Ok(Some(mut saved)) = metadata::read_metadata(&session.root, &record.row.sha256) {
            restored_row.store_text = saved.store.clone();
            restored_row.item_text = saved.item.clone();
            restored_row.date_text = saved.date.clone();
            restored_row.due_date = saved.due_date.clone();
            restored_row.reminder_note = saved.reminder_note.clone();
            restored_row.state = Some(saved.state.clone());
            restored_row.snoozed_until = saved.snoozed_until.clone();
            restored_row.rotated_deg = saved.rotation_deg();
            if restored_row.shelf.is_some() {
                restored_row.filed_at_us = saved.filed_at_us.or(record.row.filed_at_us);
            }
            if !metadata::same_rel_path(&saved.last_known_rel_path, &restored_rel_path) {
                saved.last_known_rel_path = restored_rel_path.clone();
                let _ = metadata::write_metadata(&session.root, &saved);
            }
        }

        if restore_money_bytes {
            if let Ok(Some(mut kept)) = crate::money::read(&session.root, &record.row.sha256) {
                if !metadata::same_rel_path(&kept.last_known_rel_path, &restored_rel_path) {
                    kept.last_known_rel_path = restored_rel_path.clone();
                    // The paper is already back, so a failed path update is
                    // not a failed Undo. The next start repairs the path.
                    let _ = crate::money::restore(&session.root, &kept);
                }
            }
            if let Some(key) = restore_shop_key.as_deref() {
                let answer_after = crate::money::remembered_shop_currency(&session.root, key);
                if restore_answer_before != answer_after {
                    crate::money_backfill::notify_shop_answer(
                        &session.root,
                        restore_shop.as_deref(),
                        answer_after.as_deref(),
                    );
                }
            }
        }
        if restore_qr_bytes {
            if let Ok(Some(mut kept)) = crate::qr::read_record(&session.root, &record.row.sha256) {
                if !metadata::same_rel_path(&kept.last_known_rel_path, &restored_rel_path) {
                    kept.last_known_rel_path = restored_rel_path.clone();
                    let _ = crate::qr::write_record(&session.root, &kept);
                }
            }
        }
        if restored_borrowed_money || restored_borrowed_qr || restored_borrowed_source {
            self.clear_borrowed_removed_record_bytes(&session.root, &record.row.sha256, id);
        }
        if !super::take_fail_next_index_update() {
            let _ = session.db.restore_removed_row(&restored_row, &ocr_text);
            let _ = crate::search::refresh_qr_search_row(&session.root, &session.db, id);
        }
        if let Some(shelf) = restored_row.shelf.as_deref() {
            if let Some(year) = restored_row.year {
                self.remember_own_filing(shelf, year, &restored_filename);
            }
            if let Some(title) = record.last_filed_title.as_deref() {
                self.set_last_filed_title(shelf, title);
            }
        }
        if was_reading {
            session
                .queue
                .enqueue(vec![join_rel(&session.root, &restored_rel_path)]);
        }
        self.forget_removed(id);
        self.clear_older_undo_for_action(id);

        let fresh = match session.db.file_by_id(id) {
            Ok(Some(row)) => row,
            _ => restored_row,
        };
        let view = super::files::file_view(&session, &fresh);
        drop(_content_gate);
        drop(gate);
        Ok(UndoResult {
            file: view,
            restored_name,
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::trash_failed_file_is_gone;
    use std::fs;
    use std::io::ErrorKind;

    #[test]
    fn trash_failed_unreadable_paths_are_not_proved_gone() {
        let temp = tempfile::tempdir().expect("temp folder");
        let blocker = temp.path().join("blocker");
        fs::write(&blocker, b"not a folder").expect("blocker file");
        let blocked = blocker.join("paper.pdf");
        let error = fs::symlink_metadata(&blocked).expect_err("metadata is blocked");
        assert_ne!(error.kind(), ErrorKind::NotFound);
        assert!(!trash_failed_file_is_gone(&blocked));
        assert!(trash_failed_file_is_gone(&temp.path().join("missing.pdf")));
    }
}

fn shared(state: &State<'_, Arc<AppState>>) -> Arc<AppState> {
    Arc::clone(state.inner())
}

#[tauri::command]
pub async fn removal_check(
    state: State<'_, Arc<AppState>>,
    id: i64,
) -> Result<RemovalCheck, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.removal_check(id))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn remove_file(
    state: State<'_, Arc<AppState>>,
    id: i64,
) -> Result<RemoveResult, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.remove_file(id))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn restore_removed(
    state: State<'_, Arc<AppState>>,
    id: i64,
) -> Result<UndoResult, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.restore_removed(id))
        .await
        .map_err(|_| CommandError::internal())?
}
