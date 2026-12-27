//! Removing pages from a PDF and refusing when complete removal cannot be proved.
//! Part A parses kept content and writes a fresh file; Part B reloads and checks it on its own.

use lopdf::content::{Content, Operation};
use lopdf::xref::XrefType;
use lopdf::{dictionary, Dictionary, Document, LoadOptions, Object, ObjectId, Stream};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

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
OutputUnreadable => "outputUnreadable", Verification => "verification",}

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

macro_rules! need {
    ($c:ident, $cond:expr, $msg:expr) => {
        if !$cond {
            return fail(C::$c, $msg);
        }
    };
}

// Load strictly first and refuse when a lenient reader would have to repair the file.
fn open_source(source: &[u8]) -> Res<Document> {
    let opts = |strict| LoadOptions {
        strict,
        ..LoadOptions::default()
    };
    match Document::load_mem_with_options(source, opts(true)) {
        Ok(doc) => {
            if doc.is_encrypted() || doc.was_encrypted() || doc.trailer.get(b"Encrypt").is_ok() {
                return fail(C::EncryptedSource, "the source PDF is encrypted");
            }
            if doc.xref_recovery.is_some() {
                return fail(
                    C::DamagedSource,
                    "the source cross-reference data needed repair",
                );
            }
            Ok(doc)
        }
        Err(strict_error) => match Document::load_mem_with_options(source, opts(false)) {
            Ok(doc)
                if doc.is_encrypted()
                    || doc.was_encrypted()
                    || doc.trailer.get(b"Encrypt").is_ok() =>
            {
                fail(C::EncryptedSource, "the source PDF is encrypted")
            }
            Ok(_) => fail(
                C::DamagedSource,
                "strict loading failed and a lenient reader changed the file",
            ),
            Err(
                lopdf::Error::InvalidPassword
                | lopdf::Error::UnsupportedSecurityHandler(_)
                | lopdf::Error::Decryption(_),
            ) => fail(C::EncryptedSource, "the source PDF is encrypted"),
            Err(_) => fail(
                C::UnreadableSource,
                format!("the source PDF could not be read: {strict_error}"),
            ),
        },
    }
}

/// The fresh PDF bytes and what stayed with them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanOutput {
    pub bytes: Vec<u8>,
    pub kept_shared_font: bool,
}

/// Removes every page not listed in `pages_to_keep` (zero-based, in the order
/// given) from `source` and compares the result against the source.
pub fn clean_pdf_detailed(
    source: &[u8],
    pages_to_keep: &[usize],
) -> Result<CleanOutput, CleanRefusal> {
    if pages_to_keep.is_empty() {
        return Err(refusal(C::EmptySelection, "no pages were listed to keep"));
    }
    let doc = open_source(source)?;
    let pages = doc.get_pages();
    let mut ids = Vec::with_capacity(pages_to_keep.len());
    for &index in pages_to_keep {
        let number = index.checked_add(1).and_then(|v| u32::try_from(v).ok());
        let Some(number) = number else {
            return fail(C::PageOutOfRange, "page index is too large");
        };
        let Some(&id) = pages.get(&number) else {
            return fail(
                C::PageOutOfRange,
                format!("page index {index} is outside the source"),
            );
        };
        ids.push(id);
    }
    let mut cleaner = Cleaner::new(&doc);
    let output = cleaner.build(&ids)?;
    drop(cleaner);
    let findings = check::check_finished(source, &output, pages_to_keep)?;
    Ok(CleanOutput {
        bytes: output,
        kept_shared_font: findings.kept_shared_font,
    })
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

fn int(d: &Dictionary, key: &[u8]) -> Option<i64> {
    d.get(key).ok().and_then(|v| v.as_i64().ok())
}

mod build;
mod check;
mod content;
mod fonts;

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

struct Cleaner<'a> {
    src: &'a Document,
    out: Document,
    plain_cache: BTreeMap<ObjectId, ObjectId>,
    plain_active: BTreeSet<ObjectId>,
    plain_depth: usize,
    font_cache: BTreeMap<ObjectId, ObjectId>,
    active_fonts: BTreeSet<ObjectId>,
    active_content: BTreeSet<ObjectId>,
    content_depth: usize,
}

impl<'a> Cleaner<'a> {
    fn new(src: &'a Document) -> Self {
        Self {
            src,
            out: Document::with_version("1.7"),
            plain_cache: BTreeMap::new(),
            plain_active: BTreeSet::new(),
            plain_depth: 0,
            font_cache: BTreeMap::new(),
            active_fonts: BTreeSet::new(),
            active_content: BTreeSet::new(),
            content_depth: 0,
        }
    }

    fn out_id(&mut self) -> Res<ObjectId> {
        self.out
            .try_new_object_id()
            .map_err(|_| refusal(C::OutputUnreadable, "could not make an output object id"))
    }

    fn out_add(&mut self, object: impl Into<Object>) -> Res<ObjectId> {
        self.out
            .try_add_object(object)
            .map_err(|_| refusal(C::OutputUnreadable, "could not store an output object"))
    }

    fn resolve_obj(&self, object: &Object) -> Res<Object> {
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
        match self.resolve_obj(object)? {
            Object::Dictionary(dict) => Ok(dict),
            _ => fail(C::UnsupportedStructure, "expected a dictionary"),
        }
    }

    fn resource(&self, res: Option<&Dictionary>, cat: &[u8], name: &[u8]) -> Res<Object> {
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

    fn plain_ref(&mut self, id: ObjectId) -> Res<ObjectId> {
        if let Some(&new_id) = self.plain_cache.get(&id) {
            return Ok(new_id);
        }
        need!(
            TooDeepOrCyclic,
            self.plain_active.insert(id),
            "object references form a loop"
        );
        if self.plain_depth >= MAX_DEPTH {
            self.plain_active.remove(&id);
            return fail(C::TooDeepOrCyclic, "object references are too deep");
        }
        self.plain_depth += 1;
        let result = (|| {
            let source = self
                .src
                .get_object(id)
                .cloned()
                .map_err(|_| refusal(C::MissingResource, "missing source object"))?;
            let new_id = self.out_id()?;
            let imported = self.plain(&source)?;
            self.out.objects.insert(new_id, imported);
            self.plain_cache.insert(id, new_id);
            Ok(new_id)
        })();
        self.plain_depth -= 1;
        self.plain_active.remove(&id);
        result
    }

    fn plain(&mut self, object: &Object) -> Res<Object> {
        match object {
            Object::Reference(id) => Ok(Object::Reference(self.plain_ref(*id)?)),
            Object::Array(items) => Ok(Object::Array(
                items
                    .iter()
                    .map(|item| self.plain(item))
                    .collect::<Res<Vec<_>>>()?,
            )),
            Object::Dictionary(dict) => Ok(Object::Dictionary(self.plain_dict(dict)?)),
            Object::Stream(stream) => {
                let dict = self.plain_dict(&stream.dict)?;
                Ok(Object::Stream(Stream::new(dict, stream.content.clone())))
            }
            other => Ok(other.clone()),
        }
    }

    fn plain_dict(&mut self, dict: &Dictionary) -> Res<Dictionary> {
        dict.iter()
            .map(|(key, value)| Ok((key.clone(), self.plain(value)?)))
            .collect()
    }

    fn plain_to_id(&mut self, object: &Object) -> Res<ObjectId> {
        match object {
            Object::Reference(id) => self.plain_ref(*id),
            other => {
                let imported = self.plain(other)?;
                self.out_add(imported)
            }
        }
    }

    fn copy_keys(&mut self, dst: &mut Dictionary, src: &Dictionary, keys: &[&str]) -> Res<()> {
        for key in keys {
            if let Ok(value) = src.get(key.as_bytes()) {
                let value = self.plain(value)?;
                dst.set(*key, value);
            }
        }
        Ok(())
    }

    fn deref_id(&self, object: &Object) -> Res<(Option<ObjectId>, Object)> {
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
        stream
            .decompressed_content_with_limit(MAX_DECOMP)
            .map_err(|_| refusal(C::ContentUnreadable, "stream could not be decoded"))
    }

    fn refuse_xfa(&self) -> Res<()> {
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

    fn build(&mut self, page_ids: &[ObjectId]) -> Res<Vec<u8>> {
        self.refuse_xfa()?;
        let pages_id = self.out_id()?;
        let mut kids = Vec::with_capacity(page_ids.len());
        for &page_id in page_ids {
            let page = self.import_page(page_id, pages_id)?;
            kids.push(Object::Reference(self.out_add(Object::Dictionary(page))?));
        }
        let pages = dictionary! {
        "Type" => "Pages", "Kids" => Object::Array(kids), "Count" => Object::Integer(page_ids.len() as i64),};
        self.out.objects.insert(pages_id, Object::Dictionary(pages));
        let catalog = self.out_add(dictionary! {
        "Type" => "Catalog", "Pages" => Object::Reference(pages_id),})?;
        self.out.trailer.set("Root", Object::Reference(catalog));
        self.out.reference_table.cross_reference_type = XrefType::CrossReferenceTable;
        let mut bytes = Vec::new();
        self.out
            .save_to(&mut bytes)
            .map_err(|_| refusal(C::OutputUnreadable, "could not write the finished PDF"))?;
        Ok(bytes)
    }

    fn inherited(&self, page_id: ObjectId, key: &[u8]) -> Res<Option<Object>> {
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
        let mut parts = Vec::new();
        let Ok(contents) = page.get(b"Contents") else {
            return Ok(parts);
        };
        let (_, resolved) = self.deref_id(contents)?;
        match resolved {
            Object::Stream(stream) => parts.push(self.decode(&stream)?),
            Object::Array(items) => {
                for item in &items {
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
    fn parse_content(bytes: &[u8]) -> Res<Vec<Operation>> {
        if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            return Ok(Vec::new());
        }
        Content::decode_strict(bytes)
            .map(|c| c.operations)
            .map_err(|_| refusal(C::ContentParse, "content stream could not be parsed"))
    }

    // Separate content streams with a newline so tokens cannot fuse across a stream edge.
    fn join_content(parts: &[Vec<u8>]) -> Vec<u8> {
        let mut joined = Vec::new();
        for part in parts {
            joined.extend_from_slice(part);
            joined.push(b'\n');
        }
        joined
    }
}
