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
