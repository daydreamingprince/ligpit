//! The Phone Snap wire protocol, version 1. See docs/plans/phone-snap-protocol.md.

use super::crypto::{hkdf_sha256, hmac_sha256, open, seal};
use super::SnapError;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const PROTOCOL_LABEL: &str = "ligpit-snap-v1";
pub const PIECE_PLAIN_MAX: usize = 256 * 1024;
pub const MAX_PHOTO_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_PHOTOS: usize = 10;
pub const MAX_SESSION_BYTES: u64 = 50 * 1024 * 1024;
pub const MAX_UPLOAD_IDS: usize = 64;
pub const MAX_FAILED_PROOFS: u32 = 5;
pub const SESSION_TTL: Duration = Duration::from_secs(10 * 60);

const PHONE_PROOF_INFO: &str = "ligpit-snap-v1 phone proof";
const SERVER_PROOF_INFO: &str = "ligpit-snap-v1 server proof";
const UPLOAD_REQUEST_INFO: &str = "ligpit-snap-v1 upload request";
const UPLOAD_REPLY_INFO: &str = "ligpit-snap-v1 upload reply";
const PIECE_AAD_PREFIX: &[u8] = b"ligpit-snap-v1 piece";
const REPLY_AAD_PREFIX: &[u8] = b"ligpit-snap-v1 reply";
/// Reply nonce index used for the finished-upload answer, never for a piece.
pub const DONE_REPLY_INDEX: u32 = u32::MAX;

/// Metadata sealed as piece 0 of every upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadMeta {
    pub name: String,
    #[serde(rename = "type")]
    pub mime: String,
    pub size: u64,
    pub pieces: u32,
}

fn pair_ikm(server_random: &[u8; 32], phone_random: &[u8; 32]) -> Vec<u8> {
    let mut ikm = Vec::with_capacity(64);
    ikm.extend_from_slice(server_random);
    ikm.extend_from_slice(phone_random);
    ikm
}

fn upload_ikm(server_random: &[u8; 32], phone_random: &[u8; 32], upload_id: &[u8; 16]) -> Vec<u8> {
    let mut ikm = pair_ikm(server_random, phone_random);
    ikm.extend_from_slice(upload_id);
    ikm
}

pub fn phone_proof_key(
    secret: &[u8; 32],
    server_random: &[u8; 32],
    phone_random: &[u8; 32],
) -> [u8; 32] {
    hkdf_sha256(
        secret,
        &pair_ikm(server_random, phone_random),
        PHONE_PROOF_INFO.as_bytes(),
    )
}

pub fn server_proof_key(
    secret: &[u8; 32],
    server_random: &[u8; 32],
    phone_random: &[u8; 32],
) -> [u8; 32] {
    hkdf_sha256(
        secret,
        &pair_ikm(server_random, phone_random),
        SERVER_PROOF_INFO.as_bytes(),
    )
}

pub fn phone_proof(
    secret: &[u8; 32],
    server_random: &[u8; 32],
    phone_random: &[u8; 32],
) -> [u8; 32] {
    hmac_sha256(
        &phone_proof_key(secret, server_random, phone_random),
        PHONE_PROOF_INFO.as_bytes(),
    )
}

/// Checks a phone proof with ring's constant-time HMAC verify.
pub fn verify_phone_proof(
    secret: &[u8; 32],
    server_random: &[u8; 32],
    phone_random: &[u8; 32],
    proof: &[u8; 32],
) -> bool {
    let key = ring::hmac::Key::new(
        ring::hmac::HMAC_SHA256,
        &phone_proof_key(secret, server_random, phone_random),
    );
    ring::hmac::verify(&key, PHONE_PROOF_INFO.as_bytes(), proof).is_ok()
}

pub fn server_proof(
    secret: &[u8; 32],
    server_random: &[u8; 32],
    phone_random: &[u8; 32],
) -> [u8; 32] {
    hmac_sha256(
        &server_proof_key(secret, server_random, phone_random),
        SERVER_PROOF_INFO.as_bytes(),
    )
}

pub fn upload_request_key(
    secret: &[u8; 32],
    server_random: &[u8; 32],
    phone_random: &[u8; 32],
    upload_id: &[u8; 16],
) -> [u8; 32] {
    hkdf_sha256(
        secret,
        &upload_ikm(server_random, phone_random, upload_id),
        UPLOAD_REQUEST_INFO.as_bytes(),
    )
}

pub fn upload_reply_key(
    secret: &[u8; 32],
    server_random: &[u8; 32],
    phone_random: &[u8; 32],
    upload_id: &[u8; 16],
) -> [u8; 32] {
    hkdf_sha256(
        secret,
        &upload_ikm(server_random, phone_random, upload_id),
        UPLOAD_REPLY_INFO.as_bytes(),
    )
}

/// 12-byte nonce: four zero bytes then the piece index as a big-endian u64.
/// Each upload uses fresh keys because the upload id is in the key material.
pub fn piece_nonce(index: u32) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[4..].copy_from_slice(&(index as u64).to_be_bytes());
    nonce
}

pub fn piece_aad(upload_id: &[u8; 16], index: u32, pieces: u32) -> Vec<u8> {
    let mut aad = Vec::with_capacity(PIECE_AAD_PREFIX.len() + 16 + 8);
    aad.extend_from_slice(PIECE_AAD_PREFIX);
    aad.extend_from_slice(upload_id);
    aad.extend_from_slice(&index.to_be_bytes());
    aad.extend_from_slice(&pieces.to_be_bytes());
    aad
}

pub fn reply_aad(upload_id: &[u8; 16], index: u32) -> Vec<u8> {
    let mut aad = Vec::with_capacity(REPLY_AAD_PREFIX.len() + 16 + 8);
    aad.extend_from_slice(REPLY_AAD_PREFIX);
    aad.extend_from_slice(upload_id);
    aad.extend_from_slice(&index.to_be_bytes());
    aad.extend_from_slice(&0u32.to_be_bytes());
    aad
}

/// Seals one upload piece. Index 0 is metadata (pass pieces = 0); data pieces
/// start at 1 and are bound to the total piece count.
pub fn seal_upload_piece(
    secret: &[u8; 32],
    server_random: &[u8; 32],
    phone_random: &[u8; 32],
    upload_id: &[u8; 16],
    index: u32,
    pieces: u32,
    plaintext: &[u8],
) -> Result<Vec<u8>, SnapError> {
    let key = upload_request_key(secret, server_random, phone_random, upload_id);
    let aad = piece_aad(upload_id, index, pieces);
    seal(&key, &piece_nonce(index), &aad, plaintext)
}

pub fn open_upload_piece(
    secret: &[u8; 32],
    server_random: &[u8; 32],
    phone_random: &[u8; 32],
    upload_id: &[u8; 16],
    index: u32,
    pieces: u32,
    sealed: &[u8],
) -> Result<Vec<u8>, SnapError> {
    let key = upload_request_key(secret, server_random, phone_random, upload_id);
    let aad = piece_aad(upload_id, index, pieces);
    open(&key, &piece_nonce(index), &aad, sealed)
}

pub fn seal_upload_reply(
    secret: &[u8; 32],
    server_random: &[u8; 32],
    phone_random: &[u8; 32],
    upload_id: &[u8; 16],
    index: u32,
    plaintext: &[u8],
) -> Result<Vec<u8>, SnapError> {
    let key = upload_reply_key(secret, server_random, phone_random, upload_id);
    seal_upload_reply_with_key(&key, upload_id, index, plaintext)
}

/// Seals an upload reply with a key made earlier, so an import that
/// finishes after the session stops still gets its one answer.
pub fn seal_upload_reply_with_key(
    key: &[u8; 32],
    upload_id: &[u8; 16],
    index: u32,
    plaintext: &[u8],
) -> Result<Vec<u8>, SnapError> {
    let aad = reply_aad(upload_id, index);
    seal(key, &piece_nonce(index), &aad, plaintext)
}

pub fn open_upload_reply(
    secret: &[u8; 32],
    server_random: &[u8; 32],
    phone_random: &[u8; 32],
    upload_id: &[u8; 16],
    index: u32,
    sealed: &[u8],
) -> Result<Vec<u8>, SnapError> {
    let key = upload_reply_key(secret, server_random, phone_random, upload_id);
    let aad = reply_aad(upload_id, index);
    open(&key, &piece_nonce(index), &aad, sealed)
}

pub fn pieces_for_size(size: u64) -> u32 {
    if size == 0 {
        return 0;
    }
    ((size - 1) / PIECE_PLAIN_MAX as u64 + 1) as u32
}
