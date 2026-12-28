//! Removing pages from a PDF and refusing when complete removal cannot be proved.
//! Part A parses kept content and writes a fresh file; Part B reloads and checks it on its own.

use lopdf::content::{Content, Operation};
use lopdf::xref::XrefType;
use lopdf::{dictionary, Dictionary, Document, LoadOptions, Object, ObjectId, Stream};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_DEPTH: usize = 64;

const MAX_DECOMP: usize = 64 * 1024 * 1024;

type Res<T> = Result<T, CleanRefusal>;

type C = CleanRefusalCode;

macro_rules! code_table { ($($v:ident => $s:literal),* $(,)?) => {
/// Why a page removal was refused. The written code is stable and plain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]

pub enum CleanRefusalCode { $($v),* }

impl CleanRefusalCode {
  pub fn as_str(self) -> &'static str { match self { $(CleanRefusalCode::$v => $s),* } }}};}
code_table! {
Io => "io", EmptySelection => "emptySelection", PageOutOfRange => "pageOutOfRange",
UnreadableSource => "unreadableSource", EncryptedSource => "encryptedSource",
DamagedSource => "damagedSource", ContentUnreadable => "contentUnreadable",
ContentParse => "contentParse", MissingResource => "missingResource",
UnsupportedOperator => "unsupportedOperator", UnsupportedStructure => "unsupportedStructure",
SharedEmbeddedFont => "sharedEmbeddedFont", TooDeepOrCyclic => "tooDeepOrCyclic",
UnexpectedObject => "unexpectedObject", UnexpectedStructure => "unexpectedStructure",
UnexpectedEntry => "unexpectedEntry", SharedHiddenContent => "sharedHiddenContent",
UnusedResource => "unusedResource",
RemovedStreamContent => "removedStreamContent", RemovedTextString => "removedTextString",
OutputUnreadable => "outputUnreadable", Verification => "verification",
Cancelled => "cancelled",}

/// A plain refusal with a reason code and a short detail for logs.
#[derive(Debug, Clone, PartialEq, Eq)]

pub struct CleanRefusal {
    pub code: C,
    pub detail: String,
}

impl CleanRefusal {
    pub fn new(code: C, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }

    pub fn code(&self) -> &'static str {
        self.code.as_str()
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl fmt::Display for CleanRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.detail)
    }
}

impl std::error::Error for CleanRefusal {}

pub type CleanResult = Result<Vec<u8>, CleanRefusal>;

fn refusal(code: C, detail: impl Into<String>) -> CleanRefusal {
    CleanRefusal::new(code, detail)
}

fn fail<T>(code: C, detail: impl Into<String>) -> Res<T> {
    Err(refusal(code, detail))
}

fn cancel_requested(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::SeqCst))
}

fn check_cancel(cancel: Option<&AtomicBool>) -> Res<()> {
    if cancel_requested(cancel) {
        fail(C::Cancelled, "the save was cancelled")
    } else {
        Ok(())
    }
}

macro_rules! need {
    ($c:ident, $cond:expr, $msg:expr) => {
        if !$cond {
            return fail(C::$c, $msg);
        }
    };
}

fn load_options(strict: bool, password: Option<&str>) -> LoadOptions {
    LoadOptions {
        strict,
        password: password.map(str::to_owned),
        ..LoadOptions::default()
    }
}

fn source_still_locked(doc: &Document) -> bool {
    doc.is_encrypted() || doc.trailer.get(b"Encrypt").is_ok()
}

fn show_name(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::new();
    for &byte in bytes.iter().take(64) {
        if byte.is_ascii_graphic() {
            out.push(byte as char);
        } else {
            out.push('\\');
            out.push('x');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    if bytes.len() > 64 {
        out.push_str("...");
    }
    out
}

fn unsupported_security_handler(handler: &[u8]) -> CleanRefusal {
    refusal(
        C::EncryptedSource,
        format!(
            "the source PDF uses an unsupported security handler ({}); only Standard password security is supported",
            show_name(handler)
        ),
    )
}

fn validate_encryption_dict(dict: &Dictionary) -> Res<()> {
    let filter = match dict.get(b"Filter") {
        Ok(value) => value.as_name().map_err(|_| {
            refusal(
                C::EncryptedSource,
                "the source PDF encryption dictionary has an invalid security handler",
            )
        })?,
        Err(_) => {
            return fail(
                C::EncryptedSource,
                "the source PDF encryption dictionary has no security handler",
            );
        }
    };
    if filter != b"Standard" {
        return Err(unsupported_security_handler(filter));
    }
    let version = match dict.get(b"V") {
        Ok(value) => value.as_i64().map_err(|_| {
            refusal(
                C::EncryptedSource,
                "the source PDF encryption dictionary has an invalid version",
            )
        })?,
        Err(_) => {
            return fail(
                C::EncryptedSource,
                "the source PDF encryption dictionary has no encryption version",
            );
        }
    };
    if !matches!(version, 1 | 2 | 4 | 5) {
        return fail(
            C::EncryptedSource,
            format!("the source PDF uses encryption version {version}, which is not supported"),
        );
    }
    let revision = match dict.get(b"R") {
        Ok(value) => value.as_i64().map_err(|_| {
            refusal(
                C::EncryptedSource,
                "the source PDF encryption dictionary has an invalid revision",
            )
        })?,
        Err(_) => {
            return fail(
                C::EncryptedSource,
                "the source PDF encryption dictionary has no encryption revision",
            );
        }
    };
    if !matches!(revision, 2..=6) {
        return fail(
            C::EncryptedSource,
            format!("the source PDF uses encryption revision {revision}, which is not supported"),
        );
    }
    let mut declared = BTreeSet::new();
    if let Ok(value) = dict.get(b"CF") {
        let filters = value.as_dict().map_err(|_| {
            refusal(
                C::EncryptedSource,
                "the source PDF crypt filter table is invalid",
            )
        })?;
        for (name, entry) in filters.iter() {
            let entry = entry.as_dict().map_err(|_| {
                refusal(
                    C::EncryptedSource,
                    format!("the source PDF crypt filter {} is invalid", show_name(name)),
                )
            })?;
            if let Ok(kind) = entry.get(b"Type") {
                let kind = kind.as_name().map_err(|_| {
                    refusal(
                        C::EncryptedSource,
                        format!(
                            "the source PDF crypt filter {} has an invalid type",
                            show_name(name)
                        ),
                    )
                })?;
                if kind != b"CryptFilter" {
                    return fail(
                        C::EncryptedSource,
                        format!(
                            "the source PDF crypt filter {} has an unsupported type",
                            show_name(name)
                        ),
                    );
                }
            }
            if let Ok(method) = entry.get(b"CFM") {
                let method = method.as_name().map_err(|_| {
                    refusal(
                        C::EncryptedSource,
                        format!(
                            "the source PDF crypt filter {} has an invalid method",
                            show_name(name)
                        ),
                    )
                })?;
                if !matches!(method, b"V2" | b"AESV2" | b"AESV3" | b"Identity") {
                    return fail(
                        C::EncryptedSource,
                        format!(
                            "the source PDF uses an unsupported crypt filter method {} for {}; only V2, AESV2, AESV3 and Identity are supported",
                            show_name(method),
                            show_name(name)
                        ),
                    );
                }
            }
            declared.insert(name.clone());
        }
    }
    if version == 4 || version == 5 {
        for key in [b"StmF".as_slice(), b"StrF".as_slice()] {
            if let Ok(value) = dict.get(key) {
                let name = value.as_name().map_err(|_| {
                    refusal(
                        C::EncryptedSource,
                        "the source PDF has an invalid crypt filter selection",
                    )
                })?;
                if !name.is_empty() && name != b"Identity" && !declared.contains(name) {
                    return fail(
                        C::EncryptedSource,
                        format!(
                            "the source PDF names a crypt filter {} that is not supported",
                            show_name(name)
                        ),
                    );
                }
            }
        }
    }
    Ok(())
}

fn validate_decrypted_document(doc: &Document) -> Res<()> {
    let Some(state) = doc.encryption_state.as_ref() else {
        return Ok(());
    };
    for (kind, name) in [
        ("stream", state.default_stream_filter()),
        ("string", state.default_string_filter()),
    ] {
        if name.is_empty() || name == b"Identity" {
            continue;
        }
        if !state.crypt_filters().contains_key(name) {
            return fail(
                C::EncryptedSource,
                format!(
                    "the source PDF names a default {kind} crypt filter {} that is not supported",
                    show_name(name)
                ),
            );
        }
    }
    for object in doc.objects.values() {
        let Object::Stream(stream) = object else {
            continue;
        };
        let uses_crypt = stream
            .filters()
            .map(|filters| filters.into_iter().any(|filter| filter == b"Crypt"))
            .unwrap_or(false);
        if !uses_crypt {
            continue;
        }
        let Some(params) = stream
            .dict
            .get(b"DecodeParms")
            .ok()
            .and_then(|value| value.as_dict().ok())
        else {
            continue;
        };
        let Some(name) = params
            .get(b"Name")
            .ok()
            .and_then(|value| value.as_name().ok())
        else {
            continue;
        };
        if name.is_empty() || name == b"Identity" {
            continue;
        }
        if !state.crypt_filters().contains_key(name) {
            return fail(
                C::EncryptedSource,
                format!(
                    "the source PDF names a crypt filter {} for a stream that is not supported",
                    show_name(name)
                ),
            );
        }
    }
    Ok(())
}

fn validate_locked_document(doc: &Document) -> Res<()> {
    let dict = doc.get_encrypted().map_err(|_| {
        refusal(
            C::EncryptedSource,
            "the source PDF has an unreadable encryption dictionary",
        )
    })?;
    validate_encryption_dict(dict)
}

fn locked_refusal(doc: &Document, supplied_password: bool) -> CleanRefusal {
    match validate_locked_document(doc) {
        Err(problem) => problem,
        Ok(()) if supplied_password => refusal(
            C::EncryptedSource,
            "the password did not open the source PDF",
        ),
        Ok(()) => refusal(C::EncryptedSource, "the source PDF needs a password"),
    }
}

fn inspect_locked_refusal(source: &[u8]) -> Option<CleanRefusal> {
    let doc = Document::load_mem_with_options(source, load_options(false, None)).ok()?;
    if !source_still_locked(&doc) {
        return None;
    }
    validate_locked_document(&doc).err()
}

fn encryption_error_refusal(error: &lopdf::Error, source: &PdfSource<'_>) -> Option<CleanRefusal> {
    match error {
        lopdf::Error::UnsupportedSecurityHandler(handler) => {
            Some(unsupported_security_handler(handler))
        }
        lopdf::Error::InvalidPassword => {
            if let Some(problem) = inspect_locked_refusal(source.bytes) {
                return Some(problem);
            }
            Some(if source.password.is_some() {
                refusal(
                    C::EncryptedSource,
                    "the password did not open the source PDF",
                )
            } else {
                refusal(C::EncryptedSource, "the source PDF needs a password")
            })
        }
        lopdf::Error::Decryption(inner) => {
            if let Some(problem) = inspect_locked_refusal(source.bytes) {
                return Some(problem);
            }
            Some(refusal(
                C::EncryptedSource,
                format!("the source PDF encryption could not be opened: {inner}"),
            ))
        }
        _ => None,
    }
}

// Load strictly first and refuse when a lenient reader would have to repair the file.
fn open_source(source: &PdfSource<'_>) -> Res<Document> {
    match Document::load_mem_with_options(source.bytes, load_options(true, source.password)) {
        Ok(doc) => {
            if source_still_locked(&doc) {
                return Err(locked_refusal(&doc, source.password.is_some()));
            }
            if doc.was_encrypted() {
                if let Some(problem) = inspect_locked_refusal(source.bytes) {
                    return Err(problem);
                }
                validate_decrypted_document(&doc)?;
            }
            if doc.xref_recovery.is_some() {
                return fail(
                    C::DamagedSource,
                    "the source cross-reference data needed repair",
                );
            }
            Ok(doc)
        }
        Err(strict_error) => {
            if let Some(problem) = encryption_error_refusal(&strict_error, source) {
                return Err(problem);
            }
            if let Some(problem) = inspect_locked_refusal(source.bytes) {
                return Err(problem);
            }
            match Document::load_mem_with_options(
                source.bytes,
                load_options(false, source.password),
            ) {
                Ok(doc) if source_still_locked(&doc) => {
                    Err(locked_refusal(&doc, source.password.is_some()))
                }
                Ok(_) => fail(
                    C::DamagedSource,
                    "strict loading failed and a lenient reader changed the file",
                ),
                Err(lenient_error) => {
                    if let Some(problem) = encryption_error_refusal(&lenient_error, source) {
                        return Err(problem);
                    }
                    fail(
                        C::UnreadableSource,
                        format!("the source PDF could not be read: {strict_error}"),
                    )
                }
            }
        }
    }
}

/// One source PDF for a join. The bytes are never changed.
#[derive(Debug, Clone, Copy)]
pub struct PdfSource<'a> {
    pub bytes: &'a [u8],
    pub password: Option<&'a str>,
}

impl<'a> PdfSource<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            password: None,
        }
    }
}

/// A clockwise turn added to a page's own rotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PageTurn {
    None,
    Clockwise90,
    Clockwise180,
    Clockwise270,
}

impl PageTurn {
    pub fn degrees(self) -> i64 {
        match self {
            PageTurn::None => 0,
            PageTurn::Clockwise90 => 90,
            PageTurn::Clockwise180 => 180,
            PageTurn::Clockwise270 => 270,
        }
    }

    pub fn from_degrees(degrees: u16) -> Option<Self> {
        match degrees {
            0 => Some(PageTurn::None),
            90 => Some(PageTurn::Clockwise90),
            180 => Some(PageTurn::Clockwise180),
            270 => Some(PageTurn::Clockwise270),
            _ => None,
        }
    }
}

pub(super) fn rotated_rotate(rotate: Option<&Object>, turn: PageTurn) -> Res<Option<Object>> {
    if turn == PageTurn::None {
        return Ok(rotate.cloned());
    }
    let base = match rotate {
        None => 0,
        Some(value) => value
            .as_i64()
            .map_err(|_| refusal(C::UnsupportedStructure, "source Rotate is not an integer"))?,
    };
    need!(
        UnsupportedStructure,
        base % 90 == 0,
        "source Rotate is not a multiple of 90"
    );
    let total = (base.rem_euclid(360) + turn.degrees()).rem_euclid(360);
    Ok((total != 0).then_some(Object::Integer(total)))
}

/// One chosen page from a source PDF, zero-based, in the order pages appear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinPage {
    pub source: usize,
    pub index: usize,
    pub turn: PageTurn,
}

impl JoinPage {
    pub fn new(source: usize, index: usize) -> Self {
        Self {
            source,
            index,
            turn: PageTurn::None,
        }
    }

    pub fn turned(source: usize, index: usize, turn: PageTurn) -> Self {
        Self {
            source,
            index,
            turn,
        }
    }
}

/// The fresh PDF bytes and what stayed with them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanOutput {
    pub bytes: Vec<u8>,
    pub kept_shared_font: bool,
    /// What each source PDF had that the fresh file will not have, in source order.
    pub source_losses: Vec<Vec<PdfLoss>>,
}

/// Whether a page job should keep going after a progress message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JobControl {
    Continue,
    Stop,
}

/// Joins chosen pages from several sources into one fresh PDF.
pub fn clean_pdf_join(
    sources: &[PdfSource<'_>],
    pages: &[JoinPage],
) -> Result<CleanOutput, CleanRefusal> {
    clean_pdf_join_with_progress(sources, pages, &mut |_, _| JobControl::Continue)
}

/// Joins chosen pages and reports `(done, total)` after each copied page.
pub fn clean_pdf_join_with_progress(
    sources: &[PdfSource<'_>],
    pages: &[JoinPage],
    progress: &mut dyn FnMut(usize, usize) -> JobControl,
) -> Result<CleanOutput, CleanRefusal> {
    clean_pdf_join_with_progress_cancellable(sources, pages, progress, None, &mut |_| {})
}

fn clean_pdf_join_with_progress_cancellable(
    sources: &[PdfSource<'_>],
    pages: &[JoinPage],
    progress: &mut dyn FnMut(usize, usize) -> JobControl,
    cancel: Option<&AtomicBool>,
    checkpoint: &mut dyn FnMut(CleanCheckpoint),
) -> Result<CleanOutput, CleanRefusal> {
    check_cancel(cancel)?;
    if pages.is_empty() {
        return Err(refusal(C::EmptySelection, "no pages were listed to keep"));
    }
    let total = pages.len();
    if progress(0, total) == JobControl::Stop {
        return fail(C::Cancelled, "the page job was stopped before it began");
    }
    let mut docs = Vec::with_capacity(sources.len());
    for source in sources {
        check_cancel(cancel)?;
        docs.push(open_source(source)?);
    }
    let mut page_maps = Vec::with_capacity(docs.len());
    for doc in &docs {
        check_cancel(cancel)?;
        page_maps.push(doc.get_pages());
    }
    let mut ids = Vec::with_capacity(pages.len());
    for page in pages {
        check_cancel(cancel)?;
        let Some(source_pages) = page_maps.get(page.source) else {
            return fail(
                C::PageOutOfRange,
                format!("source index {} is outside the join", page.source),
            );
        };
        let number = page
            .index
            .checked_add(1)
            .and_then(|value| u32::try_from(value).ok());
        let Some(number) = number else {
            return fail(C::PageOutOfRange, "page index is too large");
        };
        let Some(&id) = source_pages.get(&number) else {
            return fail(
                C::PageOutOfRange,
                format!("page index {} is outside the source", page.index),
            );
        };
        ids.push(id);
    }
    let mut source_losses = Vec::with_capacity(docs.len());
    for doc in &docs {
        check_cancel(cancel)?;
        source_losses.push(losses::detect_checked(doc, cancel)?);
    }
    let output = build_joined(&docs, pages, &ids, progress, cancel)?;
    checkpoint(CleanCheckpoint::Checking);
    let findings = check::check_finished(docs, &output, pages, cancel)?;
    check_cancel(cancel)?;
    Ok(CleanOutput {
        bytes: output,
        kept_shared_font: findings.kept_shared_font,
        source_losses,
    })
}

/// Points inside cleaning and writing where a save can be cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CleanCheckpoint {
    Checking,
    Writing,
}

/// Cleans and checks a page job, then writes it to a new file without overwriting.
pub fn clean_pdf_join_to_file(
    sources: &[PdfSource<'_>],
    pages: &[JoinPage],
    destination: &Path,
    progress: &mut dyn FnMut(usize, usize) -> JobControl,
) -> Result<CleanOutput, CleanRefusal> {
    clean_pdf_join_to_file_cancellable(sources, pages, destination, progress, None, &mut |_| {})
}

pub(crate) fn clean_pdf_join_to_file_cancellable(
    sources: &[PdfSource<'_>],
    pages: &[JoinPage],
    destination: &Path,
    progress: &mut dyn FnMut(usize, usize) -> JobControl,
    cancel: Option<&AtomicBool>,
    checkpoint: &mut dyn FnMut(CleanCheckpoint),
) -> Result<CleanOutput, CleanRefusal> {
    let output =
        clean_pdf_join_with_progress_cancellable(sources, pages, progress, cancel, checkpoint)?;
    check_cancel(cancel)?;
    checkpoint(CleanCheckpoint::Writing);
    check_cancel(cancel)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                refusal(C::Io, "the destination already exists")
            } else {
                refusal(C::Io, format!("could not create the destination: {error}"))
            }
        })?;
    let mut written: Res<()> = Ok(());
    for chunk in output.bytes.chunks(64 * 1024) {
        if cancel_requested(cancel) {
            written = fail(C::Cancelled, "the save was cancelled");
            break;
        }
        if let Err(error) = std::io::Write::write_all(&mut file, chunk) {
            written = fail(C::Io, format!("could not write the destination: {error}"));
            break;
        }
    }
    if written.is_ok() && cancel_requested(cancel) {
        written = fail(C::Cancelled, "the save was cancelled");
    }
    if written.is_ok() {
        if let Err(error) = file.sync_all() {
            written = fail(C::Io, format!("could not write the destination: {error}"));
        }
    }
    if let Err(error) = written {
        drop(file);
        let _ = std::fs::remove_file(destination);
        return Err(error);
    }
    Ok(output)
}

/// Reports what a fresh copy of `source` would lose.
pub fn pdf_losses(source: &PdfSource<'_>) -> Result<Vec<PdfLoss>, CleanRefusal> {
    let doc = open_source(source)?;
    Ok(losses::detect(&doc))
}

/// Removes every page not listed in `pages_to_keep` (zero-based, in the order
/// given) from `source` and compares the result against the source.
pub fn clean_pdf_detailed(
    source: &[u8],
    pages_to_keep: &[usize],
) -> Result<CleanOutput, CleanRefusal> {
    let pages: Vec<JoinPage> = pages_to_keep
        .iter()
        .map(|&index| JoinPage::new(0, index))
        .collect();
    clean_pdf_join(&[PdfSource::new(source)], &pages)
}

/// Removes every page not listed in `pages_to_keep` and returns only the bytes.
pub fn clean_pdf(source: &[u8], pages_to_keep: &[usize]) -> CleanResult {
    clean_pdf_detailed(source, pages_to_keep).map(|output| output.bytes)
}

/// Reads a source PDF from `path` and calls [`clean_pdf`].
pub fn clean_pdf_file(path: &Path, pages_to_keep: &[usize]) -> CleanResult {
    let bytes =
        std::fs::read(path).map_err(|e| refusal(C::Io, format!("could not read source: {e}")))?;
    clean_pdf(&bytes, pages_to_keep)
}

fn req<'a>(d: &'a Dictionary, key: &[u8], c: C, msg: &'static str) -> Res<&'a Object> {
    d.get(key).map_err(|_| refusal(c, msg))
}

fn nm<'a>(d: &'a Dictionary, key: &[u8]) -> Option<&'a [u8]> {
    d.get(key).ok().and_then(|v| v.as_name().ok())
}

// Keep only plain printable web URLs; anything doubtful is dropped like other links.
pub(super) fn is_web_uri(bytes: &[u8]) -> bool {
    if bytes.is_empty() || !bytes.iter().all(|byte| (0x21..=0x7e).contains(byte)) {
        return false;
    }
    let rest = if bytes.len() > 7 && bytes[..7].eq_ignore_ascii_case(b"http://") {
        &bytes[7..]
    } else if bytes.len() > 8 && bytes[..8].eq_ignore_ascii_case(b"https://") {
        &bytes[8..]
    } else {
        return false;
    };
    !rest.is_empty()
}

fn is_plain_number(object: &Object) -> bool {
    matches!(object, Object::Integer(_) | Object::Real(_))
}

pub(super) fn valid_number_array(object: &Object, len: Option<usize>) -> bool {
    let Object::Array(items) = object else {
        return false;
    };
    if len.is_some_and(|wanted| items.len() != wanted) {
        return false;
    }
    items.iter().all(is_plain_number)
}

pub(super) fn valid_user_unit(object: &Object) -> bool {
    match object {
        Object::Integer(value) => *value > 0,
        Object::Real(value) => value.is_finite() && *value > 0.0,
        _ => false,
    }
}

pub(super) fn non_zero_number(object: &Object) -> bool {
    match object {
        Object::Integer(value) => *value != 0,
        Object::Real(value) => value.is_finite() && *value != 0.0,
        _ => false,
    }
}

pub(super) fn plain_int(object: &Object) -> Option<i64> {
    match object {
        Object::Integer(value) => Some(*value),
        _ => None,
    }
}

pub(super) fn plain_number(object: &Object) -> bool {
    matches!(object, Object::Integer(_) | Object::Real(_))
}

pub(super) fn valid_even_number_array(object: &Object) -> bool {
    let Object::Array(items) = object else {
        return false;
    };
    !items.is_empty() && items.len() % 2 == 0 && items.iter().all(is_plain_number)
}

pub(super) fn decode_parm_key_allowed(key: &[u8]) -> bool {
    matches!(
        key,
        b"Predictor"
            | b"Colors"
            | b"BitsPerComponent"
            | b"Columns"
            | b"EarlyChange"
            | b"K"
            | b"EndOfLine"
            | b"EncodedByteAlign"
            | b"Rows"
            | b"EndOfBlock"
            | b"BlackIs1"
            | b"DamagedRowsBeforeError"
            | b"DamageRowsBeforeError"
            | b"ColorTransform"
    )
}

pub(super) fn valid_decode_parm(key: &[u8], value: &Object) -> bool {
    match key {
        b"Predictor" => plain_int(value).is_some_and(|number| (1..=15).contains(&number)),
        b"Colors" | b"Columns" | b"Rows" => plain_int(value).is_some_and(|number| number > 0),
        b"BitsPerComponent" => {
            plain_int(value).is_some_and(|number| matches!(number, 1 | 2 | 4 | 8 | 16))
        }
        b"EarlyChange" => plain_int(value).is_some_and(|number| matches!(number, 0 | 1)),
        b"K" | b"ColorTransform" | b"DamagedRowsBeforeError" | b"DamageRowsBeforeError" => {
            plain_int(value).is_some()
        }
        b"EndOfLine" | b"EncodedByteAlign" | b"EndOfBlock" | b"BlackIs1" => {
            matches!(value, Object::Boolean(_))
        }
        _ => false,
    }
}

pub(super) fn positive_number(object: &Object) -> bool {
    match object {
        Object::Integer(value) => *value > 0,
        Object::Real(value) => value.is_finite() && *value > 0.0,
        _ => false,
    }
}

pub(super) fn simple_encoding_name(name: &[u8]) -> bool {
    matches!(
        name,
        b"WinAnsiEncoding" | b"MacRomanEncoding" | b"MacExpertEncoding" | b"StandardEncoding"
    )
}

pub(super) fn valid_font_program_subtype(name: &[u8]) -> bool {
    matches!(name, b"Type1C" | b"CIDFontType0C" | b"OpenType")
}

pub(super) fn standard_stream_filter(name: &[u8]) -> bool {
    matches!(
        name,
        b"FlateDecode"
            | b"LZWDecode"
            | b"ASCII85Decode"
            | b"ASCIIHexDecode"
            | b"RunLengthDecode"
            | b"CCITTFaxDecode"
            | b"JBIG2Decode"
            | b"DCTDecode"
            | b"JPXDecode"
    )
}

pub(super) fn predefined_cmap_name(name: &[u8]) -> bool {
    matches!(
        name,
        b"Identity-H"
            | b"Identity-V"
            | b"GB-EUC-H"
            | b"GB-EUC-V"
            | b"GBpc-EUC-H"
            | b"GBpc-EUC-V"
            | b"GBK-EUC-H"
            | b"GBK-EUC-V"
            | b"GBKp-EUC-H"
            | b"GBKp-EUC-V"
            | b"GBK2K-H"
            | b"GBK2K-V"
            | b"UniGB-UCS2-H"
            | b"UniGB-UCS2-V"
            | b"UniGB-UTF16-H"
            | b"UniGB-UTF16-V"
            | b"B5pc-H"
            | b"B5pc-V"
            | b"HKscs-B5-H"
            | b"HKscs-B5-V"
            | b"ETen-B5-H"
            | b"ETen-B5-V"
            | b"ETenms-B5-H"
            | b"ETenms-B5-V"
            | b"CNS-EUC-H"
            | b"CNS-EUC-V"
            | b"UniCNS-UCS2-H"
            | b"UniCNS-UCS2-V"
            | b"UniCNS-UTF16-H"
            | b"UniCNS-UTF16-V"
            | b"83pv-RKSJ-H"
            | b"90ms-RKSJ-H"
            | b"90ms-RKSJ-V"
            | b"90msp-RKSJ-H"
            | b"90msp-RKSJ-V"
            | b"90pv-RKSJ-H"
            | b"Add-RKSJ-H"
            | b"Add-RKSJ-V"
            | b"EUC-H"
            | b"EUC-V"
            | b"Ext-RKSJ-H"
            | b"Ext-RKSJ-V"
            | b"H"
            | b"V"
            | b"UniJIS-UCS2-H"
            | b"UniJIS-UCS2-V"
            | b"UniJIS-UCS2-HW-H"
            | b"UniJIS-UCS2-HW-V"
            | b"UniJIS-UTF16-H"
            | b"UniJIS-UTF16-V"
            | b"KSC-EUC-H"
            | b"KSC-EUC-V"
            | b"KSCms-UHC-H"
            | b"KSCms-UHC-V"
            | b"KSCms-UHC-HW-H"
            | b"KSCms-UHC-HW-V"
            | b"KSCpc-EUC-H"
            | b"UniKS-UCS2-H"
            | b"UniKS-UCS2-V"
            | b"UniKS-UTF16-H"
            | b"UniKS-UTF16-V"
    )
}

pub(super) fn valid_font_differences(object: &Object) -> bool {
    let Object::Array(items) = object else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    let mut index = 0;
    while index < items.len() {
        let Object::Integer(code) = items[index] else {
            return false;
        };
        if !(0..=255).contains(&code) {
            return false;
        }
        index += 1;
        let start = index;
        while index < items.len() {
            match &items[index] {
                Object::Name(name) if !name.is_empty() => index += 1,
                _ => break,
            }
        }
        if index == start {
            return false;
        }
    }
    true
}

pub(super) fn valid_font_widths(first: &Object, last: &Object, widths: &Object) -> bool {
    let (Some(first), Some(last)) = (plain_int(first), plain_int(last)) else {
        return false;
    };
    if !(0..=255).contains(&first) || !(0..=255).contains(&last) || last < first {
        return false;
    }
    let Object::Array(items) = widths else {
        return false;
    };
    items.len() == (last - first + 1) as usize && items.iter().all(plain_number)
}

pub(super) fn valid_font_widths_dict(dict: &Dictionary, required: bool) -> bool {
    let present = [b"FirstChar".as_slice(), b"LastChar", b"Widths"]
        .into_iter()
        .filter(|key| dict.get(key).is_ok())
        .count();
    if !required && present == 0 {
        return true;
    }
    if present != 3 {
        return false;
    }
    let (Ok(first), Ok(last), Ok(widths)) = (
        dict.get(b"FirstChar"),
        dict.get(b"LastChar"),
        dict.get(b"Widths"),
    ) else {
        return false;
    };
    valid_font_widths(first, last, widths)
}

pub(super) fn valid_cid_w_array(object: &Object) -> bool {
    let Object::Array(items) = object else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    let mut index = 0;
    while index < items.len() {
        let Some(first) = plain_int(&items[index]).filter(|cid| *cid >= 0) else {
            return false;
        };
        index += 1;
        let Some(entry) = items.get(index) else {
            return false;
        };
        match entry {
            Object::Array(widths) => {
                if widths.is_empty() || !widths.iter().all(plain_number) {
                    return false;
                }
                index += 1;
            }
            other => {
                let Some(last) = plain_int(other).filter(|cid| *cid >= first) else {
                    return false;
                };
                let _ = last;
                index += 1;
                let Some(width) = items.get(index) else {
                    return false;
                };
                if !plain_number(width) {
                    return false;
                }
                index += 1;
            }
        }
    }
    true
}

pub(super) fn valid_cid_w2_array(object: &Object) -> bool {
    let Object::Array(items) = object else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    let mut index = 0;
    while index < items.len() {
        let Some(first) = plain_int(&items[index]).filter(|cid| *cid >= 0) else {
            return false;
        };
        index += 1;
        let Some(entry) = items.get(index) else {
            return false;
        };
        match entry {
            Object::Array(entries) => {
                if entries.is_empty() || entries.len() % 3 != 0 || !entries.iter().all(plain_number)
                {
                    return false;
                }
                index += 1;
            }
            other => {
                let Some(last) = plain_int(other).filter(|cid| *cid >= first) else {
                    return false;
                };
                let _ = last;
                index += 1;
                for _ in 0..3 {
                    let Some(number) = items.get(index) else {
                        return false;
                    };
                    if !plain_number(number) {
                        return false;
                    }
                    index += 1;
                }
            }
        }
    }
    true
}

pub(super) fn valid_cid_system_info(dict: &Dictionary) -> bool {
    matches!(dict.get(b"Registry"), Ok(Object::String(_, _)))
        && matches!(dict.get(b"Ordering"), Ok(Object::String(_, _)))
        && dict.get(b"Supplement").ok().and_then(plain_int).is_some()
}

pub(super) fn clean_group_dict(dict: &Dictionary) -> Res<Dictionary> {
    need!(
        UnsupportedStructure,
        nm(dict, b"S") == Some(b"Transparency".as_slice()),
        "Group S is not Transparency"
    );
    let mut fresh = Dictionary::new();
    if let Ok(kind) = dict.get(b"Type") {
        need!(
            UnsupportedStructure,
            kind.as_name().ok() == Some(b"Group".as_slice()),
            "Group Type is not Group"
        );
        fresh.set("Type", Object::Name(b"Group".to_vec()));
    }
    fresh.set("S", Object::Name(b"Transparency".to_vec()));
    if let Ok(value) = dict.get(b"CS") {
        let name = value
            .as_name()
            .map_err(|_| refusal(C::UnsupportedStructure, "Group CS is not a name"))?;
        need!(
            UnsupportedStructure,
            matches!(name, b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK"),
            "Group CS is not a device colour space"
        );
        fresh.set("CS", Object::Name(name.to_vec()));
    }
    for key in [b"I".as_slice(), b"K"] {
        if let Ok(value) = dict.get(key) {
            let flag = value
                .as_bool()
                .map_err(|_| refusal(C::UnsupportedStructure, "Group flag is not boolean"))?;
            fresh.set(key.to_vec(), Object::Boolean(flag));
        }
    }
    Ok(fresh)
}

mod build;
mod check;
mod content;
mod fonts;
mod losses;
pub use losses::PdfLoss;

#[derive(Default)]

struct BuiltResources {
    fonts: BTreeMap<Vec<u8>, Object>,
    xobjects: BTreeMap<Vec<u8>, Object>,
    patterns: BTreeMap<Vec<u8>, Object>,
    shadings: BTreeMap<Vec<u8>, Object>,
    extgstates: BTreeMap<Vec<u8>, Object>,
    colorspaces: BTreeMap<Vec<u8>, Object>,
    properties: BTreeMap<Vec<u8>, Object>,
}

impl BuiltResources {
    fn into_dictionary(self) -> Option<Dictionary> {
        let groups = [
            ("Font", self.fonts),
            ("XObject", self.xobjects),
            ("Pattern", self.patterns),
            ("Shading", self.shadings),
            ("ExtGState", self.extgstates),
            ("ColorSpace", self.colorspaces),
            ("Properties", self.properties),
        ];
        let mut out = Dictionary::new();
        for (key, group) in groups {
            if !group.is_empty() {
                out.set(key, Object::Dictionary(group.into_iter().collect()));
            }
        }
        (!out.is_empty()).then_some(out)
    }
}

struct Cleaner<'s, 'o, 'c> {
    src: &'s Document,
    out: &'o mut Document,
    cancel: Option<&'c AtomicBool>,
    font_cache: BTreeMap<ObjectId, ObjectId>,
    active_fonts: BTreeSet<ObjectId>,
    active_content: BTreeSet<ObjectId>,
    content_depth: usize,
}

impl<'s, 'o, 'c> Cleaner<'s, 'o, 'c> {
    fn new(src: &'s Document, out: &'o mut Document, cancel: Option<&'c AtomicBool>) -> Self {
        Self {
            src,
            out,
            cancel,
            font_cache: BTreeMap::new(),
            active_fonts: BTreeSet::new(),
            active_content: BTreeSet::new(),
            content_depth: 0,
        }
    }

    fn check_cancel(&self) -> Res<()> {
        check_cancel(self.cancel)
    }

    fn out_add(&mut self, object: impl Into<Object>) -> Res<ObjectId> {
        self.check_cancel()?;
        self.out
            .try_add_object(object)
            .map_err(|_| refusal(C::OutputUnreadable, "could not store an output object"))
    }

    fn resolve_obj(&self, object: &Object) -> Res<Object> {
        self.check_cancel()?;
        match object {
            Object::Reference(id) => self
                .src
                .get_object(*id)
                .cloned()
                .map_err(|_| refusal(C::MissingResource, "missing source object")),
            other => Ok(other.clone()),
        }
    }

    fn resolve_dict(&self, object: &Object) -> Res<Dictionary> {
        self.check_cancel()?;
        match self.resolve_obj(object)? {
            Object::Dictionary(dict) => Ok(dict),
            _ => fail(C::UnsupportedStructure, "expected a dictionary"),
        }
    }

    fn resource(&self, res: Option<&Dictionary>, cat: &[u8], name: &[u8]) -> Res<Object> {
        self.check_cancel()?;
        let Some(res) = res else {
            return fail(C::MissingResource, "resource dictionary is absent");
        };
        let cat = match res.get(cat) {
            Ok(Object::Dictionary(dict)) => dict.clone(),
            Ok(Object::Reference(id)) => self
                .src
                .get_dictionary(*id)
                .cloned()
                .map_err(|_| refusal(C::MissingResource, "missing resource category"))?,
            _ => return fail(C::MissingResource, "resource category is absent"),
        };
        cat.get(name)
            .cloned()
            .map_err(|_| refusal(C::MissingResource, "named resource is absent"))
    }

    fn enter_content(&mut self, id: Option<ObjectId>) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            self.content_depth < MAX_DEPTH,
            "content graph is too deep"
        );
        if let Some(id) = id {
            need!(
                TooDeepOrCyclic,
                self.active_content.insert(id),
                "content graph forms a loop"
            );
        }
        self.content_depth += 1;
        Ok(())
    }

    fn leave_content(&mut self, id: Option<ObjectId>) {
        self.content_depth -= 1;
        if let Some(id) = id {
            self.active_content.remove(&id);
        }
    }

    fn deref_id(&self, object: &Object) -> Res<(Option<ObjectId>, Object)> {
        self.check_cancel()?;
        match object {
            Object::Reference(id) => {
                let target = self
                    .src
                    .get_object(*id)
                    .cloned()
                    .map_err(|_| refusal(C::MissingResource, "missing source object"))?;
                Ok((Some(*id), target))
            }
            other => Ok((None, other.clone())),
        }
    }

    // Decode with a fixed ceiling so a small compressed stream cannot expand without bound.
    fn decode(&self, stream: &Stream) -> Res<Vec<u8>> {
        self.check_cancel()?;
        stream
            .decompressed_content_with_limit(MAX_DECOMP)
            .map_err(|_| refusal(C::ContentUnreadable, "stream could not be decoded"))
    }

    fn refuse_xfa(&self) -> Res<()> {
        self.check_cancel()?;
        let cat = self
            .src
            .catalog()
            .map_err(|_| refusal(C::UnsupportedStructure, "source catalog is missing"))?;
        need!(
            UnsupportedStructure,
            cat.get(b"XFA").is_err(),
            "XFA form data is present"
        );
        if let Ok(value) = cat.get(b"AcroForm") {
            let form = match value {
                Object::Dictionary(dict) => dict.clone(),
                Object::Reference(id) => self.src.get_dictionary(*id).cloned().map_err(|_| {
                    refusal(C::UnsupportedStructure, "AcroForm reference is missing")
                })?,
                _ => return fail(C::UnsupportedStructure, "AcroForm is not a dictionary"),
            };
            need!(
                UnsupportedStructure,
                form.get(b"XFA").is_err(),
                "XFA form data is present"
            );
        }
        Ok(())
    }

    fn inherited(&self, page_id: ObjectId, key: &[u8]) -> Res<Option<Object>> {
        self.check_cancel()?;
        let mut current = Some(page_id);
        for _ in 0..MAX_DEPTH {
            let Some(id) = current else { return Ok(None) };
            let dict = self
                .src
                .get_dictionary(id)
                .map_err(|_| refusal(C::MissingResource, "missing page tree object"))?;
            if let Ok(value) = dict.get(key) {
                let (_, resolved) = self.deref_id(value)?;
                return Ok(Some(resolved));
            }
            current = match dict.get(b"Parent") {
                Ok(Object::Reference(parent)) => Some(*parent),
                _ => None,
            };
        }
        fail(C::TooDeepOrCyclic, "page tree is too deep or cyclic")
    }

    fn read_contents(&self, page: &Dictionary) -> Res<Vec<Vec<u8>>> {
        self.check_cancel()?;
        let mut parts = Vec::new();
        let Ok(contents) = page.get(b"Contents") else {
            return Ok(parts);
        };
        let (_, resolved) = self.deref_id(contents)?;
        match resolved {
            Object::Stream(stream) => parts.push(self.decode(&stream)?),
            Object::Array(items) => {
                for item in &items {
                    self.check_cancel()?;
                    match self.deref_id(item)?.1 {
                        Object::Stream(stream) => parts.push(self.decode(&stream)?),
                        _ => {
                            return fail(
                                C::UnsupportedStructure,
                                "Contents array holds a non-stream",
                            )
                        }
                    }
                }
            }
            Object::Null => {}
            _ => return fail(C::UnsupportedStructure, "Contents is not a stream or array"),
        }
        Ok(parts)
    }

    // Use the content parser rather than text search so names and strings are read correctly.
    fn parse_content(&self, bytes: &[u8]) -> Res<Vec<Operation>> {
        self.check_cancel()?;
        if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            return Ok(Vec::new());
        }
        Content::decode_strict(bytes)
            .map(|c| c.operations)
            .map_err(|_| refusal(C::ContentParse, "content stream could not be parsed"))
    }

    // Separate content streams with a newline so tokens cannot fuse across a stream edge.
    fn join_content(&self, parts: &[Vec<u8>]) -> Res<Vec<u8>> {
        self.check_cancel()?;
        let mut joined = Vec::new();
        for part in parts {
            self.check_cancel()?;
            joined.extend_from_slice(part);
            joined.push(b'\n');
        }
        Ok(joined)
    }
}

struct CancelWriter<'a, 'b> {
    inner: &'a mut Vec<u8>,
    cancel: Option<&'b AtomicBool>,
}

impl std::io::Write for CancelWriter<'_, '_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        for chunk in buf.chunks(64 * 1024) {
            if cancel_requested(self.cancel) {
                return Err(std::io::Error::other("cancelled"));
            }
            self.inner.extend_from_slice(chunk);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if cancel_requested(self.cancel) {
            return Err(std::io::Error::other("cancelled"));
        }
        self.inner.flush()
    }
}

fn build_joined(
    docs: &[Document],
    pages: &[JoinPage],
    ids: &[ObjectId],
    progress: &mut dyn FnMut(usize, usize) -> JobControl,
    cancel: Option<&AtomicBool>,
) -> Res<Vec<u8>> {
    check_cancel(cancel)?;
    let mut out = Document::with_version("1.7");
    let pages_id = out
        .try_new_object_id()
        .map_err(|_| refusal(C::OutputUnreadable, "could not make an output object id"))?;
    for doc in docs {
        check_cancel(cancel)?;
        let cleaner = Cleaner::new(doc, &mut out, cancel);
        cleaner.refuse_xfa()?;
    }
    let total = pages.len();
    let mut page_dicts: Vec<Option<Dictionary>> = Vec::with_capacity(total);
    page_dicts.resize_with(total, || None);
    let mut caches: Vec<BTreeMap<ObjectId, ObjectId>> = vec![BTreeMap::new(); docs.len()];
    for (position, page) in pages.iter().enumerate() {
        check_cancel(cancel)?;
        let doc = docs
            .get(page.source)
            .ok_or_else(|| refusal(C::PageOutOfRange, "source index is outside the join"))?;
        let mut cleaner = Cleaner::new(doc, &mut out, cancel);
        cleaner.font_cache = std::mem::take(&mut caches[page.source]);
        let result = cleaner.import_page(ids[position], pages_id, page.turn);
        let cache_after = std::mem::take(&mut cleaner.font_cache);
        drop(cleaner);
        caches[page.source] = cache_after;
        page_dicts[position] = Some(result?);
        if progress(position + 1, total) == JobControl::Stop {
            return fail(C::Cancelled, "the page job was stopped between pages");
        }
    }
    let mut kids = Vec::with_capacity(pages.len());
    for page_dict in page_dicts {
        check_cancel(cancel)?;
        let page =
            page_dict.ok_or_else(|| refusal(C::Verification, "a chosen page was not built"))?;
        let id = out
            .try_add_object(Object::Dictionary(page))
            .map_err(|_| refusal(C::OutputUnreadable, "could not store an output object"))?;
        kids.push(Object::Reference(id));
    }
    let pages_dict = dictionary! {
        "Type" => "Pages",
        "Kids" => Object::Array(kids),
        "Count" => Object::Integer(pages.len() as i64),
    };
    out.objects.insert(pages_id, Object::Dictionary(pages_dict));
    let catalog = out
        .try_add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => Object::Reference(pages_id),
        })
        .map_err(|_| refusal(C::OutputUnreadable, "could not store an output object"))?;
    out.trailer.set("Root", Object::Reference(catalog));
    out.reference_table.cross_reference_type = XrefType::CrossReferenceTable;
    let stream_bytes: usize = out
        .objects
        .values()
        .filter_map(|object| match object {
            Object::Stream(stream) => Some(stream.content.len()),
            _ => None,
        })
        .fold(0usize, usize::saturating_add);
    let reserve = stream_bytes
        .saturating_add(out.objects.len().saturating_mul(64))
        .saturating_add(1024);
    let mut bytes = Vec::new();
    let _ = bytes.try_reserve_exact(reserve);
    let saved = {
        let mut writer = CancelWriter {
            inner: &mut bytes,
            cancel,
        };
        out.save_to(&mut writer)
    };
    if saved.is_err() {
        if cancel_requested(cancel) {
            return fail(C::Cancelled, "the save was cancelled");
        }
        return fail(C::OutputUnreadable, "could not write the finished PDF");
    }
    check_cancel(cancel)?;
    Ok(bytes)
}
