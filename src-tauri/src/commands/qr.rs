//! QR picture commands: open, image, open link, labels, keep/not code, and
//! the shared Undo for those actions. Pictures are always read again; saved
//! records never hold secrets.

use super::files::{
    apply_rotation, basename, capped_image, encode_png, enqueue_after_move, ensure_real_folders,
    existing_vault_file, file_view, map_move_error, move_trying_exact_name, rel_path_to_abs,
    resolve_row,
};
use super::{AppState, CommandError, QrUndoRecord, UndoResult, VaultSession};
use crate::db::FileRow;
use crate::decode::{self, DecodeError};
use crate::fsops::{self, EntryKind};
use crate::metadata;
use crate::qr::{self, Marks, QrKind, QrRecord, QrStoreError, Secret};
use crate::qr_detect::{check_codes, detect_codes, CodeCheck, DetectedCode};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::State;

const UNREADABLE_PICTURE: &str = "This code picture couldn't be opened.";
const MISSING_PICTURE: &str = "This code picture isn't in your Vault any more.";
const LABEL_SECRET_REFUSED: &str = "A name can't include something secret from this code.";
const RECORD_UNREADABLE: &str = "This code's saved details couldn't be read. Nothing was changed.";
const RECORD_FAILED: &str = "This code's saved details couldn't be saved. Nothing was changed.";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct QrBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Shapes match `src/features/qr/types.ts`; names stay snake_case as saved
/// records do.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct QrLinkFlags {
    pub not_https: bool,
    pub lookalike_letters: bool,
    pub user_info_before_host: bool,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QrLinkPreview {
    pub address: String,
    pub host: String,
    pub flags: QrLinkFlags,
}

impl fmt::Debug for QrLinkPreview {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("QrLinkPreview")
            .field("address", &"[link hidden]")
            .field("host", &self.host)
            .field("flags", &self.flags)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QrFound {
    #[serde(rename = "box")]
    pub r#box: QrBox,
    pub kind: QrKind,
    pub person_label: Option<String>,
    pub app_label: Option<String>,
    pub masked_details: Vec<String>,
    pub marks: Marks,
    pub link: Option<QrLinkPreview>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QrOpened {
    pub id: i64,
    pub codes: Vec<QrFound>,
}

fn picture_not_found() -> CommandError {
    CommandError::new("notFound", MISSING_PICTURE)
}

fn map_decode_error(error: DecodeError) -> CommandError {
    match error {
        DecodeError::HeicUnavailable => {
            CommandError::new("heicUnavailable", &DecodeError::HeicUnavailable.to_string())
        }
        DecodeError::TooLarge | DecodeError::TooManyPixels => {
            CommandError::new("tooLarge", "This file is too large to show.")
        }
        DecodeError::Io
        | DecodeError::UnsupportedFormat
        | DecodeError::InvalidImage
        | DecodeError::ZeroSize => CommandError::new("unreadable", UNREADABLE_PICTURE),
    }
}

fn map_record_error(error: &QrStoreError) -> CommandError {
    match error {
        QrStoreError::Corrupt { .. }
        | QrStoreError::UnsupportedVersion { .. }
        | QrStoreError::InvalidHash
        | QrStoreError::InvalidPath { .. }
        | QrStoreError::InvalidField { .. }
        | QrStoreError::TooLarge { .. } => CommandError::new("recordUnreadable", RECORD_UNREADABLE),
        _ => CommandError::new("recordFailed", RECORD_FAILED),
    }
}

fn load_oriented_picture(
    path: &Path,
    rotated_deg: i32,
) -> Result<image::DynamicImage, CommandError> {
    let image = decode::decode_image(path).map_err(map_decode_error)?;
    Ok(apply_rotation(image, rotated_deg))
}

fn present_qr_candidates(
    session: &VaultSession,
    sha256: &str,
) -> Result<Vec<(FileRow, PathBuf)>, CommandError> {
    if !metadata::is_valid_sha256(sha256) {
        return Err(picture_not_found());
    }
    let rows = session
        .db
        .files_by_sha(sha256)
        .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
    let mut found = Vec::new();
    for row in rows {
        if !qr::is_qr_rel_path(&row.vault_rel_path) {
            continue;
        }
        let Ok(path) = existing_vault_file(session, &row.vault_rel_path) else {
            continue;
        };
        let Ok(digest) = fsops::sha256_file(&path) else {
            continue;
        };
        if digest == sha256 {
            found.push((row, path));
        }
    }
    Ok(found)
}

fn find_picture_by_sha(
    session: &VaultSession,
    sha256: &str,
    preferred_rel_path: Option<&str>,
) -> Result<(FileRow, PathBuf), CommandError> {
    let candidates = present_qr_candidates(session, sha256)?;
    if let Some(preferred) = preferred_rel_path {
        if let Some(found) = candidates
            .iter()
            .find(|(row, _)| row.vault_rel_path == preferred)
        {
            return Ok(found.clone());
        }
    }
    candidates.into_iter().next().ok_or_else(picture_not_found)
}

fn verified_file_for_row(session: &VaultSession, row: &FileRow) -> Result<PathBuf, CommandError> {
    let path = existing_vault_file(session, &row.vault_rel_path)?;
    if fsops::is_cloud_placeholder(&path).unwrap_or(false) {
        return Err(CommandError::new(
            "notDownloaded",
            "This picture isn't downloaded yet. Download it and try again.",
        ));
    }
    let digest = fsops::sha256_file(&path)
        .map_err(|_| CommandError::new("fileChanged", "This picture changed outside Ligpit."))?;
    if digest != row.sha256 {
        return Err(CommandError::new(
            "fileChanged",
            "This picture changed outside Ligpit, so it was read again. Try again.",
        ));
    }
    Ok(path)
}

fn code_box(corners: &[[f32; 2]; 4]) -> QrBox {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for corner in corners {
        min_x = min_x.min(corner[0]);
        min_y = min_y.min(corner[1]);
        max_x = max_x.max(corner[0]);
        max_y = max_y.max(corner[1]);
    }
    if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
        return QrBox {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
    }
    let x = min_x.clamp(0.0, 1.0);
    let y = min_y.clamp(0.0, 1.0);
    QrBox {
        x,
        y,
        width: (max_x - min_x).clamp(0.0, 1.0 - x),
        height: (max_y - min_y).clamp(0.0, 1.0 - y),
    }
}

fn found_code(code: &DetectedCode) -> QrFound {
    let understanding = qr::understand(code.payload.expose());
    let link = understanding.link.map(|preview| QrLinkPreview {
        address: preview.address,
        host: preview.host,
        flags: QrLinkFlags {
            not_https: preview.flags.not_https,
            lookalike_letters: preview.flags.lookalike_letters,
            user_info_before_host: preview.flags.user_info_before_host,
        },
    });
    QrFound {
        r#box: code_box(&code.corners),
        kind: understanding.kind,
        person_label: understanding.person_label,
        app_label: understanding.app_label,
        masked_details: understanding.masked_details,
        marks: understanding.marks,
        link,
    }
}

fn code_secrets_from_codes(codes: &[DetectedCode]) -> Vec<Secret> {
    let mut secrets = Vec::new();
    for code in codes {
        secrets.extend(qr::code_secrets(code.payload.expose()));
    }
    secrets
}

fn prepare_qr_dirs(root: &Path, rel_dir: &str) -> Result<Vec<String>, CommandError> {
    let mut current = String::new();
    let mut missing = Vec::new();
    for part in rel_dir.split('/').filter(|part| !part.is_empty()) {
        if !current.is_empty() {
            current.push('/');
        }
        current.push_str(part);
        match fsops::entry_kind_no_follow(&root.join(&current)) {
            Ok(Some(EntryKind::Dir)) => {}
            Ok(Some(_)) => {
                return Err(CommandError::new(
                    "moveFailed",
                    "A folder where this code belongs isn't a real folder.",
                ))
            }
            Ok(None) => missing.push(current.clone()),
            Err(_) => {
                return Err(CommandError::new(
                    "moveFailed",
                    "This code picture's folder couldn't be opened.",
                ))
            }
        }
    }
    ensure_real_folders(root, rel_dir).map_err(|error| map_move_error(&error))?;
    Ok(missing)
}

fn cleanup_created_dirs(root: &Path, created: &[String]) {
    for rel in created.iter().rev() {
        let _ = fs::remove_dir(root.join(rel));
    }
}

fn check_record_write_hook() -> Result<(), CommandError> {
    if super::take_fail_next_qr_record_write() {
        Err(CommandError::new("recordFailed", RECORD_FAILED))
    } else {
        Ok(())
    }
}

fn save_record(
    root: &Path,
    record: &QrRecord,
    created_dirs: &mut Vec<String>,
) -> Result<Vec<u8>, CommandError> {
    check_record_write_hook()?;
    let record_dirs = prepare_qr_dirs(root, ".ligpit/qr")?;
    created_dirs.extend(record_dirs);
    if let Err(error) = qr::write_record(root, record) {
        return Err(map_record_error(&error));
    }
    fs::read(qr::record_path(root, &record.sha256))
        .map_err(|_| CommandError::new("recordFailed", RECORD_FAILED))
}

fn restore_record_bytes(
    root: &Path,
    sha256: &str,
    previous: Option<&[u8]>,
) -> Result<(), CommandError> {
    restore_record_bytes_for_path(root, sha256, previous, None, None)
}

pub(crate) fn restore_record_bytes_for_path(
    root: &Path,
    sha256: &str,
    previous: Option<&[u8]>,
    intended_rel_path: Option<&str>,
    actual_rel_path: Option<&str>,
) -> Result<(), CommandError> {
    check_record_write_hook()?;
    let path = qr::record_path(root, sha256);
    match previous {
        Some(bytes) => {
            let adjusted = intended_rel_path
                .zip(actual_rel_path)
                .and_then(|(intended, actual)| {
                    if intended == actual {
                        return None;
                    }
                    let mut record: QrRecord = serde_json::from_slice(bytes).ok()?;
                    if record.last_known_rel_path != intended {
                        return None;
                    }
                    record.last_known_rel_path = actual.to_string();
                    Some(record)
                });
            match adjusted {
                Some(record) => {
                    let mut created = Vec::new();
                    prepare_qr_dirs(root, ".ligpit/qr")
                        .map(|dirs| created.extend(dirs))
                        .map_err(|_| CommandError::new("recordFailed", RECORD_FAILED))?;
                    let result =
                        qr::write_record(root, &record).map_err(|error| map_record_error(&error));
                    if result.is_err() {
                        cleanup_created_dirs(root, &created);
                    }
                    result
                }
                None => qr::restore_trashed_bytes(root, sha256, bytes)
                    .map_err(|error| map_record_error(&error)),
            }
        }
        None => match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(CommandError::new("recordFailed", RECORD_FAILED)),
        },
    }
}

fn record_written_matches(root: &Path, sha256: &str, written: Option<&[u8]>) -> bool {
    match fs::read(qr::record_path(root, sha256)).ok() {
        Some(current) => written.is_some_and(|bytes| {
            bytes == current.as_slice() || qr::records_unchanged_apart_from_sign_in(bytes, &current)
        }),
        None => written.is_none(),
    }
}

fn move_existing_qr(
    session: &VaultSession,
    old_path: &Path,
    old_rel: &str,
    target_dir_rel: &str,
    requested_name: &str,
    sha256: &str,
) -> Result<(String, Vec<String>), CommandError> {
    let created = prepare_qr_dirs(&session.root, target_dir_rel)?;
    let target_dir = rel_path_to_abs(&session.root, target_dir_rel);
    let published = match move_trying_exact_name(old_path, &target_dir, requested_name) {
        Ok(published) => published,
        Err(error) => {
            recover_failed_move(session, &error, old_path, old_rel, sha256);
            cleanup_created_dirs(&session.root, &created);
            return Err(map_move_error(&error));
        }
    };
    let new_rel = published
        .path
        .strip_prefix(&session.root)
        .map(|relative| {
            relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_else(|_| format!("{target_dir_rel}/{requested_name}"));
    if published.sha256 != sha256 {
        if matches!(
            fsops::entry_kind_no_follow(old_path),
            Ok(Some(EntryKind::File))
        ) {
            let _ = fsops::discard_published_file(&published.path, sha256);
        } else {
            let _ = rollback_qr_move(session, &new_rel, old_rel);
        }
        cleanup_created_dirs(&session.root, &created);
        return Err(CommandError::new(
            "fileChanged",
            "This picture changed while it was moved. Nothing was changed.",
        ));
    }
    Ok((new_rel, created))
}

fn relative_components(path: &Path, root: &Path) -> Option<String> {
    path.strip_prefix(root).ok().map(|relative| {
        relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/")
    })
}

fn recover_failed_move(
    session: &VaultSession,
    error: &fsops::FsError,
    source_path: &Path,
    source_rel: &str,
    sha256: &str,
) {
    let Some(published) = error.published_path() else {
        return;
    };
    if published == source_path {
        return;
    }
    if matches!(
        fsops::entry_kind_no_follow(source_path),
        Ok(Some(EntryKind::File))
    ) {
        let _ = fsops::discard_published_file(published, sha256);
        return;
    }
    if let Some(published_rel) = relative_components(published, &session.root) {
        let _ = rollback_qr_move(session, &published_rel, source_rel);
    }
}

fn rollback_qr_move(session: &VaultSession, current_rel: &str, previous_rel: &str) -> bool {
    let current_path = session.root.join(current_rel);
    let previous_name = basename(previous_rel);
    let previous_parent = previous_rel
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or("");
    let previous_dir = if previous_parent.is_empty() {
        session.root.clone()
    } else {
        rel_path_to_abs(&session.root, previous_parent)
    };
    if fsops::move_into_dir_exact(&current_path, &previous_dir, previous_name).is_ok() {
        return true;
    }
    move_trying_exact_name(&current_path, &previous_dir, previous_name).is_ok()
}

fn update_row_path(
    session: &VaultSession,
    row: &mut FileRow,
    new_rel_path: &str,
) -> Result<(), CommandError> {
    if super::take_fail_next_index_update() {
        return Err(CommandError::new(
            "indexFailed",
            "This code picture couldn't be added to Ligpit's list. Nothing was changed.",
        ));
    }
    row.vault_rel_path = new_rel_path.to_string();
    let changed = session.db.update_filed_row(row.id, row).map_err(|error| {
        CommandError::from_db(
            error,
            "This code picture's index entry couldn't be updated.",
        )
    })?;
    if !changed {
        return Err(CommandError::new(
            "indexFailed",
            "This code picture couldn't be added to Ligpit's list. Nothing was changed.",
        ));
    }
    Ok(())
}

impl AppState {
    pub fn qr_open(&self, sha256: &str) -> Result<QrOpened, CommandError> {
        let session = self.session()?;
        let _gates = self
            .acquire_sha_gates(&session.db, sha256)
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        let (row, path) = find_picture_by_sha(&session, sha256, None)?;
        let picture = load_oriented_picture(&path, row.rotated_deg)?;
        let codes = detect_codes(&picture).unwrap_or_default();
        Ok(QrOpened {
            id: row.id,
            codes: codes.iter().map(found_code).collect(),
        })
    }

    pub fn qr_image(
        &self,
        sha256: &str,
        max_px: u32,
    ) -> Result<super::files::PageImage, CommandError> {
        if max_px == 0 {
            return Err(CommandError::new(
                "invalidSize",
                "Choose a size between 1 and 3500 pixels.",
            ));
        }
        let cap = max_px.min(crate::pdf::MAX_RENDER_EDGE_PX);
        let session = self.session()?;
        let _gates = self
            .acquire_sha_gates(&session.db, sha256)
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        let (row, path) = find_picture_by_sha(&session, sha256, None)?;
        let picture = load_oriented_picture(&path, row.rotated_deg)?;
        let resized = capped_image(picture, cap);
        let width = resized.width();
        let height = resized.height();
        let bytes = encode_png(&resized)?;
        Ok(super::files::PageImage {
            bytes,
            width,
            height,
        })
    }

    fn qr_link_address(&self, sha256: &str, code: usize) -> Result<String, CommandError> {
        let session = self.session()?;
        let _gates = self
            .acquire_sha_gates(&session.db, sha256)
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        let (row, path) = find_picture_by_sha(&session, sha256, None)?;
        let picture = load_oriented_picture(&path, row.rotated_deg)?;
        let codes = detect_codes(&picture)
            .map_err(|_| CommandError::new("invalidLink", "That link isn't available."))?;
        let detected = codes
            .get(code)
            .ok_or_else(|| CommandError::new("invalidLink", "That link isn't available."))?;
        let understanding = qr::understand(detected.payload.expose());
        let link = understanding
            .link
            .ok_or_else(|| CommandError::new("invalidLink", "That link isn't available."))?;
        let lower = link.address.to_ascii_lowercase();
        let http = lower.starts_with("http://") || lower.starts_with("https://");
        if link.host.is_empty() || !http || link.address.chars().any(char::is_control) {
            return Err(CommandError::new(
                "invalidLink",
                "That link isn't available.",
            ));
        }
        Ok(link.address)
    }

    pub fn qr_open_link_with<E>(
        &self,
        sha256: &str,
        code: usize,
        open: impl FnOnce(&str) -> Result<(), E>,
    ) -> Result<(), CommandError> {
        let address = self.qr_link_address(sha256, code)?;
        open(&address).map_err(|_| {
            CommandError::new(
                "openFailed",
                "Couldn't open your browser. You can copy the address.",
            )
        })
    }

    pub fn qr_set_labels(
        &self,
        sha256: &str,
        kind: QrKind,
        person_label: Option<&str>,
        app_label: Option<&str>,
    ) -> Result<QrRecord, CommandError> {
        let session = self.session()?;
        if !metadata::is_valid_sha256(sha256) {
            return Err(picture_not_found());
        }
        let _gates = self
            .acquire_sha_gates(&session.db, sha256)
            .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?;
        self.ensure_session_current(&session)?;
        let record = match qr::read_record(&session.root, sha256) {
            Ok(Some(record)) => record,
            Ok(None) => {
                return Err(CommandError::new(
                    "notFound",
                    "This code's saved details are missing.",
                ))
            }
            Err(error) => return Err(map_record_error(&error)),
        };
        let previous_record = fs::read(qr::record_path(&session.root, sha256))
            .map_err(|_| CommandError::new("recordUnreadable", RECORD_UNREADABLE))?;
        let (row, path) =
            find_picture_by_sha(&session, sha256, Some(record.last_known_rel_path.as_str()))?;
        let verified_path = verified_file_for_row(&session, &row)?;
        if verified_path != path {
            return Err(CommandError::new(
                "fileChanged",
                "This picture changed outside Ligpit.",
            ));
        }
        let person_label = qr::normalize_manual_label(person_label).map_err(|_| {
            CommandError::new(
                "invalidLabel",
                "Enter a shorter name without hidden characters.",
            )
        })?;
        let app_label = qr::normalize_manual_label(app_label).map_err(|_| {
            CommandError::new(
                "invalidLabel",
                "Enter a shorter name without hidden characters.",
            )
        })?;
        let picture = load_oriented_picture(&path, row.rotated_deg)?;
        let picture_check = check_codes(&picture);
        let picture_codes: &[DetectedCode] = match &picture_check {
            CodeCheck::Codes(codes) => codes,
            CodeCheck::NoCodes | CodeCheck::CouldNotCheck(_) => &[],
        };
        let secrets = code_secrets_from_codes(picture_codes);
        let labels = [person_label.as_deref(), app_label.as_deref()];
        if labels
            .iter()
            .flatten()
            .any(|label| qr::text_contains_secret(label, &secrets))
        {
            return Err(CommandError::new("invalidLabel", LABEL_SECRET_REFUSED));
        }
        let old_rel = row.vault_rel_path.clone();
        let extension = Path::new(&old_rel)
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        let new_name =
            qr::suggested_file_name(person_label.as_deref(), app_label.as_deref(), &extension);
        let target_dir = format!("{}/{}", qr::QR_CODES_FOLDER, qr::kind_folder_name(kind));
        let target_rel = format!("{target_dir}/{new_name}");
        let mut new_record = record.clone();
        new_record.kind = kind;
        new_record.person_label = person_label;
        new_record.app_label = app_label;
        if new_record.contains_sign_in_code.is_none() {
            new_record.contains_sign_in_code = match &picture_check {
                CodeCheck::Codes(codes) => Some(qr::codes_contain_sign_in(codes)),
                CodeCheck::NoCodes => Some(false),
                CodeCheck::CouldNotCheck(_) => None,
            };
        }
        let sign_in_changed = new_record.contains_sign_in_code != record.contains_sign_in_code;
        let same_fields = new_record.kind == record.kind
            && new_record.person_label == record.person_label
            && new_record.app_label == record.app_label;
        if same_fields && target_rel == old_rel && !sign_in_changed {
            return Ok(record);
        }

        let mut current_rel = old_rel.clone();
        let mut created_dirs = Vec::new();
        let mut moved = false;
        if !metadata::same_rel_path(&old_rel, &target_rel) {
            let (moved_rel, dirs) =
                move_existing_qr(&session, &path, &old_rel, &target_dir, &new_name, sha256)?;
            created_dirs = dirs;
            current_rel = moved_rel;
            moved = true;
        }
        new_record.last_known_rel_path = current_rel.clone();
        let written_record = match save_record(&session.root, &new_record, &mut created_dirs) {
            Ok(bytes) => bytes,
            Err(error) => {
                if moved {
                    rollback_qr_move(&session, &current_rel, &old_rel);
                }
                cleanup_created_dirs(&session.root, &created_dirs);
                return Err(error);
            }
        };
        let mut updated_row = row.clone();
        if let Err(error) = update_row_path(&session, &mut updated_row, &current_rel) {
            let _ = restore_record_bytes(&session.root, sha256, Some(&previous_record));
            if moved {
                rollback_qr_move(&session, &current_rel, &old_rel);
            }
            cleanup_created_dirs(&session.root, &created_dirs);
            return Err(error);
        }
        if moved {
            enqueue_after_move(&session, &old_rel, &current_rel);
        }
        let _ = crate::search::refresh_qr_search_row(&session.root, &session.db, row.id);
        self.record_qr_undo(QrUndoRecord {
            vault_root: session.root.clone(),
            id: row.id,
            sequence: 0,
            previous_row: row,
            current_row: updated_row,
            previous_record: Some(previous_record),
            written_record: Some(written_record),
            record_touched: true,
            created_dirs,
        });
        Ok(new_record)
    }

    pub fn qr_keep(&self, id: i64) -> Result<super::files::FileView, CommandError> {
        let _gate = self.acquire_file_gate(id);
        let session = self.session()?;
        let row = resolve_row(&session, id)?;
        let _content_gate = self.acquire_content_gate(&row.sha256);
        self.ensure_session_current(&session)?;
        if qr::is_qr_rel_path(&row.vault_rel_path) {
            return Err(CommandError::new(
                "alreadyKept",
                "This picture is already in QR Codes.",
            ));
        }
        let in_inbox = row
            .vault_rel_path
            .split('/')
            .next()
            .is_some_and(|first| first.eq_ignore_ascii_case("Inbox"));
        if !in_inbox || row.shelf.is_some() || row.year.is_some() {
            return Err(CommandError::new(
                "notInInbox",
                "Only a picture on your desk can go to QR Codes. A filed paper stays filed.",
            ));
        }
        if !super::files::is_image_ext_for_qr(&row.ext) {
            return Err(CommandError::new(
                "notPicture",
                "Only pictures can go to QR Codes.",
            ));
        }
        let path = verified_file_for_row(&session, &row)?;
        let existing_record = match qr::read_record(&session.root, &row.sha256) {
            Ok(record) => record,
            Err(error) => return Err(map_record_error(&error)),
        };
        let previous_record = match &existing_record {
            Some(_) => Some(
                fs::read(qr::record_path(&session.root, &row.sha256))
                    .map_err(|_| CommandError::new("recordUnreadable", RECORD_UNREADABLE))?,
            ),
            None => None,
        };
        let filename = basename(&row.vault_rel_path).to_string();
        let mut record = match existing_record {
            Some(record) => record,
            None => {
                let picture = load_oriented_picture(&path, row.rotated_deg)?;
                let check = check_codes(&picture);
                let codes: &[DetectedCode] = match &check {
                    CodeCheck::Codes(codes) => codes,
                    CodeCheck::NoCodes | CodeCheck::CouldNotCheck(_) => &[],
                };
                let understanding = qr::understanding_for_codes(codes);
                let placeholder_rel = format!(
                    "{}/{}/{}",
                    qr::QR_CODES_FOLDER,
                    qr::kind_folder_name(
                        understanding
                            .as_ref()
                            .map(|u| u.kind)
                            .unwrap_or(QrKind::Other)
                    ),
                    filename
                );
                match understanding {
                    Some(understanding) => {
                        let mut record = understanding.record(&row.sha256, placeholder_rel);
                        record.contains_sign_in_code = Some(qr::codes_contain_sign_in(codes));
                        record
                    }
                    None => QrRecord {
                        version: qr::QR_RECORD_VERSION,
                        sha256: row.sha256.clone(),
                        last_known_rel_path: placeholder_rel,
                        kind: QrKind::Other,
                        person_label: None,
                        app_label: None,
                        masked_details: Vec::new(),
                        marks: Marks::default(),
                        contains_sign_in_code: match &check {
                            CodeCheck::NoCodes => Some(false),
                            CodeCheck::Codes(_) | CodeCheck::CouldNotCheck(_) => None,
                        },
                    },
                }
            }
        };
        let kind_folder = qr::kind_folder_name(record.kind);
        let target_dir = format!("{}/{}", qr::QR_CODES_FOLDER, kind_folder);
        let (new_rel, mut created_dirs) = move_existing_qr(
            &session,
            &path,
            &row.vault_rel_path,
            &target_dir,
            &filename,
            &row.sha256,
        )?;
        record.last_known_rel_path = new_rel.clone();
        let written_record = match save_record(&session.root, &record, &mut created_dirs) {
            Ok(bytes) => bytes,
            Err(error) => {
                rollback_qr_move(&session, &new_rel, &row.vault_rel_path);
                cleanup_created_dirs(&session.root, &created_dirs);
                return Err(error);
            }
        };
        let mut updated_row = row.clone();
        if let Err(error) = update_row_path(&session, &mut updated_row, &new_rel) {
            let _ = restore_record_bytes(&session.root, &row.sha256, previous_record.as_deref());
            rollback_qr_move(&session, &new_rel, &row.vault_rel_path);
            cleanup_created_dirs(&session.root, &created_dirs);
            return Err(error);
        }
        enqueue_after_move(&session, &row.vault_rel_path, &new_rel);
        let _ = crate::search::refresh_qr_search_row(&session.root, &session.db, id);
        self.record_qr_undo(QrUndoRecord {
            vault_root: session.root.clone(),
            id,
            sequence: 0,
            previous_row: row.clone(),
            current_row: updated_row.clone(),
            previous_record,
            written_record: Some(written_record),
            record_touched: true,
            created_dirs,
        });
        Ok(file_view(&session, &updated_row))
    }

    pub fn qr_not_code(&self, id: i64) -> Result<super::files::FileView, CommandError> {
        let _gate = self.acquire_file_gate(id);
        let session = self.session()?;
        let row = resolve_row(&session, id)?;
        let _content_gate = self.acquire_content_gate(&row.sha256);
        self.ensure_session_current(&session)?;
        if !qr::is_qr_rel_path(&row.vault_rel_path) || row.shelf.is_some() || row.year.is_some() {
            return Err(CommandError::new(
                "notInQrCodes",
                "This picture isn't filed under QR Codes.",
            ));
        }
        let path = verified_file_for_row(&session, &row)?;
        let filename = basename(&row.vault_rel_path).to_string();
        let record_state = qr::read_record(&session.root, &row.sha256);
        let previous_record = match &record_state {
            Ok(Some(_)) => Some(
                fs::read(qr::record_path(&session.root, &row.sha256))
                    .map_err(|_| CommandError::new("recordUnreadable", RECORD_UNREADABLE))?,
            ),
            _ => None,
        };
        let has_other_copy = super::remove::another_copy_may_need_records(
            &session,
            &row.vault_rel_path,
            row.bytes.max(0) as u64,
            &row.sha256,
        );
        let record_removable = matches!(record_state, Ok(Some(_))) && !has_other_copy;
        let (new_rel, created_dirs) = move_existing_qr(
            &session,
            &path,
            &row.vault_rel_path,
            "Inbox",
            &filename,
            &row.sha256,
        )?;
        if record_removable {
            if let Err(error) = check_record_write_hook() {
                rollback_qr_move(&session, &new_rel, &row.vault_rel_path);
                cleanup_created_dirs(&session.root, &created_dirs);
                return Err(error);
            }
            if let Err(error) = restore_record_bytes(&session.root, &row.sha256, None) {
                rollback_qr_move(&session, &new_rel, &row.vault_rel_path);
                cleanup_created_dirs(&session.root, &created_dirs);
                return Err(error);
            }
        }
        let mut updated_row = row.clone();
        if let Err(error) = update_row_path(&session, &mut updated_row, &new_rel) {
            if record_removable {
                let _ =
                    restore_record_bytes(&session.root, &row.sha256, previous_record.as_deref());
            }
            rollback_qr_move(&session, &new_rel, &row.vault_rel_path);
            cleanup_created_dirs(&session.root, &created_dirs);
            return Err(error);
        }
        enqueue_after_move(&session, &row.vault_rel_path, &new_rel);
        if record_removable {
            let _ = session.db.clear_qr_record_stamp(&row.sha256);
        }
        let _ = crate::search::refresh_qr_search_row(&session.root, &session.db, id);
        self.record_qr_undo(QrUndoRecord {
            vault_root: session.root.clone(),
            id,
            sequence: 0,
            previous_row: row.clone(),
            current_row: updated_row.clone(),
            previous_record,
            written_record: None,
            record_touched: record_removable,
            created_dirs,
        });
        Ok(file_view(&session, &updated_row))
    }
}

pub(crate) fn undo_qr_action(
    state: &AppState,
    session: &VaultSession,
    id: i64,
    record: &QrUndoRecord,
) -> Result<UndoResult, CommandError> {
    let _content_gate = state.acquire_content_gate(&record.previous_row.sha256);
    let current = session
        .db
        .file_by_id(id)
        .map_err(|error| CommandError::from_db(error, "The index couldn't be read."))?
        .ok_or_else(CommandError::undo_unavailable)?;
    let at_current =
        metadata::same_rel_path(&current.vault_rel_path, &record.current_row.vault_rel_path);
    let at_previous =
        metadata::same_rel_path(&current.vault_rel_path, &record.previous_row.vault_rel_path);
    if current.sha256 != record.previous_row.sha256 || !(at_current || at_previous) {
        return Err(CommandError::undo_unavailable());
    }
    let current_rel = current.vault_rel_path.clone();
    let current_path = existing_vault_file(session, &current_rel).map_err(|error| {
        if error.code == "vaultMissing" {
            error
        } else {
            CommandError::undo_unavailable()
        }
    })?;
    if fsops::is_cloud_placeholder(&current_path).unwrap_or(false) {
        return Err(CommandError::new(
            "notDownloaded",
            "This picture isn't downloaded yet. Download it and try again.",
        ));
    }
    let digest = fsops::sha256_file(&current_path).map_err(|error| {
        if error.is_sharing_violation() {
            map_move_error(&error)
        } else {
            CommandError::undo_unavailable()
        }
    })?;
    if digest != record.previous_row.sha256 {
        return Err(CommandError::undo_unavailable());
    }
    if record.record_touched
        && !record_written_matches(
            &session.root,
            &record.previous_row.sha256,
            record.written_record.as_deref(),
        )
    {
        return Err(CommandError::undo_unavailable());
    }
    let restore_rel = record.previous_row.vault_rel_path.clone();
    let restore_parent = restore_rel
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or("");
    let restore_name = basename(&restore_rel);
    let restore_dir = if restore_parent.is_empty() {
        session.root.clone()
    } else {
        rel_path_to_abs(&session.root, restore_parent)
    };
    let restore_created = prepare_qr_dirs(&session.root, restore_parent).map_err(|_| {
        CommandError::new("moveFailed", "This code picture couldn't be moved back.")
    })?;
    let published = match move_trying_exact_name(&current_path, &restore_dir, restore_name) {
        Ok(published) => published,
        Err(error) => {
            recover_failed_move(
                session,
                &error,
                &current_path,
                &current_rel,
                &record.previous_row.sha256,
            );
            cleanup_created_dirs(&session.root, &restore_created);
            return Err(if error.is_sharing_violation() {
                map_move_error(&error)
            } else {
                CommandError::new("moveFailed", "This code picture couldn't be moved back.")
            });
        }
    };
    let restored_rel = published
        .path
        .strip_prefix(&session.root)
        .map(|relative| {
            relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_else(|_| format!("{restore_parent}/{restore_name}"));
    let restored_filename = basename(&restored_rel).to_string();
    if record.record_touched {
        if let Err(error) = restore_record_bytes_for_path(
            &session.root,
            &record.previous_row.sha256,
            record.previous_record.as_deref(),
            Some(&record.previous_row.vault_rel_path),
            Some(&restored_rel),
        ) {
            rollback_qr_move(session, &restored_rel, &current_rel);
            cleanup_created_dirs(&session.root, &restore_created);
            return Err(error);
        }
    }
    let mut updated_row = record.previous_row.clone();
    updated_row.vault_rel_path = restored_rel.clone();
    if let Err(error) = update_row_path(session, &mut updated_row, &restored_rel) {
        if record.record_touched {
            let _ = restore_record_bytes(
                &session.root,
                &record.previous_row.sha256,
                record.written_record.as_deref(),
            );
        }
        rollback_qr_move(session, &restored_rel, &current_rel);
        cleanup_created_dirs(&session.root, &restore_created);
        return Err(error);
    }
    cleanup_created_dirs(&session.root, &record.created_dirs);
    enqueue_after_move(session, &current_rel, &restored_rel);
    let _ = crate::search::refresh_qr_search_row(&session.root, &session.db, id);
    state.forget_qr_undo(id);
    state.clear_older_undo_for_action(id);
    let restored_name = if restored_filename == restore_name {
        "original"
    } else {
        "changed"
    }
    .to_string();
    Ok(UndoResult {
        file: file_view(session, &updated_row),
        restored_name,
    })
}

fn shared(state: &State<'_, Arc<AppState>>) -> Arc<AppState> {
    Arc::clone(state.inner())
}

#[tauri::command]
pub async fn qr_open(
    state: State<'_, Arc<AppState>>,
    sha256: String,
) -> Result<QrOpened, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.qr_open(&sha256))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn qr_image(
    state: State<'_, Arc<AppState>>,
    sha256: String,
    max_px: u32,
) -> Result<tauri::ipc::Response, CommandError> {
    let state = shared(&state);
    let image = tauri::async_runtime::spawn_blocking(move || state.qr_image(&sha256, max_px))
        .await
        .map_err(|_| CommandError::internal())??;
    Ok(tauri::ipc::Response::new(image.bytes))
}

#[tauri::command]
pub async fn qr_open_link(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    sha256: String,
    code: usize,
) -> Result<(), CommandError> {
    use tauri_plugin_opener::OpenerExt;

    let state = shared(&state);
    let address = tauri::async_runtime::spawn_blocking(move || {
        state.qr_open_link_with(&sha256, code, |address| {
            app.opener().open_url(address, None::<&str>).map_err(|_| ())
        })
    })
    .await
    .map_err(|_| CommandError::internal())?;
    address
}

#[tauri::command]
pub async fn qr_set_labels(
    state: State<'_, Arc<AppState>>,
    sha256: String,
    kind: QrKind,
    person_label: Option<String>,
    app_label: Option<String>,
) -> Result<QrRecord, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || {
        state.qr_set_labels(&sha256, kind, person_label.as_deref(), app_label.as_deref())
    })
    .await
    .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn qr_keep(
    state: State<'_, Arc<AppState>>,
    id: i64,
) -> Result<super::files::FileView, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.qr_keep(id))
        .await
        .map_err(|_| CommandError::internal())?
}

#[tauri::command]
pub async fn qr_not_code(
    state: State<'_, Arc<AppState>>,
    id: i64,
) -> Result<super::files::FileView, CommandError> {
    let state = shared(&state);
    tauri::async_runtime::spawn_blocking(move || state.qr_not_code(id))
        .await
        .map_err(|_| CommandError::internal())?
}
