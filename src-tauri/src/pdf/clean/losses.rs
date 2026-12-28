//! What a fresh file would lose from a source PDF.

use super::{check_cancel, Res, MAX_DEPTH};
use lopdf::{Dictionary, Document, Object, ObjectId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

/// Parts of a PDF that a fresh copy does not carry over.
/// The names match the PDF screens contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PdfLoss {
    Signature,
    FilledFields,
    FormFields,
    Attachments,
    Notes,
    Bookmarks,
    JumpLinks,
    Tags,
    Password,
}

impl PdfLoss {
    pub const ALL: [PdfLoss; 9] = [
        PdfLoss::Signature,
        PdfLoss::FilledFields,
        PdfLoss::FormFields,
        PdfLoss::Attachments,
        PdfLoss::Notes,
        PdfLoss::Bookmarks,
        PdfLoss::JumpLinks,
        PdfLoss::Tags,
        PdfLoss::Password,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PdfLoss::Signature => "signature",
            PdfLoss::FilledFields => "filledFields",
            PdfLoss::FormFields => "formFields",
            PdfLoss::Attachments => "attachments",
            PdfLoss::Notes => "notes",
            PdfLoss::Bookmarks => "bookmarks",
            PdfLoss::JumpLinks => "jumpLinks",
            PdfLoss::Tags => "tags",
            PdfLoss::Password => "password",
        }
    }
}

#[derive(Default)]
struct Found {
    signature: bool,
    filled_fields: bool,
    form_fields: bool,
    attachments: bool,
    notes: bool,
    bookmarks: bool,
    jump_links: bool,
    tags: bool,
    password: bool,
}

impl Found {
    fn into_losses(self) -> Vec<PdfLoss> {
        let mut out = Vec::new();
        if self.signature {
            out.push(PdfLoss::Signature);
        }
        if self.filled_fields {
            out.push(PdfLoss::FilledFields);
        }
        if self.form_fields {
            out.push(PdfLoss::FormFields);
        }
        if self.attachments {
            out.push(PdfLoss::Attachments);
        }
        if self.notes {
            out.push(PdfLoss::Notes);
        }
        if self.bookmarks {
            out.push(PdfLoss::Bookmarks);
        }
        if self.jump_links {
            out.push(PdfLoss::JumpLinks);
        }
        if self.tags {
            out.push(PdfLoss::Tags);
        }
        if self.password {
            out.push(PdfLoss::Password);
        }
        out
    }
}

fn resolve<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Object> {
    let mut current = object;
    for _ in 0..MAX_DEPTH {
        match current {
            Object::Reference(id) => current = doc.get_object(*id).ok()?,
            other => return Some(other),
        }
    }
    None
}

fn dict_of<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Dictionary> {
    resolve(doc, object)?.as_dict().ok()
}

fn array_of<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Vec<Object>> {
    resolve(doc, object)?.as_array().ok()
}

fn name_of<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a [u8]> {
    resolve(doc, object)?.as_name().ok()
}

fn bool_of(doc: &Document, object: &Object) -> Option<bool> {
    resolve(doc, object)?.as_bool().ok()
}

fn string_of<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a [u8]> {
    match resolve(doc, object)? {
        Object::String(bytes, _) => Some(bytes),
        _ => None,
    }
}

fn collect_reachable(
    doc: &Document,
    object: &Object,
    seen: &mut BTreeSet<ObjectId>,
    depth: usize,
    cancel: Option<&AtomicBool>,
) -> Res<()> {
    check_cancel(cancel)?;
    if depth > MAX_DEPTH {
        return Ok(());
    }
    match object {
        Object::Reference(id) => {
            if seen.insert(*id) {
                if let Ok(target) = doc.get_object(*id) {
                    collect_reachable(doc, target, seen, depth + 1, cancel)?;
                }
            }
        }
        Object::Array(items) => {
            for item in items {
                collect_reachable(doc, item, seen, depth + 1, cancel)?;
            }
        }
        Object::Dictionary(dict) => {
            for (_, value) in dict.iter() {
                collect_reachable(doc, value, seen, depth + 1, cancel)?;
            }
        }
        Object::Stream(stream) => {
            for (_, value) in stream.dict.iter() {
                collect_reachable(doc, value, seen, depth + 1, cancel)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn generic_dict(doc: &Document, dict: &Dictionary, found: &mut Found) {
    let object_type = dict.get(b"Type").ok().and_then(|value| name_of(doc, value));
    let subtype = dict
        .get(b"Subtype")
        .ok()
        .and_then(|value| name_of(doc, value));
    if object_type == Some(b"Sig".as_slice()) {
        found.signature = true;
    }
    if dict.get(b"ByteRange").is_ok()
        && (dict.get(b"Contents").is_ok() || object_type == Some(b"Sig".as_slice()))
    {
        found.signature = true;
    }
    if let Some(field_type) = dict.get(b"FT").ok().and_then(|value| name_of(doc, value)) {
        found.form_fields = true;
        if field_type == b"Sig" {
            found.signature = true;
        }
    }
    if subtype == Some(b"Widget".as_slice()) {
        found.form_fields = true;
    }
    if object_type == Some(b"EmbeddedFile".as_slice()) {
        found.attachments = true;
    }
    if subtype == Some(b"FileAttachment".as_slice()) {
        found.attachments = true;
    }
    if let Some(ef) = dict.get(b"EF").ok().and_then(|value| dict_of(doc, value)) {
        if !ef.is_empty() {
            found.attachments = true;
        }
    }
    if let Some(af) = dict.get(b"AF").ok().and_then(|value| array_of(doc, value)) {
        if !af.is_empty() {
            found.attachments = true;
        }
    }
}

fn name_tree_has_entries(
    doc: &Document,
    object: &Object,
    depth: usize,
    cancel: Option<&AtomicBool>,
) -> Res<bool> {
    check_cancel(cancel)?;
    if depth > MAX_DEPTH {
        return Ok(false);
    }
    let Some(dict) = dict_of(doc, object) else {
        return Ok(false);
    };
    if let Some(names) = dict
        .get(b"Names")
        .ok()
        .and_then(|value| array_of(doc, value))
    {
        if !names.is_empty() {
            return Ok(true);
        }
    }
    if let Some(kids) = dict
        .get(b"Kids")
        .ok()
        .and_then(|value| array_of(doc, value))
    {
        for kid in kids {
            if name_tree_has_entries(doc, kid, depth + 1, cancel)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn pdf_has_text(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .any(|byte| !matches!(byte, 0 | 9 | 10 | 12 | 13 | 32))
}

fn is_filled_value(doc: &Document, object: &Object, cancel: Option<&AtomicBool>) -> Res<bool> {
    check_cancel(cancel)?;
    let Some(value) = resolve(doc, object) else {
        return Ok(false);
    };
    match value {
        Object::Null => Ok(false),
        Object::String(bytes, _) => Ok(pdf_has_text(bytes)),
        Object::Name(name) => Ok(name != b"Off"),
        Object::Array(items) => {
            for item in items {
                if is_filled_value(doc, item, cancel)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Object::Dictionary(dict) => Ok(!dict.is_empty()),
        Object::Boolean(value) => Ok(*value),
        Object::Integer(value) => Ok(*value != 0),
        Object::Real(value) => Ok(*value != 0.0),
        _ => Ok(false),
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_field(
    doc: &Document,
    object: &Object,
    inherited_ft: Option<Vec<u8>>,
    inherited_v: Option<Object>,
    seen: &mut BTreeSet<ObjectId>,
    depth: usize,
    found: &mut Found,
    cancel: Option<&AtomicBool>,
) -> Res<()> {
    check_cancel(cancel)?;
    if depth > MAX_DEPTH {
        return Ok(());
    }
    if let Object::Reference(id) = object {
        if !seen.insert(*id) {
            return Ok(());
        }
    }
    let Some(dict) = dict_of(doc, object) else {
        return Ok(());
    };
    found.form_fields = true;
    let field_type = dict
        .get(b"FT")
        .ok()
        .and_then(|value| name_of(doc, value).map(|name| name.to_vec()))
        .or(inherited_ft);
    let value = dict.get(b"V").ok().cloned().or(inherited_v);
    if field_type.as_deref() == Some(b"Sig".as_slice()) {
        found.signature = true;
    } else if let Some(value) = value.as_ref() {
        if is_filled_value(doc, value, cancel)? {
            found.filled_fields = true;
        }
    }
    if let Some(kids) = dict
        .get(b"Kids")
        .ok()
        .and_then(|value| array_of(doc, value))
    {
        for kid in kids {
            walk_field(
                doc,
                kid,
                field_type.clone(),
                value.clone(),
                seen,
                depth + 1,
                found,
                cancel,
            )?;
        }
    }
    Ok(())
}

fn inspect_standalone_widget(
    doc: &Document,
    object: &Object,
    seen: &mut BTreeSet<ObjectId>,
    found: &mut Found,
    cancel: Option<&AtomicBool>,
) -> Res<()> {
    check_cancel(cancel)?;
    if let Object::Reference(id) = object {
        if !seen.insert(*id) {
            return Ok(());
        }
    }
    let Some(mut dict) = dict_of(doc, object) else {
        return Ok(());
    };
    found.form_fields = true;
    let mut field_type = None;
    let mut value = None;
    let mut visited = BTreeSet::new();
    for _ in 0..MAX_DEPTH {
        check_cancel(cancel)?;
        if let Some(ft) = dict.get(b"FT").ok().and_then(|item| name_of(doc, item)) {
            if field_type.is_none() {
                field_type = Some(ft.to_vec());
            }
        }
        if value.is_none() {
            if let Ok(item) = dict.get(b"V") {
                value = Some(item.clone());
            }
        }
        let Ok(parent) = dict.get(b"Parent") else {
            break;
        };
        let Some(parent_id) = parent.as_reference().ok() else {
            break;
        };
        if !visited.insert(parent_id) {
            break;
        }
        seen.insert(parent_id);
        let Ok(parent_dict) = doc.get_dictionary(parent_id) else {
            break;
        };
        dict = parent_dict;
    }
    if field_type.as_deref() == Some(b"Sig".as_slice()) {
        found.signature = true;
    } else if let Some(value) = value.as_ref() {
        if is_filled_value(doc, value, cancel)? {
            found.filled_fields = true;
        }
    }
    Ok(())
}

fn note_subtype(subtype: Option<&[u8]>) -> bool {
    matches!(
        subtype,
        Some(
            b"Text"
                | b"FreeText"
                | b"Popup"
                | b"Line"
                | b"Square"
                | b"Circle"
                | b"Polygon"
                | b"PolyLine"
                | b"Highlight"
                | b"Underline"
                | b"Squiggly"
                | b"StrikeOut"
                | b"Stamp"
                | b"Caret"
                | b"Ink"
        )
    )
}

fn is_note_annotation(doc: &Document, dict: &Dictionary, subtype: Option<&[u8]>) -> bool {
    if note_subtype(subtype) {
        return true;
    }
    if matches!(subtype, Some(b"Link" | b"Widget" | b"FileAttachment")) {
        return false;
    }
    dict.get(b"Contents")
        .ok()
        .and_then(|value| string_of(doc, value))
        .is_some_and(pdf_has_text)
}

fn is_jump_link(doc: &Document, dict: &Dictionary) -> bool {
    if let Ok(dest) = dict.get(b"Dest") {
        if resolve(doc, dest).is_some_and(|value| !matches!(value, Object::Null)) {
            return true;
        }
    }
    if let Some(action) = dict.get(b"A").ok().and_then(|value| dict_of(doc, value)) {
        if let Some(action_type) = action.get(b"S").ok().and_then(|value| name_of(doc, value)) {
            if matches!(action_type, b"GoTo" | b"GoToR" | b"GoToE") {
                return true;
            }
        }
    }
    false
}

fn inspect_catalog(
    doc: &Document,
    catalog: &Dictionary,
    found: &mut Found,
    cancel: Option<&AtomicBool>,
) -> Res<()> {
    check_cancel(cancel)?;
    if let Some(names) = catalog
        .get(b"Names")
        .ok()
        .and_then(|value| dict_of(doc, value))
    {
        if let Ok(embedded) = names.get(b"EmbeddedFiles") {
            if name_tree_has_entries(doc, embedded, 0, cancel)? {
                found.attachments = true;
            }
        }
    }
    if let Some(outlines) = catalog
        .get(b"Outlines")
        .ok()
        .and_then(|value| dict_of(doc, value))
    {
        if outlines
            .get(b"First")
            .ok()
            .and_then(|value| resolve(doc, value))
            .is_some_and(|value| matches!(value, Object::Dictionary(_)))
        {
            found.bookmarks = true;
        }
    }
    if let Some(mark_info) = catalog
        .get(b"MarkInfo")
        .ok()
        .and_then(|value| dict_of(doc, value))
    {
        if mark_info
            .get(b"Marked")
            .ok()
            .and_then(|value| bool_of(doc, value))
            == Some(true)
        {
            found.tags = true;
        }
    }
    if let Some(struct_root) = catalog
        .get(b"StructTreeRoot")
        .ok()
        .and_then(|value| resolve(doc, value))
    {
        if matches!(struct_root, Object::Dictionary(_)) {
            found.tags = true;
        }
    }
    Ok(())
}

fn inspect_fields_and_pages(
    doc: &Document,
    catalog: &Dictionary,
    found: &mut Found,
    cancel: Option<&AtomicBool>,
) -> Res<()> {
    check_cancel(cancel)?;
    let mut seen = BTreeSet::new();
    if let Some(acroform) = catalog
        .get(b"AcroForm")
        .ok()
        .and_then(|value| dict_of(doc, value))
    {
        if let Some(fields) = acroform
            .get(b"Fields")
            .ok()
            .and_then(|value| array_of(doc, value))
        {
            for field in fields {
                walk_field(doc, field, None, None, &mut seen, 0, found, cancel)?;
            }
        }
    }
    let pages = doc.get_pages();
    for page_id in pages.values() {
        check_cancel(cancel)?;
        let Ok(page) = doc.get_dictionary(*page_id) else {
            continue;
        };
        let Some(annots) = page
            .get(b"Annots")
            .ok()
            .and_then(|value| array_of(doc, value))
        else {
            continue;
        };
        for item in annots {
            check_cancel(cancel)?;
            let Some(dict) = dict_of(doc, item) else {
                continue;
            };
            let subtype = dict
                .get(b"Subtype")
                .ok()
                .and_then(|value| name_of(doc, value));
            match subtype {
                Some(b"Widget") => inspect_standalone_widget(doc, item, &mut seen, found, cancel)?,
                Some(b"Link") => {
                    if is_jump_link(doc, dict) {
                        found.jump_links = true;
                    }
                }
                Some(b"FileAttachment") => found.attachments = true,
                _ => {}
            }
            if is_note_annotation(doc, dict, subtype) {
                found.notes = true;
            }
        }
    }
    Ok(())
}

pub(super) fn detect_checked(doc: &Document, cancel: Option<&AtomicBool>) -> Res<Vec<PdfLoss>> {
    check_cancel(cancel)?;
    let mut found = Found {
        password: doc.was_encrypted() || doc.trailer.get(b"Encrypt").is_ok(),
        ..Found::default()
    };
    let mut reachable = BTreeSet::new();
    if let Ok(root) = doc.trailer.get(b"Root") {
        collect_reachable(doc, root, &mut reachable, 0, cancel)?;
    }
    for id in &reachable {
        check_cancel(cancel)?;
        let Ok(object) = doc.get_object(*id) else {
            continue;
        };
        let dict = match object {
            Object::Dictionary(dict) => Some(dict),
            Object::Stream(stream) => Some(&stream.dict),
            _ => None,
        };
        if let Some(dict) = dict {
            generic_dict(doc, dict, &mut found);
        }
    }
    if let Some(catalog) = doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|value| dict_of(doc, value))
    {
        inspect_catalog(doc, catalog, &mut found, cancel)?;
        inspect_fields_and_pages(doc, catalog, &mut found, cancel)?;
    }
    check_cancel(cancel)?;
    Ok(found.into_losses())
}

pub(super) fn detect(doc: &Document) -> Vec<PdfLoss> {
    detect_checked(doc, None).unwrap_or_default()
}
