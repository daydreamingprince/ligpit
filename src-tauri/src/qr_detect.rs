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

/// The scan time limit. Only a debug build can lengthen it, for tests on a busy computer.
fn detect_time_limit() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(limit) = testing::detect_time_limit() {
        return limit;
    }
    MAX_DETECT_TIME
}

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

/// Result of looking at a picture: codes found, and whether finder marks of a
/// code were seen even if nothing could be read.
struct DetectOutcome {
    codes: Vec<DetectedCode>,
    marks_seen: bool,
}

/// Checks one page picture, trying once more on a smaller copy of the same
/// page when the first check fails.
pub fn check_codes(image: &DynamicImage) -> CodeCheck {
    #[cfg(debug_assertions)]
    testing::record_finder_run(image.width(), image.height());
    match detect_codes_impl(image, None, false, WIDE_FINDER_LIMITS) {
        Ok(outcome) if !outcome.codes.is_empty() => CodeCheck::Codes(outcome.codes),
        Ok(outcome) if !outcome.marks_seen => CodeCheck::NoCodes,
        Ok(_) => {
            let smaller = smaller_page_copy(image);
            match detect_codes_impl(&smaller, None, false, WIDE_FINDER_LIMITS) {
                Ok(outcome) if !outcome.codes.is_empty() => CodeCheck::Codes(outcome.codes),
                _ => CodeCheck::CouldNotCheck(DetectError::Failed),
            }
        }
        Err(error) => {
            let smaller = smaller_page_copy(image);
            match detect_codes_impl(&smaller, None, false, WIDE_FINDER_LIMITS) {
                Ok(outcome) if !outcome.codes.is_empty() => CodeCheck::Codes(outcome.codes),
                Ok(outcome) if outcome.marks_seen => CodeCheck::CouldNotCheck(error),
                Ok(_) => CodeCheck::NoCodes,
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
    detect_codes_impl(image, None, false, WIDE_FINDER_LIMITS).map(|outcome| outcome.codes)
}

/// A quick look at a dropped picture for its main code. Pictures larger than
/// the working limit are turned down first so a large camera photo does not
/// hold up a whole drop. Normal and inverted looks run side by side.
pub(crate) fn detect_codes_for_classification(
    image: &DynamicImage,
) -> Result<Vec<DetectedCode>, DetectError> {
    let quick = detect_codes_impl(
        image,
        Some(CLASSIFICATION_LONG_EDGE_PX),
        true,
        TIGHT_FINDER_LIMITS,
    )?;
    if quick.codes.is_empty() && quick.marks_seen {
        // The quick look saw finder marks but could not read them. Look once
        // at the full picture with the wider limits before giving up.
        #[cfg(debug_assertions)]
        testing::record_full_look();
        return detect_codes_impl(image, None, false, WIDE_FINDER_LIMITS)
            .map(|outcome| outcome.codes);
    }
    Ok(quick.codes)
}

const CLASSIFICATION_LONG_EDGE_PX: u32 = 720;
const CLASSIFICATION_MAX_PIXELS: u64 = 500_000;

fn scan_polarity(
    luma: &image::ImageBuffer<Luma<u8>, Vec<u8>>,
    width: u32,
    height: u32,
    limit: usize,
    started: Instant,
    inverted: bool,
) -> Result<Vec<DetectedCode>, DetectError> {
    let mut pass = luma.clone();
    if inverted {
        for pixel in pass.pixels_mut() {
            pixel.0[0] = 255 - pixel.0[0];
        }
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        scan_luma(pass, width, height, limit, started)
    }));
    match result {
        Ok(codes) => codes,
        Err(_) => Err(DetectError::Failed),
    }
}

fn detect_codes_impl(
    image: &DynamicImage,
    working_long_edge: Option<u32>,
    parallel_polarities: bool,
    finder_limits: FinderLimits,
) -> Result<DetectOutcome, DetectError> {
    let (source_width, source_height) = image.dimensions();
    if source_width == 0 || source_height == 0 {
        return Ok(DetectOutcome {
            codes: Vec::new(),
            marks_seen: false,
        });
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
    if !may_contain_qr(image, started, finder_limits) {
        if started.elapsed() > detect_time_limit() {
            return Err(DetectError::TooSlow);
        }
        return Ok(DetectOutcome {
            codes: Vec::new(),
            marks_seen: false,
        });
    }
    let source_pixels = u64::from(source_width).saturating_mul(u64::from(source_height));
    let luma = match working_long_edge {
        Some(limit)
            if source_width.max(source_height) > limit
                && source_pixels > CLASSIFICATION_MAX_PIXELS =>
        {
            let longest = source_width.max(source_height);
            let new_width = ((u64::from(source_width) * u64::from(limit) + u64::from(longest) / 2)
                / u64::from(longest))
            .max(1) as u32;
            let new_height = ((u64::from(source_height) * u64::from(limit)
                + u64::from(longest) / 2)
                / u64::from(longest))
            .max(1) as u32;
            let grid = crate::qr::luma_grid(image, new_width, new_height);
            image::ImageBuffer::from_raw(new_width, new_height, grid)
                .expect("scaled luma keeps its size")
        }
        _ => working_luma(image),
    };
    let mut found = scan_luma_both(&luma, parallel_polarities, started, MAX_CODES)?;
    if found.is_empty() && started.elapsed() < detect_time_limit() {
        // Rqrr's own threshold can miss clean, sharp codes at some scales. A
        // light blur softens flat edges enough for a second look.
        #[cfg(debug_assertions)]
        testing::record_blur_look();
        let blurred = image::imageops::blur(&luma, 1.0);
        if let Ok(codes) = scan_luma_both(&blurred, parallel_polarities, started, MAX_CODES) {
            merge_codes(&mut found, codes);
        }
    }
    if found.is_empty() && started.elapsed() < detect_time_limit() {
        // Another scale is a second way past a sharp-edge threshold miss.
        let width = luma.width();
        let height = luma.height();
        let new_width = ((u64::from(width) * 9 + 5) / 10).max(1) as u32;
        let new_height = ((u64::from(height) * 9 + 5) / 10).max(1) as u32;
        #[cfg(debug_assertions)]
        testing::record_scale_look();
        let scaled = image::imageops::resize(
            &luma,
            new_width,
            new_height,
            image::imageops::FilterType::Triangle,
        );
        if let Ok(codes) = scan_luma_both(&scaled, parallel_polarities, started, MAX_CODES) {
            merge_codes(&mut found, codes);
        }
    }
    if found.is_empty() && started.elapsed() > detect_time_limit() {
        return Err(DetectError::TooSlow);
    }
    Ok(DetectOutcome {
        codes: found,
        marks_seen: true,
    })
}

fn merge_codes(found: &mut Vec<DetectedCode>, codes: Vec<DetectedCode>) {
    for code in codes {
        if found.len() >= MAX_CODES {
            break;
        }
        if !found.iter().any(|existing| same_code(existing, &code)) {
            found.push(code);
        }
    }
}

fn scan_luma_both(
    luma: &image::ImageBuffer<Luma<u8>, Vec<u8>>,
    parallel_polarities: bool,
    started: Instant,
    limit: usize,
) -> Result<Vec<DetectedCode>, DetectError> {
    // Counted here, on the thread that asked, so tests running side by side
    // never see each other's looks.
    #[cfg(debug_assertions)]
    testing::record_decoder_run();
    let width = luma.width();
    let height = luma.height();
    let mut found: Vec<DetectedCode> = Vec::new();
    if parallel_polarities {
        let (normal, inverted) = std::thread::scope(|scope| {
            let normal = scope.spawn(|| scan_polarity(luma, width, height, limit, started, false));
            let inverted = scope.spawn(|| scan_polarity(luma, width, height, limit, started, true));
            (
                normal.join().unwrap_or(Err(DetectError::Failed)),
                inverted.join().unwrap_or(Err(DetectError::Failed)),
            )
        });
        if let Ok(codes) = normal {
            merge_codes(&mut found, codes);
        }
        match inverted {
            Ok(codes) => merge_codes(&mut found, codes),
            Err(error) => {
                if found.is_empty() {
                    return Err(error);
                }
            }
        }
        return Ok(found);
    }
    for inverted in [false, true] {
        if started.elapsed() > detect_time_limit() {
            return Err(DetectError::TooSlow);
        }
        let mut pass = luma.clone();
        if inverted {
            for pixel in pass.pixels_mut() {
                pixel.0[0] = 255 - pixel.0[0];
            }
        }
        let remaining = limit.saturating_sub(found.len());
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
        merge_codes(&mut found, codes);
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
#[derive(Clone, Copy)]
struct FinderLimits {
    wide: bool,
}

const WIDE_FINDER_LIMITS: FinderLimits = FinderLimits { wide: true };
const TIGHT_FINDER_LIMITS: FinderLimits = FinderLimits { wide: false };

fn may_contain_qr(image: &DynamicImage, started: Instant, limits: FinderLimits) -> bool {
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
    let candidates = std::sync::Mutex::new(Vec::<FinderCandidate>::new());
    if threads <= 1 {
        scan_qr_rows(
            &source,
            w,
            h,
            threshold,
            step_x,
            step_y,
            sampled_w,
            sampled_h,
            0,
            1,
            &found,
            &candidates,
            started,
            limits,
        );
    } else {
        std::thread::scope(|scope| {
            for thread in 0..threads {
                let source = &source;
                let found = &found;
                let candidates = &candidates;
                scope.spawn(move || {
                    scan_qr_rows(
                        source, w, h, threshold, step_x, step_y, sampled_w, sampled_h, thread,
                        threads, found, candidates, started, limits,
                    );
                });
            }
        });
    }
    found.load(Ordering::Relaxed)
}

const MAX_FINDER_CANDIDATES: usize = 256;

#[derive(Clone, Copy)]
struct FinderCandidate {
    x: f32,
    y: f32,
    center_px: f32,
}

fn finder_marks_fit(
    first: &FinderCandidate,
    second: &FinderCandidate,
    third: &FinderCandidate,
    limits: FinderLimits,
) -> bool {
    let sizes = [first.center_px, second.center_px, third.center_px];
    let smallest = sizes.iter().copied().fold(f32::INFINITY, f32::min);
    let largest = sizes.iter().copied().fold(0.0_f32, f32::max);
    let max_size_ratio = if limits.wide { 2.2 } else { 1.6 };
    if smallest <= 0.0 || largest / smallest > max_size_ratio {
        return false;
    }
    let points = [(first.x, first.y), (second.x, second.y), (third.x, third.y)];
    let average_size = (first.center_px + second.center_px + third.center_px) / 3.0;
    let finder_width = average_size * (7.0 / 3.0);
    for vertex in 0..3 {
        let (vx, vy) = points[vertex];
        let (ax, ay) = points[(vertex + 1) % 3];
        let (bx, by) = points[(vertex + 2) % 3];
        let ux = ax - vx;
        let uy = ay - vy;
        let wx = bx - vx;
        let wy = by - vy;
        let ul = (ux * ux + uy * uy).sqrt();
        let wl = (wx * wx + wy * wy).sqrt();
        if ul <= 0.0 || wl <= 0.0 {
            continue;
        }
        let max_leg_ratio = if limits.wide { 1.6 } else { 1.35 };
        let leg_ratio = ul.max(wl) / ul.min(wl);
        if leg_ratio > max_leg_ratio {
            continue;
        }
        let max_cos = if limits.wide { 0.35 } else { 0.22 };
        let cos = (ux * wx + uy * wy).abs() / (ul * wl);
        if cos > max_cos {
            continue;
        }
        let leg = (ul + wl) / 2.0;
        let min_leg = if limits.wide { 1.2 } else { 1.6 };
        let max_leg = if limits.wide { 60.0 } else { 28.0 };
        if leg < finder_width * min_leg || leg > finder_width * max_leg {
            continue;
        }
        return true;
    }
    false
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
    candidates: &std::sync::Mutex<Vec<FinderCandidate>>,
    started: Instant,
    limits: FinderLimits,
) {
    let mut runs: Vec<(u32, u32)> = Vec::with_capacity(64);
    let mut sy = first_row;
    while sy < sampled_h {
        if found.load(Ordering::Relaxed) || started.elapsed() > detect_time_limit() {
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
                    if let Some((center_x, center_px)) = finder_run_center(recent, step_x, limits) {
                        if let Some(center_y) = vertical_finder_match(
                            source, w, h, center_x, y, threshold, center_px, limits,
                        ) {
                            if record_finder_candidate(
                                candidates,
                                found,
                                FinderCandidate {
                                    x: center_x as f32,
                                    y: center_y as f32,
                                    center_px: center_px as f32,
                                },
                                limits,
                            ) {
                                return;
                            }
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
            if let Some((center_x, center_px)) = finder_run_center(recent, step_x, limits) {
                if let Some(center_y) =
                    vertical_finder_match(source, w, h, center_x, y, threshold, center_px, limits)
                {
                    if record_finder_candidate(
                        candidates,
                        found,
                        FinderCandidate {
                            x: center_x as f32,
                            y: center_y as f32,
                            center_px: center_px as f32,
                        },
                        limits,
                    ) {
                        return;
                    }
                }
            }
        }
        sy += row_step;
    }
}

fn record_finder_candidate(
    candidates: &std::sync::Mutex<Vec<FinderCandidate>>,
    found: &AtomicBool,
    candidate: FinderCandidate,
    limits: FinderLimits,
) -> bool {
    let mut list = candidates
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    for existing in list.iter() {
        let dx = (existing.x - candidate.x).abs();
        let dy = (existing.y - candidate.y).abs();
        let size = existing.center_px.max(candidate.center_px);
        let ratio = existing.center_px.max(candidate.center_px)
            / existing.center_px.min(candidate.center_px).max(1.0);
        if dx <= size && dy <= size * (7.0 / 3.0) && ratio <= 1.5 {
            return false;
        }
    }
    for first in 0..list.len() {
        for second in first + 1..list.len() {
            if finder_marks_fit(&list[first], &list[second], &candidate, limits) {
                found.store(true, Ordering::Relaxed);
                return true;
            }
        }
    }
    if list.len() >= MAX_FINDER_CANDIDATES {
        list.remove(0);
    }
    list.push(candidate);
    false
}

fn finder_run_center(
    runs: &[(u32, u32)],
    step_x: usize,
    limits: FinderLimits,
) -> Option<(usize, usize)> {
    if runs.len() != 5 {
        return None;
    }
    let a = runs[0].0 as f32;
    let b = runs[1].0 as f32;
    let c = runs[2].0 as f32;
    let d = runs[3].0 as f32;
    let e = runs[4].0 as f32;
    let outer_avg = (a + b + d + e) / 4.0;
    let tol = if limits.wide {
        outer_avg * 0.85 + 0.6
    } else {
        outer_avg * 0.45 + 0.5
    };
    if (a - outer_avg).abs() > tol
        || (b - outer_avg).abs() > tol
        || (d - outer_avg).abs() > tol
        || (e - outer_avg).abs() > tol
    {
        return None;
    }
    let center_tol = if limits.wide {
        outer_avg * 1.6 + 1.0
    } else {
        outer_avg * 0.8 + 1.0
    };
    if (c - 3.0 * outer_avg).abs() > center_tol {
        return None;
    }
    let middle_start = runs[2].1 as usize;
    let middle_samples = runs[2].0 as usize;
    let center_px = (middle_samples.max(1)) * step_x;
    Some(((middle_start + middle_samples / 2) * step_x, center_px))
}

#[allow(clippy::too_many_arguments)]
fn vertical_finder_match(
    source: &SampleSource<'_>,
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    threshold: u8,
    expected_center_px: usize,
    limits: FinderLimits,
) -> Option<usize> {
    if x >= w || y >= h {
        return None;
    }
    let max_span = (expected_center_px.saturating_mul(4) + 8).min(h);
    let sample = |ys: usize| -> bool { source.luma(x, ys) < threshold };
    let center_color = sample(y);
    let mut center_len = 1u32;
    let mut top = y;
    let mut yy = y;
    while yy > 0 && y - yy < max_span {
        yy -= 1;
        if sample(yy) != center_color {
            yy += 1;
            break;
        }
        center_len += 1;
        top = yy;
    }
    let mut up = [0u32; 2];
    let mut cursor = yy as isize - 1;
    for slot in &mut up {
        if cursor < 0 {
            return None;
        }
        let color = sample(cursor as usize);
        let mut length = 0u32;
        let limit = (y as isize - max_span as isize).max(-1);
        while cursor > limit && sample(cursor as usize) == color {
            length += 1;
            cursor -= 1;
        }
        if length == 0 {
            return None;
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
            return None;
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
            return None;
        }
        *slot = length;
    }
    let bottom = yy;
    let a = up[1] as f32;
    let b = up[0] as f32;
    let c = center_len as f32;
    let d = down[0] as f32;
    let e = down[1] as f32;
    let outer_avg = (a + b + d + e) / 4.0;
    let tol = if limits.wide {
        outer_avg * 0.9 + 0.6
    } else {
        outer_avg * 0.45 + 0.5
    };
    if (a - outer_avg).abs() > tol
        || (b - outer_avg).abs() > tol
        || (d - outer_avg).abs() > tol
        || (e - outer_avg).abs() > tol
    {
        return None;
    }
    let center_tol = if limits.wide {
        outer_avg * 1.8 + 1.0
    } else {
        outer_avg * 0.9 + 1.0
    };
    if (c - 3.0 * outer_avg).abs() <= center_tol {
        Some((top + bottom) / 2)
    } else {
        None
    }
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
    if started.elapsed() > detect_time_limit() {
        return Err(DetectError::TooSlow);
    }
    let mut found = Vec::new();
    for grid in grids {
        if started.elapsed() > detect_time_limit() {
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
    use std::time::Duration;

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

    static DETECT_SECONDS: AtomicUsize = AtomicUsize::new(0);

    /// Gives every scan in this test program this many seconds.
    pub fn allow_detect_seconds(seconds: usize) {
        DETECT_SECONDS.store(seconds, Ordering::SeqCst);
    }

    pub(crate) fn detect_time_limit() -> Option<Duration> {
        match DETECT_SECONDS.load(Ordering::SeqCst) {
            0 => None,
            seconds => Some(Duration::from_secs(seconds as u64)),
        }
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
    static BLUR_LOOKS: AtomicUsize = AtomicUsize::new(0);
    static SCALE_LOOKS: AtomicUsize = AtomicUsize::new(0);

    thread_local! {
        static DECODER_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static FULL_LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    static FINDER_RUNS_BY_SIZE: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

    pub(crate) fn record_finder_run(width: u32, height: u32) {
        FINDER_RUNS.fetch_add(1, Ordering::SeqCst);
        FINDER_RUNS_BY_SIZE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((width, height));
    }

    /// Runs for pictures of this size, on any thread. A test with its own
    /// picture size is not disturbed by tests running beside it.
    pub fn finder_runs_for(width: u32, height: u32) -> usize {
        FINDER_RUNS_BY_SIZE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|size| **size == (width, height))
            .count()
    }

    pub fn finder_runs() -> usize {
        FINDER_RUNS.load(Ordering::SeqCst)
    }

    pub fn reset_finder_runs() {
        FINDER_RUNS.store(0, Ordering::SeqCst);
    }

    pub(crate) fn record_decoder_run() {
        DECODER_RUNS.with(|runs| runs.set(runs.get() + 1));
    }

    pub fn decoder_runs() -> usize {
        DECODER_RUNS.with(|runs| runs.get())
    }

    pub fn reset_decoder_runs() {
        DECODER_RUNS.with(|runs| runs.set(0));
    }

    pub(crate) fn record_blur_look() {
        BLUR_LOOKS.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn record_scale_look() {
        SCALE_LOOKS.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn record_full_look() {
        FULL_LOOKS.with(|looks| looks.set(looks.get() + 1));
    }

    pub fn blur_looks() -> usize {
        BLUR_LOOKS.load(Ordering::SeqCst)
    }

    pub fn scale_looks() -> usize {
        SCALE_LOOKS.load(Ordering::SeqCst)
    }

    pub fn full_looks() -> usize {
        FULL_LOOKS.with(|looks| looks.get())
    }

    pub fn reset_fallback_looks() {
        BLUR_LOOKS.store(0, Ordering::SeqCst);
        SCALE_LOOKS.store(0, Ordering::SeqCst);
        FULL_LOOKS.with(|looks| looks.set(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};
    use qrcode::{types::Color, EcLevel, QrCode};

    fn text_page(width: u32, height: u32) -> DynamicImage {
        let mut page = RgbImage::from_pixel(width, height, Rgb([247, 245, 240]));
        for line in 0..(height / 70) {
            let y = 90 + line * 70;
            if y + 18 >= height {
                break;
            }
            let mut x = width / 14;
            for word in 0..(4 + (line as usize % 6)) {
                let len = width / 22 + ((word as u32 * 37 + line * 19) % (width / 12));
                let end = (x as usize + len as usize).min(width as usize - width as usize / 14);
                for yy in y..(y + 11).min(height) {
                    for xx in x as usize..end {
                        let value =
                            30 + ((xx * 7 + yy as usize * 13 + line as usize * 31) % 25) as u8;
                        page.put_pixel(xx as u32, yy, Rgb([value, value, value + 2]));
                    }
                }
                x += len + width / 90;
                if x >= width - width / 9 {
                    break;
                }
            }
        }
        DynamicImage::ImageRgb8(page)
    }

    fn code_page(payload: &str) -> DynamicImage {
        let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::Q)
            .expect("QR encodes");
        let modules = code.width() as u32;
        let colors = code.to_colors();
        let quiet = 4u32;
        let module = 6u32;
        let side = (modules + quiet * 2) * module;
        let mut page = RgbImage::from_pixel(side + 80, side + 80, Rgb([250, 250, 250]));
        for my in 0..modules + quiet * 2 {
            for mx in 0..modules + quiet * 2 {
                let dark = mx >= quiet
                    && my >= quiet
                    && mx < modules + quiet
                    && my < modules + quiet
                    && colors[((my - quiet) * modules + (mx - quiet)) as usize] == Color::Dark;
                if dark {
                    for dy in 0..module {
                        for dx in 0..module {
                            page.put_pixel(
                                40 + mx * module + dx,
                                40 + my * module + dy,
                                Rgb([15, 15, 15]),
                            );
                        }
                    }
                }
            }
        }
        DynamicImage::ImageRgb8(page)
    }

    fn draw_finder(page: &mut RgbImage, left: u32, top: u32, module: u32) {
        let pattern = [
            [1u8, 1, 1, 1, 1, 1, 1],
            [1, 0, 0, 0, 0, 0, 1],
            [1, 0, 1, 1, 1, 0, 1],
            [1, 0, 1, 1, 1, 0, 1],
            [1, 0, 1, 1, 1, 0, 1],
            [1, 0, 0, 0, 0, 0, 1],
            [1, 1, 1, 1, 1, 1, 1],
        ];
        for (row, cells) in pattern.iter().enumerate() {
            for (col, dark) in cells.iter().enumerate() {
                if *dark == 0 {
                    continue;
                }
                for dy in 0..module {
                    for dx in 0..module {
                        page.put_pixel(
                            left + col as u32 * module + dx,
                            top + row as u32 * module + dy,
                            Rgb([20, 20, 20]),
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn one_finder_mark_on_a_text_page_is_rejected_before_the_decoder() {
        let mut page = match text_page(1600, 1200) {
            DynamicImage::ImageRgb8(page) => page,
            _ => unreachable!(),
        };
        draw_finder(&mut page, 640, 480, 4);
        let page = DynamicImage::ImageRgb8(page);
        testing::reset_decoder_runs();
        let codes = detect_codes(&page).expect("picture accepted");
        assert!(codes.is_empty());
        assert_eq!(
            testing::decoder_runs(),
            0,
            "one finder mark is not enough to run the decoder"
        );
    }

    #[test]
    fn ordinary_text_page_is_rejected_before_the_decoder() {
        let page = text_page(1600, 1200);
        assert!(
            !may_contain_qr(&page, Instant::now(), WIDE_FINDER_LIMITS),
            "a dense text page has no three finder marks"
        );
    }

    #[test]
    fn a_real_code_passes_the_finder_mark_look() {
        let page = code_page("SAMPLE CODE 8842");
        assert!(may_contain_qr(&page, Instant::now(), WIDE_FINDER_LIMITS));
        testing::reset_decoder_runs();
        let codes = detect_codes(&page).expect("detect");
        assert!(testing::decoder_runs() >= 1, "the decoder run is counted");
        assert_eq!(codes.len(), 1);
        assert_eq!(codes[0].payload.expose(), b"SAMPLE CODE 8842");
    }
}
