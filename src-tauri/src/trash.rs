//! Platform Trash boundary for removing a paper without deleting it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Why the system Trash did not take an item. `Unavailable` means there is no
/// Trash for it; `InUse` means the file is open in another program; `Failed`
/// means the Trash refused for another reason. None of them moved the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrashError {
    Unavailable,
    InUse,
    Failed,
}

/// Moves one existing file to the platform Trash or Recycle Bin. Implementors
/// must never permanently delete the file when Trash is missing or refuses,
/// and must return the exact place the Trash kept it, or `None` when the file
/// went to the Trash but the system did not say where.
pub trait Trash: Send + Sync {
    fn can_trash(&self, path: &Path) -> bool;
    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError>;
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{Trash, TrashError};
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSFileManager, NSSearchPathDirectory, NSSearchPathDomainMask, NSURL};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    struct SystemTrash;

    fn trash_folder_for(path: &Path) -> Option<PathBuf> {
        let file_url = NSURL::from_file_path(path)?;
        let manager = NSFileManager::defaultManager();
        let folder = manager
            .URLForDirectory_inDomain_appropriateForURL_create_error(
                NSSearchPathDirectory::TrashDirectory,
                NSSearchPathDomainMask::UserDomainMask,
                Some(&file_url),
                false,
            )
            .ok()?;
        let folder_path = folder.path()?;
        let folder_path = PathBuf::from(folder_path.to_string());
        if matches!(
            fs::symlink_metadata(&folder_path),
            Ok(meta) if meta.is_dir()
        ) {
            Some(folder_path)
        } else {
            None
        }
    }

    impl Trash for SystemTrash {
        fn can_trash(&self, path: &Path) -> bool {
            autoreleasepool(|_| path.parent().is_some() && trash_folder_for(path).is_some())
        }

        fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
            autoreleasepool(|_| {
                let url = NSURL::from_file_path(path).ok_or(TrashError::Failed)?;
                let manager = NSFileManager::defaultManager();
                let mut resulting: Option<objc2::rc::Retained<NSURL>> = None;
                manager
                    .trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting))
                    .map_err(|error| {
                        // NSFeatureUnsupportedError: this drive has no Trash.
                        if error.code() == 3328 {
                            TrashError::Unavailable
                        } else {
                            TrashError::Failed
                        }
                    })?;
                Ok(resulting
                    .and_then(|url| url.path())
                    .map(|path| PathBuf::from(path.to_string())))
            })
        }
    }

    pub(super) fn system_trash() -> Arc<dyn Trash> {
        Arc::new(SystemTrash)
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::{Trash, TrashError};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    struct SystemTrash;

    impl Trash for SystemTrash {
        fn can_trash(&self, _path: &Path) -> bool {
            false
        }

        fn trash(&self, _path: &Path) -> Result<Option<PathBuf>, TrashError> {
            Err(TrashError::Unavailable)
        }
    }

    pub(super) fn system_trash() -> Arc<dyn Trash> {
        Arc::new(SystemTrash)
    }
}

pub fn system_trash() -> Arc<dyn Trash> {
    platform::system_trash()
}
