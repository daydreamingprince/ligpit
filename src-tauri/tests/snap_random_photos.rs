//! Random Phone Snap photo headers: generated starts, changed, checked and imported.
//!
//! The short test runs with the normal suite. The ignored long test takes
//! `SNAP_RANDOM_SEED` and `SNAP_RANDOM_SECONDS` so it can run in parts.

use ligpit_lib::snap::protocol::{self, UploadMeta};
use ligpit_lib::snap::{Session, SessionOptions, SnapError};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SECRET: [u8; 32] = [0x11; 32];
const SERVER_RANDOM: [u8; 32] = [0x22; 32];
const PHONE: [u8; 32] = [0x33; 32];
const MAX_CASE_TIME: Duration = Duration::from_secs(2);
const MAX_HEAP_GROWTH_BYTES: usize = 8 * 1024 * 1024;
const MAX_RUN_GROWTH_BYTES: usize = 16 * 1024 * 1024;
const SHORT_FILES: usize = 256;

static RANDOM_LOCK: Mutex<()> = Mutex::new(());

#[cfg(debug_assertions)]
fn heap_live_bytes() -> usize {
    ligpit_lib::memory::testing::heap_live_bytes()
}

#[cfg(not(debug_assertions))]
fn heap_live_bytes() -> usize {
    0
}

#[cfg(debug_assertions)]
struct HeapProbe {
    before: usize,
}

#[cfg(debug_assertions)]
impl HeapProbe {
    fn begin() -> Self {
        let before = ligpit_lib::memory::testing::heap_live_bytes();
        let _ = ligpit_lib::memory::testing::reset_heap_peak();
        Self { before }
    }

    fn growth(&self) -> usize {
        ligpit_lib::memory::testing::heap_peak_bytes().saturating_sub(self.before)
    }
}

#[cfg(not(debug_assertions))]
struct HeapProbe;

#[cfg(not(debug_assertions))]
impl HeapProbe {
    fn begin() -> Self {
        Self
    }

    fn growth(&self) -> usize {
        0
    }
}

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        let mut rng = Self(seed);
        let _ = rng.next_u64();
        rng
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        if n <= 1 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }

    fn byte(&mut self) -> u8 {
        (self.next_u64() & 0xff) as u8
    }

    fn bool(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn choose<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Jpeg,
    Png,
    Heic,
    Webp,
}

impl Kind {
    fn mime(self) -> &'static str {
        match self {
            Kind::Jpeg => "image/jpeg",
            Kind::Png => "image/png",
            Kind::Heic => "image/heic",
            Kind::Webp => "image/webp",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Kind::Jpeg => "jpg",
            Kind::Png => "png",
            Kind::Heic => "heic",
            Kind::Webp => "webp",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Jpeg => "jpeg",
            Kind::Png => "png",
            Kind::Heic => "heic",
            Kind::Webp => "webp",
        }
    }

    fn index(self) -> usize {
        match self {
            Kind::Jpeg => 0,
            Kind::Png => 1,
            Kind::Heic => 2,
            Kind::Webp => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Valid,
    Sizes,
    Lengths,
    Nesting,
    Counts,
    CutEnd,
    Joined,
    HugeDims,
    FlipBytes,
    AppendGarbage,
}

impl Op {
    fn label(self) -> &'static str {
        match self {
            Op::Valid => "valid",
            Op::Sizes => "sizes",
            Op::Lengths => "lengths",
            Op::Nesting => "nesting",
            Op::Counts => "counts",
            Op::CutEnd => "cut-end",
            Op::Joined => "joined",
            Op::HugeDims => "huge-dims",
            Op::FlipBytes => "flip-bytes",
            Op::AppendGarbage => "append-garbage",
        }
    }
}

const COMMON_OPS: [Op; 10] = [
    Op::Valid,
    Op::Valid,
    Op::Sizes,
    Op::Lengths,
    Op::Counts,
    Op::CutEnd,
    Op::Joined,
    Op::HugeDims,
    Op::FlipBytes,
    Op::AppendGarbage,
];
const HEIC_OPS: [Op; 12] = [
    Op::Valid,
    Op::Valid,
    Op::Sizes,
    Op::Lengths,
    Op::Nesting,
    Op::Nesting,
    Op::Counts,
    Op::CutEnd,
    Op::Joined,
    Op::HugeDims,
    Op::FlipBytes,
    Op::AppendGarbage,
];
const ALL_KINDS: [Kind; 4] = [Kind::Jpeg, Kind::Png, Kind::Heic, Kind::Webp];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WebpVariant {
    Vp8x,
    Vp8,
    Vp8l,
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn jpeg_sof_marker(marker: u8) -> bool {
    (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc)
}

fn payload_bytes(rng: &mut Rng, len: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; len];
    for byte in &mut bytes {
        *byte = rng.byte();
    }
    bytes
}

// ---------- Valid starting headers ----------

fn jpeg_base(rng: &mut Rng, width: u16, height: u16, segments: usize, payload: usize) -> Vec<u8> {
    let mut out = vec![0xff, 0xd8];
    for index in 0..segments {
        let marker = 0xe0 + (index % 16) as u8;
        let body_len = 4 + rng.below(24);
        out.push(0xff);
        out.push(marker);
        out.extend_from_slice(&((body_len + 2) as u16).to_be_bytes());
        for _ in 0..body_len {
            out.push((rng.byte() & 0x7f) | 1);
        }
    }
    let sof_marker = rng.choose(&[0xc0u8, 0xc1, 0xc2, 0xc3]);
    out.extend_from_slice(&[0xff, sof_marker]);
    let components = 3usize;
    let length = (8 + 3 * components) as u16;
    out.extend_from_slice(&length.to_be_bytes());
    out.push(8);
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.push(components as u8);
    for component in 0..components {
        out.extend_from_slice(&[(component + 1) as u8, 0x11, 0]);
    }
    out.extend_from_slice(b"invented-photo-");
    while out.len() < payload {
        out.push(0x5a);
    }
    out.extend_from_slice(&[0xff, 0xd9]);
    out
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out
}

fn png_base(
    rng: &mut Rng,
    width: u32,
    height: u32,
    extra_chunks: usize,
    payload: usize,
) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    for index in 0..extra_chunks {
        let data_len = rng.below(24);
        let data = payload_bytes(rng, data_len);
        let kind = if index % 2 == 0 { b"tEXt" } else { b"iTXt" };
        out.extend_from_slice(&png_chunk(kind, &data));
    }
    let idat = payload_bytes(rng, payload.max(1));
    out.extend_from_slice(&png_chunk(b"IDAT", &idat));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

fn webp_chunk(fourcc: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + data.len() + 1);
    out.extend_from_slice(fourcc);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
    out
}

fn webp_base(
    rng: &mut Rng,
    variant: WebpVariant,
    width: u32,
    height: u32,
    extra_chunks: usize,
    payload: usize,
) -> Vec<u8> {
    let mut first = Vec::new();
    let fourcc: &[u8; 4] = match variant {
        WebpVariant::Vp8x => {
            first.extend_from_slice(&[0, 0, 0, 0]);
            first.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
            first.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
            b"VP8X"
        }
        WebpVariant::Vp8 => {
            first.extend_from_slice(&[0x11, 0x22, 0x33]);
            first.extend_from_slice(&[0x9d, 0x01, 0x2a]);
            first.extend_from_slice(&(width as u16).to_le_bytes());
            first.extend_from_slice(&(height as u16).to_le_bytes());
            for _ in 0..payload.min(32) {
                first.push(rng.byte());
            }
            b"VP8 "
        }
        WebpVariant::Vp8l => {
            first.push(0x2f);
            let bits = (width - 1) | ((height - 1) << 14);
            first.extend_from_slice(&bits.to_le_bytes());
            for _ in 0..payload.min(32) {
                first.push(rng.byte());
            }
            b"VP8L"
        }
    };
    let mut body = webp_chunk(fourcc, &first);
    for index in 0..extra_chunks {
        let data_len = rng.below(24);
        let data = payload_bytes(rng, data_len);
        let kind = match index % 3 {
            0 => b"EXIF",
            1 => b"XMP ",
            _ => b"ALPH",
        };
        body.extend_from_slice(&webp_chunk(kind, &data));
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32 + 4).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(&body);
    out
}

fn heic_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

fn heic_box64(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + body.len());
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(&((16 + body.len()) as u64).to_be_bytes());
    out.extend_from_slice(body);
    out
}

fn heic_ispe(width: u32, height: u32, extended: bool) -> Vec<u8> {
    let mut body = vec![0, 0, 0, 0];
    body.extend_from_slice(&width.to_be_bytes());
    body.extend_from_slice(&height.to_be_bytes());
    if extended {
        heic_box64(b"ispe", &body)
    } else {
        heic_box(b"ispe", &body)
    }
}

fn heic_base(
    rng: &mut Rng,
    width: u32,
    height: u32,
    extra_boxes: usize,
    payload: usize,
) -> Vec<u8> {
    let mut ftyp_body = Vec::new();
    ftyp_body.extend_from_slice(b"heic");
    ftyp_body.extend_from_slice(&[0, 0, 0, 0]);
    ftyp_body.extend_from_slice(b"mif1");
    ftyp_body.extend_from_slice(b"heic");
    let mut out = heic_box(b"ftyp", &ftyp_body);

    let mut ipco_body = Vec::new();
    for _ in 0..extra_boxes {
        ipco_body.extend_from_slice(&heic_box(b"free", &[0, 0, 0, 0]));
    }
    let extended = rng.bool(25);
    ipco_body.extend_from_slice(&heic_ispe(width, height, extended));
    for _ in 0..extra_boxes {
        ipco_body.extend_from_slice(&heic_box(b"free", &[0, 0, 0, 0]));
    }
    let ipco = heic_box(b"ipco", &ipco_body);
    let iprp = heic_box(b"iprp", &ipco);
    let mut meta_body = vec![0, 0, 0, 0];
    meta_body.extend_from_slice(&iprp);
    let meta = heic_box(b"meta", &meta_body);
    out.extend_from_slice(&meta);
    if payload > 0 {
        let data = payload_bytes(rng, payload.min(512));
        out.extend_from_slice(&heic_box(b"mdat", &data));
    }
    out
}

fn build_base(rng: &mut Rng, kind: Kind) -> Vec<u8> {
    let width = 1 + rng.below(4096) as u32;
    let height = 1 + rng.below(4096) as u32;
    let payload = 16 + rng.below(512);
    match kind {
        Kind::Jpeg => {
            let segments = rng.below(3);
            jpeg_base(rng, width as u16, height as u16, segments, payload)
        }
        Kind::Png => {
            let extra_chunks = rng.below(3);
            png_base(rng, width, height, extra_chunks, payload)
        }
        Kind::Heic => {
            let extra_boxes = rng.below(3);
            heic_base(rng, width, height, extra_boxes, payload)
        }
        Kind::Webp => {
            let variant = rng.choose(&[WebpVariant::Vp8x, WebpVariant::Vp8, WebpVariant::Vp8l]);
            let extra_chunks = rng.below(3);
            webp_base(rng, variant, width, height, extra_chunks, payload)
        }
    }
}

// ---------- Locating fields in valid starts ----------

fn jpeg_sof_positions(bytes: &[u8]) -> Option<(usize, usize)> {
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
        let high = *bytes.get(pos)?;
        let low = *bytes.get(pos + 1)?;
        let length = usize::from(u16::from_be_bytes([high, low]));
        if jpeg_sof_marker(marker) {
            if length < 7 || pos + length > bytes.len() {
                return None;
            }
            return Some((pos + 3, pos + 5));
        }
        if length < 2 || pos + length > bytes.len() {
            return None;
        }
        pos += length;
    }
    None
}

fn jpeg_length_positions(bytes: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut pos = 2usize;
    while pos + 1 < bytes.len() {
        if bytes[pos] != 0xff {
            break;
        }
        while pos < bytes.len() && bytes[pos] == 0xff {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd8).contains(&marker) {
            continue;
        }
        let Some(high) = bytes.get(pos).copied() else {
            break;
        };
        let Some(low) = bytes.get(pos + 1).copied() else {
            break;
        };
        let length = usize::from(u16::from_be_bytes([high, low]));
        out.push(pos);
        if jpeg_sof_marker(marker) {
            break;
        }
        if length < 2 || pos + length > bytes.len() {
            break;
        }
        pos += length;
    }
    out
}

fn png_chunk_length_positions(bytes: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut pos = 8usize;
    while pos + 12 <= bytes.len() {
        out.push(pos);
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        match pos.checked_add(12).and_then(|next| next.checked_add(len)) {
            Some(next) if next <= bytes.len() => pos = next,
            _ => break,
        }
    }
    out
}

fn webp_length_positions(bytes: &[u8]) -> Vec<usize> {
    let mut out = vec![4];
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        out.push(pos + 4);
        let len = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let Some(next) = pos
            .checked_add(8)
            .and_then(|next| next.checked_add(len))
            .and_then(|next| next.checked_add(len % 2))
        else {
            break;
        };
        if next > bytes.len() {
            break;
        }
        pos = next;
    }
    out
}

fn webp_variant(bytes: &[u8]) -> Option<WebpVariant> {
    match bytes.get(12..16)? {
        b"VP8X" => Some(WebpVariant::Vp8x),
        b"VP8 " => Some(WebpVariant::Vp8),
        b"VP8L" => Some(WebpVariant::Vp8l),
        _ => None,
    }
}

fn heic_ispe_offset(bytes: &[u8]) -> Option<(usize, usize)> {
    let fourcc = find_subslice(bytes, b"ispe")?;
    let box_start = fourcc.checked_sub(4)?;
    let header = if u32::from_be_bytes([
        bytes[box_start],
        bytes[box_start + 1],
        bytes[box_start + 2],
        bytes[box_start + 3],
    ]) == 1
    {
        16
    } else {
        8
    };
    let body = box_start.checked_add(header)?;
    Some((body + 4, body + 8))
}

fn write_u16_be(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

fn write_u32_be(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

fn write_u32_le(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_u24_le(bytes: &mut [u8], at: usize, value: u32) {
    let raw = value.to_le_bytes();
    bytes[at..at + 3].copy_from_slice(&raw[..3]);
}

fn set_webp_dims(bytes: &mut [u8], variant: WebpVariant, width: u32, height: u32) {
    match variant {
        WebpVariant::Vp8x => {
            let width = width.saturating_sub(1).min(0x00ff_ffff);
            let height = height.saturating_sub(1).min(0x00ff_ffff);
            write_u24_le(bytes, 24, width);
            write_u24_le(bytes, 27, height);
        }
        WebpVariant::Vp8 => {
            write_u16_le(bytes, 26, width as u16);
            write_u16_le(bytes, 28, height as u16);
        }
        WebpVariant::Vp8l => {
            let width = width.saturating_sub(1).min(0x3fff);
            let height = height.saturating_sub(1).min(0x3fff);
            let bits = width | (height << 14);
            write_u32_le(bytes, 21, bits);
        }
    }
}

fn write_u16_le(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

const MODERATE_PAIRS: &[(u32, u32)] = &[
    (1, 1),
    (0, 1),
    (1, 0),
    (2, 2),
    (255, 256),
    (4096, 4096),
    (65535, 65535),
    (0xffff_ffff, 0xffff_ffff),
];

const JPEG_MODERATE_DIMS: &[(u16, u16)] = &[
    (1, 1),
    (0, 1),
    (1, 0),
    (2, 2),
    (255, 256),
    (4096, 4096),
    (65535, 65535),
];

const JPEG_HUGE_DIMS: &[(u16, u16)] = &[
    (0, 0),
    (0, 1),
    (1, 0),
    (1, 1),
    (7211, 7211),
    (7212, 7211),
    (7211, 7212),
    (8000, 6500),
    (8000, 6501),
    (65535, 65535),
    (65535, 1),
    (1, 65535),
];

const HUGE_PAIRS: &[(u32, u32)] = &[
    (0, 0),
    (0, 1),
    (1, 0),
    (1, 1),
    (7211, 7211),
    (7212, 7211),
    (7211, 7212),
    (8000, 6500),
    (8000, 6501),
    (65535, 65535),
    (1_000_000, 1),
    (0xffff_ffff, 1),
    (0xffff_ffff, 0xffff_ffff),
];

fn moderate_pair(rng: &mut Rng) -> (u32, u32) {
    rng.choose(MODERATE_PAIRS)
}

fn huge_pair(rng: &mut Rng) -> (u32, u32) {
    rng.choose(HUGE_PAIRS)
}

// ---------- Changes to valid starts ----------

fn mutate_sizes(rng: &mut Rng, kind: Kind) -> Vec<u8> {
    let mut bytes = build_base(rng, kind);
    match kind {
        Kind::Jpeg => {
            if let Some((height_at, width_at)) = jpeg_sof_positions(&bytes) {
                let (width, height) = rng.choose(JPEG_MODERATE_DIMS);
                write_u16_be(&mut bytes, height_at, height);
                write_u16_be(&mut bytes, width_at, width);
                let precision = rng.choose(&[0u8, 1, 8, 12, 16, 255]);
                bytes[height_at - 1] = precision;
            }
        }
        Kind::Png => {
            let (width, height) = moderate_pair(rng);
            write_u32_be(&mut bytes, 16, width);
            write_u32_be(&mut bytes, 20, height);
            for byte in &mut bytes[24..29] {
                *byte = rng.choose(&[0u8, 1, 2, 3, 8, 16, 255]);
            }
        }
        Kind::Webp => {
            if let Some(variant) = webp_variant(&bytes) {
                let (width, height) = moderate_pair(rng);
                set_webp_dims(&mut bytes, variant, width, height);
                match variant {
                    WebpVariant::Vp8x => {
                        for byte in &mut bytes[20..24] {
                            *byte = rng.byte();
                        }
                    }
                    WebpVariant::Vp8 => {
                        for byte in &mut bytes[20..23] {
                            *byte = rng.byte();
                        }
                    }
                    WebpVariant::Vp8l => {
                        bytes[20] = rng.choose(&[0x2fu8, 0x2f, 0x00, 0x2e, 0xff]);
                    }
                }
            }
        }
        Kind::Heic => {
            if let Some((width_at, height_at)) = heic_ispe_offset(&bytes) {
                let (width, height) = moderate_pair(rng);
                write_u32_be(&mut bytes, width_at, width);
                write_u32_be(&mut bytes, height_at, height);
                for byte in &mut bytes[width_at - 4..width_at] {
                    *byte = rng.byte();
                }
            }
        }
    }
    bytes
}

fn mutate_lengths(rng: &mut Rng, kind: Kind) -> Vec<u8> {
    let mut bytes = build_base(rng, kind);
    match kind {
        Kind::Jpeg => {
            let positions = jpeg_length_positions(&bytes);
            if !positions.is_empty() {
                let at = rng.choose(&positions);
                let old = u16::from_be_bytes([bytes[at], bytes[at + 1]]);
                let new = rng.choose(&[
                    0u16,
                    1,
                    2,
                    3,
                    4,
                    6,
                    7,
                    8,
                    16,
                    17,
                    old.saturating_sub(1),
                    old.saturating_add(1),
                    old.saturating_mul(2),
                    0xffff,
                ]);
                write_u16_be(&mut bytes, at, new);
            }
        }
        Kind::Png => {
            let positions = png_chunk_length_positions(&bytes);
            if !positions.is_empty() {
                let at = rng.choose(&positions);
                let old =
                    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
                let new = rng.choose(&[
                    0u32,
                    1,
                    2,
                    4,
                    8,
                    12,
                    13,
                    14,
                    old.saturating_sub(1),
                    old.saturating_add(1),
                    0xffff_ffff,
                ]);
                write_u32_be(&mut bytes, at, new);
            }
        }
        Kind::Webp => {
            let positions = webp_length_positions(&bytes);
            if !positions.is_empty() {
                let at = rng.choose(&positions);
                let old =
                    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
                let new = rng.choose(&[
                    0u32,
                    1,
                    2,
                    4,
                    8,
                    10,
                    old.saturating_sub(1),
                    old.saturating_add(1),
                    0xffff_ffff,
                ]);
                write_u32_le(&mut bytes, at, new);
            }
        }
        Kind::Heic => {
            let fourcc = rng.choose(&[b"meta", b"ipco", b"ispe"]);
            if let Some(at) = find_subslice(&bytes, fourcc) {
                if let Some(box_start) = at.checked_sub(4) {
                    let old32 = u32::from_be_bytes([
                        bytes[box_start],
                        bytes[box_start + 1],
                        bytes[box_start + 2],
                        bytes[box_start + 3],
                    ]);
                    if old32 == 1 && box_start + 16 <= bytes.len() {
                        let old = u64::from_be_bytes([
                            bytes[box_start + 8],
                            bytes[box_start + 9],
                            bytes[box_start + 10],
                            bytes[box_start + 11],
                            bytes[box_start + 12],
                            bytes[box_start + 13],
                            bytes[box_start + 14],
                            bytes[box_start + 15],
                        ]);
                        let new = rng.choose(&[
                            0u64,
                            1,
                            15,
                            16,
                            old.saturating_sub(1),
                            old.saturating_add(1),
                            old.saturating_add(4),
                            u64::MAX,
                        ]);
                        bytes[box_start + 8..box_start + 16].copy_from_slice(&new.to_be_bytes());
                    } else {
                        let old = u64::from(old32);
                        let new = rng.choose(&[
                            0u32,
                            1,
                            2,
                            7,
                            8,
                            old.saturating_sub(1) as u32,
                            old.saturating_add(1) as u32,
                            old.saturating_add(4) as u32,
                            0xffff_ffff,
                        ]);
                        write_u32_be(&mut bytes, box_start, new);
                    }
                }
            }
        }
    }
    bytes
}

fn heic_ftyp() -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"heic");
    body.extend_from_slice(&[0, 0, 0, 0]);
    body.extend_from_slice(b"mif1");
    body.extend_from_slice(b"heic");
    heic_box(b"ftyp", &body)
}

fn mutate_nesting(rng: &mut Rng) -> Vec<u8> {
    let width = 1 + rng.below(4096) as u32;
    let height = 1 + rng.below(4096) as u32;
    let relative_depth = rng.choose(&[0usize, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 16, 32, 64]);
    // A normal meta -> iprp -> ipco -> ispe start has three recursive steps.
    let wrappers = relative_depth + 3;
    let mut inner = heic_ispe(width, height, rng.bool(25));
    for level in 0..wrappers {
        inner = match level % 3 {
            0 => heic_box(b"ipco", &inner),
            1 => heic_box(b"iprp", &inner),
            _ => {
                let mut body = vec![0, 0, 0, 0];
                body.extend_from_slice(&inner);
                heic_box(b"meta", &body)
            }
        };
    }
    let mut out = heic_ftyp();
    out.extend_from_slice(&inner);
    if rng.bool(50) {
        out.extend_from_slice(&heic_box(b"mdat", &payload_bytes(rng, 32)));
    }
    out
}

fn mutate_counts(rng: &mut Rng, kind: Kind) -> Vec<u8> {
    match kind {
        Kind::Jpeg => {
            let width = 1 + rng.below(4096) as u16;
            let height = 1 + rng.below(4096) as u16;
            let segments = rng.below(2);
            let payload = 16 + rng.below(512);
            let mut bytes = jpeg_base(rng, width, height, segments, payload);
            let count = rng.choose(&[0usize, 1, 2, 4, 8, 32, 128, 512, 2048]);
            if count > 0 {
                let mut insert = Vec::with_capacity(count * 4);
                for index in 0..count {
                    insert.extend_from_slice(&[0xff, 0xe0 + (index % 16) as u8, 0x00, 0x02]);
                }
                bytes.splice(2..2, insert);
            }
            if let Some((_, width_at)) = jpeg_sof_positions(&bytes) {
                let components_at = width_at + 2;
                if components_at < bytes.len() {
                    bytes[components_at] = rng.choose(&[0u8, 1, 3, 4, 255]);
                }
            }
            bytes
        }
        Kind::Png => {
            let width = 1 + rng.below(4096) as u32;
            let height = 1 + rng.below(4096) as u32;
            let payload = 16 + rng.below(512);
            let extra_chunks = rng.below(2);
            let mut bytes = png_base(rng, width, height, extra_chunks, payload);
            let count = rng.choose(&[0usize, 1, 2, 8, 64, 256, 1024]);
            if count > 0 {
                let chunk = png_chunk(b"tEXt", &[]);
                let mut insert = Vec::with_capacity(count * chunk.len());
                for _ in 0..count {
                    insert.extend_from_slice(&chunk);
                }
                bytes.splice(33..33, insert);
            }
            bytes
        }
        Kind::Webp => {
            let width = 1 + rng.below(4096) as u32;
            let height = 1 + rng.below(4096) as u32;
            let variant = rng.choose(&[WebpVariant::Vp8x, WebpVariant::Vp8, WebpVariant::Vp8l]);
            let payload = 16 + rng.below(512);
            let extra_chunks = rng.below(2);
            let mut bytes = webp_base(rng, variant, width, height, extra_chunks, payload);
            let count = rng.choose(&[0usize, 1, 2, 8, 64, 256, 1024]);
            let chunk = webp_chunk(b"EXIF", &[]);
            for _ in 0..count {
                bytes.extend_from_slice(&chunk);
            }
            let size = (bytes.len() as u32).saturating_sub(8);
            write_u32_le(&mut bytes, 4, size);
            bytes
        }
        Kind::Heic => {
            let width = 1 + rng.below(4096) as u32;
            let height = 1 + rng.below(4096) as u32;
            let extra_boxes = rng.choose(&[0usize, 1, 2, 8, 64, 256, 1024]);
            let payload = 16 + rng.below(512);
            heic_base(rng, width, height, extra_boxes, payload)
        }
    }
}

fn mutate_cut_end(rng: &mut Rng, kind: Kind) -> Vec<u8> {
    let mut bytes = build_base(rng, kind);
    let len = bytes.len();
    let fixed = [
        0usize, 1, 2, 3, 4, 5, 7, 8, 11, 12, 13, 15, 16, 17, 19, 20, 21, 23, 24, 25, 27, 29, 30,
        31, 32, 33,
    ];
    let mut cut = if rng.bool(50) {
        rng.choose(&fixed)
    } else {
        rng.below(len + 1)
    };
    if rng.bool(25) {
        cut = len.saturating_sub(1);
    }
    bytes.truncate(cut.min(len));
    bytes
}

fn mutate_joined(rng: &mut Rng, kind: Kind) -> Vec<u8> {
    let first = build_base(rng, kind);
    let second_kind = rng.choose(&ALL_KINDS);
    let second = build_base(rng, second_kind);
    let mut out = Vec::new();
    match rng.below(4) {
        0 => {
            out.extend_from_slice(&first);
            out.extend_from_slice(&second);
        }
        1 => {
            out.extend_from_slice(&first);
            let take = rng.below(second.len() + 1);
            out.extend_from_slice(&second[..take]);
        }
        2 => {
            let take = rng.below(first.len() + 1);
            out.extend_from_slice(&first[..take]);
            out.extend_from_slice(&second);
        }
        _ => {
            out.extend_from_slice(&first);
            out.extend_from_slice(&first);
        }
    }
    out
}

fn mutate_huge_dims(rng: &mut Rng, kind: Kind) -> Vec<u8> {
    let mut bytes = build_base(rng, kind);
    match kind {
        Kind::Jpeg => {
            if let Some((height_at, width_at)) = jpeg_sof_positions(&bytes) {
                let (width, height) = rng.choose(JPEG_HUGE_DIMS);
                write_u16_be(&mut bytes, height_at, height);
                write_u16_be(&mut bytes, width_at, width);
            }
        }
        Kind::Png => {
            let (width, height) = huge_pair(rng);
            write_u32_be(&mut bytes, 16, width);
            write_u32_be(&mut bytes, 20, height);
        }
        Kind::Heic => {
            if let Some((width_at, height_at)) = heic_ispe_offset(&bytes) {
                let (width, height) = huge_pair(rng);
                write_u32_be(&mut bytes, width_at, width);
                write_u32_be(&mut bytes, height_at, height);
            }
        }
        Kind::Webp => {
            if let Some(variant) = webp_variant(&bytes) {
                let (width, height) = huge_pair(rng);
                set_webp_dims(&mut bytes, variant, width, height);
            }
        }
    }
    bytes
}

fn mutate_flip_bytes(rng: &mut Rng, kind: Kind) -> Vec<u8> {
    let mut bytes = build_base(rng, kind);
    if !bytes.is_empty() {
        let flips = 1 + rng.below(4);
        for _ in 0..flips {
            let at = rng.below(bytes.len());
            let bit = 1u8 << rng.below(8);
            bytes[at] ^= bit;
        }
    }
    bytes
}

fn mutate_append_garbage(rng: &mut Rng, kind: Kind) -> Vec<u8> {
    let mut bytes = build_base(rng, kind);
    let extra_len = 1 + rng.below(64);
    let extra = payload_bytes(rng, extra_len);
    bytes.extend_from_slice(&extra);
    bytes
}

fn generate_case(rng: &mut Rng, kind: Kind, op: Op) -> Vec<u8> {
    match op {
        Op::Valid => build_base(rng, kind),
        Op::Sizes => mutate_sizes(rng, kind),
        Op::Lengths => mutate_lengths(rng, kind),
        Op::Nesting => mutate_nesting(rng),
        Op::Counts => mutate_counts(rng, kind),
        Op::CutEnd => mutate_cut_end(rng, kind),
        Op::Joined => mutate_joined(rng, kind),
        Op::HugeDims => mutate_huge_dims(rng, kind),
        Op::FlipBytes => mutate_flip_bytes(rng, kind),
        Op::AppendGarbage => mutate_append_garbage(rng, kind),
    }
}

// ---------- The same receive check and import a photo goes through ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Accepted,
    Refused,
}

fn numbered_upload_id(case: u64) -> [u8; 16] {
    let mut id = [0u8; 16];
    id[8..].copy_from_slice(&case.to_be_bytes());
    id
}

fn receive_and_import(
    inbox: &Path,
    temp: &Path,
    case: u64,
    kind: Kind,
    bytes: &[u8],
) -> Result<Outcome, String> {
    let id = numbered_upload_id(case);
    let mut options = SessionOptions::new(inbox.to_path_buf(), temp.to_path_buf());
    options.secret = Some(SECRET);
    options.server_random = Some(SERVER_RANDOM);
    let mut session =
        Session::with_options(options).map_err(|error| format!("session refused: {error:?}"))?;
    let server_random = session
        .server_random()
        .map_err(|error| format!("hello refused: {error:?}"))?;
    let proof = protocol::phone_proof(&SECRET, &server_random, &PHONE);
    session
        .verify_hello(&PHONE, &proof)
        .map_err(|error| format!("pairing refused: {error:?}"))?;

    let meta = UploadMeta {
        name: format!("invented-{case}"),
        mime: kind.mime().to_string(),
        size: bytes.len() as u64,
        pieces: protocol::pieces_for_size(bytes.len() as u64),
    };
    let plain = serde_json::to_vec(&meta).map_err(|error| format!("meta json: {error}"))?;
    let sealed = protocol::seal_upload_piece(&SECRET, &server_random, &PHONE, &id, 0, 0, &plain)
        .map_err(|error| format!("seal meta: {error:?}"))?;
    match session.open_piece(&id, 0, &sealed) {
        Ok(_) => {}
        Err(SnapError::BadMetadata) => return Ok(Outcome::Refused),
        Err(error) => return Err(format!("metadata refused unexpectedly: {error:?}")),
    }
    let pieces = meta.pieces;
    for index in 0..pieces {
        let start = index as usize * protocol::PIECE_PLAIN_MAX;
        let end = (start + protocol::PIECE_PLAIN_MAX).min(bytes.len());
        let sealed = protocol::seal_upload_piece(
            &SECRET,
            &server_random,
            &PHONE,
            &id,
            index + 1,
            pieces,
            &bytes[start..end],
        )
        .map_err(|error| format!("seal data piece {index}: {error:?}"))?;
        session
            .open_piece(&id, index + 1, &sealed)
            .map_err(|error| format!("data piece {index} refused unexpectedly: {error:?}"))?;
    }
    let photo = match session.finish_upload(&id) {
        Ok(photo) => photo,
        Err(SnapError::UnsupportedType | SnapError::TooManyPixels) => return Ok(Outcome::Refused),
        Err(error) => return Err(format!("import failed unexpectedly: {error:?}")),
    };
    let expected_name = format!("invented-{case}.{}", kind.extension());
    if photo.filename != expected_name {
        return Err(format!(
            "accepted photo got name {:?}, expected {expected_name:?}",
            photo.filename
        ));
    }
    if photo.bytes != bytes.len() as u64 {
        return Err(format!(
            "accepted photo reported {} bytes, expected {}",
            photo.bytes,
            bytes.len()
        ));
    }
    let stored_path = inbox.join(&photo.filename);
    let stored = std::fs::read(&stored_path)
        .map_err(|error| format!("reading imported {}: {error}", stored_path.display()))?;
    if stored != bytes {
        return Err(format!(
            "imported {} changed {} bytes",
            photo.filename,
            stored.len()
        ));
    }
    std::fs::remove_file(&stored_path)
        .map_err(|error| format!("removing imported {}: {error}", stored_path.display()))?;
    if std::fs::read_dir(temp)
        .map_err(|error| format!("reading temp: {error}"))?
        .next()
        .is_some()
    {
        return Err("temporary upload folder was left behind".to_string());
    }
    Ok(Outcome::Accepted)
}

fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "non-string panic".to_string()
    }
}

enum RunLimit {
    Files(usize),
    Seconds(Duration),
}

struct RunStats {
    files: usize,
    accepted: usize,
    refused: usize,
    slowest: Duration,
    largest_growth: usize,
    final_live_growth: usize,
    elapsed: Duration,
    valid_kinds: [bool; 4],
    observed_ops: Vec<Op>,
}

fn run_random_photos(seed: u64, limit: RunLimit) -> RunStats {
    let dir = tempfile::tempdir().expect("temp folder");
    let vault =
        ligpit_lib::vault::create_vault(dir.path().join("Invented Vault")).expect("invented vault");
    let inbox = vault.inbox;
    let temp = dir.path().join("snap-tmp");
    std::fs::create_dir_all(&temp).expect("snap temp");
    let mut rng = Rng::new(seed);
    let run_baseline = heap_live_bytes();
    let start = Instant::now();
    let mut stats = RunStats {
        files: 0,
        accepted: 0,
        refused: 0,
        slowest: Duration::ZERO,
        largest_growth: 0,
        final_live_growth: 0,
        elapsed: Duration::ZERO,
        valid_kinds: [false; 4],
        observed_ops: Vec::new(),
    };

    loop {
        if let RunLimit::Files(max) = limit {
            if stats.files >= max {
                break;
            }
        }
        if let RunLimit::Seconds(max) = limit {
            if start.elapsed() >= max {
                break;
            }
        }
        let case = stats.files as u64;
        let kind = rng.choose(&ALL_KINDS);
        let op = if kind == Kind::Heic {
            rng.choose(&HEIC_OPS)
        } else {
            rng.choose(&COMMON_OPS)
        };
        let probe = HeapProbe::begin();
        let case_start = Instant::now();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let bytes = generate_case(&mut rng, kind, op);
            let outcome = receive_and_import(&inbox, &temp, case, kind, &bytes)?;
            Ok::<_, String>((bytes.len(), outcome))
        }));
        let case_elapsed = case_start.elapsed();
        let growth = probe.growth();
        let context = format!(
            "seed={seed} case={case} kind={} op={}",
            kind.label(),
            op.label()
        );
        let (byte_len, outcome) = match result {
            Ok(Ok(ok)) => ok,
            Ok(Err(message)) => panic!("random photo failed ({context}): {message}"),
            Err(payload) => panic!("random photo panicked ({context}): {}", panic_text(payload)),
        };
        if case_elapsed > MAX_CASE_TIME {
            panic!(
                "random photo took {} ms over the {} ms guard ({context}, bytes={byte_len})",
                case_elapsed.as_millis(),
                MAX_CASE_TIME.as_millis()
            );
        }
        if growth > MAX_HEAP_GROWTH_BYTES {
            panic!(
                "random photo grew heap by {growth} bytes over the {MAX_HEAP_GROWTH_BYTES} byte guard ({context}, bytes={byte_len})"
            );
        }
        let run_growth = heap_live_bytes().saturating_sub(run_baseline);
        if run_growth > MAX_RUN_GROWTH_BYTES {
            panic!(
                "random photos kept {run_growth} bytes over the {MAX_RUN_GROWTH_BYTES} byte run guard ({context}, bytes={byte_len})"
            );
        }
        if op == Op::Valid {
            if outcome != Outcome::Accepted {
                panic!("a valid starting header was refused ({context}, bytes={byte_len})");
            }
            stats.valid_kinds[kind.index()] = true;
        }
        if !stats.observed_ops.contains(&op) {
            stats.observed_ops.push(op);
        }
        match outcome {
            Outcome::Accepted => stats.accepted += 1,
            Outcome::Refused => stats.refused += 1,
        }
        stats.files += 1;
        if case_elapsed > stats.slowest {
            stats.slowest = case_elapsed;
        }
        if growth > stats.largest_growth {
            stats.largest_growth = growth;
        }
    }
    stats.final_live_growth = heap_live_bytes().saturating_sub(run_baseline);
    stats.elapsed = start.elapsed();
    stats
}

fn print_line(label: &str, seed: u64, stats: &RunStats) {
    println!(
        "random-photo {label} seed={seed} elapsed_s={:.2} files={} accepted={} refused={} slowest_ms={:.2} largest_heap_growth_kb={} largest_heap_growth_bytes={} final_live_growth_kb={}",
        stats.elapsed.as_secs_f64(),
        stats.files,
        stats.accepted,
        stats.refused,
        stats.slowest.as_secs_f64() * 1000.0,
        stats.largest_growth / 1024,
        stats.largest_growth,
        stats.final_live_growth / 1024
    );
}

#[test]
fn random_photo_headers_survive_receive_and_import() {
    let _guard = RANDOM_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let seed = 0x51a7_2026_c0de_0001u64;
    let stats = run_random_photos(seed, RunLimit::Files(SHORT_FILES));
    print_line("short", seed, &stats);
    assert_eq!(stats.files, SHORT_FILES);
    assert!(
        stats.accepted > 0,
        "some changed headers and valid starts import"
    );
    assert!(stats.refused > 0, "some changed headers are refused");
    assert_eq!(
        stats.valid_kinds, [true; 4],
        "a valid start of every photo kind must be accepted"
    );
    for op in [
        Op::Valid,
        Op::Sizes,
        Op::Lengths,
        Op::Nesting,
        Op::Counts,
        Op::CutEnd,
        Op::Joined,
        Op::HugeDims,
        Op::FlipBytes,
        Op::AppendGarbage,
    ] {
        assert!(
            stats.observed_ops.contains(&op),
            "short run did not cover {}",
            op.label()
        );
    }
}

#[test]
#[ignore = "long random photo run; set SNAP_RANDOM_SEED and SNAP_RANDOM_SECONDS"]
fn random_photos_long() {
    let _guard = RANDOM_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let seed = std::env::var("SNAP_RANDOM_SEED")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0x51a7_2026_10a6_0001);
    let seconds = std::env::var("SNAP_RANDOM_SECONDS")
        .ok()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(55.0)
        .max(0.1);
    let stats = run_random_photos(seed, RunLimit::Seconds(Duration::from_secs_f64(seconds)));
    print_line("long", seed, &stats);
    assert!(stats.files > 0);
    assert_eq!(
        stats.valid_kinds, [true; 4],
        "a valid start of every photo kind must be accepted"
    );
}
