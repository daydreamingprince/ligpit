//! Thin wrappers over ring for keys, proofs and sealed boxes.
//! No cipher or MAC is written here; ring does all of it.

use super::SnapError;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
use ring::hkdf::{Salt, HKDF_SHA256};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};

struct HkdfLen(usize);

impl ring::hkdf::KeyType for HkdfLen {
    fn len(&self) -> usize {
        self.0
    }
}

pub fn random_bytes(len: usize) -> Result<Vec<u8>, SnapError> {
    let mut out = vec![0u8; len];
    SystemRandom::new()
        .fill(&mut out)
        .map_err(|_| SnapError::Crypto)?;
    Ok(out)
}

pub fn random_array<const N: usize>() -> Result<[u8; N], SnapError> {
    let mut out = [0u8; N];
    SystemRandom::new()
        .fill(&mut out)
        .map_err(|_| SnapError::Crypto)?;
    Ok(out)
}

pub fn hkdf_sha256(salt: &[u8], ikm: &[u8], info: &[u8]) -> [u8; 32] {
    let salt = Salt::new(HKDF_SHA256, salt);
    let prk = salt.extract(ikm);
    let infos = [info];
    let okm = prk
        .expand(&infos, HkdfLen(32))
        .expect("HKDF-SHA256 can always produce 32 bytes");
    let mut out = [0u8; 32];
    okm.fill(&mut out).expect("output is 32 bytes");
    out
}

pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    let tag = hmac::sign(&key, message);
    let mut out = [0u8; 32];
    out.copy_from_slice(tag.as_ref());
    out
}

fn aead_key(key: &[u8; 32]) -> Result<LessSafeKey, SnapError> {
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, key).map_err(|_| SnapError::Crypto)?;
    Ok(LessSafeKey::new(unbound))
}

/// Seals with ChaCha20-Poly1305. Returns ciphertext followed by the 16-byte tag.
pub fn seal(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, SnapError> {
    let key = aead_key(key)?;
    let mut out = Vec::with_capacity(plaintext.len() + 16);
    out.extend_from_slice(plaintext);
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(*nonce),
        Aad::from(aad),
        &mut out,
    )
    .map_err(|_| SnapError::Crypto)?;
    Ok(out)
}

/// Opens a sealed box and returns the plaintext, or a content-free error.
pub fn open(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Vec<u8>, SnapError> {
    if sealed.len() < 16 {
        return Err(SnapError::BadPiece);
    }
    let key = aead_key(key)?;
    let mut buffer = sealed.to_vec();
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(*nonce),
            Aad::from(aad),
            &mut buffer,
        )
        .map_err(|_| SnapError::BadPiece)?;
    Ok(plain.to_vec())
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_decode(text: &str) -> Result<Vec<u8>, SnapError> {
    if !text.len().is_multiple_of(2) {
        return Err(SnapError::BadRequest);
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let high = hex_digit(pair[0]).ok_or(SnapError::BadRequest)?;
        let low = hex_digit(pair[1]).ok_or(SnapError::BadRequest)?;
        out.push((high << 4) | low);
    }
    Ok(out)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub fn decode_fixed<const N: usize>(text: &str) -> Result<[u8; N], SnapError> {
    let bytes = hex_decode(text)?;
    if bytes.len() != N {
        return Err(SnapError::BadRequest);
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// A 256-bit one-time secret. It is redacted in Debug and wiped on drop.
pub struct Secret([u8; 32]);

impl Secret {
    pub fn random() -> Result<Self, SnapError> {
        Ok(Self(random_array::<32>()?))
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn hex(&self) -> String {
        hex_encode(&self.0)
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // Volatile write keeps the wipe from being removed as a dead store.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}
