//! Synced-folder detection for calm setup notes.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncKind {
    #[serde(rename = "iCloudDrive")]
    ICloudDrive,
    #[serde(rename = "GoogleDrive")]
    GoogleDrive,
    #[serde(rename = "OneDrive")]
    OneDrive,
    #[serde(rename = "Syncthing")]
    Syncthing,
    #[serde(rename = "Dropbox")]
    Dropbox,
}

/// On macOS, asks Foundation whether an existing ancestor is targeted for
/// iCloud storage. `isUbiquitousItemAtURL:` is a metadata query: it returns
/// false for missing paths and does not request or start a download.
#[cfg(target_os = "macos")]
fn is_ubiquitous_on_macos(path: &Path) -> bool {
    use objc2_foundation::{NSFileManager, NSURL};
    objc2::rc::autoreleasepool(|_| {
        let manager = NSFileManager::defaultManager();
        for ancestor in path.ancestors() {
            if fs::symlink_metadata(ancestor).is_err() {
                continue;
            }
            let Some(url) = NSURL::from_file_path(ancestor) else {
                continue;
            };
            if manager.isUbiquitousItemAtURL(&url) {
                return true;
            }
        }
        false
    })
}

#[cfg(not(target_os = "macos"))]
fn is_ubiquitous_on_macos(_path: &Path) -> bool {
    false
}

/// Matches a service folder name on its own, with a parenthesised account
/// label such as `Dropbox (Company Name)`, or with a dash suffix such as
/// `OneDrive - Company`. Similar names like `Dropbox backup notes` do not
/// match.
fn matches_service_folder(lower: &str, service: &str) -> bool {
    if lower == service {
        return true;
    }
    let Some(rest) = lower.strip_prefix(service) else {
        return false;
    };
    rest.starts_with(" (") || rest.starts_with(" -") || rest.starts_with('-')
}

/// Detects whether `path` sits inside a supported synced folder. Read-only:
/// it only inspects path components, environment variables, `.stfolder`, and
/// on macOS Foundation's iCloud status for existing ancestors (needed for
/// iCloud Desktop & Documents, where `~/Documents` has no iCloud path marker).
pub fn detect_synced_root(path: &Path) -> Option<SyncKind> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };

    for ancestor in absolute.ancestors() {
        if fs::symlink_metadata(ancestor.join(".stfolder")).is_ok() {
            return Some(SyncKind::Syncthing);
        }
        if let Some(name) = ancestor.file_name().and_then(|name| name.to_str()) {
            let lower = name.to_lowercase();
            if lower == "com~apple~clouddocs"
                || matches_service_folder(&lower, "icloud drive")
                || matches_service_folder(&lower, "iclouddrive")
            {
                return Some(SyncKind::ICloudDrive);
            }
            if matches_service_folder(&lower, "google drive")
                || matches_service_folder(&lower, "googledrive")
                || matches_service_folder(&lower, "google-drive")
                || lower == "my drive"
            {
                return Some(SyncKind::GoogleDrive);
            }
            if matches_service_folder(&lower, "onedrive") {
                return Some(SyncKind::OneDrive);
            }
            if matches_service_folder(&lower, "dropbox") {
                return Some(SyncKind::Dropbox);
            }
        }
    }

    for variable in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Some(root) = std::env::var_os(variable) {
            let root = PathBuf::from(root);
            if !root.as_os_str().is_empty() && absolute.starts_with(&root) {
                return Some(SyncKind::OneDrive);
            }
        }
    }

    if is_ubiquitous_on_macos(&absolute) {
        return Some(SyncKind::ICloudDrive);
    }

    None
}
