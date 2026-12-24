//! Local text reading for images and PDFs.
//!
//! PDF pages with a usable embedded text layer are read directly with PDFium.
//! A page that is mostly covered by a picture and has only a short text layer
//! (for example a phone-scanner footer) is also OCRed, with duplicate text
//! removed. Other pages without a text layer are rendered one at a time at
//! [`PDF_RENDER_DPI`] and passed to the OS engine behind [`OcrEngine`].
//! Results with fewer than [`MIN_TEXT_ALNUM`] alphanumeric characters are
//! `NoText`, and locked PDFs return `NeedsPassword` without calling any
//! engine. A page failure keeps text read from other pages and
//! marks the reading partial so the app can show and retry it. A temporary
//! system failure from the OS engine gets one retry; if it fails again the
//! file stays queued for the next start. On macOS the OS engine runs in one
//! long-lived helper process so a hung call can be ended and retried.
//!
//! Input files are only ever read. Errors never include file names, document
//! text or passwords.

use crate::decode::{self, DecodeError};
use crate::pdf::{self, PdfError, PdfOpen};
use image::DynamicImage;
use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use thiserror::Error;

pub mod group;
#[cfg(target_os = "macos")]
pub mod helper;
pub mod queue;
#[cfg(target_os = "macos")]
pub mod vision;
#[cfg(windows)]
pub mod windows;

/// Fewer alphanumeric characters than this means the file has no usable text.
pub const MIN_TEXT_ALNUM: usize = 8;
/// PDF pages without a text layer are rasterized at this resolution.
pub const PDF_RENDER_DPI: u32 = 250;
/// Largest input file read for text recognition (128 MiB).
pub const MAX_INPUT_BYTES: u64 = 128 * 1024 * 1024;
/// A page with at least this fraction covered by images and fewer than
/// [`PDF_OCR_IMAGE_MAX_TEXT_ALNUM`] alphanumeric characters in its own text
/// layer is read as a picture too (scanner footers, padded scans, and similar).
pub const PDF_OCR_IMAGE_MIN_COVERAGE: f64 = 0.5;
/// Short-text threshold for the picture coverage rule above, in alphanumeric
/// characters (about two lines). Longer text pages skip OCR even with a logo.
pub const PDF_OCR_IMAGE_MAX_TEXT_ALNUM: usize = 120;

pub use queue::{
    OcrFileProgress, OcrFileState, OcrProgressEvent, OcrQueue, OcrQueueError, OcrQueueSnapshot,
};

pub type Result<T> = std::result::Result<T, OcrError>;

pub(crate) const HELPER_FAILURE_DOMAIN: &str = "ligpit.ocr-helper";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OcrBBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OcrLine {
    pub text: String,
    pub bbox: Option<OcrBBox>,
    pub confidence: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OcrOutput {
    pub text: String,
    pub lines: Vec<OcrLine>,
    pub engine: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OcrOutcome {
    Done(OcrOutput),
    NoText,
    NeedsPassword,
}

/// The error domain and numeric code reported by an OS text reader. It never
/// carries an error message, because system messages can quote document text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineFailure {
    domain: String,
    code: isize,
}

impl EngineFailure {
    pub fn new(domain: impl Into<String>, code: isize) -> Self {
        Self {
            domain: domain.into(),
            code,
        }
    }

    pub fn domain(&self) -> &str {
        &self.domain
    }

    pub fn code(&self) -> isize {
        self.code
    }

    /// True when the failure is a system or resource condition that can clear
    /// without the file changing. Document, request and configuration errors
    /// stay permanent.
    pub fn is_temporary(&self) -> bool {
        (self.domain == "com.apple.Vision"
            && matches!(
                self.code,
                // VNErrorCode: RequestCancelled, OperationFailed, IOError,
                // InternalError, OutOfMemory, UnknownError, DataUnavailable,
                // Timeout and the macOS 27 ResourceUnavailable error.
                1 | 3 | 6 | 9 | 10 | 11 | 17 | 20 | 23
            ))
            || (self.domain == HELPER_FAILURE_DOMAIN && (1..=4).contains(&self.code))
            // TextRecognition returned this system-side error repeatedly after a
            // slow cold start on macOS 27; the file itself was readable later.
            || self.domain == "TextRecognition.CRImageReaderError"
    }
}

#[derive(Debug, Error)]
pub enum OcrError {
    #[error("text reading is not available")]
    Unavailable,
    #[error("this file is too large to read")]
    FileTooLarge,
    #[error("this file could not be read")]
    Io,
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error(transparent)]
    Pdf(#[from] PdfError),
    #[error("text recognition failed")]
    Engine,
    #[error("text recognition failed")]
    EngineFailure(EngineFailure),
    #[error("text reading was cancelled")]
    Cancelled,
}

impl OcrError {
    /// True when a reader is not currently usable for this content. The file
    /// stays queued for a later start or retry instead of being saved as a
    /// finished failure.
    pub fn is_reading_unavailable(&self) -> bool {
        matches!(
            self,
            OcrError::Unavailable | OcrError::Decode(DecodeError::HeicUnavailable)
        )
    }

    /// True when the OS reader reported a temporary system failure rather
    /// than a problem with the file itself.
    pub fn is_temporary(&self) -> bool {
        match self {
            OcrError::EngineFailure(failure) => failure.is_temporary(),
            _ => false,
        }
    }
}

/// A local text reading engine. Implementations must be safe to call from
/// more than one queue worker when shared behind an `Arc`.
pub trait OcrEngine {
    fn ocr_image(&self, image: &DynamicImage) -> Result<OcrOutput>;
}

/// Outcome plus whether some pages of a multi-page document could not be
/// read. The public outcome still carries the text that was read.
pub(crate) struct OcrBytesResult {
    pub outcome: OcrOutcome,
    pub partial: bool,
}

/// Engine used on platforms without an OS text reader.
pub struct UnavailableEngine;

impl OcrEngine for UnavailableEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> Result<OcrOutput> {
        Err(OcrError::Unavailable)
    }
}

/// The default OS engine for this platform.
pub fn default_engine() -> Arc<dyn OcrEngine + Send + Sync> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(vision::VisionEngine::new())
    }
    #[cfg(windows)]
    {
        Arc::new(windows::WindowsOcrEngine::new())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Arc::new(UnavailableEngine)
    }
}

/// Counts alphanumeric characters across scripts.
pub fn alnum_count(text: &str) -> usize {
    text.chars().filter(|ch| ch.is_alphanumeric()).count()
}

fn looks_like_pdf(bytes: &[u8]) -> bool {
    let prefix = &bytes[..bytes.len().min(1024)];
    prefix.windows(5).any(|window| window == b"%PDF-")
}

fn read_file_capped(path: &Path) -> Result<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| OcrError::Io)?;
    if !meta.is_file() {
        return Err(OcrError::Io);
    }
    if meta.len() > MAX_INPUT_BYTES {
        return Err(OcrError::FileTooLarge);
    }
    let file = File::open(path).map_err(|_| OcrError::Io)?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OcrError::Io)?;
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(OcrError::FileTooLarge);
    }
    Ok(bytes)
}

fn text_layer_lines(text: &str) -> Vec<OcrLine> {
    text.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .map(|line| OcrLine {
            text: line.to_string(),
            bbox: None,
            confidence: None,
        })
        .collect()
}

fn normalized_line_key(line: &str) -> Option<String> {
    let key: String = line
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect();
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

fn engine_lines(output: OcrOutput) -> (Vec<OcrLine>, String) {
    let id = output.engine.trim().to_string();
    let mut lines: Vec<OcrLine> = Vec::new();
    for line in output.lines {
        let pieces: Vec<&str> = line.text.lines().collect();
        if pieces.len() <= 1 {
            let text = group::clean_amount_junk(line.text.trim());
            if !text.is_empty() {
                lines.push(OcrLine {
                    text,
                    bbox: line.bbox,
                    confidence: line.confidence,
                });
            }
        } else {
            for piece in pieces {
                let text = group::clean_amount_junk(piece.trim());
                if !text.is_empty() {
                    lines.push(OcrLine {
                        text,
                        bbox: None,
                        confidence: line.confidence,
                    });
                }
            }
        }
    }
    if lines.is_empty() && !output.text.trim().is_empty() {
        for piece in output.text.lines() {
            let text = group::clean_amount_junk(piece.trim());
            if !text.is_empty() {
                lines.push(OcrLine {
                    text,
                    bbox: None,
                    confidence: None,
                });
            }
        }
    }
    (lines, id)
}

/// Runs one engine call, retrying a temporary system failure once. The caller
/// decides what a second temporary failure means for the file's state.
fn ocr_engine_with_retry<E: OcrEngine + ?Sized>(
    engine: &E,
    image: &DynamicImage,
    cancelled: &dyn Fn() -> bool,
) -> Result<OcrOutput> {
    match engine.ocr_image(image) {
        Err(error) if error.is_temporary() => {
            if cancelled() {
                return Err(OcrError::Cancelled);
            }
            engine.ocr_image(image)
        }
        result => result,
    }
}

fn lines_text(lines: &[OcrLine]) -> String {
    lines
        .iter()
        .map(|line| line.text.trim())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn rotate_image(image: DynamicImage, degrees: i32) -> DynamicImage {
    match degrees.rem_euclid(360) {
        90 => image.rotate90(),
        180 => image.rotate180(),
        270 => image.rotate270(),
        _ => image,
    }
}

fn ocr_pdf<E: OcrEngine + ?Sized>(
    bytes: &[u8],
    engine: &E,
    cancelled: &dyn Fn() -> bool,
    started: Instant,
    degrees: i32,
) -> Result<OcrBytesResult> {
    ocr_pdf_with_page_hook(
        bytes,
        engine,
        cancelled,
        started,
        degrees,
        false,
        true,
        |_| {},
    )
    .0
}

/// Turns a PDF's pages once for text reading. Every turned page picture is
/// passed to `on_page_picture`; when `scan_extra_pages` is set, pages whose
/// own text mentions a secret sign or whose page holds a picture are turned
/// even though their own text is already usable. Returns how many pages that
/// should have been looked at could not be turned.
#[allow(clippy::too_many_arguments)]
pub(crate) fn ocr_pdf_with_page_hook<E: OcrEngine + ?Sized, F: FnMut(&DynamicImage)>(
    bytes: &[u8],
    engine: &E,
    cancelled: &dyn Fn() -> bool,
    started: Instant,
    degrees: i32,
    scan_extra_pages: bool,
    read_text: bool,
    mut on_page_picture: F,
) -> (Result<OcrBytesResult>, usize, bool) {
    let mut missed_pictures = 0usize;
    let mut reader = match pdf::PdfSession::start_for_reading() {
        Ok(reader) => reader,
        Err(error) => return (Err(error.into()), missed_pictures, false),
    };
    match reader.open(bytes) {
        Ok(PdfOpen::NeedsPassword) => {
            return (
                Ok(OcrBytesResult {
                    outcome: OcrOutcome::NeedsPassword,
                    partial: false,
                }),
                missed_pictures,
                false,
            )
        }
        Ok(PdfOpen::Invalid) => return (Err(PdfError::Invalid.into()), missed_pictures, false),
        Err(error) => return (Err(error.into()), missed_pictures, false),
        Ok(PdfOpen::Ok(info)) => {
            if info.pages == 0 {
                return (
                    Ok(OcrBytesResult {
                        outcome: OcrOutcome::NoText,
                        partial: false,
                    }),
                    missed_pictures,
                    true,
                );
            }
        }
    }

    let pages = match reader.extract_pages() {
        Ok(pages) => pages,
        Err(PdfError::NeedsPassword) => {
            return (
                Ok(OcrBytesResult {
                    outcome: OcrOutcome::NeedsPassword,
                    partial: false,
                }),
                missed_pictures,
                false,
            )
        }
        Err(error) => return (Err(error.into()), missed_pictures, false),
    };

    let mut sections: Vec<String> = Vec::new();
    let mut all_lines: Vec<OcrLine> = Vec::new();
    let mut used_text_layer = false;
    let mut engine_ids: Vec<String> = Vec::new();
    let mut failed_pages = 0usize;
    let mut saw_unavailable = false;
    let mut last_page_error: Option<OcrError> = None;

    for (index, page_text) in pages.iter().enumerate() {
        if cancelled() {
            return (Err(OcrError::Cancelled), missed_pictures, false);
        }
        let own_text_alnum = alnum_count(page_text);
        let has_text = own_text_alnum >= MIN_TEXT_ALNUM;
        let mut needs_ocr = !has_text;
        if read_text && has_text && own_text_alnum < PDF_OCR_IMAGE_MAX_TEXT_ALNUM {
            match reader.page_image_coverage(index) {
                Ok(coverage) => {
                    if coverage >= PDF_OCR_IMAGE_MIN_COVERAGE {
                        needs_ocr = true;
                    }
                }
                Err(error @ (PdfError::TimedOut | PdfError::HelperLost)) => {
                    return (Err(error.into()), missed_pictures, false);
                }
                Err(_) => {}
            }
        }

        let own_trimmed = page_text.trim();
        let own_lines = if has_text {
            used_text_layer = true;
            text_layer_lines(own_trimmed)
        } else {
            Vec::new()
        };
        if !needs_ocr {
            let mentions_sign = scan_extra_pages && crate::qr::mentions_secret_sign(page_text);
            if scan_extra_pages && mentions_sign {
                match reader.render_page(index, PDF_RENDER_DPI) {
                    Ok(image) => {
                        #[cfg(debug_assertions)]
                        testing::record_page_drawn(&image);
                        let image = rotate_image(image, degrees);
                        if cancelled() {
                            return (Err(OcrError::Cancelled), missed_pictures, false);
                        }
                        on_page_picture(&image);
                    }
                    Err(_) => {
                        missed_pictures += 1;
                    }
                }
            } else if scan_extra_pages {
                match reader.page_picture_rects(index) {
                    Ok(rects) => {
                        for rect in rects {
                            if cancelled() {
                                return (Err(OcrError::Cancelled), missed_pictures, false);
                            }
                            match reader.render_picture_rect(index, rect, PDF_RENDER_DPI) {
                                Ok(image) => {
                                    #[cfg(debug_assertions)]
                                    testing::record_page_drawn(&image);
                                    let image = rotate_image(image, degrees);
                                    if cancelled() {
                                        return (Err(OcrError::Cancelled), missed_pictures, false);
                                    }
                                    on_page_picture(&image);
                                }
                                Err(_) => {
                                    missed_pictures += 1;
                                }
                            }
                        }
                    }
                    Err(_) => {
                        missed_pictures += 1;
                    }
                }
            }
            if !own_trimmed.is_empty() {
                sections.push(own_trimmed.to_string());
                all_lines.extend(own_lines);
            }
            continue;
        }

        let image = match reader.render_page(index, PDF_RENDER_DPI) {
            Ok(image) => {
                #[cfg(debug_assertions)]
                testing::record_page_drawn(&image);
                rotate_image(image, degrees)
            }
            Err(PdfError::NeedsPassword) => {
                missed_pictures += 1;
                return (
                    Ok(OcrBytesResult {
                        outcome: OcrOutcome::NeedsPassword,
                        partial: false,
                    }),
                    missed_pictures,
                    false,
                );
            }
            Err(error @ (PdfError::TimedOut | PdfError::HelperLost)) => {
                missed_pictures += 1;
                return (Err(error.into()), missed_pictures, false);
            }
            Err(error) => {
                missed_pictures += 1;
                failed_pages += 1;
                last_page_error = Some(error.into());
                if has_text && !own_trimmed.is_empty() {
                    sections.push(own_trimmed.to_string());
                    all_lines.extend(own_lines);
                }
                continue;
            }
        };
        if cancelled() {
            return (Err(OcrError::Cancelled), missed_pictures, false);
        }
        on_page_picture(&image);
        if !read_text {
            continue;
        }
        match ocr_engine_with_retry(engine, &image, cancelled) {
            Ok(output) => {
                let (ocr_lines, engine_id) = engine_lines(output);
                if !engine_id.is_empty() && !engine_ids.iter().any(|id| id == &engine_id) {
                    engine_ids.push(engine_id);
                }
                let ocr_keys: HashSet<String> = ocr_lines
                    .iter()
                    .filter_map(|line| normalized_line_key(&line.text))
                    .collect();
                let unique_own: Vec<OcrLine> = own_lines
                    .into_iter()
                    .filter(|line| {
                        normalized_line_key(&line.text).is_none_or(|key| !ocr_keys.contains(&key))
                    })
                    .collect();
                let ocr_text = lines_text(&ocr_lines);
                let own_text = lines_text(&unique_own);
                if !ocr_text.is_empty() {
                    sections.push(ocr_text);
                }
                if !own_text.is_empty() {
                    sections.push(own_text);
                }
                all_lines.extend(ocr_lines);
                all_lines.extend(unique_own);
            }
            Err(OcrError::Cancelled) => return (Err(OcrError::Cancelled), missed_pictures, false),
            Err(OcrError::Unavailable) => {
                failed_pages += 1;
                saw_unavailable = true;
                if has_text && !own_trimmed.is_empty() {
                    sections.push(own_trimmed.to_string());
                    all_lines.extend(own_lines);
                }
            }
            Err(error) => {
                failed_pages += 1;
                last_page_error = Some(error);
                if has_text && !own_trimmed.is_empty() {
                    sections.push(own_trimmed.to_string());
                    all_lines.extend(own_lines);
                }
            }
        }
    }

    let mut combined_engines: Vec<String> = Vec::new();
    if used_text_layer {
        combined_engines.push("pdf_text".to_string());
    }
    for id in engine_ids {
        if !combined_engines.iter().any(|existing| existing == &id) {
            combined_engines.push(id);
        }
    }
    let engine_id = if combined_engines.is_empty() {
        "none".to_string()
    } else {
        combined_engines.join("+")
    };
    let text = sections.join("\n");
    let has_usable_text = alnum_count(&text) >= MIN_TEXT_ALNUM;

    if failed_pages > 0 {
        if has_usable_text {
            return (
                Ok(OcrBytesResult {
                    outcome: OcrOutcome::Done(OcrOutput {
                        text,
                        lines: all_lines,
                        engine: engine_id,
                        duration_ms: started.elapsed().as_millis() as u64,
                    }),
                    partial: true,
                }),
                missed_pictures,
                true,
            );
        }
        if saw_unavailable && last_page_error.is_none() {
            return (Err(OcrError::Unavailable), missed_pictures, true);
        }
        return (
            Err(last_page_error.unwrap_or(OcrError::Engine)),
            missed_pictures,
            true,
        );
    }

    if !has_usable_text {
        return (
            Ok(OcrBytesResult {
                outcome: OcrOutcome::NoText,
                partial: false,
            }),
            missed_pictures,
            true,
        );
    }
    (
        Ok(OcrBytesResult {
            outcome: OcrOutcome::Done(OcrOutput {
                text,
                lines: all_lines,
                engine: engine_id,
                duration_ms: started.elapsed().as_millis() as u64,
            }),
            partial: false,
        }),
        missed_pictures,
        true,
    )
}

pub(crate) fn ocr_bytes_cancellable<E: OcrEngine + ?Sized>(
    bytes: &[u8],
    engine: &E,
    cancelled: &dyn Fn() -> bool,
) -> Result<OcrBytesResult> {
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(OcrError::FileTooLarge);
    }
    let started = Instant::now();
    if looks_like_pdf(bytes) {
        return ocr_pdf(bytes, engine, cancelled, started, 0);
    }
    let image = decode::decode_bytes(bytes)?;
    if cancelled() {
        return Err(OcrError::Cancelled);
    }
    let output = ocr_engine_with_retry(engine, &image, cancelled)?;
    if alnum_count(&output.text) < MIN_TEXT_ALNUM {
        return Ok(OcrBytesResult {
            outcome: OcrOutcome::NoText,
            partial: false,
        });
    }
    Ok(OcrBytesResult {
        outcome: OcrOutcome::Done(output),
        partial: false,
    })
}

/// OCRs raw file bytes using the given engine.
pub fn ocr_bytes<E: OcrEngine + ?Sized>(bytes: &[u8], engine: &E) -> Result<OcrOutcome> {
    ocr_bytes_cancellable(bytes, engine, &|| false).map(|result| result.outcome)
}

/// OCRs one file using the given engine. The file is only read.
pub fn ocr_file_with_engine<E: OcrEngine + ?Sized>(path: &Path, engine: &E) -> Result<OcrOutcome> {
    let bytes = read_file_capped(path)?;
    ocr_bytes(&bytes, engine)
}

/// OCRs one file with the platform OS engine. The file is only read.
pub fn ocr_file(path: &Path) -> Result<OcrOutcome> {
    let engine = default_engine();
    ocr_file_with_engine(path, engine.as_ref())
}

#[cfg(debug_assertions)]
pub mod testing {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    static PAGE_DRAWINGS: AtomicUsize = AtomicUsize::new(0);
    static PAGE_DRAW_SIZES: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

    pub(crate) fn record_page_drawn(image: &image::DynamicImage) {
        PAGE_DRAWINGS.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut sizes) = PAGE_DRAW_SIZES.lock() {
            sizes.push((image.width(), image.height()));
        }
    }

    pub fn page_drawings() -> usize {
        PAGE_DRAWINGS.load(Ordering::SeqCst)
    }

    pub fn page_draw_sizes() -> Vec<(u32, u32)> {
        PAGE_DRAW_SIZES
            .lock()
            .map(|sizes| sizes.clone())
            .unwrap_or_default()
    }

    pub fn finder_runs() -> usize {
        crate::qr_detect::testing::finder_runs()
    }

    pub fn reset_activity() {
        PAGE_DRAWINGS.store(0, Ordering::SeqCst);
        if let Ok(mut sizes) = PAGE_DRAW_SIZES.lock() {
            sizes.clear();
        }
        crate::qr_detect::testing::reset_finder_runs();
    }
}
