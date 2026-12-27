//! Checks a finished photo by its first bytes, before it can reach Inbox.

use super::SnapError;
use crate::decode::MAX_IMAGE_PIXELS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Jpeg,
    Png,
    Heic,
    Webp,
}

impl ImageKind {
    pub fn mime(self) -> &'static str {
        match self {
            ImageKind::Jpeg => "image/jpeg",
            ImageKind::Png => "image/png",
            ImageKind::Heic => "image/heic",
            ImageKind::Webp => "image/webp",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ImageKind::Jpeg => "jpg",
            ImageKind::Png => "png",
            ImageKind::Heic => "heic",
            ImageKind::Webp => "webp",
        }
    }

    pub fn from_mime(mime: &str) -> Option<Self> {
        match mime {
            "image/jpeg" => Some(ImageKind::Jpeg),
            "image/png" => Some(ImageKind::Png),
            "image/heic" => Some(ImageKind::Heic),
            "image/webp" => Some(ImageKind::Webp),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    pub kind: ImageKind,
    pub width: u32,
    pub height: u32,
}

pub fn inspect_image(bytes: &[u8]) -> Result<ImageInfo, SnapError> {
    let kind = detect_kind(bytes)?;
    let (width, height) = match kind {
        ImageKind::Jpeg => jpeg_size(bytes).ok_or(SnapError::UnsupportedType)?,
        ImageKind::Png => png_size(bytes).ok_or(SnapError::UnsupportedType)?,
        ImageKind::Heic => heic_size(bytes).ok_or(SnapError::UnsupportedType)?,
        ImageKind::Webp => webp_size(bytes).ok_or(SnapError::UnsupportedType)?,
    };
    if width == 0 || height == 0 {
        return Err(SnapError::UnsupportedType);
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_IMAGE_PIXELS {
        return Err(SnapError::TooManyPixels);
    }
    Ok(ImageInfo {
        kind,
        width,
        height,
    })
}

fn detect_kind(bytes: &[u8]) -> Result<ImageKind, SnapError> {
    if bytes.len() >= 3 && bytes[..3] == [0xff, 0xd8, 0xff] {
        return Ok(ImageKind::Jpeg);
    }
    if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] {
        return Ok(ImageKind::Png);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Ok(ImageKind::Webp);
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if [b"heic", b"heix", b"hevc", b"hevx", b"mif1", b"msf1"]
            .iter()
            .any(|candidate| brand == *candidate)
        {
            return Ok(ImageKind::Heic);
        }
    }
    Err(SnapError::UnsupportedType)
}

fn be_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn be_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let slice = bytes.get(at..at + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn le_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let slice = bytes.get(at..at + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn le_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn le_u24(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at + 3)?;
    Some(u32::from(slice[0]) | (u32::from(slice[1]) << 8) | (u32::from(slice[2]) << 16))
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    Some((be_u32(bytes, 16)?, be_u32(bytes, 20)?))
}

fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut pos = 2usize;
    while pos + 1 < bytes.len() {
        if bytes[pos] != 0xff {
            return None;
        }
        while pos < bytes.len() && bytes[pos] == 0xff {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xd9 || marker == 0xda {
            return None;
        }
        if marker == 0x01 || (0xd0..=0xd8).contains(&marker) {
            continue;
        }
        let length = usize::from(be_u16(bytes, pos)?);
        if length < 2 || pos + length > bytes.len() {
            return None;
        }
        if (0xc0..=0xcf).contains(&marker) && marker != 0xc4 && marker != 0xc8 && marker != 0xcc {
            if length < 7 {
                return None;
            }
            let height = u32::from(be_u16(bytes, pos + 3)?);
            let width = u32::from(be_u16(bytes, pos + 5)?);
            return Some((width, height));
        }
        pos += length;
    }
    None
}

fn webp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let chunk = bytes.get(12..16)?;
    match chunk {
        b"VP8X" => {
            if bytes.len() < 30 {
                return None;
            }
            let width = le_u24(bytes, 24)? + 1;
            let height = le_u24(bytes, 27)? + 1;
            Some((width, height))
        }
        b"VP8 " => {
            if bytes.len() < 30 || bytes.get(23..26)? != [0x9d, 0x01, 0x2a] {
                return None;
            }
            let width = u32::from(le_u16(bytes, 26)? & 0x3fff);
            let height = u32::from(le_u16(bytes, 28)? & 0x3fff);
            Some((width, height))
        }
        b"VP8L" => {
            if bytes.len() < 25 || bytes[20] != 0x2f {
                return None;
            }
            let bits = le_u32(bytes, 21)?;
            let width = (bits & 0x3fff) + 1;
            let height = ((bits >> 14) & 0x3fff) + 1;
            Some((width, height))
        }
        _ => None,
    }
}

fn heic_size(bytes: &[u8]) -> Option<(u32, u32)> {
    find_ispe(bytes, 0, bytes.len(), 0)
}

fn find_ispe(bytes: &[u8], mut pos: usize, end: usize, depth: usize) -> Option<(u32, u32)> {
    if depth > 8 {
        return None;
    }
    while pos + 8 <= end {
        let size32 = be_u32(bytes, pos)?;
        let kind = bytes.get(pos + 4..pos + 8)?;
        let (size, header) = if size32 == 1 {
            let high = u64::from(be_u32(bytes, pos + 8)?);
            let low = u64::from(be_u32(bytes, pos + 12)?);
            ((high << 32) | low, 16usize)
        } else if size32 == 0 {
            ((end - pos) as u64, 8usize)
        } else {
            (u64::from(size32), 8usize)
        };
        if size < header as u64 || pos as u64 + size > end as u64 {
            return None;
        }
        let body = pos + header;
        let box_end = pos + size as usize;
        if kind == b"ispe" {
            if box_end < body + 12 {
                return None;
            }
            let width = be_u32(bytes, body + 4)?;
            let height = be_u32(bytes, body + 8)?;
            return Some((width, height));
        }
        if kind == b"meta" {
            return find_ispe(bytes, body + 4, box_end, depth + 1);
        }
        if kind == b"iprp" || kind == b"ipco" {
            if let Some(found) = find_ispe(bytes, body, box_end, depth + 1) {
                return Some(found);
            }
        }
        pos = box_end;
    }
    None
}
