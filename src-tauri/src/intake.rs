//! Local file intake: source checks, safe copies into Inbox and the first-photo warm-up.

use crate::decode;
use crate::fsops::{self, FsError, PublishedFile};
use crate::metadata;
use crate::ocr::{self, OcrEngine};
use crate::paths;
use image::{DynamicImage, Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// File name of the app-data marker recording which app version warmed up OCR.
pub const WARMUP_MARKER_FILE: &str = "ocr-warmup.txt";

/// File endings Ligpit reads and keeps in suggested names.
pub const ACCEPTED_EXTENSIONS: &[&str] =
    &["pdf", "jpg", "jpeg", "png", "webp", "tif", "tiff", "heic"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportStatus {
    Imported,
    Duplicate,
    AlreadyInVault,
    NotAdded,
}

/// One per-path result returned by `import_paths`. Every input path gets one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedFile {
    pub source_name: String,
    pub status: ImportStatus,
    pub path: Option<String>,
    pub duplicate_of: Option<String>,
    pub sha256: Option<String>,
    pub bytes: Option<u64>,
    pub id: Option<i64>,
    pub code: Option<String>,
    pub message: Option<String>,
    /// True when this picture was mainly a QR code and went to QR Codes.
    pub in_qr_codes: bool,
}

impl ImportedFile {
    pub(crate) fn imported(source_name: String) -> Self {
        Self {
            source_name,
            status: ImportStatus::Imported,
            path: None,
            duplicate_of: None,
            sha256: None,
            bytes: None,
            id: None,
            code: None,
            message: None,
            in_qr_codes: false,
        }
    }

    pub(crate) fn not_added(source_name: String, code: &str, message: &str) -> Self {
        Self {
            source_name,
            status: ImportStatus::NotAdded,
            path: None,
            duplicate_of: None,
            sha256: None,
            bytes: None,
            id: None,
            code: Some(code.to_string()),
            message: Some(message.to_string()),
            in_qr_codes: false,
        }
    }

    pub(crate) fn duplicate(
        source_name: String,
        path: String,
        sha256: String,
        bytes: u64,
        id: i64,
    ) -> Self {
        Self {
            source_name,
            status: ImportStatus::Duplicate,
            duplicate_of: Some(path.clone()),
            path: Some(path),
            sha256: Some(sha256),
            bytes: Some(bytes),
            id: Some(id),
            code: None,
            message: Some("This file is already in your Vault.".to_string()),
            in_qr_codes: false,
        }
    }

    pub(crate) fn already_in_vault(source_name: String, path: String) -> Self {
        Self {
            source_name,
            status: ImportStatus::AlreadyInVault,
            path: Some(path),
            duplicate_of: None,
            sha256: None,
            bytes: None,
            id: None,
            code: None,
            message: Some("This file is already in your Vault.".to_string()),
            in_qr_codes: false,
        }
    }
}

pub(crate) struct SourceCheck {
    pub source_name: String,
}

fn base_name(src: &Path) -> String {
    let name = src
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "file".to_string());
    paths::display_safe(&name)
}

/// File extensions Ligpit reads (PDF and image formats). Anything else is
/// listed by name but never sent to OCR.
pub fn is_accepted_extension(ext: &str) -> bool {
    ACCEPTED_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
}

/// Whether a readable ending is an image format rather than a PDF.
pub fn is_image_extension(ext: &str) -> bool {
    let lower = ext.to_ascii_lowercase();
    lower != "pdf" && ACCEPTED_EXTENSIONS.contains(&lower.as_str())
}

fn max_bytes_for_ext(ext: &str) -> u64 {
    if ext == "pdf" {
        ocr::MAX_INPUT_BYTES
    } else {
        decode::MAX_IMAGE_BYTES
    }
}

fn accepted_extension(src: &Path) -> Option<String> {
    let ext = src.extension()?.to_str()?.to_ascii_lowercase();
    ACCEPTED_EXTENSIONS.contains(&ext.as_str()).then_some(ext)
}

/// Checks a source path without opening it. Cloud placeholders are reported
/// before any read attempt so a not-downloaded file is never pulled down.
#[cfg(debug_assertions)]
fn is_marked_cloud_placeholder(src: &Path) -> bool {
    crate::vault::testing::is_marked_cloud_placeholder(src)
}

#[cfg(not(debug_assertions))]
fn is_marked_cloud_placeholder(_src: &Path) -> bool {
    false
}

fn is_cloud_placeholder(src: &Path) -> bool {
    is_marked_cloud_placeholder(src) || fsops::is_cloud_placeholder(src).unwrap_or(false)
}

pub(crate) fn check_import_source(src: &Path) -> Result<SourceCheck, Box<ImportedFile>> {
    let source_name = base_name(src);
    let reject = |source_name: String, code: &str, message: &str| {
        Err(Box::new(ImportedFile::not_added(
            source_name,
            code,
            message,
        )))
    };
    let kind = match fsops::entry_kind_no_follow(src) {
        Ok(Some(kind)) => kind,
        Ok(None) => return reject(source_name, "notFound", "This file isn't there any more."),
        Err(_) => return reject(source_name, "readFailed", "This file couldn't be read."),
    };
    match kind {
        fsops::EntryKind::Link => {
            return reject(
                source_name,
                "link",
                "Links can't be added. Add the file itself instead.",
            )
        }
        fsops::EntryKind::Dir => {
            return reject(
                source_name,
                "folder",
                "Folders can't be added. Add the files inside instead.",
            )
        }
        fsops::EntryKind::Other => {
            return reject(
                source_name,
                "notFile",
                "This isn't a file that can be added.",
            )
        }
        fsops::EntryKind::File => {}
    }
    if is_cloud_placeholder(src) {
        return reject(
            source_name,
            "notDownloaded",
            "This file isn't downloaded yet. Download it, then add it again.",
        );
    }
    let meta = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(_) => return reject(source_name, "readFailed", "This file couldn't be read."),
    };
    let bytes = meta.len();
    if bytes == 0 {
        return reject(source_name, "emptyFile", "This file is empty.");
    }
    let Some(ext) = accepted_extension(src) else {
        return reject(
            source_name,
            "unsupportedType",
            "Ligpit takes PDF, JPEG, PNG, WebP, TIFF and HEIC files.",
        );
    };
    if bytes > max_bytes_for_ext(&ext) {
        return reject(source_name, "tooLarge", "This file is too large to add.");
    }
    Ok(SourceCheck { source_name })
}

pub(crate) fn inbox_rel_path(inbox_dir: &Path, published: &Path) -> String {
    let vault_root = inbox_dir.parent().unwrap_or(inbox_dir);
    let relative = published
        .strip_prefix(vault_root)
        .map(|path| path.to_path_buf())
        .unwrap_or_else(|_| {
            PathBuf::from("Inbox").join(
                published
                    .file_name()
                    .unwrap_or_else(|| std::ffi::OsStr::new("file")),
            )
        });
    let parts: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    metadata::normalize_rel_path(&parts.join("/"))
}

pub(crate) fn copy_failure(source_name: String, error: &FsError) -> ImportedFile {
    match error {
        FsError::SourceSymlink { .. } => ImportedFile::not_added(
            source_name,
            "link",
            "Links can't be added. Add the file itself instead.",
        ),
        FsError::SourceNotRegular { .. } => ImportedFile::not_added(
            source_name,
            "notFile",
            "This isn't a file that can be added.",
        ),
        FsError::SourceRead { .. } | FsError::Hash { .. } => {
            ImportedFile::not_added(source_name, "readFailed", "This file couldn't be read.")
        }
        FsError::SourceChanged { .. }
        | FsError::SourceCheck { .. }
        | FsError::SourceUnstable { .. }
        | FsError::MovePublished { .. } => ImportedFile::not_added(
            source_name,
            "changedDuringCopy",
            "This file changed while it was being copied. Try again.",
        ),
        _ => ImportedFile::not_added(
            source_name,
            "copyFailed",
            "This file couldn't be copied. Your original is unchanged.",
        ),
    }
}

pub(crate) fn import_local_file_detailed(
    src: &Path,
    inbox_dir: &Path,
) -> (ImportedFile, Option<PublishedFile>) {
    let check = match check_import_source(src) {
        Ok(check) => check,
        Err(result) => return (*result, None),
    };
    match fsops::copy_into_dir(src, inbox_dir, &check.source_name) {
        Ok(published) => {
            let rel_path = inbox_rel_path(inbox_dir, &published.path);
            let mut result = ImportedFile::imported(check.source_name);
            result.path = Some(rel_path);
            result.sha256 = Some(published.sha256.clone());
            result.bytes = Some(published.bytes);
            (result, Some(published))
        }
        Err(error) => (copy_failure(check.source_name, &error), None),
    }
}

/// Copies one external file into `inbox_dir` without changing the original.
///
/// Checks links, folders, placeholders, empty files, accepted types and size
/// limits before copying; duplicate detection and indexing are layered on by
/// the app state.
pub fn import_local_file(src: impl AsRef<Path>, inbox_dir: impl AsRef<Path>) -> ImportedFile {
    import_local_file_detailed(src.as_ref(), inbox_dir.as_ref()).0
}

fn warmup_in_flight() -> &'static Mutex<HashSet<String>> {
    static IN_FLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Starts one tiny in-memory reading once per app version, off the main
/// thread. It never touches a Vault, never joins the OCR queue and never emits
/// progress. Returns true when a warm-up reading was started.
pub fn start_first_photo_warmup(
    app_data_dir: impl AsRef<Path>,
    engine: Arc<dyn OcrEngine + Send + Sync>,
    version: &str,
) -> bool {
    let app_data_dir = app_data_dir.as_ref();
    let marker_path = app_data_dir.join(WARMUP_MARKER_FILE);
    if fs::read_to_string(&marker_path)
        .map(|text| text.trim() == version)
        .unwrap_or(false)
    {
        return false;
    }
    let key = format!("{}|{version}", app_data_dir.to_string_lossy());
    {
        let mut in_flight = warmup_in_flight()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !in_flight.insert(key.clone()) {
            return false;
        }
    }
    let app_data = app_data_dir.to_path_buf();
    let marker_path_owned = marker_path.clone();
    let version_owned = version.to_string();
    let key_for_thread = key.clone();
    let spawned = std::thread::Builder::new()
        .name("ligpit-first-photo-warmup".to_string())
        .spawn(move || {
            let image = DynamicImage::ImageRgb8(RgbImage::from_pixel(32, 32, Rgb([255, 255, 255])));
            let _ = engine.ocr_image(&image);
            if fsops::ensure_dir(&app_data).is_ok() {
                let _ = fsops::set_private_dir_permissions(&app_data);
                let _ = metadata::atomic_replace_file(
                    &marker_path_owned,
                    format!("{version_owned}\n").as_bytes(),
                );
            }
            let mut in_flight = warmup_in_flight()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            in_flight.remove(&key_for_thread);
        });
    if spawned.is_err() {
        let mut in_flight = warmup_in_flight()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        in_flight.remove(&key);
        return false;
    }
    true
}
