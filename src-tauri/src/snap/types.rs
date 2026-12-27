//! Public types of a Phone Snap session: errors, clock, limits, import seam
//! and the options used to build a session.

use super::protocol::{
    MAX_FAILED_PROOFS, MAX_PHOTOS, MAX_PHOTO_BYTES, MAX_SESSION_BYTES, SESSION_TTL,
};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapError {
    Expired,
    Stopped,
    AlreadyPaired,
    WrongProof,
    TooManyAttempts,
    Unauthorized,
    BadRequest,
    BadMetadata,
    BadPiece,
    OutOfOrder,
    DuplicatePiece,
    DuplicateUpload,
    UnknownUpload,
    Incomplete,
    TooLarge,
    TooManyPhotos,
    SessionFull,
    UnsupportedType,
    TooManyPixels,
    ImportFailed,
    Crypto,
    Io,
}

impl fmt::Display for SnapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            SnapError::Expired => "This pairing has expired.",
            SnapError::Stopped => "Phone Snap has stopped.",
            SnapError::AlreadyPaired => "Another phone is already paired.",
            SnapError::WrongProof => "That pairing proof did not match.",
            SnapError::TooManyAttempts => "Too many wrong attempts.",
            SnapError::Unauthorized => "Pair the phone first.",
            SnapError::BadRequest => "That request was not understood.",
            SnapError::BadMetadata => "That photo's details were not valid.",
            SnapError::BadPiece => "A photo piece was damaged.",
            SnapError::OutOfOrder => "Photo pieces arrived out of order.",
            SnapError::DuplicatePiece => "That photo piece was already sent.",
            SnapError::DuplicateUpload => "That upload was already used.",
            SnapError::UnknownUpload => "That upload is not known.",
            SnapError::Incomplete => "The photo did not arrive in full.",
            SnapError::TooLarge => "That photo is too large.",
            SnapError::TooManyPhotos => "This session has taken enough photos.",
            SnapError::SessionFull => "This session has no room for more photos.",
            SnapError::UnsupportedType => "That file is not a photo Ligpit takes.",
            SnapError::TooManyPixels => "That photo has too many pixels.",
            SnapError::ImportFailed => "That photo could not be added.",
            SnapError::Crypto => "The secure channel failed.",
            SnapError::Io => "A temporary file could not be used.",
        };
        f.write_str(text)
    }
}

impl std::error::Error for SnapError {}

/// Time source, so expiry tests do not wait ten minutes.
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_photo_bytes: u64,
    pub max_photos: usize,
    pub max_session_bytes: u64,
    pub max_failed_proofs: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_photo_bytes: MAX_PHOTO_BYTES,
            max_photos: MAX_PHOTOS,
            max_session_bytes: MAX_SESSION_BYTES,
            max_failed_proofs: MAX_FAILED_PROOFS,
        }
    }
}

/// A photo that has landed in Inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadedSnap {
    pub filename: String,
    pub bytes: u64,
    pub reply: Vec<u8>,
}

/// Where a finished photo is sent. The app plugs in the same import a dropped
/// file uses; tests can use InboxImporter on a temporary Inbox.
pub trait PhotoImporter: Send + Sync {
    fn import(&self, source: &Path) -> Result<UploadedSnap, SnapError>;
}

/// Copies through intake::import_local_file, which applies the name rules and
/// never leaves a half file in Inbox.
pub struct InboxImporter {
    pub inbox_dir: PathBuf,
}

impl PhotoImporter for InboxImporter {
    fn import(&self, source: &Path) -> Result<UploadedSnap, SnapError> {
        let result = crate::intake::import_local_file(source, &self.inbox_dir);
        match result.status {
            crate::intake::ImportStatus::Imported
            | crate::intake::ImportStatus::Duplicate
            | crate::intake::ImportStatus::AlreadyInVault => {
                let filename = result
                    .path
                    .as_deref()
                    .and_then(|path| Path::new(path).file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| result.source_name.clone());
                let bytes = result
                    .bytes
                    .or_else(|| std::fs::metadata(source).ok().map(|meta| meta.len()))
                    .unwrap_or(0);
                Ok(UploadedSnap {
                    filename,
                    bytes,
                    reply: Vec::new(),
                })
            }
            crate::intake::ImportStatus::NotAdded => Err(SnapError::ImportFailed),
        }
    }
}

pub struct SessionOptions {
    pub inbox_dir: PathBuf,
    pub temp_dir: PathBuf,
    pub ttl: Duration,
    pub secret: Option<[u8; 32]>,
    pub server_random: Option<[u8; 32]>,
    pub clock: Option<Arc<dyn Clock>>,
    pub limits: Limits,
    pub importer: Option<Arc<dyn PhotoImporter>>,
}

impl SessionOptions {
    pub fn new(inbox_dir: PathBuf, temp_dir: PathBuf) -> Self {
        Self {
            inbox_dir,
            temp_dir,
            ttl: SESSION_TTL,
            secret: None,
            server_random: None,
            clock: None,
            limits: Limits::default(),
            importer: None,
        }
    }
}
