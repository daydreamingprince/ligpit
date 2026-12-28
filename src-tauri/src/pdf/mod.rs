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

pub mod clean;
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

    pub fn read_info(bytes: &[u8], secret: &[u8]) -> Result<PdfReadInfo, PdfError> {
        super::direct_open_reading(bytes, secret)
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

/// Largest password, in bytes, passed to PDFium.
pub(crate) const MAX_PASSWORD_BYTES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PdfDocumentInfo {
    pub pages: usize,
}

/// What a PDF has that making a new file from its pages would lose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PdfLosses {
    pub signature: bool,
    pub filled_fields: bool,
    pub form_fields: bool,
    pub attachments: bool,
    pub notes: bool,
    pub bookmarks: bool,
    pub jump_links: bool,
    pub tags: bool,
    pub password: bool,
}

impl PdfLosses {
    const SIGNATURE: u16 = 1 << 0;
    const FILLED_FIELDS: u16 = 1 << 1;
    const FORM_FIELDS: u16 = 1 << 2;
    const ATTACHMENTS: u16 = 1 << 3;
    const NOTES: u16 = 1 << 4;
    const BOOKMARKS: u16 = 1 << 5;
    const JUMP_LINKS: u16 = 1 << 6;
    const TAGS: u16 = 1 << 7;
    const PASSWORD: u16 = 1 << 8;
    const ALL: u16 = Self::SIGNATURE
        | Self::FILLED_FIELDS
        | Self::FORM_FIELDS
        | Self::ATTACHMENTS
        | Self::NOTES
        | Self::BOOKMARKS
        | Self::JUMP_LINKS
        | Self::TAGS
        | Self::PASSWORD;

    pub(crate) fn to_bits(self) -> u16 {
        let mut bits = 0;
        for (set, bit) in [
            (self.signature, Self::SIGNATURE),
            (self.filled_fields, Self::FILLED_FIELDS),
            (self.form_fields, Self::FORM_FIELDS),
            (self.attachments, Self::ATTACHMENTS),
            (self.notes, Self::NOTES),
            (self.bookmarks, Self::BOOKMARKS),
            (self.jump_links, Self::JUMP_LINKS),
            (self.tags, Self::TAGS),
            (self.password, Self::PASSWORD),
        ] {
            if set {
                bits |= bit;
            }
        }
        bits
    }

    pub(crate) fn from_bits(bits: u16) -> Option<Self> {
        if bits & !Self::ALL != 0 {
            return None;
        }
        Some(Self {
            signature: bits & Self::SIGNATURE != 0,
            filled_fields: bits & Self::FILLED_FIELDS != 0,
            form_fields: bits & Self::FORM_FIELDS != 0,
            attachments: bits & Self::ATTACHMENTS != 0,
            notes: bits & Self::NOTES != 0,
            bookmarks: bits & Self::BOOKMARKS != 0,
            jump_links: bits & Self::JUMP_LINKS != 0,
            tags: bits & Self::TAGS != 0,
            password: bits & Self::PASSWORD != 0,
        })
    }
}

/// Page count, which pages PDFium could not load one by one, and what is lost
/// when a new file is made from the pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfReadInfo {
    pub pages: usize,
    pub damaged: Vec<bool>,
    pub losses: PdfLosses,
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
    while merge_touching_rects_once(&mut rects) {}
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

/// One sweep pass joins every pair of touching rectangles at once. A further
/// pass is needed only when a joined bounding box now reaches a rectangle that
/// none of its parts reached on their own.
fn merge_touching_rects_once(rects: &mut Vec<PdfPictureRect>) -> bool {
    let count = rects.len();
    if count < 2 {
        return false;
    }
    let mut parent: Vec<usize> = (0..count).collect();
    fn find(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            let next = parent[parent[index]];
            parent[index] = next;
            index = next;
        }
        index
    }
    fn union(parent: &mut [usize], a: usize, b: usize) -> bool {
        let root_a = find(parent, a);
        let root_b = find(parent, b);
        if root_a == root_b {
            return false;
        }
        let (low, high) = if root_a < root_b {
            (root_a, root_b)
        } else {
            (root_b, root_a)
        };
        parent[high] = low;
        true
    }
    let mut order: Vec<usize> = (0..count).collect();
    order.sort_by(|&a, &b| {
        rects[a]
            .left
            .total_cmp(&rects[b].left)
            .then_with(|| rects[a].top.total_cmp(&rects[b].top))
    });
    let mut active: Vec<usize> = Vec::new();
    let mut merged = false;
    for &index in &order {
        let current = rects[index];
        active.retain(|&other| rects[other].right + PICTURE_TOUCH_TOLERANCE_POINTS >= current.left);
        for &other in &active {
            let candidate = rects[other];
            if current.top <= candidate.bottom + PICTURE_TOUCH_TOLERANCE_POINTS
                && candidate.top <= current.bottom + PICTURE_TOUCH_TOLERANCE_POINTS
                && union(&mut parent, index, other)
            {
                merged = true;
            }
        }
        active.push(index);
    }
    if !merged {
        return false;
    }
    let mut merged_rects: Vec<Option<PdfPictureRect>> = vec![None; count];
    for (index, current) in rects.iter().enumerate() {
        let root = find(&mut parent, index);
        let current = *current;
        merged_rects[root] = Some(match merged_rects[root] {
            None => current,
            Some(existing) => PdfPictureRect {
                left: existing.left.min(current.left),
                top: existing.top.min(current.top),
                right: existing.right.max(current.right),
                bottom: existing.bottom.max(current.bottom),
            },
        });
    }
    *rects = merged_rects.into_iter().flatten().collect();
    true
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

/// Overwrites bytes of a password before their storage is reused or freed.
pub(crate) fn wipe_secret(secret: &mut [u8]) {
    for byte in secret.iter_mut() {
        // SAFETY: `byte` is a valid, aligned mutable reference for this write.
        unsafe {
            std::ptr::write_volatile(byte, 0);
        }
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

fn password_from_secret(secret: &[u8]) -> Result<Option<&str>, PdfError> {
    if secret.is_empty() {
        return Ok(None);
    }
    if secret.len() > MAX_PASSWORD_BYTES || secret.contains(&0) {
        return Err(PdfError::NeedsPassword);
    }
    let password = std::str::from_utf8(secret).map_err(|_| PdfError::NeedsPassword)?;
    Ok(Some(password))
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

fn load_document_with_password<'a>(
    pdfium: &'a Pdfium,
    bytes: &'a [u8],
    password: Option<&str>,
) -> Result<PdfDocument<'a>, PdfError> {
    match pdfium.load_pdf_from_byte_slice(bytes, password) {
        Ok(document) => Ok(document),
        Err(error) if is_password_error(&error) => Err(PdfError::NeedsPassword),
        Err(_) => Err(PdfError::Invalid),
    }
}

fn load_document<'a>(pdfium: &'a Pdfium, bytes: &'a [u8]) -> Result<PdfDocument<'a>, PdfError> {
    load_document_with_password(pdfium, bytes, None)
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

/// Opens a PDF with an optional password and reports its page count, password
/// state or invalid state. Passwords are never logged or returned.
pub(crate) fn direct_open_with_password(bytes: &[u8], secret: &[u8]) -> Result<PdfOpen, PdfError> {
    let password = password_from_secret(secret)?;
    let _guard = lock_operations();
    let pdfium = ensure_pdfium()?;
    Ok(match pdfium.load_pdf_from_byte_slice(bytes, password) {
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

/// PDFium counts blank signature fields too; only a field with a signature
/// value counts as a signed PDF.
fn has_signature(document: &PdfDocument<'_>) -> bool {
    let signatures = document.signatures();
    for index in 0..signatures.len() {
        let Ok(signature) = signatures.get(index) else {
            break;
        };
        // Do not use signature.byte_range(): the crate treats PDFium's int count
        // as a byte count and can write past its buffer. Only non-empty
        // signature contents mean the field is actually signed.
        if !signature.bytes().is_empty() {
            return true;
        }
    }
    false
}

/// Opens a PDF and checks each page can be loaded, marking only the pages that
/// cannot. Refuses documents above the page limit before walking them.
pub(crate) fn direct_open_reading(bytes: &[u8], secret: &[u8]) -> Result<PdfReadInfo, PdfError> {
    let password = password_from_secret(secret)?;
    let _guard = lock_operations();
    let pdfium = ensure_pdfium()?;
    let document = load_document_with_password(pdfium, bytes, password)?;
    let page_count = document.pages().len();
    if page_count < 0 {
        return Err(PdfError::Invalid);
    }
    let pages = page_count as usize;
    if pages > MAX_EXTRACTED_PAGES {
        return Err(PdfError::DocumentTooLarge);
    }
    let mut losses = PdfLosses {
        signature: has_signature(&document),
        form_fields: document.form().is_some(),
        attachments: !document.attachments().is_empty(),
        bookmarks: document.bookmarks().root().is_some(),
        tags: document.catalog().is_tagged(),
        password: !matches!(
            document.permissions().security_handler_revision(),
            Ok(PdfSecurityHandlerRevision::Unprotected)
        ),
        ..PdfLosses::default()
    };
    let mut damaged = Vec::with_capacity(pages);
    for index in 0..pages {
        let page_index = i32::try_from(index).map_err(|_| PdfError::DocumentTooLarge)?;
        let broken = match document.pages().get(page_index) {
            Ok(page) => {
                let width = page.width().value;
                let height = page.height().value;
                let broken =
                    !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0;
                for annotation in page.annotations().iter() {
                    match annotation.annotation_type() {
                        PdfPageAnnotationType::Widget | PdfPageAnnotationType::XfaWidget => {
                            losses.form_fields = true;
                            if let Some(field) = annotation.as_form_field() {
                                let filled = match field.field_type() {
                                    PdfFormFieldType::Text => field
                                        .as_text_field()
                                        .and_then(|text| text.value())
                                        .is_some_and(|value| !value.trim().is_empty()),
                                    PdfFormFieldType::Checkbox => {
                                        field.as_checkbox_field().is_some_and(|checkbox| {
                                            checkbox.is_checked().unwrap_or(false)
                                        })
                                    }
                                    PdfFormFieldType::RadioButton => field
                                        .as_radio_button_field()
                                        .is_some_and(|radio| radio.is_checked().unwrap_or(false)),
                                    PdfFormFieldType::ComboBox => field
                                        .as_combo_box_field()
                                        .and_then(|combo| combo.value())
                                        .is_some_and(|value| !value.trim().is_empty()),
                                    PdfFormFieldType::ListBox => field
                                        .as_list_box_field()
                                        .and_then(|list| list.value())
                                        .is_some_and(|value| !value.trim().is_empty()),
                                    PdfFormFieldType::PushButton
                                    | PdfFormFieldType::Signature
                                    | PdfFormFieldType::Unknown => false,
                                };
                                if filled {
                                    losses.filled_fields = true;
                                }
                            }
                        }
                        PdfPageAnnotationType::Link => {
                            if let Some(link) = annotation
                                .as_link_annotation()
                                .and_then(|link| link.link().ok())
                            {
                                let local = match link.action() {
                                    Some(PdfAction::LocalDestination(_)) => true,
                                    Some(_) => false,
                                    None => link.destination().is_some(),
                                };
                                if local {
                                    losses.jump_links = true;
                                }
                            }
                        }
                        PdfPageAnnotationType::FileAttachment => {
                            losses.attachments = true;
                        }
                        PdfPageAnnotationType::Text
                        | PdfPageAnnotationType::FreeText
                        | PdfPageAnnotationType::Line
                        | PdfPageAnnotationType::Square
                        | PdfPageAnnotationType::Circle
                        | PdfPageAnnotationType::Polygon
                        | PdfPageAnnotationType::Polyline
                        | PdfPageAnnotationType::Highlight
                        | PdfPageAnnotationType::Underline
                        | PdfPageAnnotationType::Squiggly
                        | PdfPageAnnotationType::Strikeout
                        | PdfPageAnnotationType::Stamp
                        | PdfPageAnnotationType::Caret
                        | PdfPageAnnotationType::Ink
                        | PdfPageAnnotationType::Popup
                        | PdfPageAnnotationType::Redacted => {
                            losses.notes = true;
                        }
                        PdfPageAnnotationType::Unknown
                        | PdfPageAnnotationType::Sound
                        | PdfPageAnnotationType::Movie
                        | PdfPageAnnotationType::Screen
                        | PdfPageAnnotationType::PrinterMark
                        | PdfPageAnnotationType::TrapNet
                        | PdfPageAnnotationType::Watermark
                        | PdfPageAnnotationType::ThreeD
                        | PdfPageAnnotationType::RichMedia => {}
                    }
                }
                broken
            }
            Err(error) if is_password_error(&error) => return Err(PdfError::NeedsPassword),
            Err(_) => true,
        };
        damaged.push(broken);
    }
    Ok(PdfReadInfo {
        pages,
        damaged,
        losses,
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
) -> Result<(f32, f32, f32, f32, PdfPageRenderRotation, PdfRect), PdfError> {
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
    let boundaries = pdf_page.boundaries();
    let drawing_box = boundaries
        .crop()
        .ok()
        .map(|boundary| boundary.bounds)
        .filter(|rect| {
            rect.width().value.is_finite()
                && rect.height().value.is_finite()
                && rect.width().value > 0.0
                && rect.height().value > 0.0
        })
        .or_else(|| boundaries.media().ok().map(|boundary| boundary.bounds))
        .filter(|rect| {
            rect.width().value.is_finite()
                && rect.height().value.is_finite()
                && rect.width().value > 0.0
                && rect.height().value > 0.0
        })
        .unwrap_or_else(|| PdfRect::new_from_values(0.0, 0.0, unrotated_height, unrotated_width));
    Ok((
        display_width,
        display_height,
        unrotated_width,
        unrotated_height,
        rotation,
        drawing_box,
    ))
}

fn map_pdf_bounds_to_display(
    bounds: PdfRect,
    drawing_box: PdfRect,
    unrotated_width: f32,
    unrotated_height: f32,
    rotation: PdfPageRenderRotation,
) -> Option<PdfPictureRect> {
    let left = bounds.left().value - drawing_box.left().value;
    let right = bounds.right().value - drawing_box.left().value;
    let bottom = bounds.bottom().value - drawing_box.bottom().value;
    let top = bounds.top().value - drawing_box.bottom().value;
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

/// Object and segment work allowed before an unusual page is treated as one
/// full-page picture instead of walking or dropping its contents silently.
const MAX_VECTOR_OBJECTS: usize = 4096;
const MAX_VECTOR_SEGMENTS: usize = 32_768;
const MAX_FORM_DEPTH: usize = 8;
const MAX_SIMPLE_PATH_SEGMENTS: usize = 8;
const MIN_BIG_PATH_SEGMENTS: usize = 64;
const MIN_VECTOR_PARTS: usize = 32;
const MIN_VECTOR_MODULES_PER_SIDE: f32 = 12.0;

#[derive(Clone, Copy)]
struct SimpleVectorPart {
    bounds: PdfRect,
    short_side: f32,
}

#[derive(Default)]
struct PageVectorWork {
    pictures: Vec<PdfRect>,
    parts: Vec<SimpleVectorPart>,
    big_paths: Vec<(PdfRect, f32)>,
    objects: usize,
    segments: usize,
    overflow: bool,
}

fn transform_pdf_rect(bounds: PdfRect, matrix: &PdfMatrix) -> PdfRect {
    let (x1, y1) = matrix.apply_to_points(bounds.left(), bounds.bottom());
    let (x2, y2) = matrix.apply_to_points(bounds.left(), bounds.top());
    let (x3, y3) = matrix.apply_to_points(bounds.right(), bounds.bottom());
    let (x4, y4) = matrix.apply_to_points(bounds.right(), bounds.top());
    let xs = [x1.value, x2.value, x3.value, x4.value];
    let ys = [y1.value, y2.value, y3.value, y4.value];
    let left = xs.iter().copied().fold(f32::INFINITY, f32::min);
    let right = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let bottom = ys.iter().copied().fold(f32::INFINITY, f32::min);
    let top = ys.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    PdfRect::new_from_values(bottom, left, top, right)
}

fn matrix_scale(matrix: &PdfMatrix) -> f32 {
    let a = matrix.a();
    let b = matrix.b();
    let c = matrix.c();
    let d = matrix.d();
    let sx = (a * a + b * b).sqrt();
    let sy = (c * c + d * d).sqrt();
    let scale = (sx * sy).sqrt();
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

fn collect_picture_bounds<'a>(
    object: &PdfPageObject<'a>,
    depth: usize,
    transform: &PdfMatrix,
    work: &mut PageVectorWork,
) {
    if work.overflow {
        return;
    }
    if depth > MAX_FORM_DEPTH || work.objects >= MAX_VECTOR_OBJECTS {
        work.overflow = true;
        return;
    }
    work.objects += 1;
    match object.object_type() {
        PdfPageObjectType::Image => {
            if work.pictures.len() >= MAX_PICTURE_RECTS {
                work.overflow = true;
                return;
            }
            if let Ok(bounds) = object.bounds() {
                work.pictures
                    .push(transform_pdf_rect(bounds.to_rect(), transform));
            }
        }
        PdfPageObjectType::Path => {
            let Some(path) = object.as_path_object() else {
                return;
            };
            if !matches!(
                path.fill_mode(),
                Ok(PdfPathFillMode::EvenOdd) | Ok(PdfPathFillMode::Winding)
            ) {
                return;
            }
            let Ok(raw_bounds) = object.bounds() else {
                return;
            };
            let local_bounds = raw_bounds.to_rect();
            let local_width = local_bounds.width().value;
            let local_height = local_bounds.height().value;
            if !local_width.is_finite()
                || !local_height.is_finite()
                || local_width <= 0.0
                || local_height <= 0.0
            {
                return;
            }
            let bounds = transform_pdf_rect(local_bounds, transform);
            let width = bounds.width().value;
            let height = bounds.height().value;
            if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
                return;
            }
            let segments = path.segments();
            let segment_count: usize = segments.len().try_into().unwrap_or(usize::MAX);
            if work.segments.saturating_add(segment_count) > MAX_VECTOR_SEGMENTS {
                work.overflow = true;
                return;
            }
            work.segments += segment_count;
            let mut has_curve = false;
            let mut line_segments = 0usize;
            let mut start_x = 0.0_f32;
            let mut start_y = 0.0_f32;
            let mut prev_x = 0.0_f32;
            let mut prev_y = 0.0_f32;
            let mut has_prev = false;
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            let mut min_dx = f32::INFINITY;
            let mut min_dy = f32::INFINITY;
            for segment in segments.iter() {
                let (x, y) = segment.point();
                let x = x.value;
                let y = y.value;
                if !x.is_finite() || !y.is_finite() {
                    has_curve = true;
                    break;
                }
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                match segment.segment_type() {
                    PdfPathSegmentType::BezierTo => {
                        has_curve = true;
                        break;
                    }
                    PdfPathSegmentType::MoveTo => {
                        start_x = x;
                        start_y = y;
                        prev_x = x;
                        prev_y = y;
                        has_prev = true;
                        line_segments += 1;
                    }
                    PdfPathSegmentType::LineTo => {
                        line_segments += 1;
                        if has_prev {
                            let dx = (x - prev_x).abs();
                            let dy = (y - prev_y).abs();
                            if dx > 0.0001 && dy <= 0.0001 {
                                min_dx = min_dx.min(dx);
                            } else if dy > 0.0001 && dx <= 0.0001 {
                                min_dy = min_dy.min(dy);
                            }
                        }
                        prev_x = x;
                        prev_y = y;
                        has_prev = true;
                        if segment.is_close() {
                            let dx = (start_x - prev_x).abs();
                            let dy = (start_y - prev_y).abs();
                            if dx > 0.0001 && dy <= 0.0001 {
                                min_dx = min_dx.min(dx);
                            } else if dy > 0.0001 && dx <= 0.0001 {
                                min_dy = min_dy.min(dy);
                            }
                            prev_x = start_x;
                            prev_y = start_y;
                        }
                    }
                    PdfPathSegmentType::Unknown => {}
                }
            }
            if has_curve || line_segments == 0 {
                return;
            }
            let raw_width = max_x - min_x;
            let raw_height = max_y - min_y;
            if raw_width <= 0.0 || raw_height <= 0.0 {
                return;
            }
            let scale_x = local_width / raw_width;
            let scale_y = local_height / raw_height;
            let scaled_dx = if min_dx.is_finite() {
                min_dx * scale_x
            } else {
                f32::INFINITY
            };
            let scaled_dy = if min_dy.is_finite() {
                min_dy * scale_y
            } else {
                f32::INFINITY
            };
            let module = scaled_dx.min(scaled_dy) * matrix_scale(transform);
            let module = if module.is_finite() && module > 0.0 {
                module
            } else {
                0.0
            };
            if line_segments >= MIN_BIG_PATH_SEGMENTS {
                work.big_paths.push((bounds, module));
            } else if line_segments <= MAX_SIMPLE_PATH_SEGMENTS {
                work.parts.push(SimpleVectorPart {
                    bounds,
                    short_side: width.min(height),
                });
            }
        }
        PdfPageObjectType::XObjectForm => {
            if let Some(form) = object.as_x_object_form_object() {
                let form_matrix = object.matrix().unwrap_or_else(|_| PdfMatrix::identity());
                let child_transform = transform.multiply(form_matrix);
                for child in form.iter() {
                    collect_picture_bounds(&child, depth + 1, &child_transform, work);
                    if work.overflow {
                        return;
                    }
                }
            }
        }
        _ => {}
    }
}

fn vector_candidates(work: &PageVectorWork) -> Vec<PdfRect> {
    let mut candidates = Vec::new();
    for &(bounds, module) in &work.big_paths {
        let width = bounds.width().value;
        let height = bounds.height().value;
        let max_side = width.max(height);
        let min_side = width.min(height);
        if min_side < MIN_CODE_PICTURE_SIDE_POINTS
            || max_side / min_side > 1.35
            || module <= 0.0
            || min_side / module < MIN_VECTOR_MODULES_PER_SIDE
        {
            continue;
        }
        let expand = 4.0 * module;
        candidates.push(PdfRect::new_from_values(
            bounds.bottom().value - expand,
            bounds.left().value - expand,
            bounds.top().value + expand,
            bounds.right().value + expand,
        ));
    }
    if work.parts.len() < MIN_VECTOR_PARTS {
        return candidates;
    }
    let mut short_sides: Vec<f32> = work.parts.iter().map(|part| part.short_side).collect();
    short_sides.sort_by(|a, b| a.total_cmp(b));
    let median = short_sides[short_sides.len() / 2];
    let small_limit = median * 8.0;
    let parts: Vec<SimpleVectorPart> = work
        .parts
        .iter()
        .copied()
        .filter(|part| part.short_side <= small_limit)
        .collect();
    if parts.len() < MIN_VECTOR_PARTS {
        return candidates;
    }
    let count = parts.len();
    let mut parent: Vec<usize> = (0..count).collect();
    fn find(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            let next = parent[parent[index]];
            parent[index] = next;
            index = next;
        }
        index
    }
    fn union(parent: &mut [usize], a: usize, b: usize) {
        let root_a = find(parent, a);
        let root_b = find(parent, b);
        if root_a != root_b {
            let (low, high) = if root_a < root_b {
                (root_a, root_b)
            } else {
                (root_b, root_a)
            };
            parent[high] = low;
        }
    }
    let tolerance = (median * 2.5).max(PICTURE_TOUCH_TOLERANCE_POINTS);
    let mut order: Vec<usize> = (0..count).collect();
    order.sort_by(|&a, &b| {
        parts[a]
            .bounds
            .left()
            .value
            .total_cmp(&parts[b].bounds.left().value)
            .then_with(|| {
                parts[a]
                    .bounds
                    .top()
                    .value
                    .total_cmp(&parts[b].bounds.top().value)
            })
    });
    let mut active: Vec<usize> = Vec::new();
    for &index in &order {
        let current = parts[index].bounds;
        active
            .retain(|&other| parts[other].bounds.right().value + tolerance >= current.left().value);
        for &other in &active {
            let candidate = parts[other].bounds;
            if current.bottom().value <= candidate.top().value + tolerance
                && candidate.bottom().value <= current.top().value + tolerance
            {
                union(&mut parent, index, other);
            }
        }
        active.push(index);
    }
    #[derive(Default)]
    struct Cluster {
        bounds: Option<PdfRect>,
        count: usize,
        area: f32,
        short_sides: Vec<f32>,
    }
    let mut clusters: Vec<Cluster> = Vec::new();
    let mut root_to_cluster = vec![usize::MAX; count];
    for (index, part) in parts.iter().enumerate() {
        let root = find(&mut parent, index);
        if root_to_cluster[root] == usize::MAX {
            root_to_cluster[root] = clusters.len();
            clusters.push(Cluster::default());
        }
        let cluster = &mut clusters[root_to_cluster[root]];
        let bounds = part.bounds;
        cluster.bounds = Some(match cluster.bounds {
            None => bounds,
            Some(existing) => PdfRect::new_from_values(
                existing.bottom().value.min(bounds.bottom().value),
                existing.left().value.min(bounds.left().value),
                existing.top().value.max(bounds.top().value),
                existing.right().value.max(bounds.right().value),
            ),
        });
        cluster.count += 1;
        cluster.area += bounds.width().value * bounds.height().value;
        cluster.short_sides.push(part.short_side);
    }
    for mut cluster in clusters {
        let Some(bounds) = cluster.bounds else {
            continue;
        };
        let width = bounds.width().value;
        let height = bounds.height().value;
        let max_side = width.max(height);
        let min_side = width.min(height);
        let area = width * height;
        if cluster.count < MIN_VECTOR_PARTS
            || min_side < MIN_CODE_PICTURE_SIDE_POINTS
            || max_side / min_side > 1.35
            || area <= 0.0
        {
            continue;
        }
        let density = cluster.area / area;
        if !(0.12..=0.85).contains(&density) {
            continue;
        }
        cluster.short_sides.sort_by(|a, b| a.total_cmp(b));
        let module = cluster.short_sides[cluster.short_sides.len() / 2];
        if module <= 0.0 || min_side / module < MIN_VECTOR_MODULES_PER_SIDE {
            continue;
        }
        let expand = 4.0 * module;
        candidates.push(PdfRect::new_from_values(
            bounds.bottom().value - expand,
            bounds.left().value - expand,
            bounds.top().value + expand,
            bounds.right().value + expand,
        ));
    }
    candidates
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
    let (display_width, display_height, unrotated_width, unrotated_height, rotation, drawing_box) =
        page_display_and_unrotated_size(&pdf_page)?;
    let full_page = PdfPictureRect {
        left: 0.0,
        top: 0.0,
        right: display_width,
        bottom: display_height,
    };
    let mut work = PageVectorWork::default();
    for object in pdf_page.objects().iter() {
        collect_picture_bounds(&object, 0, &PdfMatrix::identity(), &mut work);
        if work.overflow {
            return Ok(vec![full_page]);
        }
    }
    let vector_rects = vector_candidates(&work);
    let mut bounds = work.pictures;
    bounds.extend(vector_rects);
    if bounds.len() > MAX_PICTURE_RECTS {
        return Ok(vec![full_page]);
    }
    let mut rects = Vec::with_capacity(bounds.len());
    for bound in bounds {
        if let Some(rect) = map_pdf_bounds_to_display(
            bound,
            drawing_box,
            unrotated_width,
            unrotated_height,
            rotation,
        ) {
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
    let (display_width, display_height, _, _, _, _) = page_display_and_unrotated_size(&pdf_page)?;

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
    render_page_with_locked(pdfium, bytes, page, RenderSize::Dpi(dpi), None)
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
    render_page_with_locked(pdfium, bytes, page, RenderSize::Fit(max_px), None)
}

pub(crate) fn direct_render_page_fitted_with_password(
    bytes: &[u8],
    page: usize,
    max_px: u32,
    secret: &[u8],
) -> Result<DynamicImage, PdfError> {
    if max_px == 0 {
        return Err(PdfError::InvalidDpi);
    }
    let password = password_from_secret(secret)?;
    let _guard = lock_operations();
    let pdfium = ensure_pdfium()?;
    render_page_with_locked(pdfium, bytes, page, RenderSize::Fit(max_px), password)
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

/// Opens a PDF whose helper and cache belong to `folder`.
pub(crate) fn open_in_folder(bytes: &[u8], folder: &Path) -> Result<PdfOpen, PdfError> {
    worker::open_cached_in_folder(bytes, folder)
}

/// Opens a PDF for the pages screen with an optional password, reusing the
/// folder's cached helper document when it is the same file.
pub(crate) fn read_open_in_folder_with_password(
    key: &str,
    bytes: &[u8],
    secret: &[u8],
    folder: &Path,
) -> Result<PdfReadInfo, PdfError> {
    worker::read_open_cached_in_folder(key, bytes, secret, folder)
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

/// Renders a page with a helper and cache that belong to `folder`.
pub(crate) fn render_page_fitted_in_folder(
    bytes: &[u8],
    page: usize,
    max_px: u32,
    folder: &Path,
) -> Result<DynamicImage, PdfError> {
    worker::render_page_fitted_cached_in_folder(bytes, page, max_px, folder)
}

/// Renders a page of an optionally locked PDF with a helper and cache that
/// belong to `folder`, using the document the helper already holds when it is
/// the same file. A missing held document returns `Ok(None)`.
pub(crate) fn render_page_fitted_if_held_in_folder_with_password(
    key: &str,
    page: usize,
    max_px: u32,
    secret: &[u8],
    folder: &Path,
) -> Result<Option<DynamicImage>, PdfError> {
    worker::render_page_fitted_if_held_in_folder_with_password(key, page, max_px, secret, folder)
}

/// Renders a page of an optionally locked PDF with a helper and cache that
/// belong to `folder`, loading the file into a new helper when needed.
pub(crate) fn render_page_fitted_cached_in_folder_with_password(
    key: &str,
    bytes: &[u8],
    page: usize,
    max_px: u32,
    secret: &[u8],
    folder: &Path,
) -> Result<DynamicImage, PdfError> {
    worker::render_page_fitted_cached_in_folder_with_password(
        key, bytes, page, max_px, secret, folder,
    )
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
    render_page_with_locked(pdfium, bytes, page, RenderSize::Dpi(dpi), None)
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
    password: Option<&str>,
) -> Result<DynamicImage, PdfError> {
    let document = load_document_with_password(pdfium, bytes, password)?;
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
            let mut width = (width_points / longest) * edge;
            let mut height = (height_points / longest) * edge;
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

    #[test]
    fn thousand_touching_strips_join_fast_and_in_any_order() {
        let strips: Vec<PdfPictureRect> = (0..MAX_PICTURE_RECTS)
            .map(|index| {
                let left = index as f32 * 30.0;
                picture(left, 0.0, left + 30.0, 60.0)
            })
            .collect();
        let worst: Vec<PdfPictureRect> = strips.iter().rev().copied().collect();
        let interleaved: Vec<PdfPictureRect> = (0..MAX_PICTURE_RECTS)
            .map(|index| {
                if index % 2 == 0 {
                    strips[index / 2]
                } else {
                    strips[MAX_PICTURE_RECTS - 1 - index / 2]
                }
            })
            .collect();
        let started = std::time::Instant::now();
        let from_worst = prepare_picture_rects(worst);
        let elapsed = started.elapsed();
        let expected = vec![picture(0.0, 0.0, MAX_PICTURE_RECTS as f32 * 30.0, 60.0)];
        assert_eq!(from_worst, expected);
        assert_eq!(prepare_picture_rects(strips), expected);
        assert_eq!(prepare_picture_rects(interleaved), expected);
        #[cfg(not(debug_assertions))]
        assert!(
            elapsed < std::time::Duration::from_millis(5),
            "1,024 strips in worst order took {elapsed:?}"
        );
        #[cfg(debug_assertions)]
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "1,024 strips in worst order took {elapsed:?} in debug"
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
