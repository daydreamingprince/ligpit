//! One Phone Snap session: a one-time secret, pairing, sealed pieces and import.

use super::crypto::{self, Secret};
use super::image::{inspect_image, ImageKind};
use super::protocol::{self, UploadMeta, PIECE_PLAIN_MAX};
use super::types::{
    Clock, InboxImporter, Limits, PhotoImporter, SessionOptions, SnapError, SystemClock,
    UploadedSnap,
};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndReason {
    Stopped,
    Expired,
    TooManyAttempts,
}

struct Upload {
    meta: UploadMeta,
    kind: ImageKind,
    data: Vec<u8>,
    next_index: u32,
}

impl Upload {
    fn drop_data(&mut self) {
        crypto::wipe(&mut self.data);
    }
}

pub struct Session {
    secret: Option<Secret>,
    server_random: Option<[u8; 32]>,
    paired_phone: Option<[u8; 32]>,
    temp_dir: PathBuf,
    ttl: Duration,
    clock: Arc<dyn Clock>,
    limits: Limits,
    last_activity: Instant,
    ended: Option<EndReason>,
    failed_proofs: u32,
    uploads: BTreeMap<[u8; 16], Upload>,
    seen_uploads: HashSet<[u8; 16]>,
    completed_photos: usize,
    completed_bytes: u64,
    /// Inbox names of the finished photos, for the window.
    names: Vec<String>,
    /// The last thing the phone sent that was not added, for the window.
    refused: Option<&'static str>,
    importer: Arc<dyn PhotoImporter>,
}

/// A photo with no new piece for this long is no longer said to be coming in.
const STALLED: Duration = Duration::from_secs(8);

/// What the window on the computer shows. Holds no secret.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapReport {
    pub active: bool,
    pub paired: bool,
    pub receiving: Option<f32>,
    pub refused: Option<&'static str>,
    pub names: Vec<String>,
}

fn refusal(error: SnapError) -> Option<&'static str> {
    match error {
        SnapError::TooLarge | SnapError::TooManyPixels => Some("tooLarge"),
        SnapError::UnsupportedType => Some("notPicture"),
        _ => None,
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("active", &self.ended.is_none())
            .field("paired", &self.paired_phone.is_some())
            .field("uploads", &self.uploads.len())
            .field("completed_photos", &self.completed_photos)
            .field("completed_bytes", &self.completed_bytes)
            .field("failed_proofs", &self.failed_proofs)
            .finish()
    }
}

impl Session {
    pub fn new(
        inbox_dir: impl Into<PathBuf>,
        temp_dir: impl Into<PathBuf>,
    ) -> Result<Self, SnapError> {
        Self::with_options(SessionOptions::new(inbox_dir.into(), temp_dir.into()))
    }

    pub fn with_options(options: SessionOptions) -> Result<Self, SnapError> {
        let secret = match options.secret {
            Some(bytes) => Secret::from_bytes(bytes),
            None => Secret::random()?,
        };
        let server_random = match options.server_random {
            Some(bytes) => bytes,
            None => crypto::random_array::<32>()?,
        };
        let clock = options.clock.unwrap_or_else(|| Arc::new(SystemClock));
        let last_activity = clock.now();
        let importer = options.importer.unwrap_or_else(|| {
            Arc::new(InboxImporter {
                inbox_dir: options.inbox_dir.clone(),
            })
        });
        Ok(Self {
            secret: Some(secret),
            server_random: Some(server_random),
            paired_phone: None,
            temp_dir: options.temp_dir,
            ttl: options.ttl,
            clock,
            limits: options.limits,
            last_activity,
            ended: None,
            failed_proofs: 0,
            uploads: BTreeMap::new(),
            seen_uploads: HashSet::new(),
            completed_photos: 0,
            completed_bytes: 0,
            names: Vec::new(),
            refused: None,
            importer,
        })
    }

    pub fn pairing_url(&self, address: IpAddr, port: u16) -> String {
        let secret = self.secret.as_ref().map(Secret::hex).unwrap_or_default();
        format!("http://{address}:{port}/#{secret}")
    }

    fn check_active(&mut self) -> Result<(), SnapError> {
        if let Some(reason) = self.ended {
            return Err(match reason {
                EndReason::Stopped => SnapError::Stopped,
                EndReason::Expired => SnapError::Expired,
                EndReason::TooManyAttempts => SnapError::TooManyAttempts,
            });
        }
        let now = self.clock.now();
        if now.saturating_duration_since(self.last_activity) >= self.ttl {
            self.end(EndReason::Expired);
            return Err(SnapError::Expired);
        }
        Ok(())
    }

    fn touch(&mut self) {
        self.last_activity = self.clock.now();
    }

    /// Wipes the secret, keys and any pieces in memory, and removes temp folders.
    fn end(&mut self, reason: EndReason) {
        self.ended = Some(reason);
        self.secret = None;
        if let Some(mut random) = self.server_random.take() {
            crypto::wipe(&mut random);
        }
        if let Some(mut phone) = self.paired_phone.take() {
            crypto::wipe(&mut phone);
        }
        for (_, mut upload) in std::mem::take(&mut self.uploads) {
            upload.drop_data();
        }
        self.seen_uploads.clear();
    }

    pub fn stop(&mut self) {
        self.end(EndReason::Stopped);
    }

    pub fn is_active(&mut self) -> bool {
        self.check_active().is_ok()
    }

    pub fn is_paired(&mut self) -> bool {
        self.check_active().is_ok() && self.paired_phone.is_some()
    }

    pub fn is_ended(&self) -> bool {
        self.ended.is_some()
    }

    pub fn failed_proofs(&self) -> u32 {
        self.failed_proofs
    }

    pub fn upload_count(&self) -> usize {
        self.uploads.len()
    }

    pub fn completed_photos(&self) -> usize {
        self.completed_photos
    }

    pub fn completed_bytes(&self) -> u64 {
        self.completed_bytes
    }

    pub fn report(&mut self) -> SnapReport {
        let active = self.is_active();
        let fresh = self
            .clock
            .now()
            .saturating_duration_since(self.last_activity)
            < STALLED;
        SnapReport {
            active,
            paired: self.paired_phone.is_some(),
            receiving: self
                .uploads
                .values()
                .next()
                .filter(|_| fresh)
                .map(|upload| upload.data.len() as f32 / upload.meta.size as f32),
            refused: self.refused,
            names: self.names.clone(),
        }
    }

    pub fn server_random(&mut self) -> Result<[u8; 32], SnapError> {
        self.check_active()?;
        self.server_random.ok_or(SnapError::Stopped)
    }

    fn secret_bytes(&self) -> Result<[u8; 32], SnapError> {
        self.secret
            .as_ref()
            .map(Secret::bytes)
            .copied()
            .ok_or(SnapError::Stopped)
    }

    fn server_random_bytes(&self) -> Result<[u8; 32], SnapError> {
        self.server_random.ok_or(SnapError::Stopped)
    }

    /// Checks the phone's proof. Wrong proofs are counted; the session ends on
    /// the last allowed one. Returns the server's proof of the same secret.
    pub fn verify_hello(
        &mut self,
        phone_random: &[u8; 32],
        proof: &[u8; 32],
    ) -> Result<[u8; 32], SnapError> {
        self.check_active()?;
        if self
            .paired_phone
            .is_some_and(|paired| paired != *phone_random)
        {
            return Err(SnapError::AlreadyPaired);
        }
        let secret = self.secret_bytes()?;
        let server_random = self.server_random_bytes()?;
        if !protocol::verify_phone_proof(&secret, &server_random, phone_random, proof) {
            self.failed_proofs = self.failed_proofs.saturating_add(1);
            if self.failed_proofs >= self.limits.max_failed_proofs {
                self.end(EndReason::TooManyAttempts);
                return Err(SnapError::TooManyAttempts);
            }
            return Err(SnapError::WrongProof);
        }
        self.paired_phone = Some(*phone_random);
        self.touch();
        Ok(protocol::server_proof(
            &secret,
            &server_random,
            phone_random,
        ))
    }

    fn seal_reply(
        &self,
        secret: &[u8; 32],
        phone_random: &[u8; 32],
        upload_id: &[u8; 16],
        index: u32,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, SnapError> {
        let server_random = self.server_random_bytes()?;
        protocol::seal_upload_reply(
            secret,
            &server_random,
            phone_random,
            upload_id,
            index,
            plaintext,
        )
    }

    /// Checks and keeps one sealed piece. Piece 0 is sealed metadata; pieces
    /// 1..=pieces must arrive in order. Returns the sealed reply for this piece.
    pub fn open_piece(
        &mut self,
        upload_id: &[u8; 16],
        index: u32,
        sealed: &[u8],
    ) -> Result<Vec<u8>, SnapError> {
        let result = self.take_piece(upload_id, index, sealed);
        if let Some(refused) = result.as_ref().err().copied().and_then(refusal) {
            self.refused = Some(refused);
        }
        result
    }

    fn take_piece(
        &mut self,
        upload_id: &[u8; 16],
        index: u32,
        sealed: &[u8],
    ) -> Result<Vec<u8>, SnapError> {
        self.check_active()?;
        let phone_random = self.paired_phone.ok_or(SnapError::Unauthorized)?;
        let secret = self.secret_bytes()?;
        let server_random = self.server_random_bytes()?;

        if index == 0 {
            if self.uploads.contains_key(upload_id) || self.seen_uploads.contains(upload_id) {
                return Err(SnapError::DuplicateUpload);
            }
            if self.completed_photos >= self.limits.max_photos {
                return Err(SnapError::TooManyPhotos);
            }
            let plain = protocol::open_upload_piece(
                &secret,
                &server_random,
                &phone_random,
                upload_id,
                0,
                0,
                sealed,
            )?;
            let meta: UploadMeta =
                serde_json::from_slice(&plain).map_err(|_| SnapError::BadMetadata)?;
            validate_meta(&meta, &self.limits)?;
            if self.completed_bytes + meta.size > self.limits.max_session_bytes {
                return Err(SnapError::SessionFull);
            }
            let kind = ImageKind::from_mime(&meta.mime).ok_or(SnapError::UnsupportedType)?;
            let capacity = meta.size as usize;
            // One photo at a time: a send that was given up is forgotten, so a phone
            // cannot fill the memory with photos it never finishes.
            for (_, mut left) in std::mem::take(&mut self.uploads) {
                left.drop_data();
            }
            self.refused = None;
            self.seen_uploads.insert(*upload_id);
            self.uploads.insert(
                *upload_id,
                Upload {
                    meta,
                    kind,
                    data: Vec::with_capacity(capacity),
                    next_index: 1,
                },
            );
            self.touch();
            let reply = self.seal_reply(&secret, &phone_random, upload_id, 0, b"{\"ok\":true}")?;
            return Ok(reply);
        }

        let upload = self
            .uploads
            .get(upload_id)
            .ok_or(SnapError::UnknownUpload)?;
        let pieces = upload.meta.pieces;
        if index > pieces {
            return Err(SnapError::BadRequest);
        }
        if index < upload.next_index {
            return Err(SnapError::DuplicatePiece);
        }
        if index > upload.next_index {
            return Err(SnapError::OutOfOrder);
        }
        let mut plain = protocol::open_upload_piece(
            &secret,
            &server_random,
            &phone_random,
            upload_id,
            index,
            pieces,
            sealed,
        )?;
        let upload = self
            .uploads
            .get_mut(upload_id)
            .ok_or(SnapError::UnknownUpload)?;
        let remaining = upload.meta.size - upload.data.len() as u64;
        let expected = if index == pieces {
            remaining
        } else {
            remaining.min(PIECE_PLAIN_MAX as u64)
        };
        if plain.len() as u64 != expected {
            return Err(SnapError::BadPiece);
        }
        upload.data.extend_from_slice(&plain);
        crypto::wipe(&mut plain);
        upload.next_index += 1;
        self.touch();
        self.seal_reply(&secret, &phone_random, upload_id, index, b"{\"ok\":true}")
    }

    /// Finishes an upload: every piece must be here, the bytes must be an image
    /// intake accepts, and limits must hold. The photo then goes through the
    /// importer from a private temp file, never straight into Inbox.
    pub fn finish_upload(&mut self, upload_id: &[u8; 16]) -> Result<UploadedSnap, SnapError> {
        self.check_active()?;
        let phone_random = self.paired_phone.ok_or(SnapError::Unauthorized)?;
        let secret = self.secret_bytes()?;
        let upload = self
            .uploads
            .get(upload_id)
            .ok_or(SnapError::UnknownUpload)?;
        if upload.next_index != upload.meta.pieces + 1
            || upload.data.len() as u64 != upload.meta.size
        {
            return Err(SnapError::Incomplete);
        }
        if self.completed_photos >= self.limits.max_photos {
            return Err(SnapError::TooManyPhotos);
        }
        if self.completed_bytes + upload.meta.size > self.limits.max_session_bytes {
            return Err(SnapError::SessionFull);
        }
        let checked = inspect_image(&upload.data).and_then(|info| {
            (info.kind == upload.kind)
                .then_some(())
                .ok_or(SnapError::UnsupportedType)
        });
        if let Err(error) = checked {
            self.refused = refusal(error);
            if let Some(mut left) = self.uploads.remove(upload_id) {
                left.drop_data();
            }
            return Err(error);
        }

        let upload = self
            .uploads
            .remove(upload_id)
            .ok_or(SnapError::UnknownUpload)?;
        let result = self.write_and_import(&upload);
        let mut upload = upload;
        upload.drop_data();
        let photo = result?;
        self.completed_photos += 1;
        self.names.push(photo.filename.clone());
        self.completed_bytes += photo.bytes.max(upload.meta.size);
        self.touch();
        let done_text = format!(
            "{{\"ok\":true,\"name\":{},\"bytes\":{}}}",
            serde_json::to_string(&photo.filename).map_err(|_| SnapError::Crypto)?,
            photo.bytes
        );
        let reply = self.seal_reply(
            &secret,
            &phone_random,
            upload_id,
            protocol::DONE_REPLY_INDEX,
            done_text.as_bytes(),
        )?;
        Ok(UploadedSnap {
            filename: photo.filename,
            bytes: photo.bytes,
            reply,
        })
    }

    fn write_and_import(&self, upload: &Upload) -> Result<UploadedSnap, SnapError> {
        let safe = crate::paths::sanitize_component(&upload.meta.name);
        let stem = Path::new(&safe)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .filter(|stem| !stem.is_empty())
            .unwrap_or_else(|| "photo".to_string());
        let file_name = format!("{stem}.{}", upload.kind.extension());
        let dir_name = format!("snap-{}", crypto::hex_encode(&crypto::random_bytes(16)?));
        let dir = self.temp_dir.join(dir_name);
        std::fs::create_dir_all(&dir).map_err(|_| SnapError::Io)?;
        let _ = crate::fsops::set_private_dir_permissions(&dir);
        let path = dir.join(&file_name);
        let write_result = std::fs::write(&path, &upload.data).map_err(|_| SnapError::Io);
        if write_result.is_ok() {
            let _ = crate::fsops::set_private_file_permissions(&path);
        }
        let imported = write_result.and_then(|_| self.importer.import(&path));
        let _ = std::fs::remove_dir_all(&dir);
        imported
    }
}

fn validate_meta(meta: &UploadMeta, limits: &Limits) -> Result<(), SnapError> {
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

impl Drop for Session {
    fn drop(&mut self) {
        self.end(EndReason::Stopped);
    }
}
