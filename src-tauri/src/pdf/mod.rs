//! PDF text extraction and page rendering through the bundled PDFium library.
//!
//! PDF files are untrusted input. Loading errors, password-protected files,
//! zero-page files and malformed data are reported as normal values. Rendered
//! pages are capped at [`MAX_RENDER_EDGE_PX`] pixels on the longest edge and
//! [`MAX_RENDER_PIXELS`] pixels in total; larger requests are scaled down
//! proportionally. Text extraction stops with [`PdfError::DocumentTooLarge`]
//! beyond [`MAX_EXTRACTED_PAGES`] pages or [`MAX_EXTRACTED_TEXT_BYTES`] bytes.
//!
//! PDFium is not thread-safe. Calls are serialized through a process-wide lock,
//! and the library is loaded once from the app bundle or the build folder only.
//! Document text, file names and passwords are never logged.

use image::DynamicImage;
use pdfium_render::prelude::*;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

pub mod self_check;
pub mod worker;

#[cfg(debug_assertions)]
#[doc(hidden)]
pub use worker::testing;

/// In-process PDFium entry points for tests that measure the work PDFium and
/// the page loops do, rather than the time a waiting caller spends for the
/// helper process.
#[cfg(debug_assertions)]
#[doc(hidden)]
pub mod in_process {
    use super::*;

    pub fn open(bytes: &[u8]) -> Result<PdfOpen, PdfError> {
        super::direct_open(bytes)
    }

    pub fn extract_text(bytes: &[u8]) -> Result<PdfText, PdfError> {
        super::direct_extract_text(bytes)
    }

    pub fn extract_pages(bytes: &[u8]) -> Result<Vec<String>, PdfError> {
        super::direct_extract_pages(bytes)
    }

    pub fn page_image_coverage(bytes: &[u8], page: usize) -> Result<f64, PdfError> {
        super::direct_page_image_coverage(bytes, page)
    }

    pub fn render_page(bytes: &[u8], page: usize, dpi: u32) -> Result<DynamicImage, PdfError> {
        super::direct_render_page(bytes, page, dpi)
    }

    pub fn render_page_fitted(
        bytes: &[u8],
        page: usize,
        max_px: u32,
    ) -> Result<DynamicImage, PdfError> {
        super::direct_render_page_fitted(bytes, page, max_px)
    }

    pub fn page_picture_rects(bytes: &[u8], page: usize) -> Result<Vec<PdfPictureRect>, PdfError> {
        super::direct_page_picture_rects(bytes, page)
    }

    pub fn render_picture_rect(
        bytes: &[u8],
        page: usize,
        rect: PdfPictureRect,
        dpi: u32,
    ) -> Result<DynamicImage, PdfError> {
        super::direct_render_picture_rect(bytes, page, rect, dpi)
    }
}
pub(crate) use worker::PdfSession;

/// Largest allowed width or height of a rendered page, in pixels.
pub const MAX_RENDER_EDGE_PX: u32 = 3500;

/// Largest allowed total pixel count of a rendered page.
pub const MAX_RENDER_PIXELS: u64 = 12_250_000;

/// Largest number of pages text extraction will walk.
pub const MAX_EXTRACTED_PAGES: usize = 5_000;

/// Largest extracted text size accepted before reporting the document as too large.
pub const MAX_EXTRACTED_TEXT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PdfDocumentInfo {
    pub pages: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfOpen {
    Ok(PdfDocumentInfo),
    NeedsPassword,
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfText {
    pub pages: usize,
    pub text: String,
}

/// A picture rectangle on a rendered page, in page points with the origin at
/// the top left after the page's own rotation is applied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfPictureRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// Smallest side on paper, in points, that can hold a readable code.
const MIN_CODE_PICTURE_SIDE_POINTS: f32 = 54.0;
/// Pictures this close on paper are treated as touching and joined.
const PICTURE_TOUCH_TOLERANCE_POINTS: f32 = 2.0;
/// Extra paper margin around a picture rectangle so edges are not cut off.
const PICTURE_RECT_MARGIN_POINTS: f32 = 2.0;
/// Safety cap on picture rectangles handled for one page.
pub(crate) const MAX_PICTURE_RECTS: usize = 1024;

/// Joins touching or overlapping picture rectangles, then keeps only those
/// big enough on paper to hold a readable code.
pub(crate) fn prepare_picture_rects(mut rects: Vec<PdfPictureRect>) -> Vec<PdfPictureRect> {
    rects.retain(|rect| {
        rect.left.is_finite()
            && rect.top.is_finite()
            && rect.right.is_finite()
            && rect.bottom.is_finite()
            && rect.right > rect.left
            && rect.bottom > rect.top
    });
    if rects.len() > MAX_PICTURE_RECTS {
        rects.truncate(MAX_PICTURE_RECTS);
    }
    loop {
        let mut merged = false;
        'pairs: for first in 0..rects.len() {
            for second in first + 1..rects.len() {
                let a = rects[first];
                let b = rects[second];
                let touch_x = a.left <= b.right + PICTURE_TOUCH_TOLERANCE_POINTS
                    && b.left <= a.right + PICTURE_TOUCH_TOLERANCE_POINTS;
                let touch_y = a.top <= b.bottom + PICTURE_TOUCH_TOLERANCE_POINTS
                    && b.top <= a.bottom + PICTURE_TOUCH_TOLERANCE_POINTS;
                if touch_x && touch_y {
                    let union = PdfPictureRect {
                        left: a.left.min(b.left),
                        top: a.top.min(b.top),
                        right: a.right.max(b.right),
                        bottom: a.bottom.max(b.bottom),
                    };
                    rects[first] = union;
                    rects.remove(second);
                    merged = true;
                    break 'pairs;
                }
            }
        }
        if !merged {
            break;
        }
    }
    rects.retain(|rect| {
        rect.right - rect.left >= MIN_CODE_PICTURE_SIDE_POINTS
            && rect.bottom - rect.top >= MIN_CODE_PICTURE_SIDE_POINTS
    });
    rects.sort_by(|a, b| {
        a.top
            .total_cmp(&b.top)
            .then_with(|| a.left.total_cmp(&b.left))
    });
    rects
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfError {
    NeedsPassword,
    Invalid,
    PageOutOfRange { page: usize, pages: usize },
    InvalidDpi,
    DocumentTooLarge,
    RenderFailed,
    LibraryNotFound(String),
    LibraryUnavailable(String),
    TimedOut,
    HelperLost,
}

impl fmt::Display for PdfError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PdfError::NeedsPassword => formatter.write_str("this PDF needs its password"),
            PdfError::Invalid => formatter.write_str("this file is not a readable PDF"),
            PdfError::PageOutOfRange { page, pages } => {
                write!(
                    formatter,
                    "page {page} is outside the {pages} page(s) in this PDF"
                )
            }
            PdfError::InvalidDpi => {
                formatter.write_str("render resolution must be greater than zero")
            }
            PdfError::DocumentTooLarge => formatter.write_str("this PDF is too large to process"),
            PdfError::RenderFailed => formatter.write_str("the PDF page could not be rendered"),
            PdfError::LibraryNotFound(message) | PdfError::LibraryUnavailable(message) => {
                formatter.write_str(message)
            }
            PdfError::TimedOut => formatter.write_str("this PDF took too long to read"),
            PdfError::HelperLost => formatter.write_str("the PDF reader stopped"),
        }
    }
}

impl std::error::Error for PdfError {}

static PDFIUM: OnceLock<Result<Pdfium, PdfError>> = OnceLock::new();
static OPERATION_LOCK: Mutex<()> = Mutex::new(());

fn lock_operations() -> MutexGuard<'static, ()> {
    OPERATION_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn library_file_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "pdfium.dll"
    } else {
        "libpdfium.dylib"
    }
}

/// Resolves only the packaged library location for an executable.
///
/// Unlike [`resolve_library_path`], this never falls back to the build folder,
/// so the packaged self-check cannot pass from `src-tauri/resources`.
pub(crate) fn packaged_library_path(executable: &Path) -> Result<PathBuf, PdfError> {
    let exe_dir = executable.parent().ok_or_else(|| {
        PdfError::LibraryNotFound("the application path has no parent directory".to_string())
    })?;
    let library_name = library_file_name();

    #[cfg(target_os = "macos")]
    {
        let bundled = exe_dir
            .join("..")
            .join("Resources")
            .join("pdfium")
            .join(library_name);
        if bundled.is_file() {
            return Ok(bundled);
        }
    }
    #[cfg(target_os = "windows")]
    {
        let bundled = exe_dir.join("pdfium").join(library_name);
        if bundled.is_file() {
            return Ok(bundled);
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = exe_dir;

    Err(PdfError::LibraryNotFound(format!(
        "the bundled PDFium library {library_name} was not found inside the app bundle"
    )))
}

fn resolve_library_path(executable: &Path) -> Result<PathBuf, PdfError> {
    let packaged = packaged_library_path(executable);
    if packaged.is_ok() {
        return packaged;
    }

    // Build folder for tests and `tauri dev`: src-tauri/resources/pdfium.
    // Installed release builds only use the app bundle location above.
    #[cfg(debug_assertions)]
    {
        let exe_dir = executable.parent().ok_or_else(|| {
            PdfError::LibraryNotFound("the application path has no parent directory".to_string())
        })?;
        let library_name = library_file_name();
        for ancestor in exe_dir.ancestors() {
            if ancestor.file_name().and_then(|name| name.to_str()) != Some("src-tauri") {
                continue;
            }
            let candidate = ancestor.join("resources").join("pdfium").join(library_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
        if let Err(PdfError::LibraryNotFound(_)) = &packaged {
            return Err(PdfError::LibraryNotFound(format!(
                "the bundled PDFium library {library_name} was not found with the app or in the build folder"
            )));
        }
    }
    packaged
}

/// Resolves the bundled PDFium library for the running executable.
pub fn library_path() -> Result<PathBuf, PdfError> {
    let executable = std::env::current_exe().map_err(|error| {
        PdfError::LibraryNotFound(format!("cannot locate the running application: {error}"))
    })?;
    resolve_library_path(&executable)
}

/// Resolves the bundled PDFium library for a specific application executable.
pub fn library_path_for_executable(executable: &Path) -> Result<PathBuf, PdfError> {
    resolve_library_path(executable)
}

pub(crate) fn bind_pdfium(path: &Path) -> Result<Pdfium, PdfError> {
    match Pdfium::bind_to_library(path) {
        Ok(bindings) => Ok(Pdfium::new(bindings)),
        Err(_) => Err(PdfError::LibraryUnavailable(
            "could not load the bundled PDFium library".to_string(),
        )),
    }
}

fn load_pdfium_once<'a>(
    cell: &'a OnceLock<Result<Pdfium, PdfError>>,
    executable: &Path,
) -> Result<&'a Pdfium, PdfError> {
    let initialized = cell.get_or_init(|| {
        let path = resolve_library_path(executable)?;
        bind_pdfium(&path)
    });
    match initialized {
        Ok(pdfium) => Ok(pdfium),
        Err(error) => Err(error.clone()),
    }
}

fn ensure_pdfium_for_executable(executable: &Path) -> Result<&'static Pdfium, PdfError> {
    load_pdfium_once(&PDFIUM, executable)
}

fn ensure_pdfium() -> Result<&'static Pdfium, PdfError> {
    let executable = std::env::current_exe().map_err(|error| {
        PdfError::LibraryNotFound(format!("cannot locate the running application: {error}"))
    })?;
    ensure_pdfium_for_executable(&executable)
}

/// Loads the PDFium library once before the helper reports ready.
pub(super) fn warm_up_pdfium() {
    let _ = ensure_pdfium();
}

/// Loads the bundled PDFium library for the given application executable.
///
/// This is used to verify the packaged app bundle and tests; normal calls load
/// the library for the running executable.
pub fn preload_library_for_executable(executable: &Path) -> Result<(), PdfError> {
    let _guard = lock_operations();
    ensure_pdfium_for_executable(executable).map(|_| ())
}

fn is_password_error(error: &PdfiumError) -> bool {
    matches!(
        error,
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError)
            | PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::SecurityError)
    )
}

fn load_document<'a>(pdfium: &'a Pdfium, bytes: &'a [u8]) -> Result<PdfDocument<'a>, PdfError> {
    match pdfium.load_pdf_from_byte_slice(bytes, None) {
        Ok(document) => Ok(document),
        Err(error) if is_password_error(&error) => Err(PdfError::NeedsPassword),
        Err(_) => Err(PdfError::Invalid),
    }
}

fn map_page_error(error: PdfiumError) -> PdfError {
    if is_password_error(&error) {
        PdfError::NeedsPassword
    } else {
        PdfError::Invalid
    }
}

/// Opens a PDF and reports its page count, password state or invalid state.
///
/// `Ok(NeedsPassword)` and `Ok(Invalid)` are normal states for a document. The
/// error result is only for a missing or unloadable PDFium library.
pub(crate) fn direct_open(bytes: &[u8]) -> Result<PdfOpen, PdfError> {
    let _guard = lock_operations();
    let pdfium = ensure_pdfium()?;
    Ok(match pdfium.load_pdf_from_byte_slice(bytes, None) {
        Ok(document) => {
            let page_count = document.pages().len();
            if page_count < 0 {
                PdfOpen::Invalid
            } else {
                PdfOpen::Ok(PdfDocumentInfo {
                    pages: page_count as usize,
                })
            }
        }
        Err(error) if is_password_error(&error) => PdfOpen::NeedsPassword,
        Err(_) => PdfOpen::Invalid,
    })
}

/// Extracts the embedded text layer, page by page in document order.
pub(crate) fn direct_extract_text(bytes: &[u8]) -> Result<PdfText, PdfError> {
    let _guard = lock_operations();
    let pdfium = ensure_pdfium()?;
    let document = load_document(pdfium, bytes)?;
    let page_count = document.pages().len();
    if page_count < 0 {
        return Err(PdfError::Invalid);
    }
    let pages = page_count as usize;
    if pages > MAX_EXTRACTED_PAGES {
        return Err(PdfError::DocumentTooLarge);
    }

    let mut text = String::new();
    for index in 0..page_count {
        let page = document.pages().get(index).map_err(map_page_error)?;
        let page_text = page.text().map_err(map_page_error)?;
        let character_count = page_text.len().max(0) as usize;
        if text.len().saturating_add(character_count).saturating_add(1) > MAX_EXTRACTED_TEXT_BYTES {
            return Err(PdfError::DocumentTooLarge);
        }
        let extracted = page_text.all();
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&extracted);
    }
    Ok(PdfText { pages, text })
}

/// Extracts the embedded text layer of each page in document order.
///
/// The same page and byte limits as [`extract_text`] apply.
pub(crate) fn direct_extract_pages(bytes: &[u8]) -> Result<Vec<String>, PdfError> {
    let _guard = lock_operations();
    let pdfium = ensure_pdfium()?;
    let document = load_document(pdfium, bytes)?;
    let page_count = document.pages().len();
    if page_count < 0 {
        return Err(PdfError::Invalid);
    }
    let pages = page_count as usize;
    if pages > MAX_EXTRACTED_PAGES {
        return Err(PdfError::DocumentTooLarge);
    }

    let mut out = Vec::with_capacity(pages);
    let mut total = 0usize;
    for index in 0..page_count {
        let page = document.pages().get(index).map_err(map_page_error)?;
        let page_text = page.text().map_err(map_page_error)?;
        let character_count = page_text.len().max(0) as usize;
        if total.saturating_add(character_count).saturating_add(1) > MAX_EXTRACTED_TEXT_BYTES {
            return Err(PdfError::DocumentTooLarge);
        }
        total = total.saturating_add(character_count);
        out.push(page_text.all());
    }
    Ok(out)
}

/// Returns the fraction of a page area covered by image objects (0.0 to 1.0).
///
/// The page size and image bounds come from PDFium in page points, so the
/// result is independent of rendering resolution and page rotation.
pub(crate) fn direct_page_image_coverage(bytes: &[u8], page: usize) -> Result<f64, PdfError> {
    let _guard = lock_operations();
    let pdfium = ensure_pdfium()?;
    let document = load_document(pdfium, bytes)?;
    let page_count = document.pages().len();
    if page_count < 0 {
        return Err(PdfError::Invalid);
    }
    let pages = page_count as usize;
    if page >= pages {
        return Err(PdfError::PageOutOfRange { page, pages });
    }
    let page_index = i32::try_from(page).map_err(|_| PdfError::PageOutOfRange { page, pages })?;
    let pdf_page = document.pages().get(page_index).map_err(map_page_error)?;
    let page_width = f64::from(pdf_page.width().value);
    let page_height = f64::from(pdf_page.height().value);
    if !page_width.is_finite()
        || !page_height.is_finite()
        || page_width <= 0.0
        || page_height <= 0.0
    {
        return Err(PdfError::Invalid);
    }
    let page_area = page_width * page_height;
    let mut image_area = 0.0_f64;
    for object in pdf_page.objects().iter() {
        if object.object_type() != PdfPageObjectType::Image {
            continue;
        }
        if let Ok(bounds) = object.bounds() {
            let width = f64::from(bounds.width().value);
            let height = f64::from(bounds.height().value);
            if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
                image_area += width * height;
            }
        }
    }
    Ok((image_area / page_area).clamp(0.0, 1.0))
}

fn page_display_and_unrotated_size(
    pdf_page: &PdfPage<'_>,
) -> Result<(f32, f32, f32, f32, PdfPageRenderRotation), PdfError> {
    let display_width = pdf_page.width().value;
    let display_height = pdf_page.height().value;
    if !display_width.is_finite()
        || !display_height.is_finite()
        || display_width <= 0.0
        || display_height <= 0.0
    {
        return Err(PdfError::Invalid);
    }
    let rotation = pdf_page.rotation().map_err(map_page_error)?;
    let (unrotated_width, unrotated_height) = match rotation {
        PdfPageRenderRotation::Degrees90 | PdfPageRenderRotation::Degrees270 => {
            (display_height, display_width)
        }
        _ => (display_width, display_height),
    };
    Ok((
        display_width,
        display_height,
        unrotated_width,
        unrotated_height,
        rotation,
    ))
}

fn map_pdf_bounds_to_display(
    bounds: PdfRect,
    unrotated_width: f32,
    unrotated_height: f32,
    rotation: PdfPageRenderRotation,
) -> Option<PdfPictureRect> {
    let left = bounds.left().value;
    let right = bounds.right().value;
    let bottom = bounds.bottom().value;
    let top = bounds.top().value;
    if !left.is_finite()
        || !right.is_finite()
        || !bottom.is_finite()
        || !top.is_finite()
        || right <= left
        || top <= bottom
    {
        return None;
    }
    let (display_left, display_top, display_right, display_bottom) = match rotation {
        PdfPageRenderRotation::None => (
            left,
            unrotated_height - top,
            right,
            unrotated_height - bottom,
        ),
        PdfPageRenderRotation::Degrees180 => {
            (unrotated_width - right, bottom, unrotated_width - left, top)
        }
        PdfPageRenderRotation::Degrees90 => (bottom, left, top, right),
        PdfPageRenderRotation::Degrees270 => (
            unrotated_height - top,
            unrotated_width - right,
            unrotated_height - bottom,
            unrotated_width - left,
        ),
    };
    Some(PdfPictureRect {
        left: display_left,
        top: display_top,
        right: display_right,
        bottom: display_bottom,
    })
}

fn collect_picture_bounds<'a>(object: &PdfPageObject<'a>, depth: usize, out: &mut Vec<PdfRect>) {
    if depth > 8 || out.len() >= MAX_PICTURE_RECTS {
        return;
    }
    match object.object_type() {
        PdfPageObjectType::Image => {
            if let Ok(bounds) = object.bounds() {
                out.push(bounds.to_rect());
            }
        }
        PdfPageObjectType::XObjectForm => {
            if let Some(form) = object.as_x_object_form_object() {
                for child in form.iter() {
                    collect_picture_bounds(&child, depth + 1, out);
                }
            }
        }
        _ => {}
    }
}

/// Returns picture rectangles on a page that are big enough on paper to hold a
/// readable code, after joining pictures that touch.
pub(crate) fn direct_page_picture_rects(
    bytes: &[u8],
    page: usize,
) -> Result<Vec<PdfPictureRect>, PdfError> {
    let _guard = lock_operations();
    let pdfium = ensure_pdfium()?;
    let document = load_document(pdfium, bytes)?;
    let page_count = document.pages().len();
    if page_count < 0 {
        return Err(PdfError::Invalid);
    }
    let pages = page_count as usize;
    if page >= pages {
        return Err(PdfError::PageOutOfRange { page, pages });
    }
    let page_index = i32::try_from(page).map_err(|_| PdfError::PageOutOfRange { page, pages })?;
    let pdf_page = document.pages().get(page_index).map_err(map_page_error)?;
    let (display_width, display_height, unrotated_width, unrotated_height, rotation) =
        page_display_and_unrotated_size(&pdf_page)?;
    let mut bounds = Vec::new();
    for object in pdf_page.objects().iter() {
        collect_picture_bounds(&object, 0, &mut bounds);
    }
    let mut rects = Vec::with_capacity(bounds.len());
    for bound in bounds {
        if let Some(rect) =
            map_pdf_bounds_to_display(bound, unrotated_width, unrotated_height, rotation)
        {
            let clamped = PdfPictureRect {
                left: rect.left.clamp(0.0, display_width),
                top: rect.top.clamp(0.0, display_height),
                right: rect.right.clamp(0.0, display_width),
                bottom: rect.bottom.clamp(0.0, display_height),
            };
            if clamped.right > clamped.left && clamped.bottom > clamped.top {
                rects.push(clamped);
            }
        }
    }
    Ok(prepare_picture_rects(rects))
}

/// Renders only one picture rectangle, at the requested resolution capped by
/// the same page pixel limits as a full page render.
pub(crate) fn direct_render_picture_rect(
    bytes: &[u8],
    page: usize,
    rect: PdfPictureRect,
    dpi: u32,
) -> Result<DynamicImage, PdfError> {
    if dpi == 0 {
        return Err(PdfError::InvalidDpi);
    }
    if !rect.left.is_finite()
        || !rect.top.is_finite()
        || !rect.right.is_finite()
        || !rect.bottom.is_finite()
        || rect.right <= rect.left
        || rect.bottom <= rect.top
    {
        return Err(PdfError::Invalid);
    }
    let _guard = lock_operations();
    let pdfium = ensure_pdfium()?;
    let document = load_document(pdfium, bytes)?;
    let page_count = document.pages().len();
    if page_count < 0 {
        return Err(PdfError::Invalid);
    }
    let pages = page_count as usize;
    if page >= pages {
        return Err(PdfError::PageOutOfRange { page, pages });
    }
    let page_index = i32::try_from(page).map_err(|_| PdfError::PageOutOfRange { page, pages })?;
    let pdf_page = document.pages().get(page_index).map_err(map_page_error)?;
    let (display_width, display_height, _, _, _) = page_display_and_unrotated_size(&pdf_page)?;

    let max_edge = f64::from(MAX_RENDER_EDGE_PX);
    let scale = f64::from(dpi) / 72.0;
    let raw_width = f64::from(display_width) * scale;
    let raw_height = f64::from(display_height) * scale;
    if !raw_width.is_finite() || !raw_height.is_finite() || raw_width <= 0.0 || raw_height <= 0.0 {
        return Err(PdfError::Invalid);
    }
    let mut shrink = 1.0_f64;
    if raw_width > max_edge {
        shrink = shrink.min(max_edge / raw_width);
    }
    if raw_height > max_edge {
        shrink = shrink.min(max_edge / raw_height);
    }
    let raw_pixels = raw_width * raw_height;
    if raw_pixels.is_finite() && raw_pixels > 0.0 {
        let max_pixels = MAX_RENDER_PIXELS as f64;
        if raw_pixels * shrink * shrink > max_pixels {
            shrink = shrink.min((max_pixels / raw_pixels).sqrt());
        }
    }
    let full_width = (raw_width * shrink).floor().clamp(1.0, max_edge) as i32;
    let full_height = (raw_height * shrink).floor().clamp(1.0, max_edge) as i32;
    let scale_x = f64::from(full_width) / f64::from(display_width);
    let scale_y = f64::from(full_height) / f64::from(display_height);

    let left = (f64::from(rect.left) - f64::from(PICTURE_RECT_MARGIN_POINTS))
        .max(0.0)
        .min(f64::from(display_width));
    let top = (f64::from(rect.top) - f64::from(PICTURE_RECT_MARGIN_POINTS))
        .max(0.0)
        .min(f64::from(display_height));
    let right = (f64::from(rect.right) + f64::from(PICTURE_RECT_MARGIN_POINTS))
        .max(0.0)
        .min(f64::from(display_width));
    let bottom = (f64::from(rect.bottom) + f64::from(PICTURE_RECT_MARGIN_POINTS))
        .max(0.0)
        .min(f64::from(display_height));
    let x0 = (left * scale_x)
        .floor()
        .clamp(0.0, f64::from(full_width - 1)) as i32;
    let y0 = (top * scale_y)
        .floor()
        .clamp(0.0, f64::from(full_height - 1)) as i32;
    let x1 = (right * scale_x)
        .ceil()
        .clamp(f64::from(x0 + 1), f64::from(full_width)) as i32;
    let y1 = (bottom * scale_y)
        .ceil()
        .clamp(f64::from(y0 + 1), f64::from(full_height)) as i32;
    let width = (x1 - x0).max(1);
    let height = (y1 - y0).max(1);
    if u64::from(width as u32) * u64::from(height as u32) > MAX_RENDER_PIXELS {
        return Err(PdfError::RenderFailed);
    }
    let mut bitmap =
        PdfBitmap::empty(width, height, PdfBitmapFormat::default()).map_err(|error| {
            if is_password_error(&error) {
                PdfError::NeedsPassword
            } else {
                PdfError::RenderFailed
            }
        })?;
    let config = PdfRenderConfig::new()
        .set_fixed_size(full_width, full_height)
        .set_origin(-x0, -y0);
    pdf_page
        .render_into_bitmap_with_config(&mut bitmap, &config)
        .map_err(|error| {
            if is_password_error(&error) {
                PdfError::NeedsPassword
            } else {
                PdfError::RenderFailed
            }
        })?;
    bitmap.as_image().map_err(|error| {
        if is_password_error(&error) {
            PdfError::NeedsPassword
        } else {
            PdfError::RenderFailed
        }
    })
}

/// Renders a zero-based page at the requested DPI, capped to the pixel limits.
pub(crate) fn direct_render_page(
    bytes: &[u8],
    page: usize,
    dpi: u32,
) -> Result<DynamicImage, PdfError> {
    if dpi == 0 {
        return Err(PdfError::InvalidDpi);
    }
    let _guard = lock_operations();
    let pdfium = ensure_pdfium()?;
    render_page_with_locked(pdfium, bytes, page, RenderSize::Dpi(dpi))
}

pub(crate) fn direct_render_page_fitted(
    bytes: &[u8],
    page: usize,
    max_px: u32,
) -> Result<DynamicImage, PdfError> {
    if max_px == 0 {
        return Err(PdfError::InvalidDpi);
    }
    let _guard = lock_operations();
    let pdfium = ensure_pdfium()?;
    render_page_with_locked(pdfium, bytes, page, RenderSize::Fit(max_px))
}

fn open_for_extraction(session: &mut PdfSession, bytes: &[u8]) -> Result<(), PdfError> {
    match session.open(bytes)? {
        PdfOpen::Ok(_) => Ok(()),
        PdfOpen::NeedsPassword => Err(PdfError::NeedsPassword),
        PdfOpen::Invalid => Err(PdfError::Invalid),
    }
}

/// Opens a PDF in the timed reader process and reports its page count,
/// password state or invalid state.
pub fn open(bytes: &[u8]) -> Result<PdfOpen, PdfError> {
    worker::open_cached(bytes)
}

/// Extracts the embedded text layer in the timed reader process.
pub fn extract_text(bytes: &[u8]) -> Result<PdfText, PdfError> {
    let mut session = PdfSession::start_for_reading()?;
    open_for_extraction(&mut session, bytes)?;
    session.extract_text()
}

/// Extracts the embedded text layer of each page in the timed reader process.
pub fn extract_pages(bytes: &[u8]) -> Result<Vec<String>, PdfError> {
    let mut session = PdfSession::start_for_reading()?;
    open_for_extraction(&mut session, bytes)?;
    session.extract_pages()
}

/// Returns the fraction of a page covered by image objects in the timed
/// reader process.
pub fn page_image_coverage(bytes: &[u8], page: usize) -> Result<f64, PdfError> {
    let mut session = PdfSession::start_for_reading()?;
    open_for_extraction(&mut session, bytes)?;
    session.page_image_coverage(page)
}

/// Renders a zero-based page at the requested DPI, reusing the last open
/// document's helper for a short while.
pub fn render_page(bytes: &[u8], page: usize, dpi: u32) -> Result<DynamicImage, PdfError> {
    worker::render_page_cached(bytes, page, dpi)
}

/// Renders a zero-based page no larger than `max_px` pixels on its longest
/// edge, at the resolution that fits that edge.
pub fn render_page_fitted(
    bytes: &[u8],
    page: usize,
    max_px: u32,
) -> Result<DynamicImage, PdfError> {
    worker::render_page_fitted_cached(bytes, page, max_px)
}

/// Renders with an already loaded PDFium while serializing against the app's calls.
pub(crate) fn render_page_with(
    pdfium: &Pdfium,
    bytes: &[u8],
    page: usize,
    dpi: u32,
) -> Result<DynamicImage, PdfError> {
    if dpi == 0 {
        return Err(PdfError::InvalidDpi);
    }
    let _guard = lock_operations();
    render_page_with_locked(pdfium, bytes, page, RenderSize::Dpi(dpi))
}

#[derive(Clone, Copy)]
enum RenderSize {
    Dpi(u32),
    Fit(u32),
}

fn render_page_with_locked(
    pdfium: &Pdfium,
    bytes: &[u8],
    page: usize,
    size: RenderSize,
) -> Result<DynamicImage, PdfError> {
    let document = load_document(pdfium, bytes)?;
    let page_count = document.pages().len();
    if page_count < 0 {
        return Err(PdfError::Invalid);
    }
    let pages = page_count as usize;
    if page >= pages {
        return Err(PdfError::PageOutOfRange { page, pages });
    }
    let page_index = i32::try_from(page).map_err(|_| PdfError::PageOutOfRange { page, pages })?;
    let pdf_page = document.pages().get(page_index).map_err(map_page_error)?;
    // PDFium reports page width and height with the page's intrinsic rotation applied,
    // and applies that rotation while rendering. Passing it again would double-rotate.
    let width_points = f64::from(pdf_page.width().value);
    let height_points = f64::from(pdf_page.height().value);
    if !width_points.is_finite() || !height_points.is_finite() {
        return Err(PdfError::Invalid);
    }
    if width_points <= 0.0 || height_points <= 0.0 {
        return Err(PdfError::Invalid);
    }

    let max_edge = f64::from(MAX_RENDER_EDGE_PX);
    let (pixel_width, pixel_height) = match size {
        RenderSize::Dpi(dpi) => {
            let scale = f64::from(dpi) / 72.0;
            let raw_width = width_points * scale;
            let raw_height = height_points * scale;
            if !raw_width.is_finite() || !raw_height.is_finite() {
                return Err(PdfError::Invalid);
            }
            let mut shrink = 1.0_f64;
            if raw_width > max_edge {
                shrink = shrink.min(max_edge / raw_width);
            }
            if raw_height > max_edge {
                shrink = shrink.min(max_edge / raw_height);
            }
            let raw_pixels = raw_width * raw_height;
            if raw_pixels.is_finite() && raw_pixels > 0.0 {
                let max_pixels = MAX_RENDER_PIXELS as f64;
                if raw_pixels * shrink * shrink > max_pixels {
                    shrink = shrink.min((max_pixels / raw_pixels).sqrt());
                }
            }
            (
                (raw_width * shrink).floor().clamp(1.0, max_edge) as i32,
                (raw_height * shrink).floor().clamp(1.0, max_edge) as i32,
            )
        }
        RenderSize::Fit(max_px) => {
            let edge = f64::from(max_px.min(MAX_RENDER_EDGE_PX)).max(1.0);
            let longest = width_points.max(height_points);
            let mut width = width_points * edge / longest;
            let mut height = height_points * edge / longest;
            let pixels = width * height;
            let max_pixels = MAX_RENDER_PIXELS as f64;
            if !pixels.is_finite() || pixels <= 0.0 {
                return Err(PdfError::Invalid);
            }
            if pixels > max_pixels {
                let shrink = (max_pixels / pixels).sqrt();
                width *= shrink;
                height *= shrink;
            }
            (
                width.floor().clamp(1.0, max_edge) as i32,
                height.floor().clamp(1.0, max_edge) as i32,
            )
        }
    };

    let config = PdfRenderConfig::new().set_fixed_size(pixel_width, pixel_height);
    let bitmap = pdf_page.render_with_config(&config).map_err(|error| {
        if is_password_error(&error) {
            PdfError::NeedsPassword
        } else {
            PdfError::RenderFailed
        }
    })?;
    bitmap.as_image().map_err(|error| {
        if is_password_error(&error) {
            PdfError::NeedsPassword
        } else {
            PdfError::RenderFailed
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn test_executable(temp: &TempDir) -> PathBuf {
        #[cfg(target_os = "macos")]
        {
            temp.path().join("Contents").join("MacOS").join("Ligpit")
        }
        #[cfg(target_os = "windows")]
        {
            temp.path().join("Ligpit.exe")
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            temp.path().join("Ligpit")
        }
    }

    #[test]
    fn missing_library_stays_library_not_found_on_repeated_calls() {
        let cell = OnceLock::new();
        let temp = TempDir::new().expect("temp dir");
        let executable = test_executable(&temp);
        for _ in 0..3 {
            assert!(matches!(
                load_pdfium_once(&cell, &executable),
                Err(PdfError::LibraryNotFound(_))
            ));
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn broken_library_stays_library_unavailable_on_repeated_calls() {
        let cell = OnceLock::new();
        let temp = TempDir::new().expect("temp dir");
        let executable = test_executable(&temp);
        #[cfg(target_os = "macos")]
        let library = temp
            .path()
            .join("Contents")
            .join("Resources")
            .join("pdfium")
            .join("libpdfium.dylib");
        #[cfg(target_os = "windows")]
        let library = temp.path().join("pdfium").join("pdfium.dll");
        fs::create_dir_all(library.parent().expect("parent")).expect("library dir");
        fs::create_dir_all(executable.parent().expect("exe parent")).expect("exe dir");
        fs::write(&library, b"not a real PDFium library").expect("broken library");

        for _ in 0..3 {
            assert!(matches!(
                load_pdfium_once(&cell, &executable),
                Err(PdfError::LibraryUnavailable(_))
            ));
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn broken_library_error_message_does_not_leak_a_path() {
        let temp = TempDir::new().expect("temp dir");
        let cell = OnceLock::new();
        let executable = test_executable(&temp);
        #[cfg(target_os = "macos")]
        let library = temp
            .path()
            .join("Contents")
            .join("Resources")
            .join("pdfium")
            .join("libpdfium.dylib");
        #[cfg(target_os = "windows")]
        let library = temp.path().join("pdfium").join("pdfium.dll");
        fs::create_dir_all(library.parent().expect("parent")).expect("library dir");
        fs::create_dir_all(executable.parent().expect("exe parent")).expect("exe dir");
        fs::write(&library, b"not a real PDFium library").expect("broken library");

        let error = match load_pdfium_once(&cell, &executable) {
            Err(error) => error.to_string(),
            Ok(_) => panic!("broken library should not load"),
        };
        assert!(
            error.contains("could not load the bundled PDFium library"),
            "expected a plain message, got: {error}"
        );
        assert!(
            !error.contains(&temp.path().to_string_lossy().to_string()),
            "error must not contain a local path: {error}"
        );
    }

    fn picture(left: f32, top: f32, right: f32, bottom: f32) -> PdfPictureRect {
        PdfPictureRect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn picture_rectangles_join_touching_pieces_and_skip_too_small_ones() {
        let strips = vec![
            picture(60.0, 300.0, 114.0, 540.0),
            picture(114.0, 300.0, 170.0, 540.0),
            picture(170.0, 300.0, 226.0, 540.0),
            picture(226.0, 300.0, 282.0, 540.0),
        ];
        assert_eq!(
            prepare_picture_rects(strips),
            vec![picture(60.0, 300.0, 282.0, 540.0)]
        );

        let small_logo = vec![picture(40.0, 80.0, 104.0, 128.0)];
        assert!(prepare_picture_rects(small_logo).is_empty());

        let narrow_photo = vec![picture(40.0, 80.0, 300.0, 120.0)];
        assert!(prepare_picture_rects(narrow_photo).is_empty());

        let stacked = vec![
            picture(10.0, 10.0, 200.0, 40.0),
            picture(10.0, 41.0, 200.0, 90.0),
        ];
        assert_eq!(
            prepare_picture_rects(stacked),
            vec![picture(10.0, 10.0, 200.0, 90.0)]
        );

        let separate = vec![
            picture(10.0, 10.0, 100.0, 100.0),
            picture(120.0, 10.0, 210.0, 100.0),
        ];
        assert_eq!(prepare_picture_rects(separate.clone()), separate);

        let invalid = vec![
            picture(f32::NAN, 0.0, 100.0, 100.0),
            picture(10.0, 10.0, 10.0, 100.0),
        ];
        assert!(prepare_picture_rects(invalid).is_empty());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn packaged_library_path_never_uses_the_src_tauri_build_folder() {
        let temp = TempDir::new().expect("temp dir");
        let exe_name = if cfg!(target_os = "windows") {
            "ligpit.exe"
        } else {
            "ligpit"
        };
        let executable = temp
            .path()
            .join("src-tauri")
            .join("target")
            .join("debug")
            .join(exe_name);
        let library = temp
            .path()
            .join("src-tauri")
            .join("resources")
            .join("pdfium")
            .join(library_file_name());
        fs::create_dir_all(library.parent().expect("library parent")).expect("library directory");
        fs::write(&library, b"build folder only").expect("build library file");

        assert!(matches!(
            packaged_library_path(&executable),
            Err(PdfError::LibraryNotFound(_))
        ));
        assert_eq!(
            resolve_library_path(&executable).expect("debug build fallback"),
            library
        );
    }
}
