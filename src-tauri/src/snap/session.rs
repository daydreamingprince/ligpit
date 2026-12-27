//! One Phone Snap session: a one-time secret, pairing, sealed pieces and import.

use super::crypto::{self, Secret};
use super::finish::{validate_meta, FinishedUpload, Upload};
use super::image::{inspect_image, ImageKind};
use super::protocol::{self, UploadMeta, PIECE_PLAIN_MAX};
use super::types::{
    Clock, InboxImporter, Limits, PhotoImporter, SessionOptions, SnapError, SystemClock,
    UploadedSnap,
};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Condvar};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndReason {
    Stopped,
    Expired,
}

const MAX_OPEN_UPLOADS: usize = 2;

struct PendingUpload {
    size: u64,
    reply_key: [u8; 32],
}

impl Drop for PendingUpload {
    fn drop(&mut self) {
        crypto::wipe(&mut self.reply_key);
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
    failed_proofs: BTreeMap<IpAddr, u32>,
    uploads: BTreeMap<[u8; 16], Upload>,
    next_upload_order: u64,
    pending: BTreeMap<[u8; 16], PendingUpload>,
    pending_done: Arc<Condvar>,
    finished: BTreeMap<[u8; 16], Result<UploadedSnap, SnapError>>,
    seen_uploads: HashSet<[u8; 16]>,
    completed_photos: usize,
    completed_bytes: u64,
    /// Inbox names of the finished photos, for the window.
    names: Vec<String>,
    /// The last thing the phone sent that was not added, for the window.
    refused: Option<&'static str>,
    /// The upload begun last, the one the window follows.
    current: Option<[u8; 16]>,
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
            .field("failed_proofs", &self.failed_proofs.values().sum::<u32>())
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
            failed_proofs: BTreeMap::new(),
            uploads: BTreeMap::new(),
            next_upload_order: 0,
            pending: BTreeMap::new(),
            pending_done: Arc::new(Condvar::new()),
            finished: BTreeMap::new(),
            seen_uploads: HashSet::new(),
            completed_photos: 0,
            completed_bytes: 0,
            names: Vec::new(),
            refused: None,
            current: None,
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
        self.finished.clear();
        self.failed_proofs.clear();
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
        self.failed_proofs.values().sum()
    }

    pub fn upload_count(&self) -> usize {
        self.uploads.len()
    }

    pub fn has_pending_uploads(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(crate) fn pending_condvar(&self) -> Arc<Condvar> {
        Arc::clone(&self.pending_done)
    }

    /// Gives up waiting for imports that have not finished by the exit limit.
    pub(crate) fn abandon_pending(&mut self) {
        self.pending.clear();
        self.pending_done.notify_all();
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
                .current
                .and_then(|id| self.uploads.get(&id))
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

    /// Checks the phone's proof for one peer address. Wrong proofs are counted
    /// per peer; after the last allowed one that peer is refused while the
    /// session stays open for another phone. Returns the server's proof.
    pub fn verify_hello(
        &mut self,
        phone_random: &[u8; 32],
        proof: &[u8; 32],
    ) -> Result<[u8; 32], SnapError> {
        self.verify_hello_from(
            IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1)),
            phone_random,
            proof,
        )
    }

    pub fn verify_hello_from(
        &mut self,
        peer: IpAddr,
        phone_random: &[u8; 32],
        proof: &[u8; 32],
    ) -> Result<[u8; 32], SnapError> {
        self.check_active()?;
        let attempts = self.failed_proofs.get(&peer).copied().unwrap_or(0);
        if attempts >= self.limits.max_failed_proofs {
            return Err(SnapError::TooManyAttempts);
        }
        if self
            .paired_phone
            .is_some_and(|paired| paired != *phone_random)
        {
            return Err(SnapError::AlreadyPaired);
        }
        let secret = self.secret_bytes()?;
        let server_random = self.server_random_bytes()?;
        if !protocol::verify_phone_proof(&secret, &server_random, phone_random, proof) {
            let attempts = self.failed_proofs.entry(peer).or_insert(0);
            *attempts = attempts.saturating_add(1);
            if *attempts >= self.limits.max_failed_proofs {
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
            if self.seen_uploads.len() >= protocol::MAX_UPLOAD_IDS {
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
            let kind = ImageKind::from_mime(&meta.mime).ok_or(SnapError::UnsupportedType)?;
            if self.uploads.len() >= MAX_OPEN_UPLOADS {
                if let Some(oldest) = self
                    .uploads
                    .iter()
                    .min_by_key(|(_, upload)| upload.order)
                    .map(|(id, _)| *id)
                {
                    if let Some(mut old) = self.uploads.remove(&oldest) {
                        old.drop_data();
                    }
                }
            }
            if self.completed_photos + self.uploads.len() + self.pending.len()
                >= self.limits.max_photos
            {
                return Err(SnapError::TooManyPhotos);
            }
            let open_bytes = self
                .uploads
                .values()
                .map(|upload| upload.meta.size)
                .sum::<u64>()
                + self
                    .pending
                    .values()
                    .map(|pending| pending.size)
                    .sum::<u64>();
            if self
                .completed_bytes
                .saturating_add(open_bytes)
                .saturating_add(meta.size)
                > self.limits.max_session_bytes
            {
                return Err(SnapError::SessionFull);
            }
            let capacity = meta.size as usize;
            self.refused = None;
            self.current = Some(*upload_id);
            self.seen_uploads.insert(*upload_id);
            let order = self.next_upload_order;
            self.next_upload_order += 1;
            self.uploads.insert(
                *upload_id,
                Upload {
                    meta,
                    kind,
                    data: Vec::with_capacity(capacity),
                    next_index: 1,
                    order,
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

    /// Finishes an upload directly; HTTP callers use begin_finish and
    /// complete_finish so the slow import runs without the session lock.
    pub fn finished_upload(&mut self, upload_id: &[u8; 16]) -> Option<UploadedSnap> {
        self.check_active().ok()?;
        match self.finished.get(upload_id) {
            Some(Ok(done)) => Some(done.clone()),
            _ => None,
        }
    }

    pub(crate) fn finished_outcome_any(
        &self,
        upload_id: &[u8; 16],
    ) -> Option<Result<UploadedSnap, SnapError>> {
        self.finished.get(upload_id).cloned()
    }

    pub(crate) fn is_pending(&self, upload_id: &[u8; 16]) -> bool {
        self.pending.contains_key(upload_id)
    }

    pub fn finish_upload(&mut self, upload_id: &[u8; 16]) -> Result<UploadedSnap, SnapError> {
        if let Some(outcome) = self.finished_outcome_any(upload_id) {
            self.check_active()?;
            return outcome;
        }
        let pending = self.begin_finish(upload_id)?;
        let upload_id = pending.upload_id;
        let size = pending.size;
        let imported =
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pending.import())) {
                Ok(imported) => imported,
                Err(payload) => {
                    let _ = self.complete_finish(&upload_id, size, Err(SnapError::ImportFailed));
                    std::panic::resume_unwind(payload);
                }
            };
        self.complete_finish(&upload_id, size, imported)
    }

    pub(crate) fn begin_finish(
        &mut self,
        upload_id: &[u8; 16],
    ) -> Result<FinishedUpload, SnapError> {
        self.check_active()?;
        let phone_random = self.paired_phone.ok_or(SnapError::Unauthorized)?;
        let secret = self.secret_bytes()?;
        let server_random = self.server_random_bytes()?;
        let upload = self
            .uploads
            .get(upload_id)
            .ok_or(SnapError::UnknownUpload)?;
        if upload.next_index != upload.meta.pieces + 1
            || upload.data.len() as u64 != upload.meta.size
        {
            return Err(SnapError::Incomplete);
        }
        let mut upload = self
            .uploads
            .remove(upload_id)
            .ok_or(SnapError::UnknownUpload)?;
        let checked = (|| {
            if self.completed_photos + self.pending.len() >= self.limits.max_photos {
                return Err(SnapError::TooManyPhotos);
            }
            let other_open = self
                .uploads
                .values()
                .map(|upload| upload.meta.size)
                .sum::<u64>()
                + self
                    .pending
                    .values()
                    .map(|pending| pending.size)
                    .sum::<u64>();
            if self
                .completed_bytes
                .saturating_add(other_open)
                .saturating_add(upload.meta.size)
                > self.limits.max_session_bytes
            {
                return Err(SnapError::SessionFull);
            }
            let info = inspect_image(&upload.data)?;
            if info.kind != upload.kind {
                return Err(SnapError::UnsupportedType);
            }
            Ok(())
        })();
        if let Err(error) = checked {
            upload.drop_data();
            self.refused = refusal(error);
            return Err(error);
        }
        let reply_key =
            protocol::upload_reply_key(&secret, &server_random, &phone_random, upload_id);
        self.pending.insert(
            *upload_id,
            PendingUpload {
                size: upload.meta.size,
                reply_key,
            },
        );
        self.touch();
        Ok(FinishedUpload {
            upload_id: *upload_id,
            size: upload.meta.size,
            name: upload.meta.name.clone(),
            kind: upload.kind,
            data: upload.data,
            temp_dir: self.temp_dir.clone(),
            importer: self.importer.clone(),
        })
    }

    pub(crate) fn complete_finish(
        &mut self,
        upload_id: &[u8; 16],
        size: u64,
        imported: Result<UploadedSnap, SnapError>,
    ) -> Result<UploadedSnap, SnapError> {
        let Some(pending) = self.pending.remove(upload_id) else {
            return Err(SnapError::Stopped);
        };
        self.pending_done.notify_all();
        let result = (|| {
            let photo = imported?;
            self.completed_photos += 1;
            if !self.names.contains(&photo.filename) {
                self.names.push(photo.filename.clone());
            }
            self.completed_bytes += photo.bytes.max(size);
            self.touch();
            let done_text = format!(
                "{{\"ok\":true,\"name\":{},\"bytes\":{}}}",
                serde_json::to_string(&photo.filename).map_err(|_| SnapError::Crypto)?,
                photo.bytes
            );
            let reply = protocol::seal_upload_reply_with_key(
                &pending.reply_key,
                upload_id,
                protocol::DONE_REPLY_INDEX,
                done_text.as_bytes(),
            )?;
            Ok(UploadedSnap {
                filename: photo.filename,
                bytes: photo.bytes,
                reply,
            })
        })();
        self.finished.insert(*upload_id, result.clone());
        result
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.end(EndReason::Stopped);
    }
}
