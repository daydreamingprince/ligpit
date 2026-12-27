//! One finished photo, taken out of the session so its import can run
//! without holding the session lock.

use super::crypto;
use super::image::ImageKind;
use super::protocol::{self, UploadMeta};
use super::types::{Limits, PhotoImporter, SnapError, UploadedSnap};
use std::path::PathBuf;
use std::sync::Arc;

struct TempDirCleanup(PathBuf);

impl Drop for TempDirCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) struct FinishedUpload {
    pub(crate) upload_id: [u8; 16],
    pub(crate) size: u64,
    pub(crate) name: String,
    pub(crate) kind: ImageKind,
    pub(crate) data: Vec<u8>,
    pub(crate) temp_dir: PathBuf,
    pub(crate) importer: Arc<dyn PhotoImporter>,
}

impl FinishedUpload {
    pub(crate) fn import(&self) -> Result<UploadedSnap, SnapError> {
        let safe = crate::paths::sanitize_component(&self.name);
        let stem = std::path::Path::new(&safe)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .filter(|stem| !stem.is_empty())
            .unwrap_or_else(|| "photo".to_string());
        let file_name = format!("{stem}.{}", self.kind.extension());
        let dir_name = format!("snap-{}", crypto::hex_encode(&crypto::random_bytes(16)?));
        let dir = self.temp_dir.join(dir_name);
        std::fs::create_dir_all(&dir).map_err(|_| SnapError::Io)?;
        let _cleanup = TempDirCleanup(dir.clone());
        let _ = crate::fsops::set_private_dir_permissions(&dir);
        let path = dir.join(&file_name);
        let write_result = std::fs::write(&path, &self.data).map_err(|_| SnapError::Io);
        if write_result.is_ok() {
            let _ = crate::fsops::set_private_file_permissions(&path);
        }
        write_result.and_then(|_| self.importer.import(&path))
    }
}

impl Drop for FinishedUpload {
    fn drop(&mut self) {
        crypto::wipe(&mut self.data);
    }
}

pub(crate) struct Upload {
    pub(crate) meta: UploadMeta,
    pub(crate) kind: ImageKind,
    pub(crate) data: Vec<u8>,
    pub(crate) next_index: u32,
    pub(crate) order: u64,
}

impl Upload {
    pub(crate) fn drop_data(&mut self) {
        crypto::wipe(&mut self.data);
    }
}

pub(crate) fn validate_meta(meta: &UploadMeta, limits: &Limits) -> Result<(), SnapError> {
    if meta.size == 0 || meta.size > limits.max_photo_bytes {
        return Err(SnapError::TooLarge);
    }
    if meta.pieces == 0 || meta.pieces != protocol::pieces_for_size(meta.size) {
        return Err(SnapError::BadMetadata);
    }
    if ImageKind::from_mime(&meta.mime).is_none() {
        return Err(SnapError::UnsupportedType);
    }
    let name = &meta.name;
    if name.is_empty()
        || name.chars().count() > 200
        || name == "."
        || name == ".."
        || name
            .chars()
            .any(|ch| ch == '/' || ch == '\\' || ch == '\0' || ch.is_control())
    {
        return Err(SnapError::BadMetadata);
    }
    Ok(())
}
