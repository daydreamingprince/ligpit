//! One finished photo, taken out of the session so its import can run
//! without holding the session lock.

use super::crypto;
use super::image::ImageKind;
use super::types::{PhotoImporter, SnapError, UploadedSnap};
use std::path::PathBuf;
use std::sync::Arc;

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
        let _ = crate::fsops::set_private_dir_permissions(&dir);
        let path = dir.join(&file_name);
        let write_result = std::fs::write(&path, &self.data).map_err(|_| SnapError::Io);
        if write_result.is_ok() {
            let _ = crate::fsops::set_private_file_permissions(&path);
        }
        let imported = write_result.and_then(|_| self.importer.import(&path));
        let _ = std::fs::remove_dir_all(&dir);
        imported
    }
}

impl Drop for FinishedUpload {
    fn drop(&mut self) {
        crypto::wipe(&mut self.data);
    }
}
