//! Removing pages from a PDF and refusing when complete removal cannot be proved.
//! Part A parses kept content and writes a fresh file; Part B reloads and checks it on its own.
#[rustfmt::skip]
mod inner {
use lopdf::content::{Content, Operation};
use lopdf::xref::XrefType;
use lopdf::{dictionary, Dictionary, Document, LoadOptions, Object, ObjectId, Stream};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::fmt;
const MAX_DEPTH: usize = 64;
const MAX_DECOMP: usize = 64 * 1024 * 1024;
type Res<T> = Result<T, CleanRefusal>;
type C = CleanRefusalCode;

macro_rules! code_table { ($($v:ident => $s:literal),* $(,)?) => {
    /// Why a page removal was refused. The written code is stable and plain.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum CleanRefusalCode { $($v),* }
    impl CleanRefusalCode {
      pub fn as_str(self) -> &'static str { match self { $(CleanRefusalCode::$v => $s),* } }}};} code_table! {
  Io => "io", EmptySelection => "emptySelection", PageOutOfRange => "pageOutOfRange",
  UnreadableSource => "unreadableSource", EncryptedSource => "encryptedSource",
  DamagedSource => "damagedSource", ContentUnreadable => "contentUnreadable",
  ContentParse => "contentParse", MissingResource => "missingResource",
  UnsupportedOperator => "unsupportedOperator", UnsupportedStructure => "unsupportedStructure",
  SharedEmbeddedFont => "sharedEmbeddedFont", TooDeepOrCyclic => "tooDeepOrCyclic",
  UnexpectedObject => "unexpectedObject", UnexpectedStructure => "unexpectedStructure",
  UnexpectedEntry => "unexpectedEntry", UnusedResource => "unusedResource",
  RemovedStreamContent => "removedStreamContent", RemovedTextString => "removedTextString",
  OutputUnreadable => "outputUnreadable", Verification => "verification",}

/// A plain refusal with a reason code and a short detail for logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanRefusal { pub code: C, pub detail: String,}

impl CleanRefusal {
  pub fn new(code: C, detail: impl Into<String>) -> Self { Self { code, detail: detail.into() }}
  pub fn code(&self) -> &'static str { self.code.as_str()}
  pub fn detail(&self) -> &str { &self.detail}}

impl fmt::Display for CleanRefusal {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "{}: {}", self.code.as_str(), self.detail)}}

impl std::error::Error for CleanRefusal {}
pub type CleanResult = Result<Vec<u8>, CleanRefusal>;

fn refusal(code: C, detail: impl Into<String>) -> CleanRefusal { CleanRefusal::new(code, detail)}

fn fail<T>(code: C, detail: impl Into<String>) -> Res<T> { Err(refusal(code, detail))}

macro_rules! need { ($c:ident, $cond:expr, $msg:expr) => { if !$cond { return fail(C::$c, $msg);}};}

fn open_source(source: &[u8]) -> Res<Document> { let opts = |strict| LoadOptions { strict, ..LoadOptions::default() };
  match Document::load_mem_with_options(source, opts(true)) { Ok(doc) => {
      if doc.is_encrypted() || doc.was_encrypted() || doc.trailer.get(b"Encrypt").is_ok() {
        return fail(C::EncryptedSource, "the source PDF is encrypted");}
        if doc.xref_recovery.is_some() {
        return fail(C::DamagedSource, "the source cross-reference data needed repair");} Ok(doc)}
    Err(strict_error) => match Document::load_mem_with_options(source, opts(false)) { Ok(doc) if doc.is_encrypted()
      || doc.was_encrypted() || doc.trailer.get(b"Encrypt").is_ok() => {
        fail(C::EncryptedSource, "the source PDF is encrypted")}
      Ok(_) => fail(C::DamagedSource, "strict loading failed and a lenient reader changed the file"), Err(
        lopdf::Error::InvalidPassword | lopdf::Error::UnsupportedSecurityHandler(_) | lopdf::Error::Decryption(_),
      ) => fail(C::EncryptedSource, "the source PDF is encrypted"),
      Err(_) => fail(C::UnreadableSource, format!("the source PDF could not be read: {strict_error}")),},}}

/// Removes every page not listed in `pages_to_keep` (zero-based, in the order
/// given) from `source` and compares the result against the source.
pub fn clean_pdf(source: &[u8], pages_to_keep: &[usize]) -> CleanResult { if pages_to_keep.is_empty() {
    return Err(refusal(C::EmptySelection, "no pages were listed to keep"));} let doc = open_source(source)?;
  let pages = doc.get_pages(); let mut ids = Vec::with_capacity(pages_to_keep.len()); for &index in pages_to_keep {
    let number = index.checked_add(1).and_then(|v| u32::try_from(v).ok()); let Some(number) = number else {
      return fail(C::PageOutOfRange, "page index is too large");}; let Some(&id) = pages.get(&number) else {
      return fail(C::PageOutOfRange, format!("page index {index} is outside the source"));}; ids.push(id);}
  let mut cleaner = Cleaner::new(&doc); let output = cleaner.build(&ids)?; drop(cleaner);
  check_finished(source, &output, pages_to_keep)?; Ok(output)}

/// Reads a source PDF from `path` and calls [`clean_pdf`].
pub fn clean_pdf_file(path: &Path, pages_to_keep: &[usize]) -> CleanResult {
  let bytes = std::fs::read(path).map_err(|e| refusal(C::Io, format!("could not read source: {e}")))?;
  clean_pdf(&bytes, pages_to_keep)}

fn req<'a>(d: &'a Dictionary, key: &[u8], c: C, msg: &'static str) -> Res<&'a Object> {
  d.get(key).map_err(|_| refusal(c, msg))}

fn nm<'a>(d: &'a Dictionary, key: &[u8]) -> Option<&'a [u8]> { d.get(key).ok().and_then(|v| v.as_name().ok())}

fn int(d: &Dictionary, key: &[u8]) -> Option<i64> { d.get(key).ok().and_then(|v| v.as_i64().ok())}

#[derive(Default)]
struct BuiltResources { fonts: BTreeMap<Vec<u8>, Object>, xobjects: BTreeMap<Vec<u8>, Object>,
  patterns: BTreeMap<Vec<u8>, Object>, shadings: BTreeMap<Vec<u8>, Object>, extgstates: BTreeMap<Vec<u8>, Object>,
  colorspaces: BTreeMap<Vec<u8>, Object>, properties: BTreeMap<Vec<u8>, Object>,}

impl BuiltResources {
  fn into_dictionary(self) -> Option<Dictionary> { let groups = [("Font", self.fonts), ("XObject", self.xobjects),
      ("Pattern", self.patterns), ("Shading", self.shadings), ("ExtGState", self.extgstates),
      ("ColorSpace", self.colorspaces), ("Properties", self.properties),]; let mut out = Dictionary::new();
    for (key, group) in groups { if !group.is_empty() { out.set(key, Object::Dictionary(group.into_iter().collect()));}}
    (!out.is_empty()).then_some(out)}}

struct Cleaner<'a> { src: &'a Document, out: Document, plain_cache: BTreeMap<ObjectId, ObjectId>,
  plain_active: BTreeSet<ObjectId>, plain_depth: usize, font_cache: BTreeMap<ObjectId, ObjectId>,
  active_fonts: BTreeSet<ObjectId>, active_content: BTreeSet<ObjectId>, content_depth: usize,}

impl<'a> Cleaner<'a> {
  fn new(src: &'a Document) -> Self { Self { src, out: Document::with_version("1.7"), plain_cache: BTreeMap::new(),
      plain_active: BTreeSet::new(), plain_depth: 0, font_cache: BTreeMap::new(), active_fonts: BTreeSet::new(),
      active_content: BTreeSet::new(), content_depth: 0,}}
  fn out_id(&mut self) -> Res<ObjectId> { self.out.try_new_object_id()
    .map_err(|_| refusal(C::OutputUnreadable, "could not make an output object id"))}
  fn out_add(&mut self, object: impl Into<Object>) -> Res<ObjectId> { self.out.try_add_object(object)
    .map_err(|_| refusal(C::OutputUnreadable, "could not store an output object"))}
  fn resolve_obj(&self, object: &Object) -> Res<Object> { match object { Object::Reference(id) => self.src.get_object(*id)
      .cloned().map_err(|_| refusal(C::MissingResource, "missing source object")), other => Ok(other.clone()),}}
  fn resolve_dict(&self, object: &Object) -> Res<Dictionary> { match self.resolve_obj(object)? {
      Object::Dictionary(dict) => Ok(dict), _ => fail(C::UnsupportedStructure, "expected a dictionary"),}}
  fn resource(&self, res: Option<&Dictionary>, cat: &[u8], name: &[u8]) -> Res<Object> { let Some(res) = res else {
      return fail(C::MissingResource, "resource dictionary is absent");}; let cat = match res.get(cat) {
      Ok(Object::Dictionary(dict)) => dict.clone(), Ok(Object::Reference(id)) => self.src.get_dictionary(*id).cloned()
      .map_err(|_| refusal(C::MissingResource, "missing resource category"))?,
      _ => return fail(C::MissingResource, "resource category is absent"),}; cat.get(name).cloned()
    .map_err(|_| refusal(C::MissingResource, "named resource is absent"))}
  fn enter_content(&mut self, id: Option<ObjectId>) -> Res<()> {
    need!(TooDeepOrCyclic, self.content_depth < MAX_DEPTH, "content graph is too deep"); if let Some(id) = id {
      need!(TooDeepOrCyclic, self.active_content.insert(id), "content graph forms a loop");} self.content_depth += 1;
    Ok(())}
  fn leave_content(&mut self, id: Option<ObjectId>) { self.content_depth -= 1; if let Some(id) = id {
      self.active_content.remove(&id);}}
  fn plain_ref(&mut self, id: ObjectId) -> Res<ObjectId> { if let Some(&new_id) = self.plain_cache.get(&id) {
      return Ok(new_id);} need!(TooDeepOrCyclic, self.plain_active.insert(id), "object references form a loop");
    if self.plain_depth >= MAX_DEPTH { self.plain_active.remove(&id);
      return fail(C::TooDeepOrCyclic, "object references are too deep");} self.plain_depth += 1; let result = (|| {
        let source = self.src.get_object(id).cloned().map_err(|_| refusal(C::MissingResource, "missing source object"))?;
        let new_id = self.out_id()?; let imported = self.plain(&source)?; self.out.objects.insert(new_id, imported);
        self.plain_cache.insert(id, new_id); Ok(new_id)})(); self.plain_depth -= 1; self.plain_active.remove(&id); result}
  fn plain(&mut self, object: &Object) -> Res<Object> { match object {
      Object::Reference(id) => Ok(Object::Reference(self.plain_ref(*id)?)), Object::Array(items) => Ok(Object::Array(items
          .iter().map(|item| self.plain(item)).collect::<Res<Vec<_>>>()?,)),
      Object::Dictionary(dict) => Ok(Object::Dictionary(self.plain_dict(dict)?)), Object::Stream(stream) => {
        let dict = self.plain_dict(&stream.dict)?; Ok(Object::Stream(Stream::new(dict, stream.content.clone())))}
      other => Ok(other.clone()),}}
  fn plain_dict(&mut self, dict: &Dictionary) -> Res<Dictionary> { dict.iter()
    .map(|(key, value)| Ok((key.clone(), self.plain(value)?))).collect()}
  fn plain_to_id(&mut self, object: &Object) -> Res<ObjectId> { match object {
      Object::Reference(id) => self.plain_ref(*id), other => { let imported = self.plain(other)?; self.out_add(imported)}}
  }
  fn copy_keys(&mut self, dst: &mut Dictionary, src: &Dictionary, keys: &[&str]) -> Res<()> { for key in keys {
      if let Ok(value) = src.get(key.as_bytes()) { let value = self.plain(value)?; dst.set(*key, value);}} Ok(())}
  fn deref_id(&self, object: &Object) -> Res<(Option<ObjectId>, Object)> { match object { Object::Reference(id) => {
        let target = self.src.get_object(*id).cloned().map_err(|_| refusal(C::MissingResource, "missing source object"))?;
        Ok((Some(*id), target))} other => Ok((None, other.clone())),}}
  fn decode(&self, stream: &Stream) -> Res<Vec<u8>> { stream.decompressed_content_with_limit(MAX_DECOMP)
    .map_err(|_| refusal(C::ContentUnreadable, "stream could not be decoded"))}
  fn refuse_xfa(&self) -> Res<()> { let cat = self.src.catalog()
    .map_err(|_| refusal(C::UnsupportedStructure, "source catalog is missing"))?;
    need!(UnsupportedStructure, cat.get(b"XFA").is_err(), "XFA form data is present");
    if let Ok(value) = cat.get(b"AcroForm") { let form = match value { Object::Dictionary(dict) => dict.clone(),
        Object::Reference(id) => self.src.get_dictionary(*id).cloned().map_err(|_| {
            refusal(C::UnsupportedStructure, "AcroForm reference is missing")})?,
        _ => return fail(C::UnsupportedStructure, "AcroForm is not a dictionary"),};
      need!(UnsupportedStructure, form.get(b"XFA").is_err(), "XFA form data is present");} Ok(())}
  fn build(&mut self, page_ids: &[ObjectId]) -> Res<Vec<u8>> { self.refuse_xfa()?; let pages_id = self.out_id()?;
    let mut kids = Vec::with_capacity(page_ids.len()); for &page_id in page_ids {
      let page = self.import_page(page_id, pages_id)?;
      kids.push(Object::Reference(self.out_add(Object::Dictionary(page))?));} let pages = dictionary! {
      "Type" => "Pages", "Kids" => Object::Array(kids), "Count" => Object::Integer(page_ids.len() as i64),};
    self.out.objects.insert(pages_id, Object::Dictionary(pages)); let catalog = self.out_add(dictionary! {
        "Type" => "Catalog", "Pages" => Object::Reference(pages_id),})?;
    self.out.trailer.set("Root", Object::Reference(catalog));
    self.out.reference_table.cross_reference_type = XrefType::CrossReferenceTable; let mut bytes = Vec::new(); self.out
    .save_to(&mut bytes).map_err(|_| refusal(C::OutputUnreadable, "could not write the finished PDF"))?; Ok(bytes)}
  fn inherited(&self, page_id: ObjectId, key: &[u8]) -> Res<Option<Object>> { let mut current = Some(page_id);
    for _ in 0..MAX_DEPTH { let Some(id) = current else { return Ok(None) }; let dict = self.src.get_dictionary(id)
      .map_err(|_| refusal(C::MissingResource, "missing page tree object"))?; if let Ok(value) = dict.get(key) {
        let (_, resolved) = self.deref_id(value)?; return Ok(Some(resolved));} current = match dict.get(b"Parent") {
        Ok(Object::Reference(parent)) => Some(*parent), _ => None,};}
    fail(C::TooDeepOrCyclic, "page tree is too deep or cyclic")}
  fn read_contents(&self, page: &Dictionary) -> Res<Vec<Vec<u8>>> { let mut parts = Vec::new();
    let Ok(contents) = page.get(b"Contents") else { return Ok(parts) }; let (_, resolved) = self.deref_id(contents)?;
    match resolved { Object::Stream(stream) => parts.push(self.decode(&stream)?), Object::Array(items) => {
        for item in &items { match self.deref_id(item)?.1 { Object::Stream(stream) => parts.push(self.decode(&stream)?),
            _ => return fail(C::UnsupportedStructure, "Contents array holds a non-stream"),}}} Object::Null => {}
      _ => return fail(C::UnsupportedStructure, "Contents is not a stream or array"),} Ok(parts)}
  fn parse_content(bytes: &[u8]) -> Res<Vec<Operation>> { if bytes.iter().all(|b| b.is_ascii_whitespace()) {
      return Ok(Vec::new());} Content::decode_strict(bytes).map(|c| c.operations)
    .map_err(|_| refusal(C::ContentParse, "content stream could not be parsed"))}
  fn join_content(parts: &[Vec<u8>]) -> Vec<u8> { let mut joined = Vec::new(); for part in parts {
      joined.extend_from_slice(part); joined.push(b'\n');} joined}
  fn import_page(&mut self, page_id: ObjectId, pages_root_id: ObjectId) -> Res<Dictionary> { let page_dict = self.src
    .get_dictionary(page_id).cloned().map_err(|_| refusal(C::MissingResource, "missing page object"))?;
    let media = match self.inherited(page_id, b"MediaBox")? { Some(value) => value,
      None => return fail(C::UnsupportedStructure, "page has no MediaBox"),};
    need!(UnsupportedStructure, matches!(media, Object::Array(_)), "MediaBox is not an array");
    let crop = self.inherited(page_id, b"CropBox")?; need!(UnsupportedStructure,
      crop.as_ref().is_none_or(|v| matches!(v, Object::Array(_))), "CropBox is not an array");
    let rotate = self.inherited(page_id, b"Rotate")?; need!(UnsupportedStructure,
      rotate.as_ref().is_none_or(|v| v.as_i64().is_ok()), "Rotate is not an integer");
    let res = match self.inherited(page_id, b"Resources")? { Some(Object::Dictionary(dict)) => Some(dict),
      Some(_) => return fail(C::UnsupportedStructure, "Resources is not a dictionary"), None => None,};
    let parts = self.read_contents(&page_dict)?; let joined = Self::join_content(&parts);
    let operations = Self::parse_content(&joined)?; let mut built = BuiltResources::default();
    self.scan_content(&operations, res.as_ref(), &mut built)?; let mut fresh = dictionary! {
      "Type" => "Page", "Parent" => Object::Reference(pages_root_id), "MediaBox" => media,}; if let Some(value) = crop {
      fresh.set("CropBox", value);}
        if let Some(value) = rotate { fresh.set("Rotate", value);}
    if let Some(resources) = built.into_dictionary() { fresh.set("Resources", Object::Dictionary(resources));}
    if !parts.is_empty() { let mut ids = Vec::with_capacity(parts.len()); for bytes in parts {
        let id = self.out_add(Stream::new(dictionary! {}, bytes))?; ids.push(Object::Reference(id));}
      fresh.set("Contents", Object::Array(ids));}
        if let Some(annots) = self.import_annots(&page_dict, res.as_ref())? {
      fresh.set("Annots", Object::Array(annots));} Ok(fresh)}
  fn import_annots(&mut self, page: &Dictionary, page_resources: Option<&Dictionary>,) -> Res<Option<Vec<Object>>> {
    let Ok(annots) = page.get(b"Annots") else { return Ok(None) }; let items = match self.deref_id(annots)?.1 {
      Object::Array(items) => items, Object::Null => return Ok(None),
      _ => return fail(C::UnsupportedStructure, "Annots is not an array"),}; let mut kept = Vec::new();
    for item in &items { let annot = match self.deref_id(item)?.1 { Object::Dictionary(dict) => dict,
        _ => return fail(C::UnsupportedStructure, "annotation is not a dictionary"),};
      let Some(subtype) = nm(&annot, b"Subtype").map(|name| name.to_vec()) else {
        return fail(C::UnsupportedStructure, "annotation lacks Subtype");}; if subtype == b"Link" || subtype == b"Popup" {
        continue;} let Ok(ap_obj) = annot.get(b"AP") else { continue }; let ap = match self.deref_id(ap_obj)?.1 {
        Object::Dictionary(dict) => dict, _ => return fail(C::UnsupportedStructure, "AP is not a dictionary"),};
      let Ok(n_obj) = ap.get(b"N") else { continue }; let chosen = match self.deref_id(n_obj)?.1 {
        Object::Stream(_) => Some(n_obj.clone()), Object::Dictionary(states) => nm(&annot, b"AS")
        .and_then(|name| states.get(name).ok().cloned()), _ => None,}; let Some(chosen) = chosen else { continue };
      let form_id = self.import_form(&chosen, page_resources)?; let mut fresh = dictionary! {
        "Type" => "Annot", "Subtype" => Object::Name(subtype),};
      let rect = req(&annot, b"Rect", C::UnsupportedStructure, "annotation lacks Rect")?;
      let (_, rect) = self.deref_id(rect)?;
      need!(UnsupportedStructure, matches!(rect, Object::Array(_)), "annotation Rect is not an array");
      fresh.set("Rect", rect); fresh.set("AP", Object::Dictionary(dictionary! { "N" => Object::Reference(form_id) }));
      for key in [b"AS".as_slice(), b"C", b"F"] { if let Ok(value) = annot.get(key) {
          let resolved = self.deref_id(value)?.1; fresh.set(key.to_vec(), resolved);}}
      kept.push(Object::Reference(self.out_add(Object::Dictionary(fresh))?));}
    Ok(if kept.is_empty() { None } else { Some(kept) })}
  fn import_xobject(&mut self, value: &Object, caller: Option<&Dictionary>) -> Res<Object> {
    let stream = match self.deref_id(value)?.1 { Object::Stream(stream) => stream,
      _ => return fail(C::UnsupportedStructure, "XObject is not a stream"),};
    let subtype = nm(&stream.dict, b"Subtype").map(|n| n.to_vec()); match subtype.as_deref() {
      Some(b"Form") => Ok(Object::Reference(self.import_form(value, caller)?)),
      Some(b"Image") => self.import_image(value), _ => fail(C::UnsupportedStructure, "XObject is neither Form nor Image"),
    }}
  fn import_form(&mut self, value: &Object, caller: Option<&Dictionary>) -> Res<ObjectId> {
    let (id, resolved) = self.deref_id(value)?; let stream = match resolved { Object::Stream(stream) => stream,
      _ => return fail(C::UnsupportedStructure, "Form XObject is not a stream"),}; need!(UnsupportedStructure,
      nm(&stream.dict, b"Subtype") == Some(b"Form".as_slice()), "XObject is not a Form"); self.enter_content(id)?;
    let result = (|| { let bytes = self.decode(&stream)?; let own = match stream.dict.get(b"Resources") {
          Ok(value) => Some(self.resolve_dict(value)?), Err(_) => None,}; let resources = own.as_ref().or(caller);
        let operations = Self::parse_content(&bytes)?; let mut built = BuiltResources::default();
        self.scan_content(&operations, resources, &mut built)?; let mut fresh = Dictionary::new();
        fresh.set("Type", Object::Name(b"XObject".to_vec())); fresh.set("Subtype", Object::Name(b"Form".to_vec()));
        self.copy_keys(&mut fresh, &stream.dict, &["FormType", "BBox", "Matrix", "Group"])?;
        need!(UnsupportedStructure, fresh.get(b"BBox").is_ok(), "Form XObject lacks BBox");
        if let Some(resources) = built.into_dictionary() { fresh.set("Resources", Object::Dictionary(resources));}
        self.out_add(Stream::new(fresh, bytes))})(); self.leave_content(id); result}
  fn import_image(&mut self, value: &Object) -> Res<Object> { let stream = match self.deref_id(value)?.1 {
      Object::Stream(stream) => stream, _ => return fail(C::UnsupportedStructure, "image XObject is not a stream"),};
    need!(UnsupportedStructure, nm(&stream.dict, b"Subtype") == Some(b"Image".as_slice()), "XObject is not an Image");
    let mut fresh = Dictionary::new(); self.copy_keys(&mut fresh, &stream.dict, &[
        "Type", "Subtype", "Width", "Height", "BitsPerComponent", "ColorSpace",
        "Decode", "DecodeParms", "Filter", "Intent", "Interpolate", "ImageMask", "Mask", "SMask", "Alternates",],)?;
    let id = self.out_add(Stream::new(fresh, stream.content.clone()))?; Ok(Object::Reference(id))}
  fn import_pattern(&mut self, value: &Object, caller: Option<&Dictionary>) -> Res<Object> {
    let (id, resolved) = self.deref_id(value)?; match resolved { Object::Stream(stream) => { need!(UnsupportedStructure,
          int(&stream.dict, b"PatternType").unwrap_or(1) == 1, "pattern stream is not a tiling pattern");
        self.enter_content(id)?; let result = (|| { let bytes = self.decode(&stream)?;
            let own = match stream.dict.get(b"Resources") { Ok(value) => Some(self.resolve_dict(value)?), Err(_) => None,
            }; let resources = own.as_ref().or(caller); let operations = Self::parse_content(&bytes)?;
            let mut built = BuiltResources::default(); self.scan_content(&operations, resources, &mut built)?;
            let mut fresh = dictionary! { "Type" => "Pattern", "PatternType" => 1 }; self.copy_keys(&mut fresh,
              &stream.dict, &["PaintType", "TilingType", "BBox", "XStep", "YStep", "Matrix"],)?;
            if let Some(resources) = built.into_dictionary() { fresh.set("Resources", Object::Dictionary(resources));}
            self.out_add(Stream::new(fresh, bytes))})(); self.leave_content(id); result.map(Object::Reference)}
      Object::Dictionary(pattern) => { need!(UnsupportedStructure, int(&pattern, b"PatternType").unwrap_or(2) == 2,
          "pattern dictionary has an unsupported type");
        let mut fresh = dictionary! { "Type" => "Pattern", "PatternType" => 2 };
        let shading = req(&pattern, b"Shading", C::UnsupportedStructure, "shading pattern lacks Shading")?;
        let shading = self.import_shading(shading)?; fresh.set("Shading", shading);
        self.copy_keys(&mut fresh, &pattern, &["Matrix"])?; if let Ok(value) = pattern.get(b"ExtGState") {
          fresh.set("ExtGState", self.import_extgstate(value, caller)?);}
        Ok(Object::Reference(self.out_add(Object::Dictionary(fresh))?))}
      _ => fail(C::UnsupportedStructure, "pattern is not a stream or dictionary"),}}
  fn import_shading(&mut self, value: &Object) -> Res<Object> { let (dict, raw) = match self.deref_id(value)?.1 {
      Object::Dictionary(dict) => (dict, None), Object::Stream(stream) => (stream.dict.clone(), Some(stream.content)),
      _ => return fail(C::UnsupportedStructure, "shading is not a dictionary or stream"),};
    let mut fresh = Dictionary::new(); self.copy_keys(&mut fresh, &dict, &[
        "Type", "ShadingType", "ColorSpace", "Background", "BBox", "AntiAlias", "Coords", "Domain", "Function", "Extend",
      ],)?; need!(UnsupportedStructure, fresh.get(b"ShadingType").is_ok(), "shading lacks ShadingType");
    if let Some(content) = raw { self.copy_keys(&mut fresh, &dict, &["Filter", "DecodeParms"])?;
      Ok(Object::Reference(self.out_add(Stream::new(fresh, content))?))} else {
      Ok(Object::Reference(self.out_add(Object::Dictionary(fresh))?))}}
  fn import_property(&mut self, value: &Object) -> Res<Object> { let dict = match self.deref_id(value)?.1 {
      Object::Dictionary(dict) => dict,
      _ => return fail(C::UnsupportedStructure, "marked content property is not a dictionary"),};
    let mut fresh = Dictionary::new(); self.copy_keys(&mut fresh, &dict, &["MCID", "ActualText", "Alt", "E", "Lang"])?;
    Ok(Object::Dictionary(fresh))}
  fn import_extgstate(&mut self, value: &Object, caller: Option<&Dictionary>) -> Res<Object> {
    let dict = match self.deref_id(value)?.1 { Object::Dictionary(dict) => dict,
      _ => return fail(C::UnsupportedStructure, "ExtGState is not a dictionary"),}; let mut fresh = Dictionary::new();
    for (key, value) in dict.iter() { match key.as_slice() { b"SMask" => match self.deref_id(value)?.1 {
          Object::Name(_) => fresh.set(key.clone(), self.plain(value)?), Object::Dictionary(mask) => {
            let mut out = Dictionary::new(); for (mask_key, mask_value) in mask.iter() { match mask_key.as_slice() {
                b"G" => { let form = self.import_form(mask_value, caller)?; out.set("G", Object::Reference(form));}
                b"S" | b"BC" | b"TR" => { out.set(mask_key.clone(), self.plain(mask_value)?);} _ => {}}}
            need!(UnsupportedStructure, out.get(b"G").is_ok(), "soft mask lacks G");
            fresh.set("SMask", Object::Dictionary(out));}
          _ => return fail(C::UnsupportedStructure, "soft mask has an unknown form"),}, b"Font" => {
          let fonts = match self.deref_id(value)?.1 { Object::Array(items) => items,
            _ => return fail(C::UnsupportedStructure, "ExtGState Font is not an array"),};
          need!(UnsupportedStructure, fonts.len() == 2, "ExtGState Font array has the wrong size");
          let font = self.import_font(&fonts[0])?; let size = self.plain(&fonts[1])?;
          fresh.set("Font", Object::Array(vec![font, size]));} _ => fresh.set(key.clone(), self.plain(value)?),}}
    Ok(Object::Reference(self.out_add(Object::Dictionary(fresh))?))}
  fn import_font(&mut self, value: &Object) -> Res<Object> { let (id, resolved) = self.deref_id(value)?;
    let dict = match resolved { Object::Dictionary(dict) => dict,
      _ => return fail(C::UnsupportedStructure, "font is not a dictionary"),};
    let type3 = nm(&dict, b"Subtype") == Some(b"Type3".as_slice()); if let Some(id) = id {
      if let Some(&new_id) = self.font_cache.get(&id) { return Ok(Object::Reference(new_id));}
      need!(TooDeepOrCyclic, self.active_fonts.insert(id), "font references form a loop");} let result = (|| { if !type3 {
          let new_id = self.plain_to_id(value)?; if let Some(id) = id { self.font_cache.insert(id, new_id);}
          return Ok(Object::Reference(new_id));} let mut fresh = Dictionary::new();
        fresh.set("Type", Object::Name(b"Font".to_vec())); fresh.set("Subtype", Object::Name(b"Type3".to_vec()));
        self.copy_keys(&mut fresh, &dict, &["Name", "FontBBox", "FontMatrix", "Encoding", "FirstChar", "LastChar",
            "Widths", "FontDescriptor", "ToUnicode",],)?; let font_res = match dict.get(b"Resources") {
          Ok(value) => Some(self.resolve_dict(value)?), Err(_) => None,};
        let char_obj = req(&dict, b"CharProcs", C::UnsupportedStructure, "Type3 font lacks CharProcs")?;
        let char_procs = self.resolve_dict(char_obj)?; let mut built = BuiltResources::default();
        let mut procs = Dictionary::new(); for (name, glyph_value) in char_procs.iter() {
          let glyph = match self.deref_id(glyph_value)?.1 { Object::Stream(stream) => stream,
            _ => return fail(C::UnsupportedStructure, "Type3 glyph is not a stream"),}; let bytes = self.decode(&glyph)?;
          let operations = Self::parse_content(&bytes)?; self.scan_content(&operations, font_res.as_ref(), &mut built)?;
          let glyph_id = self.out_add(Stream::new(dictionary! {}, bytes))?;
          procs.set(name.clone(), Object::Reference(glyph_id));} fresh.set("CharProcs", Object::Dictionary(procs));
        if let Some(resources) = built.into_dictionary() { fresh.set("Resources", Object::Dictionary(resources));}
        let new_id = self.out_add(Object::Dictionary(fresh))?; if let Some(id) = id { self.font_cache.insert(id, new_id);}
        Ok(Object::Reference(new_id))})(); if let Some(id) = id { self.active_fonts.remove(&id);} result}
  fn use_res<F>(&mut self, resources: Option<&Dictionary>, cat: &[u8], name: &[u8], dst: &mut BTreeMap<Vec<u8>, Object>,
    import: F,) -> Res<()> where F: FnOnce(&mut Self, &Object, Option<&Dictionary>) -> Res<Object>, {
    if dst.contains_key(name) { return Ok(());} let value = self.resource(resources, cat, name)?;
    let imported = import(self, &value, resources)?; dst.insert(name.to_vec(), imported); Ok(())}
  fn scan_content(&mut self, operations: &[Operation], res: Option<&Dictionary>, built: &mut BuiltResources,) -> Res<()> {
    for op in operations { match op.operator.as_str() { "Do" => { let name = Self::operand_name(op)?;
          let dst = &mut built.xobjects; self.use_res(res, b"XObject", name, dst, |s, v, r| s.import_xobject(v, r))?;}
        "Tf" => { let name = Self::operand_name(op)?; let dst = &mut built.fonts;
          self.use_res(res, b"Font", name, dst, |s, v, _| s.import_font(v))?;} "gs" => {
          let name = Self::operand_name(op)?; let dst = &mut built.extgstates;
          self.use_res(res, b"ExtGState", name, dst, |s, v, r| s.import_extgstate(v, r))?;} "sh" => {
          let name = Self::operand_name(op)?; let dst = &mut built.shadings;
          self.use_res(res, b"Shading", name, dst, |s, v, _| s.import_shading(v))?;} "cs" | "CS" => {
          let name = Self::operand_name(op)?; if !Self::is_standard_cs(name) { let dst = &mut built.colorspaces;
            self.use_res(res, b"ColorSpace", name, dst, |s, v, _| s.plain(v))?;}} "scn" | "SCN" => {
          for operand in &op.operands { if let Object::Name(name) = operand { let dst = &mut built.patterns;
              self.use_res(res, b"Pattern", name, dst, |s, v, r| s.import_pattern(v, r))?;}}} "BDC" | "DP" => {
          if op.operands.len() >= 2 { if let Some(Object::Name(name)) = op.operands.last() {
              let dst = &mut built.properties;
              self.use_res(res, b"Properties", name, dst, |s, v, _| s.import_property(v))?;}}} "BI" => {
          if let Some(Object::Stream(image)) = op.operands.first() { let space = image.dict.get(b"CS").ok()
            .or_else(|| image.dict.get(b"ColorSpace").ok()); if let Some(Object::Name(name)) = space {
              if !Self::is_standard_cs(name) && !matches!(name.as_slice(), b"G" | b"RGB" | b"CMYK" | b"I") {
                let dst = &mut built.colorspaces; self.use_res(res, b"ColorSpace", name, dst, |s, v, _| s.plain(v))?;}}}}
        _ => {}}} Ok(())}
  fn operand_name(op: &Operation) -> Res<&[u8]> { for operand in op.operands.iter().rev() {
      if let Object::Name(name) = operand { return Ok(name);}}
    fail(C::UnsupportedStructure, "resource operator lacks a name")}
  fn is_standard_cs(name: &[u8]) -> bool { matches!(name, b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern")}}
// Part B: independent checking of the finished bytes.
const B_CATS: [&[u8]; 7] = [b"Font", b"XObject", b"Pattern", b"Shading", b"ExtGState", b"ColorSpace", b"Properties",];
const B_FONT: usize = 0;
const B_XOBJ: usize = 1;
const B_PAT: usize = 2;
const B_SHADE: usize = 3;
const B_GS: usize = 4;
const B_CS: usize = 5;
const B_PROP: usize = 6;

#[derive(Default)]
struct BUsedNames([BTreeSet<Vec<u8>>; 7]);

impl BUsedNames {
  fn has_any(&self) -> bool { self.0.iter().any(|set| !set.is_empty())}
  fn merge(&mut self, other: BUsedNames) { for (a, b) in self.0.iter_mut().zip(other.0) { a.extend(b);}}}

fn b_fingerprint(stream: &Stream) -> Vec<u8> { match stream.decompressed_content_with_limit(MAX_DECOMP) { Ok(bytes) => {
      let mut print = vec![0]; print.extend_from_slice(&bytes); print} Err(_) => { let mut print = vec![1];
      print.extend_from_slice(&stream.content); print}}}

fn b_decode(stream: &Stream) -> Res<Vec<u8>> { stream.decompressed_content_with_limit(MAX_DECOMP)
  .map_err(|_| refusal(C::ContentUnreadable, "stream could not be decoded"))}

fn b_parse(bytes: &[u8]) -> Res<Vec<Operation>> { if bytes.iter().all(|b| b.is_ascii_whitespace()) {
    return Ok(Vec::new());} Content::decode_strict(bytes).map(|c| c.operations)
  .map_err(|_| refusal(C::ContentParse, "content stream could not be parsed"))}

fn b_join(parts: &[Vec<u8>]) -> Vec<u8> { let mut out = Vec::new(); for part in parts { out.extend_from_slice(part);
    out.push(b'\n');} out}

fn b_obj<'a>(doc: &'a Document, object: &'a Object) -> Res<&'a Object> { match object { Object::Reference(id) => doc
    .get_object(*id).map_err(|_| refusal(C::MissingResource, "missing source object")), other => Ok(other),}}

fn b_out_obj<'a>(doc: &'a Document, object: &'a Object) -> Res<&'a Object> { match object { Object::Reference(id) => doc
    .get_object(*id).map_err(|_| refusal(C::OutputUnreadable, "missing finished object")), other => Ok(other),}}

fn b_out_get(doc: &Document, id: ObjectId) -> Res<&Object> { doc.get_object(id)
  .map_err(|_| refusal(C::OutputUnreadable, "missing finished object"))}

fn b_dict(object: &Object) -> Res<&Dictionary> { match object { Object::Dictionary(dict) => Ok(dict),
    _ => fail(C::UnsupportedStructure, "expected a dictionary"),}}

fn b_stream(object: &Object) -> Res<&Stream> { match object { Object::Stream(stream) => Ok(stream),
    _ => fail(C::UnsupportedStructure, "expected a stream"),}}

fn b_req<'a>(dict: &'a Dictionary, key: &[u8], c: C, msg: &'static str) -> Res<&'a Object> {
  dict.get(key).map_err(|_| refusal(c, msg))}

fn b_nm<'a>(dict: &'a Dictionary, key: &[u8]) -> Option<&'a [u8]> { dict.get(key).ok().and_then(|v| v.as_name().ok())}

fn b_int(dict: &Dictionary, key: &[u8]) -> Option<i64> { dict.get(key).ok().and_then(|v| v.as_i64().ok())}

fn b_allowed(dict: &Dictionary, allowed: &[&str]) -> Res<()> { for (key, _) in dict.iter() { need!(UnexpectedEntry,
      allowed.iter().any(|name| key.as_slice() == name.as_bytes()), "unexpected dictionary entry");} Ok(())}

fn b_operand_name(op: &Operation) -> Res<&[u8]> { for operand in op.operands.iter().rev() {
    if let Object::Name(name) = operand { return Ok(name);}}
  fail(C::UnsupportedStructure, "resource operator lacks a name")}

fn b_standard_cs(name: &[u8]) -> bool { matches!(name, b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern")}

fn b_inline_cs(image: &Stream) -> Option<&[u8]> { image.dict.get(b"CS").ok()
  .or_else(|| image.dict.get(b"ColorSpace").ok()).and_then(|value| value.as_name().ok())}

fn b_inherited<'a>(doc: &'a Document, page_id: ObjectId, key: &[u8]) -> Res<Option<&'a Object>> {
  let mut current = Some(page_id); for _ in 0..MAX_DEPTH { let Some(id) = current else { return Ok(None) }; let dict = doc
    .get_dictionary(id).map_err(|_| refusal(C::MissingResource, "page tree object is missing"))?;
    if let Ok(value) = dict.get(key) { return Ok(Some(b_obj(doc, value)?));} current = match dict.get(b"Parent") {
      Ok(Object::Reference(parent)) => Some(*parent), _ => None,};}
  fail(C::TooDeepOrCyclic, "page tree is too deep or cyclic")}

fn b_resource<'a>(doc: &'a Document, resources: Option<&'a Dictionary>, cat: &[u8], name: &[u8],) -> Res<&'a Object> {
  let Some(resources) = resources else { return fail(C::MissingResource, "resource dictionary is absent");};
  let cat_obj = resources.get(cat).map_err(|_| refusal(C::MissingResource, "resource category is absent"))?;
  let cat_dict = b_dict(b_obj(doc, cat_obj)?)?; cat_dict.get(name)
  .map_err(|_| refusal(C::MissingResource, "named resource is absent"))}

fn b_collect_text_strings(ops: &[Operation], out: &mut BTreeSet<Vec<u8>>) {
  fn walk(object: &Object, out: &mut BTreeSet<Vec<u8>>) { match object { Object::String(bytes, _) => {
        out.insert(bytes.clone());} Object::Array(items) => { for item in items { walk(item, out);}} _ => {}}}
  for op in ops { if matches!(op.operator.as_str(), "Tj" | "TJ" | "'" | "\"") { for operand in &op.operands {
        walk(operand, out);}}}}

fn b_collect_used(ops: &[Operation]) -> Res<BUsedNames> { let mut used = BUsedNames::default(); for op in ops {
    match op.operator.as_str() { "Do" => { used.0[B_XOBJ].insert(b_operand_name(op)?.to_vec());} "Tf" => {
        used.0[B_FONT].insert(b_operand_name(op)?.to_vec());} "gs" => { used.0[B_GS].insert(b_operand_name(op)?.to_vec());
      } "sh" => { used.0[B_SHADE].insert(b_operand_name(op)?.to_vec());} "cs" | "CS" => { let name = b_operand_name(op)?;
        if !b_standard_cs(name) { used.0[B_CS].insert(name.to_vec());}} "scn" | "SCN" => { for operand in &op.operands {
          if let Object::Name(name) = operand { used.0[B_PAT].insert(name.clone());}}} "BDC" | "DP" => {
        if op.operands.len() >= 2 { if let Some(Object::Name(name)) = op.operands.last() {
            used.0[B_PROP].insert(name.clone());}}} "BI" => { if let Some(Object::Stream(image)) = op.operands.first() {
          if let Some(name) = b_inline_cs(image) {
            if !b_standard_cs(name) && !matches!(name, b"G" | b"RGB" | b"CMYK" | b"I") {
              used.0[B_CS].insert(name.to_vec());}}}} _ => {}}} Ok(used)}

fn b_subset_font_name(name: &[u8]) -> bool { name.len() >= 7 && name[..6].iter().all(|byte| byte.is_ascii_uppercase())
  && name[6] == b'+'}

fn b_key(prefix: u8, bytes: &[u8]) -> Vec<u8> { let mut key = vec![prefix]; key.extend_from_slice(bytes); key}

fn b_font_id_key(id: ObjectId) -> Vec<u8> { let mut key = vec![b'i']; key.extend_from_slice(&id.0.to_be_bytes());
  key.extend_from_slice(&id.1.to_be_bytes()); key}

#[derive(Default)]
struct BUsage { streams: BTreeSet<Vec<u8>>, strings: BTreeSet<Vec<u8>>, font_keys: BTreeSet<Vec<u8>>,
  seen_support: BTreeSet<ObjectId>,}

struct BExpectedAnnot { subtype: Vec<u8>, rect: Object, content: Vec<u8>,}

struct BSourcePage { media: Object, crop: Option<Object>, rotate: Option<Object>, parts: Vec<Vec<u8>>, usage: BUsage,
  expected_annots: Vec<BExpectedAnnot>,}

struct SrcScan<'a> { doc: &'a Document, usage: BUsage, active: BTreeSet<ObjectId>,}

impl<'a> SrcScan<'a> {
  fn new(doc: &'a Document) -> Self { Self { doc, usage: BUsage::default(), active: BTreeSet::new() }}
  fn support(&mut self, object: &'a Object, depth: usize) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "resource graph is too deep or cyclic"); match object {
      Object::Reference(id) => { if !self.usage.seen_support.insert(*id) { return Ok(());}
        let target = b_obj(self.doc, object)?; self.support_body(target, depth + 1)}
      other => self.support_body(other, depth + 1),}}
  fn support_body(&mut self, object: &'a Object, depth: usize) -> Res<()> { match object { Object::Dictionary(dict) => {
        for (_, value) in dict.iter() { self.support(value, depth + 1)?;}} Object::Array(items) => { for item in items {
          self.support(item, depth + 1)?;}} Object::Stream(stream) => { self.usage.streams.insert(b_fingerprint(stream));
        for (_, value) in stream.dict.iter() { self.support(value, depth + 1)?;}} Object::String(bytes, _) => {
        self.usage.strings.insert(bytes.clone());} _ => {}} Ok(())}
  fn extgstate(&mut self, object: &'a Object, caller: Option<&'a Dictionary>, depth: usize,) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "graphics state graph is too deep");
    let dict = b_dict(b_obj(self.doc, object)?)?; for (key, value) in dict.iter() { match key.as_slice() {
        b"SMask" => match b_obj(self.doc, value)? { Object::Dictionary(mask) => {
            for (mask_key, mask_value) in mask.iter() { if mask_key.as_slice() == b"G" {
                self.xobject(mask_value, caller, depth + 1)?;} else { self.support(mask_value, depth + 1)?;}}}
          _ => self.support(value, depth + 1)?,}, b"Font" => match b_obj(self.doc, value)? { Object::Array(items) => {
            if let Some(first) = items.first() { self.font(first, depth + 1)?;} for rest in items.iter().skip(1) {
              self.support(rest, depth + 1)?;}} _ => self.support(value, depth + 1)?,},
        _ => self.support(value, depth + 1)?,}} Ok(())}
  fn pattern(&mut self, object: &'a Object, caller: Option<&'a Dictionary>, depth: usize,) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "pattern graph is too deep or cyclic"); let id = match object {
      Object::Reference(id) => Some(*id), _ => None,}; let doc = self.doc; match b_obj(doc, object)? {
      Object::Stream(stream) => { if let Some(id) = id {
          need!(TooDeepOrCyclic, self.active.insert(id), "pattern graph forms a loop");} let result = (|| {
            self.usage.streams.insert(b_fingerprint(stream)); let bytes = b_decode(stream)?; let ops = b_parse(&bytes)?;
            for (key, value) in stream.dict.iter() { if key.as_slice() != b"Resources" { self.support(value, depth + 1)?;}
            } let own = match stream.dict.get(b"Resources") { Ok(value) => Some(b_dict(b_obj(doc, value)?)?),
              Err(_) => None,}; self.content(&ops, own.or(caller), depth + 1)})(); if let Some(id) = id {
          self.active.remove(&id);} result} Object::Dictionary(dict) => { for (key, value) in dict.iter() {
          match key.as_slice() { b"Shading" => self.support(value, depth + 1)?,
            b"ExtGState" => self.extgstate(value, caller, depth + 1)?, _ => self.support(value, depth + 1)?,}} Ok(())}
      _ => fail(C::UnsupportedStructure, "pattern is not a stream or dictionary"),}}
  fn xobject(&mut self, object: &'a Object, caller: Option<&'a Dictionary>, depth: usize,) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "form graph is too deep or cyclic"); let id = match object {
      Object::Reference(id) => Some(*id), _ => None,}; let doc = self.doc; let stream = b_stream(b_obj(doc, object)?)?;
    let subtype = b_nm(&stream.dict, b"Subtype").map(|name| name.to_vec());
    if subtype.as_deref() == Some(b"Form".as_slice()) { if let Some(id) = id {
        need!(TooDeepOrCyclic, self.active.insert(id), "form graph forms a loop");} let result = (|| {
          self.usage.streams.insert(b_fingerprint(stream)); let bytes = b_decode(stream)?; let ops = b_parse(&bytes)?;
          for (key, value) in stream.dict.iter() { if key.as_slice() != b"Resources" { self.support(value, depth + 1)?;}}
          let own = match stream.dict.get(b"Resources") { Ok(value) => Some(b_dict(b_obj(doc, value)?)?), Err(_) => None,
          }; self.content(&ops, own.or(caller), depth + 1)})(); if let Some(id) = id { self.active.remove(&id);} result
    } else if subtype.as_deref() == Some(b"Image".as_slice()) { self.support(object, depth + 1)} else {
      fail(C::UnsupportedStructure, "XObject is neither Form nor Image")}}
  fn font(&mut self, object: &'a Object, depth: usize) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "font graph is too deep"); let doc = self.doc; let id = match object {
      Object::Reference(id) => Some(*id), _ => None,}; let dict = match b_obj(doc, object)? {
      Object::Dictionary(dict) => dict, _ => { self.support(object, depth + 1)?; return Ok(());}};
    let type3 = b_nm(dict, b"Subtype") == Some(b"Type3".as_slice());
    let base = b_nm(dict, b"BaseFont").map(|name| name.to_vec());
    let subset = base.as_deref().map(b_subset_font_name).unwrap_or(false); let mut prints = Vec::new();
    if let Ok(descriptor_obj) = dict.get(b"FontDescriptor") {
      if let Object::Dictionary(descriptor) = b_obj(doc, descriptor_obj)? {
        for key in [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"] { if let Ok(file_obj) = descriptor.get(key) {
            if let Object::Stream(stream) = b_obj(doc, file_obj)? { prints.push(b_fingerprint(stream));}}}}}
    let embedded = type3 || subset || !prints.is_empty(); if embedded { if let Some(id) = id {
        self.usage.font_keys.insert(b_font_id_key(id));}
        if subset { if let Some(name) = base.as_deref() {
          self.usage.font_keys.insert(b_key(b'n', name));}} for print in &prints {
        self.usage.font_keys.insert(b_key(b's', print));}}
      if type3 { let font_res = match dict.get(b"Resources") {
        Ok(value) => Some(b_dict(b_obj(doc, value)?)?), Err(_) => None,};
      let char_obj = b_req(dict, b"CharProcs", C::UnsupportedStructure, "Type3 font lacks CharProcs")?;
      let char_procs = b_dict(b_obj(doc, char_obj)?)?; for (_, glyph_obj) in char_procs.iter() {
        let glyph = b_stream(b_obj(doc, glyph_obj)?)?; let print = b_fingerprint(glyph);
        self.usage.streams.insert(print.clone()); self.usage.font_keys.insert(b_key(b's', &print));
        let bytes = b_decode(glyph)?; let ops = b_parse(&bytes)?; self.content(&ops, font_res, depth + 1)?;}
      for (key, value) in dict.iter() { if !matches!(key.as_slice(), b"CharProcs" | b"Resources" | b"Type" | b"Subtype") {
          self.support(value, depth + 1)?;}}} else { self.support(object, depth + 1)?;} Ok(())}
  fn content(&mut self, ops: &[Operation], res: Option<&'a Dictionary>, depth: usize,) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "content graph is too deep or cyclic");
    b_collect_text_strings(ops, &mut self.usage.strings); let doc = self.doc; for op in ops { match op.operator.as_str() {
        "Do" => { let name = b_operand_name(op)?; let value = b_resource(doc, res, b"XObject", name)?;
          self.xobject(value, res, depth + 1)?;} "Tf" => { let name = b_operand_name(op)?;
          let value = b_resource(doc, res, b"Font", name)?; self.font(value, depth + 1)?;} "gs" => {
          let name = b_operand_name(op)?; let value = b_resource(doc, res, b"ExtGState", name)?;
          self.extgstate(value, res, depth + 1)?;} "sh" => { let name = b_operand_name(op)?;
          let value = b_resource(doc, res, b"Shading", name)?; self.support(value, depth + 1)?;} "cs" | "CS" => {
          let name = b_operand_name(op)?; if !b_standard_cs(name) {
            let value = b_resource(doc, res, b"ColorSpace", name)?; self.support(value, depth + 1)?;}} "scn" | "SCN" => {
          for operand in &op.operands { if let Object::Name(name) = operand {
              let value = b_resource(doc, res, b"Pattern", name)?; self.pattern(value, res, depth + 1)?;}}}
        "BDC" | "DP" => { if op.operands.len() >= 2 { if let Some(Object::Name(name)) = op.operands.last() {
              let value = b_resource(doc, res, b"Properties", name)?; self.support(value, depth + 1)?;}}} "BI" => {
          if let Some(Object::Stream(image)) = op.operands.first() { if let Some(name) = b_inline_cs(image) {
              if !b_standard_cs(name) && !matches!(name, b"G" | b"RGB" | b"CMYK" | b"I") {
                let value = b_resource(doc, res, b"ColorSpace", name)?; self.support(value, depth + 1)?;}}}} _ => {}}}
    Ok(())}
  fn ap(&mut self, object: &'a Object, res: Option<&'a Dictionary>, depth: usize, seen: &mut BTreeSet<ObjectId>,
  ) -> Res<()> { need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "appearance graph is too deep"); let doc = self.doc;
    match b_obj(doc, object)? { Object::Stream(stream) if b_nm(&stream.dict, b"Subtype") == Some(b"Form".as_slice()) => {
        self.xobject(object, res, depth + 1)} Object::Stream(stream) => {
        self.usage.streams.insert(b_fingerprint(stream)); for (key, value) in stream.dict.iter() {
          if !matches!(key.as_slice(), b"P" | b"Kids" | b"IRT") { self.annot(value, res, depth + 1, seen)?;}} Ok(())}
      Object::Dictionary(states) => { for (_, value) in states.iter() { self.ap(value, res, depth + 1, seen)?;} Ok(())}
      _ => self.annot(object, res, depth + 1, seen),}}
  fn annot(&mut self, object: &'a Object, res: Option<&'a Dictionary>, depth: usize, seen: &mut BTreeSet<ObjectId>,
  ) -> Res<()> { need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "annotation graph is too deep"); let doc = self.doc;
    match object { Object::Reference(id) => { if !seen.insert(*id) { return Ok(());} let target = b_obj(doc, object)?;
        self.annot(target, res, depth + 1, seen)} Object::Dictionary(dict) => { for (key, value) in dict.iter() {
          if matches!(key.as_slice(), b"P" | b"Kids" | b"IRT") { continue;}
          if key.as_slice() == b"AP" {
            match b_obj(doc, value)? { Object::Dictionary(ap) => { for (_, state) in ap.iter() {
                  self.ap(state, res, depth + 1, seen)?;}} _ => self.annot(value, res, depth + 1, seen)?,}} else {
            self.annot(value, res, depth + 1, seen)?;}} Ok(())} Object::Array(items) => { for item in items {
          self.annot(item, res, depth + 1, seen)?;} Ok(())} Object::Stream(stream) => {
        self.usage.streams.insert(b_fingerprint(stream)); for (key, value) in stream.dict.iter() {
          if !matches!(key.as_slice(), b"P" | b"Kids" | b"IRT") { self.annot(value, res, depth + 1, seen)?;}} Ok(())}
      Object::String(bytes, _) => { self.usage.strings.insert(bytes.clone()); Ok(())} _ => Ok(()),}}}

fn b_expected_annots(doc: &Document, page: &Dictionary) -> Res<Vec<BExpectedAnnot>> {
  let annots = match page.get(b"Annots") { Ok(value) => match b_obj(doc, value)? { Object::Array(items) => items,
      Object::Null => return Ok(Vec::new()), _ => return fail(C::UnsupportedStructure, "Annots is not an array"),},
    Err(_) => return Ok(Vec::new()),}; let mut out = Vec::new(); for item in annots {
    let annot = b_dict(b_obj(doc, item)?)?; let Some(subtype) = b_nm(annot, b"Subtype").map(|name| name.to_vec()) else {
      return fail(C::UnsupportedStructure, "annotation lacks Subtype");}; if subtype == b"Link" || subtype == b"Popup" {
      continue;} let Ok(ap_obj) = annot.get(b"AP") else { continue }; let ap = b_dict(b_obj(doc, ap_obj)?)?;
    let Ok(n_obj) = ap.get(b"N") else { continue }; let chosen = match b_obj(doc, n_obj)? { Object::Stream(_) => n_obj,
      Object::Dictionary(states) => { let Some(name) = b_nm(annot, b"AS") else { continue };
        let Ok(value) = states.get(name) else { continue }; value} _ => continue,};
    let chosen_stream = b_stream(b_obj(doc, chosen)?)?;
    let rect_obj = b_req(annot, b"Rect", C::UnsupportedStructure, "annotation lacks Rect")?;
    let rect = b_obj(doc, rect_obj)?.clone();
    need!(UnsupportedStructure, matches!(rect, Object::Array(_)), "annotation Rect is not an array");
    out.push(BExpectedAnnot { subtype, rect, content: b_decode(chosen_stream)? });} Ok(out)}

fn b_scan_source_page(doc: &Document, page_id: ObjectId) -> Res<BSourcePage> { let page = doc.get_dictionary(page_id)
  .map_err(|_| refusal(C::MissingResource, "missing source page object"))?;
  let media = match b_inherited(doc, page_id, b"MediaBox")? { Some(value) => value.clone(),
    None => return fail(C::UnsupportedStructure, "page has no MediaBox"),};
  need!(UnsupportedStructure, matches!(media, Object::Array(_)), "MediaBox is not an array");
  let crop = b_inherited(doc, page_id, b"CropBox")?.cloned(); need!(UnsupportedStructure,
    crop.as_ref().is_none_or(|v| matches!(v, Object::Array(_))), "CropBox is not an array");
  let rotate = b_inherited(doc, page_id, b"Rotate")?.cloned(); need!(UnsupportedStructure,
    rotate.as_ref().is_none_or(|v| v.as_i64().is_ok()), "Rotate is not an integer");
  let res = match b_inherited(doc, page_id, b"Resources")? { Some(value) => Some(b_dict(b_obj(doc, value)?)?),
    None => None,}; let mut scan = SrcScan::new(doc); let mut parts = Vec::new();
  if let Ok(contents) = page.get(b"Contents") { match b_obj(doc, contents)? { Object::Stream(stream) => {
        scan.usage.streams.insert(b_fingerprint(stream)); parts.push(b_decode(stream)?);} Object::Array(items) => {
        for item in items { let stream = b_stream(b_obj(doc, item)?)?; scan.usage.streams.insert(b_fingerprint(stream));
          parts.push(b_decode(stream)?);}} Object::Null => {}
      _ => return fail(C::UnsupportedStructure, "Contents is not a stream or array"),}} let joined = b_join(&parts);
  let ops = b_parse(&joined)?; scan.content(&ops, res, 0)?; if let Ok(annots) = page.get(b"Annots") {
    if let Object::Array(items) = b_obj(doc, annots)? { let mut seen = BTreeSet::new(); for item in items {
        scan.annot(item, res, 0, &mut seen)?;}}} let expected_annots = b_expected_annots(doc, page)?; Ok(BSourcePage {
      media, crop, rotate, parts, usage: scan.usage, expected_annots,})}

struct BOutputChecker<'a> { out: &'a Document, visited: BTreeSet<ObjectId>, active: BTreeSet<ObjectId>,
  removed_streams: &'a BTreeSet<Vec<u8>>, removed_strings: &'a BTreeSet<Vec<u8>>,}

impl<'a> BOutputChecker<'a> {
  fn resolve(&self, object: &'a Object) -> Res<&'a Object> { match object {
      Object::Reference(id) => b_out_get(self.out, *id), other => Ok(other),}}
  fn begin(&mut self, object: &'a Object) -> Res<bool> { if let Object::Reference(id) = object { let id = *id;
      need!(OutputUnreadable, self.out.objects.contains_key(&id), "missing finished object");
      if !self.visited.insert(id) { return Ok(true);}} Ok(false)}
  fn claim_ref(&mut self, object: &'a Object) -> Res<()> { if let Object::Reference(id) = object { let id = *id;
      need!(OutputUnreadable, self.out.objects.contains_key(&id), "missing finished object"); self.visited.insert(id);}
    Ok(())}
  fn claim_new_ref(&mut self, object: &'a Object) -> Res<Option<ObjectId>> { if let Object::Reference(id) = object {
      let id = *id; need!(OutputUnreadable, self.out.objects.contains_key(&id), "missing finished object"); need!(
        UnexpectedObject, self.visited.insert(id), "one output object is reused where one copy was expected");
      Ok(Some(id))} else { Ok(None)}}
  fn resource_dict(&mut self, object: &'a Object) -> Res<&'a Dictionary> { self.claim_ref(object)?;
    b_dict(b_out_obj(self.out, object)?)}
  fn check_stream_fp(&mut self, stream: &Stream) -> Res<()> { need!(RemovedStreamContent,
      !self.removed_streams.contains(&b_fingerprint(stream)), "a stream used only by removed pages is still present");
    Ok(())}
  fn check_output_string(&mut self, bytes: &[u8]) -> Res<()> { need!(RemovedTextString,
      !self.removed_strings.contains(bytes), "a text string used only by removed pages is still present"); Ok(())}
  fn check_text_strings(&mut self, ops: &[Operation]) -> Res<()> { let mut strings = BTreeSet::new();
    b_collect_text_strings(ops, &mut strings); for string in &strings { self.check_output_string(string)?;} Ok(())}
  fn validate_page(&mut self, page_id: ObjectId, expected: &BSourcePage, pages_id: ObjectId,) -> Res<()> {
    let out = self.out; let page = b_dict(b_out_get(out, page_id)?)?; b_allowed(page,
      &["Type", "Parent", "MediaBox", "CropBox", "Rotate", "Resources", "Contents", "Annots"],)?;
    need!(UnexpectedEntry, b_nm(page, b"Type") == Some(b"Page".as_slice()), "page Type is missing or wrong"); need!(
      UnexpectedEntry, matches!(page.get(b"Parent"), Ok(Object::Reference(id)) if *id == pages_id),
      "page Parent does not point at the page tree");
    let media = b_req(page, b"MediaBox", C::UnexpectedEntry, "page lacks MediaBox")?; if media != &expected.media {
      return fail(C::Verification, "page MediaBox differs from the source page");}
    if page.get(b"CropBox").ok() != expected.crop.as_ref() {
      return fail(C::Verification, "page CropBox differs from the source page");}
    if page.get(b"Rotate").ok() != expected.rotate.as_ref() {
      return fail(C::Verification, "page Rotate differs from the source page");}
    if expected.parts.is_empty() {
      need!(UnexpectedEntry, page.get(b"Contents").is_err(), "page has Contents that the source page did not have");
      let res = match page.get(b"Resources") { Ok(value) => Some(self.resource_dict(value)?), Err(_) => None,};
      self.validate_ops_and_resources(&[], res, 0)?;} else {
      let contents = b_req(page, b"Contents", C::UnexpectedEntry, "kept page lacks Contents")?;
      let Object::Array(items) = contents else { return fail(C::UnexpectedEntry, "page Contents is not an array");};
      need!(Verification, items.len() == expected.parts.len(),
        "page has a different number of content streams than the source");
      let mut out_parts = Vec::with_capacity(items.len()); for item in items {
        out_parts.push(self.validate_page_content_stream(item)?);}
      for (out_part, source_part) in out_parts.iter().zip(expected.parts.iter()) {
        need!(Verification, out_part == source_part, "page content differs from the source page");}
      let joined = b_join(&out_parts); let ops = b_parse(&joined)?; let res = match page.get(b"Resources") {
        Ok(value) => Some(self.resource_dict(value)?), Err(_) => None,}; self.validate_ops_and_resources(&ops, res, 0)?;}
    if expected.expected_annots.is_empty() { need!(UnexpectedEntry, page.get(b"Annots").is_err(),
        "page has annotations that should have been dropped");} else {
      let annots = b_req(page, b"Annots", C::UnexpectedEntry, "kept page lacks expected annotations")?;
      let Object::Array(items) = annots else { return fail(C::UnexpectedEntry, "page Annots is not an array");}; need!(
        Verification, items.len() == expected.expected_annots.len(), "page annotation count differs from the source");
      for (item, want) in items.iter().zip(expected.expected_annots.iter()) { self.validate_annotation(item, want)?;}}
    Ok(())}
  fn validate_page_content_stream(&mut self, object: &'a Object) -> Res<Vec<u8>> { need!(UnexpectedStructure,
      self.claim_new_ref(object)?.is_some(), "page content entry is not an indirect stream");
    let stream = b_stream(b_out_obj(self.out, object)?)?; b_allowed(&stream.dict, &["Length"])?;
    self.check_stream_fp(stream)?; b_decode(stream)}
  fn validate_annotation(&mut self, object: &'a Object, expected: &BExpectedAnnot) -> Res<()> { need!(UnexpectedStructure,
      self.claim_new_ref(object)?.is_some(), "annotation is not an indirect dictionary");
    let dict = b_dict(b_out_obj(self.out, object)?)?;
    b_allowed(dict, &["AP", "AS", "C", "F", "Rect", "Subtype", "Type"])?;
    need!(UnexpectedEntry, b_nm(dict, b"Type") == Some(b"Annot".as_slice()), "annotation Type is missing or wrong");
    let subtype = b_nm(dict, b"Subtype"); need!(UnexpectedEntry, subtype.is_some(), "annotation lacks Subtype");
    if subtype != Some(expected.subtype.as_slice()) {
      return fail(C::Verification, "annotation Subtype differs from the source");}
    let rect = b_req(dict, b"Rect", C::UnexpectedEntry, "annotation lacks Rect")?; if rect != &expected.rect {
      return fail(C::Verification, "annotation Rect differs from the source");}
    let ap_obj = b_req(dict, b"AP", C::UnexpectedEntry, "annotation lacks AP")?;
    let Object::Dictionary(ap) = ap_obj else { return fail(C::UnexpectedEntry, "annotation AP is not a dictionary");};
    need!(UnexpectedEntry, ap.len() == 1 && ap.get(b"N").is_ok(), "annotation AP has more than the normal appearance");
    let normal = b_req(ap, b"N", C::UnexpectedEntry, "annotation AP lacks N")?;
    let content = self.validate_form_object(normal, 1)?; if content != expected.content {
      return fail(C::Verification, "annotation appearance differs from the source");} for (key, value) in dict.iter() {
      if matches!(key.as_slice(), b"AS" | b"C" | b"F") { self.validate_support(value, 1)?;}} Ok(())}
  fn validate_ops_and_resources(&mut self, ops: &[Operation], resources: Option<&'a Dictionary>, depth: usize,
  ) -> Res<()> { self.check_text_strings(ops)?; let used = b_collect_used(ops)?; match resources {
      Some(dict) => self.validate_resources_dict(dict, &used, depth), None => { need!(MissingResource, !used.has_any(),
          "content uses resources but the dictionary is absent"); Ok(())}}}
  fn validate_resources_dict(&mut self, resources: &'a Dictionary, used: &BUsedNames, depth: usize,) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "resource chain is too deep"); need!(UnexpectedEntry,
      resources.iter().next().is_some(), "output contains an empty resource dictionary");
    for (key, _) in resources.iter() { need!(UnexpectedEntry, B_CATS.contains(&key.as_slice()),
        "unexpected resource category");} for (index, cat) in B_CATS.iter().enumerate() { match resources.get(cat) {
        Ok(category_obj) => { let category = self.resource_dict(category_obj)?; let names = &used.0[index];
          let actual: BTreeSet<Vec<u8>> = category.iter().map(|(key, _)| key.clone()).collect(); if &actual != names {
            let missing = names.iter().any(|name| !actual.contains(name));
            let code = if missing { C::MissingResource } else { C::UnusedResource };
            return fail(code, "resource category does not match the content");} for name in names { let value = category
            .get(name.as_slice()).map_err(|_| refusal(C::MissingResource, "named resource is missing"))?; match index {
              B_FONT => self.validate_font(value, depth + 1)?, B_XOBJ => self.validate_xobject(value, depth + 1)?,
              B_PAT => self.validate_pattern(value, depth + 1)?, B_SHADE => self.validate_shading(value, depth + 1)?,
              B_GS => self.validate_extgstate(value, depth + 1)?, B_CS => self.validate_support(value, depth + 1)?,
              B_PROP => self.validate_property(value, depth + 1)?, _ => {}}}} Err(_) => { need!(MissingResource,
            used.0[index].is_empty(), "resource category is absent");}}} Ok(())}
  fn validate_font(&mut self, object: &'a Object, depth: usize) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "font chain is too deep"); if self.begin(object)? { return Ok(());}
    let resolved = self.resolve(object)?; let dict = b_dict(resolved)?;
    let type3 = b_nm(dict, b"Subtype") == Some(b"Type3".as_slice()); if !type3 {
      need!(UnexpectedEntry, b_nm(dict, b"Subtype").is_some(), "font lacks Subtype"); for (_, value) in dict.iter() {
        self.validate_support(value, depth + 1)?;} return Ok(());} b_allowed(dict, &[
        "Type", "Subtype", "Name", "FontBBox", "FontMatrix", "Encoding",
        "FirstChar", "LastChar", "Widths", "FontDescriptor", "ToUnicode", "CharProcs", "Resources",],)?;
    let char_obj = b_req(dict, b"CharProcs", C::UnexpectedEntry, "Type3 font lacks CharProcs")?;
    let char_procs = self.resource_dict(char_obj)?; let mut glyph_used = BUsedNames::default();
    for (_, glyph_obj) in char_procs.iter() { self.claim_ref(glyph_obj)?;
      let stream = b_stream(self.resolve(glyph_obj)?)?; b_allowed(&stream.dict, &["Length"])?;
      self.check_stream_fp(stream)?; let bytes = b_decode(stream)?; let ops = b_parse(&bytes)?;
      self.check_text_strings(&ops)?; glyph_used.merge(b_collect_used(&ops)?);} for (key, value) in dict.iter() {
      if !matches!(key.as_slice(), b"CharProcs" | b"Resources") { self.validate_support(value, depth + 1)?;}}
    match dict.get(b"Resources") { Ok(value) => { let res = self.resource_dict(value)?;
        self.validate_resources_dict(res, &glyph_used, depth + 1)?;} Err(_) => { need!(MissingResource,
          !glyph_used.has_any(), "Type3 glyphs use resources but the font has none");}} Ok(())}
  fn validate_xobject(&mut self, object: &'a Object, depth: usize) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "XObject chain is too deep"); let resolved = self.resolve(object)?;
    let stream = b_stream(resolved)?; let subtype = b_nm(&stream.dict, b"Subtype").map(|name| name.to_vec());
    if subtype.as_deref() == Some(b"Form".as_slice()) { self.validate_form_object(object, depth)?; Ok(())
    } else if subtype.as_deref() == Some(b"Image".as_slice()) { if self.begin(object)? { return Ok(());}
      self.validate_image_body(stream, depth)} else { fail(C::UnexpectedEntry, "XObject is neither Form nor Image")}}
  fn validate_form_object(&mut self, object: &'a Object, depth: usize) -> Res<Vec<u8>> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "form chain is too deep or cyclic"); self.claim_ref(object)?;
    let resolved = self.resolve(object)?; let stream = b_stream(resolved)?; self.validate_form_stream(stream, depth)}
  fn validate_form_stream(&mut self, stream: &'a Stream, depth: usize) -> Res<Vec<u8>> { b_allowed(&stream.dict,
      &["Type", "Subtype", "FormType", "BBox", "Matrix", "Group", "Resources", "Length"],)?; need!(UnexpectedEntry,
      b_nm(&stream.dict, b"Type") == Some(b"XObject".as_slice()), "form Type is missing or wrong"); need!(UnexpectedEntry,
      b_nm(&stream.dict, b"Subtype") == Some(b"Form".as_slice()), "form Subtype is missing or wrong");
    let bbox = b_req(&stream.dict, b"BBox", C::UnexpectedEntry, "form lacks BBox")?;
    need!(UnexpectedEntry, matches!(bbox, Object::Array(_)), "form BBox is not an array"); self.check_stream_fp(stream)?;
    let bytes = b_decode(stream)?; for (key, value) in stream.dict.iter() { match key.as_slice() {
        b"Type" | b"Subtype" | b"FormType" | b"BBox" | b"Matrix" | b"Group" => { self.validate_support(value, depth + 1)?;
        } b"Resources" | b"Length" => {} _ => return fail(C::UnexpectedEntry, "unexpected form entry"),}}
    let ops = b_parse(&bytes)?; let res = match stream.dict.get(b"Resources") {
      Ok(value) => Some(self.resource_dict(value)?), Err(_) => None,};
    self.validate_ops_and_resources(&ops, res, depth + 1)?; Ok(bytes)}
  fn validate_image_body(&mut self, stream: &'a Stream, depth: usize) -> Res<()> { b_allowed(&stream.dict, &[
        "Type", "Subtype", "Width", "Height", "BitsPerComponent", "ColorSpace",
        "Decode", "DecodeParms", "Filter", "Intent", "Interpolate", "ImageMask", "Mask", "SMask", "Alternates", "Length",
      ],)?; need!(UnexpectedEntry, b_nm(&stream.dict, b"Subtype") == Some(b"Image".as_slice()),
      "image Subtype is missing or wrong"); need!(UnexpectedEntry,
      b_int(&stream.dict, b"Width").is_some() && b_int(&stream.dict, b"Height").is_some(), "image lacks Width or Height");
    self.check_stream_fp(stream)?; for (_, value) in stream.dict.iter() { self.validate_support(value, depth + 1)?;}
    Ok(())}
  fn validate_pattern(&mut self, object: &'a Object, depth: usize) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "pattern chain is too deep"); if self.begin(object)? { return Ok(());}
    let resolved = self.resolve(object)?; match resolved { Object::Stream(stream) => { b_allowed(&stream.dict, &[
            "Type", "PatternType", "PaintType", "TilingType", "BBox", "XStep", "YStep", "Matrix", "Resources", "Length",],
        )?; need!(UnexpectedEntry, b_nm(&stream.dict, b"Type") == Some(b"Pattern".as_slice()),
          "pattern Type is missing or wrong"); need!(UnexpectedEntry, b_int(&stream.dict, b"PatternType") == Some(1),
          "tiling pattern has the wrong PatternType"); self.check_stream_fp(stream)?; let bytes = b_decode(stream)?;
        for (key, value) in stream.dict.iter() { if !matches!(key.as_slice(), b"Resources" | b"Length") {
            self.validate_support(value, depth + 1)?;}} let ops = b_parse(&bytes)?;
        let res = match stream.dict.get(b"Resources") { Ok(value) => Some(self.resource_dict(value)?), Err(_) => None,};
        self.validate_ops_and_resources(&ops, res, depth + 1)} Object::Dictionary(dict) => {
        b_allowed(dict, &["Type", "PatternType", "Shading", "Matrix", "ExtGState"])?; need!(UnexpectedEntry,
          b_nm(dict, b"Type") == Some(b"Pattern".as_slice()), "pattern Type is missing or wrong"); need!(UnexpectedEntry,
          b_int(dict, b"PatternType") == Some(2), "shading pattern has the wrong PatternType");
        let shading = b_req(dict, b"Shading", C::UnexpectedEntry, "shading pattern lacks Shading")?;
        self.validate_shading(shading, depth + 1)?; if let Ok(value) = dict.get(b"ExtGState") {
          self.validate_extgstate(value, depth + 1)?;}
        if let Ok(value) = dict.get(b"Matrix") {
          self.validate_support(value, depth + 1)?;} Ok(())}
      _ => fail(C::UnexpectedStructure, "pattern is not a stream or dictionary"),}}
  fn validate_shading(&mut self, object: &'a Object, depth: usize) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "shading chain is too deep"); if self.begin(object)? { return Ok(());}
    let resolved = self.resolve(object)?; let keys = [
      "Type", "ShadingType", "ColorSpace", "Background", "BBox", "AntiAlias", "Coords", "Domain", "Function", "Extend",];
    match resolved { Object::Dictionary(dict) => { b_allowed(dict, &keys)?; need!(UnexpectedEntry,
          b_int(dict, b"ShadingType").is_some(), "shading lacks ShadingType"); for (_, value) in dict.iter() {
          self.validate_support(value, depth + 1)?;} Ok(())} Object::Stream(stream) => {
        let mut stream_keys = keys.to_vec(); stream_keys.extend(["Filter", "DecodeParms", "Length"]);
        b_allowed(&stream.dict, &stream_keys)?; need!(UnexpectedEntry, b_int(&stream.dict, b"ShadingType").is_some(),
          "shading lacks ShadingType"); self.check_stream_fp(stream)?; for (_, value) in stream.dict.iter() {
          self.validate_support(value, depth + 1)?;} Ok(())}
      _ => fail(C::UnexpectedStructure, "shading is not a dictionary or stream"),}}
  fn validate_extgstate(&mut self, object: &'a Object, depth: usize) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "graphics state chain is too deep"); if self.begin(object)? {
      return Ok(());} let dict = b_dict(self.resolve(object)?)?; for (key, value) in dict.iter() { match key.as_slice() {
        b"SMask" => match self.resolve(value)? { Object::Name(_) => self.validate_support(value, depth + 1)?,
          Object::Dictionary(mask) => { b_allowed(mask, &["S", "BC", "TR", "G"])?;
            let g = b_req(mask, b"G", C::UnexpectedEntry, "soft mask lacks G")?; self.validate_form_object(g, depth + 1)?;
            for (mask_key, mask_value) in mask.iter() { if mask_key.as_slice() != b"G" {
                self.validate_support(mask_value, depth + 1)?;}}}
          _ => return fail(C::UnexpectedStructure, "soft mask has an unknown form"),}, b"Font" => {
          let array = self.resolve(value)?; let Object::Array(items) = array else {
            return fail(C::UnexpectedStructure, "ExtGState Font is not an array");}; need!(UnexpectedStructure,
            items.len() == 2, "ExtGState Font array has the wrong size"); self.validate_font(&items[0], depth + 1)?;
          self.validate_support(&items[1], depth + 1)?;} _ => self.validate_support(value, depth + 1)?,}} Ok(())}
  fn validate_property(&mut self, object: &'a Object, depth: usize) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "marked content property chain is too deep"); if self.begin(object)? {
      return Ok(());} let dict = b_dict(self.resolve(object)?)?;
    b_allowed(dict, &["MCID", "ActualText", "Alt", "E", "Lang"])?; for (_, value) in dict.iter() {
      self.validate_support(value, depth + 1)?;} Ok(())}
  fn validate_support(&mut self, object: &'a Object, depth: usize) -> Res<()> {
    need!(TooDeepOrCyclic, depth <= MAX_DEPTH, "support graph is too deep or cyclic"); match object {
      Object::Reference(id) => { let id = *id; need!(OutputUnreadable, self.out.objects.contains_key(&id),
          "missing finished object"); need!(TooDeepOrCyclic, !self.active.contains(&id), "support graph forms a loop");
        if self.visited.contains(&id) { return Ok(());} self.visited.insert(id); self.active.insert(id);
        let target = b_out_get(self.out, id)?; let result = self.validate_support_body(target, depth + 1);
        self.active.remove(&id); result} other => self.validate_support_body(other, depth + 1),}}
  fn validate_support_body(&mut self, object: &'a Object, depth: usize) -> Res<()> { match object {
      Object::Dictionary(dict) => { for (_, value) in dict.iter() { self.validate_support(value, depth + 1)?;} Ok(())}
      Object::Array(items) => { for item in items { self.validate_support(item, depth + 1)?;} Ok(())}
      Object::Stream(stream) => self.validate_support_stream(stream, depth),
      Object::String(bytes, _) => self.check_output_string(bytes), _ => Ok(()),}}
  fn validate_support_stream(&mut self, stream: &'a Stream, depth: usize) -> Res<()> {
    if let Some(name) = b_nm(&stream.dict, b"Type") { need!(UnexpectedEntry, name != b"ObjStm" && name != b"XRef",
        "object or cross-reference stream survived");} self.check_stream_fp(stream)?;
    for (_, value) in stream.dict.iter() { self.validate_support(value, depth + 1)?;} Ok(())}}

fn check_finished(source: &[u8], output: &[u8], keep: &[usize]) -> Res<()> {
  let opts = || LoadOptions { strict: true, ..LoadOptions::default() };
  let source_doc = Document::load_mem_with_options(source, opts())
  .map_err(|_| refusal(C::DamagedSource, "source no longer loads strictly during checking"))?;
  let encrypted = |doc: &Document| { doc.is_encrypted() || doc.was_encrypted() || doc.trailer.get(b"Encrypt").is_ok()};
  if encrypted(&source_doc) { return fail(C::EncryptedSource, "the source is encrypted");}
  if source_doc.xref_recovery.is_some() { return fail(C::DamagedSource, "the source needed cross-reference repair");}
  let out = Document::load_mem_with_options(output, opts())
  .map_err(|_| refusal(C::OutputUnreadable, "finished PDF does not load strictly"))?; let fresh = !encrypted(&out)
  && out.xref_recovery.is_none() && out.revision_count() == 1 && out.xref_section_count == 1
  && matches!(out.reference_table.cross_reference_type, XrefType::CrossReferenceTable);
  need!(Verification, fresh, "finished PDF is not one fresh plain revision");
  let source_ids: Vec<ObjectId> = source_doc.get_pages().values().copied().collect();
  let mut infos = Vec::with_capacity(source_ids.len()); for &id in &source_ids {
    infos.push(b_scan_source_page(&source_doc, id)?);} let mut selected = BTreeSet::new(); for &index in keep { need!(
      PageOutOfRange, index < source_ids.len(), "page index is outside the source during checking");
    selected.insert(index);} let mut kept_streams = BTreeSet::new(); let mut kept_strings = BTreeSet::new();
  let mut kept_fonts = BTreeSet::new(); let mut removed_streams = BTreeSet::new();
  let mut removed_strings = BTreeSet::new(); let mut removed_fonts = BTreeSet::new();
  for (index, info) in infos.iter().enumerate() { let (streams, strings, fonts) = if selected.contains(&index) {
      (&mut kept_streams, &mut kept_strings, &mut kept_fonts)} else {
      (&mut removed_streams, &mut removed_strings, &mut removed_fonts)};
    streams.extend(info.usage.streams.iter().cloned()); strings.extend(info.usage.strings.iter().cloned());
    fonts.extend(info.usage.font_keys.iter().cloned());} let removed_only_streams: BTreeSet<Vec<u8>> =
  removed_streams.difference(&kept_streams).cloned().collect(); let removed_only_strings: BTreeSet<Vec<u8>> =
  removed_strings.difference(&kept_strings).cloned().collect(); need!(SharedEmbeddedFont,
    kept_fonts.intersection(&removed_fonts).next().is_none(),
    "an embedded, Type 3 or subset font is shared by kept and removed pages");
  let selected_infos: Vec<&BSourcePage> = keep.iter().map(|&index| &infos[index]).collect();
  let trailer_keys: BTreeSet<Vec<u8>> = out.trailer.iter().map(|(key, _)| key.clone()).collect();
  let allowed_trailer: BTreeSet<Vec<u8>> = [b"Root".to_vec(), b"Size".to_vec()].into_iter().collect(); need!(
    UnexpectedEntry, trailer_keys == allowed_trailer, "finished trailer has entries beside Root and Size");
  let root_id = match out.trailer.get(b"Root").ok() { Some(Object::Reference(id)) => *id,
    _ => return fail(C::UnexpectedStructure, "finished trailer Root is not an indirect object"),};
  let mut checker = BOutputChecker { out: &out, visited: BTreeSet::new(), active: BTreeSet::new(),
    removed_streams: &removed_only_streams, removed_strings: &removed_only_strings,}; checker.visited.insert(root_id);
  let catalog = b_dict(b_out_get(&out, root_id)?)?; b_allowed(catalog, &["Type", "Pages"])?; need!(UnexpectedEntry,
    b_nm(catalog, b"Type") == Some(b"Catalog".as_slice()), "finished Catalog Type is missing or wrong");
  let pages_id = match catalog.get(b"Pages").ok() { Some(Object::Reference(id)) => *id,
    _ => return fail(C::UnexpectedStructure, "finished Catalog Pages is not an indirect object"),};
  checker.visited.insert(pages_id); let pages = b_dict(b_out_get(&out, pages_id)?)?;
  b_allowed(pages, &["Type", "Kids", "Count"])?; need!(UnexpectedEntry, b_nm(pages, b"Type") == Some(b"Pages".as_slice()),
    "finished Pages Type is missing or wrong"); need!(Verification, b_int(pages, b"Count") == Some(keep.len() as i64),
    "finished Pages Count does not match the requested pages"); let kids = match pages.get(b"Kids").ok() {
    Some(Object::Array(kids)) => kids, _ => return fail(C::UnexpectedStructure, "finished Pages Kids is not an array"),};
  need!(Verification, kids.len() == keep.len(), "finished Pages Kids has the wrong length");
  let mut page_ids = Vec::with_capacity(kids.len()); for (kid, expected) in kids.iter().zip(selected_infos.iter()) {
    let Object::Reference(id) = kid else {
      return fail(C::UnexpectedStructure, "finished page kid is not an indirect object");}; checker.claim_new_ref(kid)?;
    page_ids.push(*id); checker.validate_page(*id, expected, pages_id)?;}
  let finished_pages: Vec<ObjectId> = out.get_pages().values().copied().collect(); need!(Verification,
    finished_pages == page_ids, "finished page order differs from the requested order"); for id in out.objects.keys() {
    need!(UnexpectedObject, checker.visited.contains(id), "finished object is not reached from a kept page");} Ok(())}
}
pub use inner::{clean_pdf, clean_pdf_file, CleanRefusal, CleanRefusalCode, CleanResult};
