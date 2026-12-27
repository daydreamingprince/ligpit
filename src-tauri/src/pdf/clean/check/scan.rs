//! Scanning each source page independently to learn what it uses.

use super::*;
use crate::pdf::clean::is_web_uri;
use lopdf::content::Operation;
use lopdf::{Document, Object, ObjectId};
use std::collections::BTreeSet;

#[derive(Default)]

pub(super) struct BUsage {
    pub(super) streams: BTreeSet<Vec<u8>>,
    pub(super) strings: BTreeSet<Vec<u8>>,
    pub(super) font_keys: BTreeSet<Vec<u8>>,
    pub(super) type3_font_keys: BTreeSet<Vec<u8>>,
    pub(super) seen_support: BTreeSet<ObjectId>,
}

pub(super) enum BExpectedAnnotKind {
    Appearance(Vec<u8>),
    WebLink(Vec<u8>),
}

pub(super) struct BExpectedAnnot {
    pub(super) subtype: Vec<u8>,
    pub(super) rect: Object,
    pub(super) kind: BExpectedAnnotKind,
}

pub(super) struct BSourcePage {
    pub(super) media: Object,
    pub(super) crop: Option<Object>,
    pub(super) rotate: Option<Object>,
    pub(super) user_unit: Option<Object>,
    pub(super) group: Option<Object>,
    pub(super) parts: Vec<Vec<u8>>,
    pub(super) usage: BUsage,
    pub(super) expected_annots: Vec<BExpectedAnnot>,
}

struct SrcScan<'a> {
    doc: &'a Document,
    usage: BUsage,
    active: BTreeSet<ObjectId>,
}

impl<'a> SrcScan<'a> {
    fn new(doc: &'a Document) -> Self {
        Self {
            doc,
            usage: BUsage::default(),
            active: BTreeSet::new(),
        }
    }

    // Follow every support object so strings and streams used by removed pages are known.
    fn support(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "resource graph is too deep or cyclic"
        );
        match object {
            Object::Reference(id) => {
                if !self.usage.seen_support.insert(*id) {
                    return Ok(());
                }
                let target = b_obj(self.doc, object)?;
                self.support_body(target, depth + 1)
            }
            other => self.support_body(other, depth + 1),
        }
    }

    fn support_body(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        match object {
            Object::Dictionary(dict) => {
                for (_, value) in dict.iter() {
                    self.support(value, depth + 1)?;
                }
            }
            Object::Array(items) => {
                for item in items {
                    self.support(item, depth + 1)?;
                }
            }
            Object::Stream(stream) => {
                self.usage.streams.insert(b_fingerprint(stream));
                for (_, value) in stream.dict.iter() {
                    self.support(value, depth + 1)?;
                }
            }
            Object::String(bytes, _) => {
                self.usage.strings.insert(bytes.clone());
            }
            _ => {}
        }
        Ok(())
    }

    fn extgstate(
        &mut self,
        object: &'a Object,
        caller: Option<&'a Dictionary>,
        depth: usize,
    ) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "graphics state graph is too deep"
        );
        let dict = b_dict(b_obj(self.doc, object)?)?;
        for (key, value) in dict.iter() {
            match key.as_slice() {
                b"SMask" => match b_obj(self.doc, value)? {
                    Object::Dictionary(mask) => {
                        for (mask_key, mask_value) in mask.iter() {
                            if mask_key.as_slice() == b"G" {
                                self.xobject(mask_value, caller, depth + 1)?;
                            } else {
                                self.support(mask_value, depth + 1)?;
                            }
                        }
                    }
                    _ => self.support(value, depth + 1)?,
                },
                b"Font" => match b_obj(self.doc, value)? {
                    Object::Array(items) => {
                        if let Some(first) = items.first() {
                            self.font(first, depth + 1)?;
                        }
                        for rest in items.iter().skip(1) {
                            self.support(rest, depth + 1)?;
                        }
                    }
                    _ => self.support(value, depth + 1)?,
                },
                _ => self.support(value, depth + 1)?,
            }
        }
        Ok(())
    }

    fn pattern(
        &mut self,
        object: &'a Object,
        caller: Option<&'a Dictionary>,
        depth: usize,
    ) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "pattern graph is too deep or cyclic"
        );
        let id = match object {
            Object::Reference(id) => Some(*id),
            _ => None,
        };
        let doc = self.doc;
        match b_obj(doc, object)? {
            Object::Stream(stream) => {
                if let Ok(value) = stream.dict.get(b"Type") {
                    need!(
                        UnsupportedStructure,
                        value.as_name().ok() == Some(b"Pattern".as_slice()),
                        "pattern Type is not Pattern"
                    );
                }
                if let Ok(value) = stream.dict.get(b"PatternType") {
                    need!(
                        UnsupportedStructure,
                        plain_int(value) == Some(1),
                        "pattern stream is not a tiling pattern"
                    );
                }
                for (key, allowed) in [
                    (b"PaintType".as_slice(), &[1, 2][..]),
                    (b"TilingType".as_slice(), &[1, 2, 3][..]),
                ] {
                    if let Ok(value) = stream.dict.get(key) {
                        need!(
                            UnsupportedStructure,
                            plain_int(value).is_some_and(|number| allowed.contains(&number)),
                            "pattern integer field is out of range"
                        );
                    }
                }
                let bbox = b_req(
                    &stream.dict,
                    b"BBox",
                    C::UnsupportedStructure,
                    "tiling pattern lacks BBox",
                )?;
                need!(
                    UnsupportedStructure,
                    valid_number_array(bbox, Some(4)),
                    "pattern BBox is not four numbers"
                );
                for key in [b"XStep".as_slice(), b"YStep"] {
                    let value = b_req(
                        &stream.dict,
                        key,
                        C::UnsupportedStructure,
                        "tiling pattern lacks step",
                    )?;
                    need!(
                        UnsupportedStructure,
                        non_zero_number(value),
                        "pattern step is not a nonzero number"
                    );
                }
                if let Ok(value) = stream.dict.get(b"Matrix") {
                    need!(
                        UnsupportedStructure,
                        valid_number_array(value, Some(6)),
                        "pattern Matrix is not six numbers"
                    );
                }
                if let Some(id) = id {
                    need!(
                        TooDeepOrCyclic,
                        self.active.insert(id),
                        "pattern graph forms a loop"
                    );
                }
                let result = (|| {
                    self.usage.streams.insert(b_fingerprint(stream));
                    let bytes = b_decode(stream)?;
                    let ops = b_parse(&bytes)?;
                    for (key, value) in stream.dict.iter() {
                        if key.as_slice() != b"Resources" {
                            self.support(value, depth + 1)?;
                        }
                    }
                    let own = match stream.dict.get(b"Resources") {
                        Ok(value) => Some(b_dict(b_obj(doc, value)?)?),
                        Err(_) => None,
                    };
                    self.content(&ops, own.or(caller), depth + 1)
                })();
                if let Some(id) = id {
                    self.active.remove(&id);
                }
                result
            }
            Object::Dictionary(dict) => {
                if let Ok(value) = dict.get(b"Type") {
                    need!(
                        UnsupportedStructure,
                        value.as_name().ok() == Some(b"Pattern".as_slice()),
                        "pattern Type is not Pattern"
                    );
                }
                if let Ok(value) = dict.get(b"PatternType") {
                    need!(
                        UnsupportedStructure,
                        plain_int(value) == Some(2),
                        "pattern dictionary has an unsupported type"
                    );
                }
                if let Ok(value) = dict.get(b"Matrix") {
                    need!(
                        UnsupportedStructure,
                        valid_number_array(value, Some(6)),
                        "pattern Matrix is not six numbers"
                    );
                }
                for (key, value) in dict.iter() {
                    match key.as_slice() {
                        b"Shading" => self.support(value, depth + 1)?,
                        b"ExtGState" => self.extgstate(value, caller, depth + 1)?,
                        _ => self.support(value, depth + 1)?,
                    }
                }
                Ok(())
            }
            _ => fail(
                C::UnsupportedStructure,
                "pattern is not a stream or dictionary",
            ),
        }
    }

    fn xobject(
        &mut self,
        object: &'a Object,
        caller: Option<&'a Dictionary>,
        depth: usize,
    ) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "form graph is too deep or cyclic"
        );
        let id = match object {
            Object::Reference(id) => Some(*id),
            _ => None,
        };
        let doc = self.doc;
        let stream = b_stream(b_obj(doc, object)?)?;
        let subtype = b_nm(&stream.dict, b"Subtype").map(|name| name.to_vec());
        if subtype.as_deref() == Some(b"Form".as_slice()) {
            if let Ok(kind) = stream.dict.get(b"Type") {
                need!(
                    UnsupportedStructure,
                    kind.as_name().ok() == Some(b"XObject".as_slice()),
                    "Form Type is not XObject"
                );
            }
            if let Ok(value) = stream.dict.get(b"FormType") {
                need!(
                    UnsupportedStructure,
                    plain_int(value) == Some(1),
                    "FormType is not 1"
                );
            }
            let bbox = b_req(
                &stream.dict,
                b"BBox",
                C::UnsupportedStructure,
                "Form XObject lacks BBox",
            )?;
            need!(
                UnsupportedStructure,
                valid_number_array(bbox, Some(4)),
                "Form BBox is not four numbers"
            );
            if let Ok(value) = stream.dict.get(b"Matrix") {
                need!(
                    UnsupportedStructure,
                    valid_number_array(value, Some(6)),
                    "Form Matrix is not six numbers"
                );
            }
            if let Ok(value) = stream.dict.get(b"Group") {
                match b_obj(doc, value)? {
                    Object::Dictionary(dict) => {
                        clean_group_dict(dict)?;
                    }
                    _ => return fail(C::UnsupportedStructure, "Form Group is not a dictionary"),
                }
            }
            if let Some(id) = id {
                need!(
                    TooDeepOrCyclic,
                    self.active.insert(id),
                    "form graph forms a loop"
                );
            }
            let result = (|| {
                self.usage.streams.insert(b_fingerprint(stream));
                let bytes = b_decode(stream)?;
                let ops = b_parse(&bytes)?;
                for (key, value) in stream.dict.iter() {
                    if key.as_slice() != b"Resources" {
                        self.support(value, depth + 1)?;
                    }
                }
                let own = match stream.dict.get(b"Resources") {
                    Ok(value) => Some(b_dict(b_obj(doc, value)?)?),
                    Err(_) => None,
                };
                self.content(&ops, own.or(caller), depth + 1)
            })();
            if let Some(id) = id {
                self.active.remove(&id);
            }
            result
        } else if subtype.as_deref() == Some(b"Image".as_slice()) {
            self.support(object, depth + 1)
        } else {
            fail(C::UnsupportedStructure, "XObject is neither Form nor Image")
        }
    }

    fn font(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "font graph is too deep"
        );
        let doc = self.doc;
        let id = match object {
            Object::Reference(id) => Some(*id),
            _ => None,
        };
        let dict = match b_obj(doc, object)? {
            Object::Dictionary(dict) => dict,
            _ => {
                self.support(object, depth + 1)?;
                return Ok(());
            }
        };
        let type3 = b_nm(dict, b"Subtype") == Some(b"Type3".as_slice());
        let base = b_nm(dict, b"BaseFont").map(|name| name.to_vec());
        let subset = base.as_deref().map(b_subset_font_name).unwrap_or(false);
        let mut prints = Vec::new();
        if let Ok(descriptor_obj) = dict.get(b"FontDescriptor") {
            if let Object::Dictionary(descriptor) = b_obj(doc, descriptor_obj)? {
                for key in [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"] {
                    if let Ok(file_obj) = descriptor.get(key) {
                        if let Object::Stream(stream) = b_obj(doc, file_obj)? {
                            prints.push(b_fingerprint(stream));
                        }
                    }
                }
            }
        }
        let embedded = type3 || subset || !prints.is_empty();
        if embedded {
            if let Some(id) = id {
                let key = b_font_id_key(id);
                self.usage.font_keys.insert(key.clone());
                if type3 {
                    self.usage.type3_font_keys.insert(key);
                }
            }
            if subset {
                if let Some(name) = base.as_deref() {
                    let key = b_key(b'n', name);
                    self.usage.font_keys.insert(key.clone());
                    if type3 {
                        self.usage.type3_font_keys.insert(key);
                    }
                }
            }
            for print in &prints {
                let key = b_key(b's', print);
                self.usage.font_keys.insert(key.clone());
                if type3 {
                    self.usage.type3_font_keys.insert(key);
                }
            }
        }
        if type3 {
            let font_res = match dict.get(b"Resources") {
                Ok(value) => Some(b_dict(b_obj(doc, value)?)?),
                Err(_) => None,
            };
            let char_obj = b_req(
                dict,
                b"CharProcs",
                C::UnsupportedStructure,
                "Type3 font lacks CharProcs",
            )?;
            let char_procs = b_dict(b_obj(doc, char_obj)?)?;
            for (_, glyph_obj) in char_procs.iter() {
                let glyph = b_stream(b_obj(doc, glyph_obj)?)?;
                let print = b_fingerprint(glyph);
                self.usage.streams.insert(print.clone());
                let key = b_key(b's', &print);
                self.usage.font_keys.insert(key.clone());
                self.usage.type3_font_keys.insert(key);
                let bytes = b_decode(glyph)?;
                let ops = b_parse(&bytes)?;
                self.content(&ops, font_res, depth + 1)?;
            }
            for (key, value) in dict.iter() {
                if !matches!(
                    key.as_slice(),
                    b"CharProcs" | b"Resources" | b"Type" | b"Subtype"
                ) {
                    self.support(value, depth + 1)?;
                }
            }
        } else {
            self.support(object, depth + 1)?;
        }
        Ok(())
    }

    fn content(&mut self, ops: &[Operation], res: Option<&'a Dictionary>, depth: usize) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "content graph is too deep or cyclic"
        );
        b_collect_text_strings(ops, &mut self.usage.strings);
        let doc = self.doc;
        for op in ops {
            match op.operator.as_str() {
                "Do" => {
                    let name = b_operand_name(op)?;
                    let value = b_resource(doc, res, b"XObject", name)?;
                    self.xobject(value, res, depth + 1)?;
                }
                "Tf" => {
                    let name = b_operand_name(op)?;
                    let value = b_resource(doc, res, b"Font", name)?;
                    self.font(value, depth + 1)?;
                }
                "gs" => {
                    let name = b_operand_name(op)?;
                    let value = b_resource(doc, res, b"ExtGState", name)?;
                    self.extgstate(value, res, depth + 1)?;
                }
                "sh" => {
                    let name = b_operand_name(op)?;
                    let value = b_resource(doc, res, b"Shading", name)?;
                    self.support(value, depth + 1)?;
                }
                "cs" | "CS" => {
                    let name = b_operand_name(op)?;
                    if !b_standard_cs(name) {
                        let value = b_resource(doc, res, b"ColorSpace", name)?;
                        self.support(value, depth + 1)?;
                    }
                }
                "scn" | "SCN" => {
                    for operand in &op.operands {
                        if let Object::Name(name) = operand {
                            let value = b_resource(doc, res, b"Pattern", name)?;
                            self.pattern(value, res, depth + 1)?;
                        }
                    }
                }
                "BDC" | "DP" => {
                    if op.operands.len() >= 2 {
                        if let Some(Object::Name(name)) = op.operands.last() {
                            let value = b_resource(doc, res, b"Properties", name)?;
                            self.support(value, depth + 1)?;
                        }
                    }
                }
                "BI" => {
                    if let Some(Object::Stream(image)) = op.operands.first() {
                        if let Some(name) = b_inline_cs(image) {
                            if !b_standard_cs(name)
                                && !matches!(name, b"G" | b"RGB" | b"CMYK" | b"I")
                            {
                                let value = b_resource(doc, res, b"ColorSpace", name)?;
                                self.support(value, depth + 1)?;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn ap(
        &mut self,
        object: &'a Object,
        res: Option<&'a Dictionary>,
        depth: usize,
        seen: &mut BTreeSet<ObjectId>,
    ) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "appearance graph is too deep"
        );
        let doc = self.doc;
        match b_obj(doc, object)? {
            Object::Stream(stream)
                if b_nm(&stream.dict, b"Subtype") == Some(b"Form".as_slice()) =>
            {
                self.xobject(object, res, depth + 1)
            }
            Object::Stream(stream) => {
                self.usage.streams.insert(b_fingerprint(stream));
                for (key, value) in stream.dict.iter() {
                    if !matches!(key.as_slice(), b"P" | b"Kids" | b"IRT") {
                        self.annot(value, res, depth + 1, seen)?;
                    }
                }
                Ok(())
            }
            Object::Dictionary(states) => {
                for (_, value) in states.iter() {
                    self.ap(value, res, depth + 1, seen)?;
                }
                Ok(())
            }
            _ => self.annot(object, res, depth + 1, seen),
        }
    }

    fn annot(
        &mut self,
        object: &'a Object,
        res: Option<&'a Dictionary>,
        depth: usize,
        seen: &mut BTreeSet<ObjectId>,
    ) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "annotation graph is too deep"
        );
        let doc = self.doc;
        match object {
            Object::Reference(id) => {
                if !seen.insert(*id) {
                    return Ok(());
                }
                let target = b_obj(doc, object)?;
                // Link destinations point at pages; those pages do not belong to this annotation.
                if let Object::Dictionary(dict) = target {
                    if matches!(b_nm(dict, b"Type"), Some(b"Page" | b"Pages")) {
                        return Ok(());
                    }
                }
                self.annot(target, res, depth + 1, seen)
            }
            Object::Dictionary(dict) => {
                for (key, value) in dict.iter() {
                    if matches!(key.as_slice(), b"P" | b"Kids" | b"IRT") {
                        continue;
                    }
                    if key.as_slice() == b"AP" {
                        match b_obj(doc, value)? {
                            Object::Dictionary(ap) => {
                                for (_, state) in ap.iter() {
                                    self.ap(state, res, depth + 1, seen)?;
                                }
                            }
                            _ => self.annot(value, res, depth + 1, seen)?,
                        }
                    } else {
                        self.annot(value, res, depth + 1, seen)?;
                    }
                }
                Ok(())
            }
            Object::Array(items) => {
                for item in items {
                    self.annot(item, res, depth + 1, seen)?;
                }
                Ok(())
            }
            Object::Stream(stream) => {
                self.usage.streams.insert(b_fingerprint(stream));
                for (key, value) in stream.dict.iter() {
                    if !matches!(key.as_slice(), b"P" | b"Kids" | b"IRT") {
                        self.annot(value, res, depth + 1, seen)?;
                    }
                }
                Ok(())
            }
            Object::String(bytes, _) => {
                self.usage.strings.insert(bytes.clone());
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

pub(super) fn b_expected_annots(doc: &Document, page: &Dictionary) -> Res<Vec<BExpectedAnnot>> {
    let annots = match page.get(b"Annots") {
        Ok(value) => match b_obj(doc, value)? {
            Object::Array(items) => items,
            Object::Null => return Ok(Vec::new()),
            _ => return fail(C::UnsupportedStructure, "Annots is not an array"),
        },
        Err(_) => return Ok(Vec::new()),
    };
    let mut out = Vec::new();
    for item in annots {
        let annot = b_dict(b_obj(doc, item)?)?;
        let Some(subtype) = b_nm(annot, b"Subtype").map(|name| name.to_vec()) else {
            return fail(C::UnsupportedStructure, "annotation lacks Subtype");
        };
        if subtype == b"Popup" {
            continue;
        }
        if subtype == b"Link" {
            if let Some((rect, uri)) = b_web_link(doc, annot)? {
                out.push(BExpectedAnnot {
                    subtype,
                    rect,
                    kind: BExpectedAnnotKind::WebLink(uri),
                });
            }
            continue;
        }
        let Ok(ap_obj) = annot.get(b"AP") else {
            continue;
        };
        let ap = b_dict(b_obj(doc, ap_obj)?)?;
        let Ok(n_obj) = ap.get(b"N") else { continue };
        let chosen = match b_obj(doc, n_obj)? {
            Object::Stream(_) => n_obj,
            Object::Dictionary(states) => {
                let Some(name) = b_nm(annot, b"AS") else {
                    continue;
                };
                let Ok(value) = states.get(name) else {
                    continue;
                };
                value
            }
            _ => continue,
        };
        let chosen_stream = b_stream(b_obj(doc, chosen)?)?;
        let rect_obj = b_req(
            annot,
            b"Rect",
            C::UnsupportedStructure,
            "annotation lacks Rect",
        )?;
        let rect = b_obj(doc, rect_obj)?.clone();
        need!(
            UnsupportedStructure,
            valid_number_array(&rect, Some(4)),
            "annotation Rect is not four numbers"
        );
        if let Ok(value) = annot.get(b"AS") {
            need!(
                UnsupportedStructure,
                b_obj(doc, value)?.as_name().is_ok(),
                "annotation AS is not a name"
            );
        }
        if let Ok(value) = annot.get(b"C") {
            need!(
                UnsupportedStructure,
                valid_number_array(b_obj(doc, value)?, None),
                "annotation C is not a number array"
            );
        }
        if let Ok(value) = annot.get(b"F") {
            need!(
                UnsupportedStructure,
                b_obj(doc, value)?.as_i64().is_ok(),
                "annotation F is not an integer"
            );
        }
        out.push(BExpectedAnnot {
            subtype,
            rect,
            kind: BExpectedAnnotKind::Appearance(b_decode(chosen_stream)?),
        });
    }
    Ok(out)
}

fn b_web_link(doc: &Document, annot: &Dictionary) -> Res<Option<(Object, Vec<u8>)>> {
    let Ok(action_obj) = annot.get(b"A") else {
        return Ok(None);
    };
    let action = match b_obj(doc, action_obj)? {
        Object::Dictionary(action) => action,
        _ => return Ok(None),
    };
    if b_nm(action, b"S") != Some(b"URI".as_slice()) {
        return Ok(None);
    }
    let Ok(uri_obj) = action.get(b"URI") else {
        return Ok(None);
    };
    let Object::String(bytes, _) = b_obj(doc, uri_obj)? else {
        return Ok(None);
    };
    if !is_web_uri(bytes) {
        return Ok(None);
    }
    let Ok(rect_obj) = annot.get(b"Rect") else {
        return Ok(None);
    };
    let rect = b_obj(doc, rect_obj)?.clone();
    need!(
        UnsupportedStructure,
        valid_number_array(&rect, Some(4)),
        "link Rect is not four numbers"
    );
    Ok(Some((rect, bytes.clone())))
}

pub(super) fn b_scan_source_page(doc: &Document, page_id: ObjectId) -> Res<BSourcePage> {
    let page = doc
        .get_dictionary(page_id)
        .map_err(|_| refusal(C::MissingResource, "missing source page object"))?;
    let media = match b_inherited(doc, page_id, b"MediaBox")? {
        Some(value) => value.clone(),
        None => return fail(C::UnsupportedStructure, "page has no MediaBox"),
    };
    need!(
        UnsupportedStructure,
        valid_number_array(&media, Some(4)),
        "MediaBox is not four numbers"
    );
    let crop = b_inherited(doc, page_id, b"CropBox")?.cloned();
    need!(
        UnsupportedStructure,
        crop.as_ref().is_none_or(|v| valid_number_array(v, Some(4))),
        "CropBox is not four numbers"
    );
    let rotate = b_inherited(doc, page_id, b"Rotate")?.cloned();
    need!(
        UnsupportedStructure,
        rotate.as_ref().is_none_or(|v| v.as_i64().is_ok()),
        "Rotate is not an integer"
    );
    let user_unit = match page.get(b"UserUnit") {
        Ok(value) => Some(b_obj(doc, value)?.clone()),
        Err(_) => None,
    };
    if let Some(value) = &user_unit {
        need!(
            UnsupportedStructure,
            valid_user_unit(value),
            "UserUnit is not a positive number"
        );
    }
    let group = match page.get(b"Group") {
        Ok(value) => match b_obj(doc, value)? {
            Object::Dictionary(dict) => Some(Object::Dictionary(clean_group_dict(dict)?)),
            _ => return fail(C::UnsupportedStructure, "page Group is not a dictionary"),
        },
        Err(_) => None,
    };
    let res = match b_inherited(doc, page_id, b"Resources")? {
        Some(value) => Some(b_dict(b_obj(doc, value)?)?),
        None => None,
    };
    let mut scan = SrcScan::new(doc);
    let mut parts = Vec::new();
    if let Ok(contents) = page.get(b"Contents") {
        match b_obj(doc, contents)? {
            Object::Stream(stream) => {
                scan.usage.streams.insert(b_fingerprint(stream));
                parts.push(b_decode(stream)?);
            }
            Object::Array(items) => {
                for item in items {
                    let stream = b_stream(b_obj(doc, item)?)?;
                    scan.usage.streams.insert(b_fingerprint(stream));
                    parts.push(b_decode(stream)?);
                }
            }
            Object::Null => {}
            _ => return fail(C::UnsupportedStructure, "Contents is not a stream or array"),
        }
    }
    let joined = b_join(&parts);
    let ops = b_parse(&joined)?;
    scan.content(&ops, res, 0)?;
    if let Ok(annots) = page.get(b"Annots") {
        if let Object::Array(items) = b_obj(doc, annots)? {
            let mut seen = BTreeSet::new();
            for item in items {
                scan.annot(item, res, 0, &mut seen)?;
            }
        }
    }
    let expected_annots = b_expected_annots(doc, page)?;
    Ok(BSourcePage {
        media,
        crop,
        rotate,
        user_unit,
        group,
        parts,
        usage: scan.usage,
        expected_annots,
    })
}
