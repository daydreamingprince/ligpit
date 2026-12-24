//! Finds QR codes in an in-memory page picture.
//!
//! Pictures are untrusted input. The same size limits as the reading code
//! apply, work is capped at [`MAX_CODES`] codes and [`MAX_DETECT_TIME`], and
//! a panic inside the decoder is caught and turned into a normal error.
//! Decoded payload bytes are held in [`HiddenBytes`], which wipes them on drop
//! and never prints them in `Debug`.

use crate::decode;
use crate::qr;
use image::{DynamicImage, GenericImageView, Luma};
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Most codes returned for one page picture.
pub const MAX_CODES: usize = 16;

/// Largest payload kept from one code. Matches the reading code's payload cap.
pub const MAX_PAYLOAD_BYTES: usize = qr::MAX_PAYLOAD_BYTES;

/// How long one page picture may take to scan.
pub const MAX_DETECT_TIME: Duration = Duration::from_secs(2);

/// Decoded payload bytes that never print and are zeroed when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct HiddenBytes {
    bytes: Vec<u8>,
}

impl HiddenBytes {
    pub fn new(bytes: impl AsRef<[u8]>) -> Self {
        Self::from_vec(bytes.as_ref().to_vec())
    }

    fn from_vec(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    /// Reads the bytes explicitly. Callers must not log or save them.
    pub fn expose(&self) -> &[u8] {
        &self.bytes
    }
}

impl fmt::Debug for HiddenBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("HiddenBytes([hidden])")
    }
}

impl Drop for HiddenBytes {
    fn drop(&mut self) {
        self.bytes.fill(0);
    }
}

/// One code found in a picture.
#[derive(Clone, PartialEq)]
pub struct DetectedCode {
    /// Four corners as fractions of the page width and height, in the order
    /// top-left, top-right, bottom-right, bottom-left of the code.
    pub corners: [[f32; 2]; 4],
    /// Raw payload bytes. Never print or save these directly.
    pub payload: HiddenBytes,
}

impl fmt::Debug for DetectedCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DetectedCode")
            .field("corners", &self.corners)
            .field("payload", &self.payload)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectError {
    TooLarge,
    TooSlow,
    Failed,
}

impl fmt::Display for DetectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DetectError::TooLarge => formatter.write_str("picture is too large to scan"),
            DetectError::TooSlow => formatter.write_str("picture took too long to scan"),
            DetectError::Failed => formatter.write_str("picture could not be scanned"),
        }
    }
}

impl std::error::Error for DetectError {}

/// The three answers to looking at one page picture for codes:
/// none, codes found, or the picture could not be checked.
#[derive(Debug, Clone, PartialEq)]
pub enum CodeCheck {
    NoCodes,
    Codes(Vec<DetectedCode>),
    CouldNotCheck(DetectError),
}

/// Checks one page picture, trying once more on a smaller copy of the same
/// page when the first check fails.
pub fn check_codes(image: &DynamicImage) -> CodeCheck {
    match detect_codes(image) {
        Ok(codes) if codes.is_empty() => CodeCheck::NoCodes,
        Ok(codes) => CodeCheck::Codes(codes),
        Err(error) => {
            let smaller = smaller_page_copy(image);
            match detect_codes(&smaller) {
                Ok(codes) if codes.is_empty() => CodeCheck::NoCodes,
                Ok(codes) => CodeCheck::Codes(codes),
                Err(_) => CodeCheck::CouldNotCheck(error),
            }
        }
    }
}

fn smaller_page_copy(image: &DynamicImage) -> DynamicImage {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return image.clone();
    }
    let new_width = width.div_ceil(2).max(1);
    let new_height = height.div_ceil(2).max(1);
    image.thumbnail_exact(new_width, new_height)
}

/// Finds QR codes in a page picture.
///
/// Normal and inverted pages are both tried so dark-on-light and light-on-dark
/// codes are found. Results are capped at [`MAX_CODES`] and [`MAX_PAYLOAD_BYTES`].
pub fn detect_codes(image: &DynamicImage) -> Result<Vec<DetectedCode>, DetectError> {
    let (source_width, source_height) = image.dimensions();
    if source_width == 0 || source_height == 0 {
        return Ok(Vec::new());
    }
    #[cfg(debug_assertions)]
    if let Some(error) = testing::injected_error(source_width, source_height) {
        return Err(error);
    }
    if source_width > decode::MAX_IMAGE_EDGE_PX
        || source_height > decode::MAX_IMAGE_EDGE_PX
        || u64::from(source_width).saturating_mul(u64::from(source_height))
            > decode::MAX_IMAGE_PIXELS
    {
        return Err(DetectError::TooLarge);
    }

    #[cfg(debug_assertions)]
    {
        let crashed = catch_unwind(AssertUnwindSafe(|| {
            testing::maybe_panic(source_width, source_height);
        }));
        if crashed.is_err() {
            return Err(DetectError::Failed);
        }
    }

    let started = Instant::now();
    if !may_contain_qr(image, started) {
        if started.elapsed() > MAX_DETECT_TIME {
            return Err(DetectError::TooSlow);
        }
        return Ok(Vec::new());
    }
    let luma = working_luma(image);
    let width = luma.width();
    let height = luma.height();
    let mut found: Vec<DetectedCode> = Vec::new();

    for inverted in [false, true] {
        if started.elapsed() > MAX_DETECT_TIME {
            return Err(DetectError::TooSlow);
        }
        let mut pass = luma.clone();
        if inverted {
            for pixel in pass.pixels_mut() {
                pixel.0[0] = 255 - pixel.0[0];
            }
        }
        let remaining = MAX_CODES.saturating_sub(found.len());
        if remaining == 0 {
            break;
        }
        let result = catch_unwind(AssertUnwindSafe(|| {
            scan_luma(pass, width, height, remaining, started)
        }));
        let codes = match result {
            Ok(Ok(codes)) => codes,
            Ok(Err(error)) => {
                if found.is_empty() {
                    return Err(error);
                }
                break;
            }
            Err(_) => {
                if found.is_empty() && !inverted {
                    continue;
                }
                if found.is_empty() {
                    return Err(DetectError::Failed);
                }
                break;
            }
        };
        for code in codes {
            if found.len() >= MAX_CODES {
                break;
            }
            if !found.iter().any(|existing| same_code(existing, &code)) {
                found.push(code);
            }
        }
    }
    Ok(found)
}

struct SampleSource<'a> {
    bytes: &'a [u8],
    channels: usize,
    width: usize,
}

impl SampleSource<'_> {
    #[inline]
    fn luma(&self, x: usize, y: usize) -> u8 {
        let index = (y * self.width + x) * self.channels;
        match self.channels {
            1 | 2 => self.bytes[index],
            3 => {
                let r = u32::from(self.bytes[index]);
                let g = u32::from(self.bytes[index + 1]);
                let b = u32::from(self.bytes[index + 2]);
                ((r * 2 + g * 5 + b) / 8) as u8
            }
            _ => {
                let r = u32::from(self.bytes[index]);
                let g = u32::from(self.bytes[index + 1]);
                let b = u32::from(self.bytes[index + 2]);
                ((r * 2 + g * 5 + b) / 8) as u8
            }
        }
    }
}

/// A cheap check for finder-pattern-like runs. Pages without any finder-like
/// pattern (blank sheets, ordinary text pictures) skip the full decoder so
/// reading papers without codes stays fast. A match is only a hint: rqrr
/// still decides what is really a code.
fn may_contain_qr(image: &DynamicImage, started: Instant) -> bool {
    #[cfg(debug_assertions)]
    testing::record_finder_run();
    let (width, height) = image.dimensions();
    let (w, h) = (width as usize, height as usize);
    let fallback;
    let (bytes, channels) = match image {
        DynamicImage::ImageLuma8(buffer) => (buffer.as_raw().as_slice(), 1usize),
        DynamicImage::ImageLumaA8(buffer) => (buffer.as_raw().as_slice(), 2usize),
        DynamicImage::ImageRgb8(buffer) => (buffer.as_raw().as_slice(), 3usize),
        DynamicImage::ImageRgba8(buffer) => (buffer.as_raw().as_slice(), 4usize),
        _ => {
            fallback = image.to_rgb8();
            (fallback.as_raw().as_slice(), 3usize)
        }
    };
    let source = SampleSource {
        bytes,
        channels,
        width: w,
    };

    // Estimate the dark/light range from a coarse grid. Flat pictures cannot
    // hold a code, and their row scan is skipped entirely.
    let grid_x = (w / 32).max(1);
    let grid_y = (h / 32).max(1);
    let mut min = 255u8;
    let mut max = 0u8;
    let mut y = 0usize;
    while y < h {
        let mut x = 0usize;
        while x < w {
            let value = source.luma(x, y);
            min = min.min(value);
            max = max.max(value);
            x += grid_x;
        }
        y += grid_y;
    }
    if max.saturating_sub(min) < 24 {
        return false;
    }
    let threshold = ((u16::from(min) + u16::from(max)) / 2) as u8;

    let step_x = if w >= 320 { 2 } else { 1 };
    let step_y = if h >= 180 { 4 } else { 1 };
    let sampled_w = w.div_ceil(step_x);
    let sampled_h = h.div_ceil(step_y);
    let threads = if sampled_w * sampled_h >= 80_000 {
        std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(1)
            .min(4)
            .min(sampled_h)
    } else {
        1
    };
    let found = AtomicBool::new(false);
    if threads <= 1 {
        scan_qr_rows(
            &source, w, h, threshold, step_x, step_y, sampled_w, sampled_h, 0, 1, &found, started,
        );
    } else {
        std::thread::scope(|scope| {
            for thread in 0..threads {
                let source = &source;
                let found = &found;
                scope.spawn(move || {
                    scan_qr_rows(
                        source, w, h, threshold, step_x, step_y, sampled_w, sampled_h, thread,
                        threads, found, started,
                    );
                });
            }
        });
    }
    found.load(Ordering::Relaxed)
}

#[allow(clippy::too_many_arguments)]
fn scan_qr_rows(
    source: &SampleSource<'_>,
    w: usize,
    h: usize,
    threshold: u8,
    step_x: usize,
    step_y: usize,
    sampled_w: usize,
    sampled_h: usize,
    first_row: usize,
    row_step: usize,
    found: &AtomicBool,
    started: Instant,
) {
    let mut runs: Vec<(u32, u32)> = Vec::with_capacity(64);
    let mut sy = first_row;
    while sy < sampled_h {
        if found.load(Ordering::Relaxed) || started.elapsed() > MAX_DETECT_TIME {
            return;
        }
        let y = sy * step_y;
        runs.clear();
        let mut current_dark = source.luma(0, y) < threshold;
        let mut start = 0u32;
        for sx in 1..sampled_w {
            let dark = source.luma(sx * step_x, y) < threshold;
            if dark != current_dark {
                let sample_index = sx as u32;
                runs.push((sample_index - start, start));
                if runs.len() >= 5 {
                    let recent = &runs[runs.len() - 5..];
                    if let Some((center_x, center_px)) = finder_run_center(recent, step_x) {
                        if vertical_finder_match(source, w, h, center_x, y, threshold, center_px) {
                            found.store(true, Ordering::Relaxed);
                            return;
                        }
                    }
                }
                current_dark = dark;
                start = sample_index;
            }
        }
        let end = sampled_w as u32;
        runs.push((end - start, start));
        if runs.len() >= 5 {
            let recent = &runs[runs.len() - 5..];
            if let Some((center_x, center_px)) = finder_run_center(recent, step_x) {
                if vertical_finder_match(source, w, h, center_x, y, threshold, center_px) {
                    found.store(true, Ordering::Relaxed);
                    return;
                }
            }
        }
        sy += row_step;
    }
}

fn finder_run_center(runs: &[(u32, u32)], step_x: usize) -> Option<(usize, usize)> {
    if runs.len() != 5 {
        return None;
    }
    let a = runs[0].0 as f32;
    let b = runs[1].0 as f32;
    let c = runs[2].0 as f32;
    let d = runs[3].0 as f32;
    let e = runs[4].0 as f32;
    let outer_avg = (a + b + d + e) / 4.0;
    let tol = outer_avg * 0.85 + 0.6;
    if (a - outer_avg).abs() > tol
        || (b - outer_avg).abs() > tol
        || (d - outer_avg).abs() > tol
        || (e - outer_avg).abs() > tol
    {
        return None;
    }
    let center_tol = outer_avg * 1.6 + 1.0;
    if (c - 3.0 * outer_avg).abs() > center_tol {
        return None;
    }
    let middle_start = runs[2].1 as usize;
    let middle_samples = runs[2].0 as usize;
    let center_px = (middle_samples.max(1)) * step_x;
    Some(((middle_start + middle_samples / 2) * step_x, center_px))
}

fn vertical_finder_match(
    source: &SampleSource<'_>,
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    threshold: u8,
    expected_center_px: usize,
) -> bool {
    if x >= w || y >= h {
        return false;
    }
    let max_span = (expected_center_px.saturating_mul(4) + 8).min(h);
    let sample = |ys: usize| -> bool { source.luma(x, ys) < threshold };
    let center_color = sample(y);
    let mut center_len = 1u32;
    let mut yy = y;
    while yy > 0 && y - yy < max_span {
        yy -= 1;
        if sample(yy) != center_color {
            yy += 1;
            break;
        }
        center_len += 1;
    }
    let mut up = [0u32; 2];
    let mut cursor = yy as isize - 1;
    for slot in &mut up {
        if cursor < 0 {
            return false;
        }
        let color = sample(cursor as usize);
        let mut length = 0u32;
        let limit = (y as isize - max_span as isize).max(-1);
        while cursor > limit && sample(cursor as usize) == color {
            length += 1;
            cursor -= 1;
        }
        if length == 0 {
            return false;
        }
        *slot = length;
    }
    let mut yy = y;
    while yy + 1 < h && yy - y < max_span {
        yy += 1;
        if sample(yy) != center_color {
            yy -= 1;
            break;
        }
        center_len += 1;
    }
    let mut down = [0u32; 2];
    let mut cursor = yy + 1;
    for slot in &mut down {
        if cursor >= h {
            return false;
        }
        let color = sample(cursor);
        let mut length = 0u32;
        let limit = (y + max_span).min(h - 1);
        while cursor < limit && sample(cursor) == color {
            length += 1;
            cursor += 1;
        }
        if cursor == limit && cursor < h && sample(cursor) == color {
            length += 1;
        }
        if length == 0 {
            return false;
        }
        *slot = length;
    }
    let a = up[1] as f32;
    let b = up[0] as f32;
    let c = center_len as f32;
    let d = down[0] as f32;
    let e = down[1] as f32;
    let outer_avg = (a + b + d + e) / 4.0;
    let tol = outer_avg * 0.9 + 0.6;
    if (a - outer_avg).abs() > tol
        || (b - outer_avg).abs() > tol
        || (d - outer_avg).abs() > tol
        || (e - outer_avg).abs() > tol
    {
        return false;
    }
    let center_tol = outer_avg * 1.8 + 1.0;
    (c - 3.0 * outer_avg).abs() <= center_tol
}

fn working_luma(image: &DynamicImage) -> image::ImageBuffer<Luma<u8>, Vec<u8>> {
    let (width, height) = image.dimensions();
    let longest = width.max(height);
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    let longest_limit = decode::MAX_DECODE_LONG_EDGE_PX;
    let pixel_limit = u64::from(longest_limit).saturating_mul(u64::from(longest_limit));
    if longest > longest_limit || pixels > pixel_limit {
        let scale = (f64::from(longest_limit) / f64::from(longest))
            .min((pixel_limit as f64 / pixels as f64).sqrt());
        let new_width = ((f64::from(width) * scale).round() as u32).max(1);
        let new_height = ((f64::from(height) * scale).round() as u32).max(1);
        return image.thumbnail(new_width, new_height).to_luma8();
    }
    image.to_luma8()
}

fn scan_luma(
    luma: image::ImageBuffer<Luma<u8>, Vec<u8>>,
    width: u32,
    height: u32,
    limit: usize,
    started: Instant,
) -> Result<Vec<DetectedCode>, DetectError> {
    let mut prepared = rqrr::PreparedImage::prepare(luma);
    let grids = prepared.detect_grids();
    if started.elapsed() > MAX_DETECT_TIME {
        return Err(DetectError::TooSlow);
    }
    let mut found = Vec::new();
    for grid in grids {
        if started.elapsed() > MAX_DETECT_TIME {
            return Err(DetectError::TooSlow);
        }
        if found.len() >= limit {
            break;
        }
        let mut payload = Vec::new();
        let decoded = grid.decode_to(&mut payload);
        if decoded.is_err() || payload.len() > MAX_PAYLOAD_BYTES {
            payload.fill(0);
            continue;
        }
        let corners = grid.bounds.map(|point| {
            [
                (point.x as f32 / width as f32).clamp(0.0, 1.0),
                (point.y as f32 / height as f32).clamp(0.0, 1.0),
            ]
        });
        found.push(DetectedCode {
            corners,
            payload: HiddenBytes::from_vec(payload),
        });
    }
    Ok(found)
}

fn same_code(left: &DetectedCode, right: &DetectedCode) -> bool {
    if left.payload.expose() != right.payload.expose() {
        return false;
    }
    let center = |corners: &[[f32; 2]; 4]| {
        let x = corners.iter().map(|point| point[0]).sum::<f32>() / 4.0;
        let y = corners.iter().map(|point| point[1]).sum::<f32>() / 4.0;
        (x, y)
    };
    let (lx, ly) = center(&left.corners);
    let (rx, ry) = center(&right.corners);
    (lx - rx).abs() < 0.05 && (ly - ry).abs() < 0.05
}

#[cfg(debug_assertions)]
pub mod testing {
    use super::DetectError;
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    #[derive(Default)]
    struct Faults {
        errors: HashMap<(u32, u32), DetectError>,
        panics: HashSet<(u32, u32)>,
    }

    fn faults() -> &'static Mutex<Faults> {
        static FAULTS: OnceLock<Mutex<Faults>> = OnceLock::new();
        FAULTS.get_or_init(|| Mutex::new(Faults::default()))
    }

    pub fn fail_size(width: u32, height: u32, error: DetectError) {
        faults()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .errors
            .insert((width, height), error);
    }

    pub fn panic_size(width: u32, height: u32) {
        faults()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .panics
            .insert((width, height));
    }

    pub fn clear() {
        let mut faults = faults()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        faults.errors.clear();
        faults.panics.clear();
    }

    pub(crate) fn injected_error(width: u32, height: u32) -> Option<DetectError> {
        faults()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .errors
            .get(&(width, height))
            .copied()
    }

    pub(crate) fn maybe_panic(width: u32, height: u32) {
        let should_panic = faults()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .panics
            .contains(&(width, height));
        if should_panic {
            panic!("injected decoder crash");
        }
    }

    static FINDER_RUNS: AtomicUsize = AtomicUsize::new(0);

    pub(crate) fn record_finder_run() {
        FINDER_RUNS.fetch_add(1, Ordering::SeqCst);
    }

    pub fn finder_runs() -> usize {
        FINDER_RUNS.load(Ordering::SeqCst)
    }

    pub fn reset_finder_runs() {
        FINDER_RUNS.store(0, Ordering::SeqCst);
    }
}
