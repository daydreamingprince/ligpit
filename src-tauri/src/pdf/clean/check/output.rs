//! Walking the finished file and checking every reached object on its own.

use super::scan::{BExpectedAnnot, BExpectedAnnotKind};
use super::*;
use lopdf::content::Operation;
use lopdf::{Dictionary, Object, ObjectId, Stream};
use std::collections::BTreeSet;

pub(super) struct BOutputChecker<'a> {
    pub(super) out: &'a Document,
    pub(super) visited: BTreeSet<ObjectId>,
    pub(super) active: BTreeSet<ObjectId>,
    pub(super) removed_streams: &'a BTreeSet<Vec<u8>>,
    pub(super) removed_strings: &'a BTreeSet<Vec<u8>>,
}

impl<'a> BOutputChecker<'a> {
    fn resolve(&self, object: &'a Object) -> Res<&'a Object> {
        match object {
            Object::Reference(id) => b_out_get(self.out, *id),
            other => Ok(other),
        }
    }

    fn begin(&mut self, object: &'a Object) -> Res<bool> {
        if let Object::Reference(id) = object {
            let id = *id;
            need!(
                OutputUnreadable,
                self.out.objects.contains_key(&id),
                "missing finished object"
            );
            if !self.visited.insert(id) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn claim_ref(&mut self, object: &'a Object) -> Res<()> {
        if let Object::Reference(id) = object {
            let id = *id;
            need!(
                OutputUnreadable,
                self.out.objects.contains_key(&id),
                "missing finished object"
            );
            self.visited.insert(id);
        }
        Ok(())
    }

    pub(super) fn claim_new_ref(&mut self, object: &'a Object) -> Res<Option<ObjectId>> {
        if let Object::Reference(id) = object {
            let id = *id;
            need!(
                OutputUnreadable,
                self.out.objects.contains_key(&id),
                "missing finished object"
            );
            need!(
                UnexpectedObject,
                self.visited.insert(id),
                "one output object is reused where one copy was expected"
            );
            Ok(Some(id))
        } else {
            Ok(None)
        }
    }

    fn resource_dict(&mut self, object: &'a Object) -> Res<&'a Dictionary> {
        self.claim_ref(object)?;
        b_dict(b_out_obj(self.out, object)?)
    }

    fn check_stream_fp(&mut self, stream: &Stream) -> Res<()> {
        need!(
            RemovedStreamContent,
            !self.removed_streams.contains(&b_fingerprint(stream)),
            "a stream used only by removed pages is still present"
        );
        Ok(())
    }

    fn check_output_string(&mut self, bytes: &[u8]) -> Res<()> {
        need!(
            RemovedTextString,
            !self.removed_strings.contains(bytes),
            "a text string used only by removed pages is still present"
        );
        Ok(())
    }

    fn check_text_strings(&mut self, ops: &[Operation]) -> Res<()> {
        let mut strings = BTreeSet::new();
        b_collect_text_strings(ops, &mut strings);
        for string in &strings {
            self.check_output_string(string)?;
        }
        Ok(())
    }

    // Check allowed keys before trusting anything reached from this page.
    pub(super) fn validate_page(
        &mut self,
        page_id: ObjectId,
        expected: &BSourcePage,
        pages_id: ObjectId,
        turn: PageTurn,
    ) -> Res<()> {
        let out = self.out;
        let page = b_dict(b_out_get(out, page_id)?)?;
        b_allowed(
            page,
            &[
                "Type",
                "Parent",
                "MediaBox",
                "CropBox",
                "Rotate",
                "UserUnit",
                "Group",
                "Resources",
                "Contents",
                "Annots",
            ],
        )?;
        need!(
            UnexpectedEntry,
            b_nm(page, b"Type") == Some(b"Page".as_slice()),
            "page Type is missing or wrong"
        );
        need!(
            UnexpectedEntry,
            matches!(page.get(b"Parent"), Ok(Object::Reference(id)) if *id == pages_id),
            "page Parent does not point at the page tree"
        );
        let media = b_req(page, b"MediaBox", C::UnexpectedEntry, "page lacks MediaBox")?;
        if media != &expected.media {
            return fail(
                C::Verification,
                "page MediaBox differs from the source page",
            );
        }
        if page.get(b"CropBox").ok() != expected.crop.as_ref() {
            return fail(C::Verification, "page CropBox differs from the source page");
        }
        let expected_rotate = rotated_rotate(expected.rotate.as_ref(), turn)?;
        if page.get(b"Rotate").ok() != expected_rotate.as_ref() {
            return fail(
                C::Verification,
                "page Rotate differs from the source page and requested turn",
            );
        }
        if page.get(b"UserUnit").ok() != expected.user_unit.as_ref() {
            return fail(C::Verification, "page UserUnit differs from the source page");
        }
        if page.get(b"Group").ok() != expected.group.as_ref() {
            return fail(C::Verification, "page Group differs from the source page");
        }
        if expected.parts.is_empty() {
            need!(
                UnexpectedEntry,
                page.get(b"Contents").is_err(),
                "page has Contents that the source page did not have"
            );
            let res = match page.get(b"Resources") {
                Ok(value) => Some(self.resource_dict(value)?),
                Err(_) => None,
            };
            self.validate_ops_and_resources(&[], res, 0)?;
        } else {
            let contents = b_req(
                page,
                b"Contents",
                C::UnexpectedEntry,
                "kept page lacks Contents",
            )?;
            let Object::Array(items) = contents else {
                return fail(C::UnexpectedEntry, "page Contents is not an array");
            };
            need!(
                Verification,
                items.len() == expected.parts.len(),
                "page has a different number of content streams than the source"
            );
            let mut out_parts = Vec::with_capacity(items.len());
            for item in items {
                out_parts.push(self.validate_page_content_stream(item)?);
            }
            for (out_part, source_part) in out_parts.iter().zip(expected.parts.iter()) {
                need!(
                    Verification,
                    out_part == source_part,
                    "page content differs from the source page"
                );
            }
            let joined = b_join(&out_parts);
            let ops = b_parse(&joined)?;
            let res = match page.get(b"Resources") {
                Ok(value) => Some(self.resource_dict(value)?),
                Err(_) => None,
            };
            self.validate_ops_and_resources(&ops, res, 0)?;
        }
        if expected.expected_annots.is_empty() {
            need!(
                UnexpectedEntry,
                page.get(b"Annots").is_err(),
                "page has annotations that should have been dropped"
            );
        } else {
            let annots = b_req(
                page,
                b"Annots",
                C::UnexpectedEntry,
                "kept page lacks expected annotations",
            )?;
            let Object::Array(items) = annots else {
                return fail(C::UnexpectedEntry, "page Annots is not an array");
            };
            need!(
                Verification,
                items.len() == expected.expected_annots.len(),
                "page annotation count differs from the source"
            );
            for (item, want) in items.iter().zip(expected.expected_annots.iter()) {
                self.validate_annotation(item, want)?;
            }
        }
        Ok(())
    }

    fn validate_page_content_stream(&mut self, object: &'a Object) -> Res<Vec<u8>> {
        need!(
            UnexpectedStructure,
            self.claim_new_ref(object)?.is_some(),
            "page content entry is not an indirect stream"
        );
        let stream = b_stream(b_out_obj(self.out, object)?)?;
        b_allowed(&stream.dict, &["Length"])?;
        self.check_stream_fp(stream)?;
        b_decode(stream)
    }

    fn validate_annotation(&mut self, object: &'a Object, expected: &BExpectedAnnot) -> Res<()> {
        need!(
            UnexpectedStructure,
            self.claim_new_ref(object)?.is_some(),
            "annotation is not an indirect dictionary"
        );
        let dict = b_dict(b_out_obj(self.out, object)?)?;
        let allowed: &[&str] = match &expected.kind {
            BExpectedAnnotKind::Appearance(_) => &["AP", "AS", "C", "F", "Rect", "Subtype", "Type"],
            BExpectedAnnotKind::WebLink(_) => &["A", "Rect", "Subtype", "Type"],
        };
        b_allowed(dict, allowed)?;
        need!(
            UnexpectedEntry,
            b_nm(dict, b"Type") == Some(b"Annot".as_slice()),
            "annotation Type is missing or wrong"
        );
        let subtype = b_nm(dict, b"Subtype");
        need!(
            UnexpectedEntry,
            subtype.is_some(),
            "annotation lacks Subtype"
        );
        if subtype != Some(expected.subtype.as_slice()) {
            return fail(
                C::Verification,
                "annotation Subtype differs from the source",
            );
        }
        let rect = b_req(dict, b"Rect", C::UnexpectedEntry, "annotation lacks Rect")?;
        if rect != &expected.rect {
            return fail(C::Verification, "annotation Rect differs from the source");
        }
        match &expected.kind {
            BExpectedAnnotKind::WebLink(uri) => {
                let action_obj = b_req(dict, b"A", C::UnexpectedEntry, "web link lacks action")?;
                let Object::Dictionary(action) = action_obj else {
                    return fail(C::UnexpectedEntry, "web link action is not a dictionary");
                };
                b_allowed(action, &["S", "URI"])?;
                need!(
                    UnexpectedEntry,
                    b_nm(action, b"S") == Some(b"URI".as_slice()),
                    "web link action is not a URI action"
                );
                let uri_obj = b_req(action, b"URI", C::UnexpectedEntry, "web link lacks URI")?;
                let Object::String(actual_uri, _) = uri_obj else {
                    return fail(C::UnexpectedEntry, "web link URI is not a string");
                };
                if actual_uri != uri {
                    return fail(C::Verification, "web link URI differs from the source");
                }
                self.check_output_string(actual_uri)?;
                Ok(())
            }
            BExpectedAnnotKind::Appearance(content) => {
                let ap_obj = b_req(dict, b"AP", C::UnexpectedEntry, "annotation lacks AP")?;
                let Object::Dictionary(ap) = ap_obj else {
                    return fail(C::UnexpectedEntry, "annotation AP is not a dictionary");
                };
                need!(
                    UnexpectedEntry,
                    ap.len() == 1 && ap.get(b"N").is_ok(),
                    "annotation AP has more than the normal appearance"
                );
                let normal = b_req(ap, b"N", C::UnexpectedEntry, "annotation AP lacks N")?;
                let actual_content = self.validate_form_object(normal, 1)?;
                if &actual_content != content {
                    return fail(
                        C::Verification,
                        "annotation appearance differs from the source",
                    );
                }
                for (key, value) in dict.iter() {
                    if matches!(key.as_slice(), b"AS" | b"C" | b"F") {
                        let valid = match key.as_slice() {
                            b"AS" => matches!(self.resolve(value)?, Object::Name(_)),
                            b"C" => valid_number_array(self.resolve(value)?, None),
                            b"F" => matches!(self.resolve(value)?, Object::Integer(_)),
                            _ => true,
                        };
                        need!(
                            UnexpectedStructure,
                            valid,
                            "annotation support field has the wrong type"
                        );
                        self.validate_support(value, 1)?;
                    }
                }
                Ok(())
            }
        }
    }

    fn validate_ops_and_resources(
        &mut self,
        ops: &[Operation],
        resources: Option<&'a Dictionary>,
        depth: usize,
    ) -> Res<()> {
        self.check_text_strings(ops)?;
        let used = b_collect_used(ops)?;
        match resources {
            Some(dict) => self.validate_resources_dict(dict, &used, depth),
            None => {
                need!(
                    MissingResource,
                    !used.has_any(),
                    "content uses resources but the dictionary is absent"
                );
                Ok(())
            }
        }
    }

    fn validate_resources_dict(
        &mut self,
        resources: &'a Dictionary,
        used: &BUsedNames,
        depth: usize,
    ) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "resource chain is too deep"
        );
        need!(
            UnexpectedEntry,
            resources.iter().next().is_some(),
            "output contains an empty resource dictionary"
        );
        for (key, _) in resources.iter() {
            need!(
                UnexpectedEntry,
                B_CATS.contains(&key.as_slice()),
                "unexpected resource category"
            );
        }
        for (index, cat) in B_CATS.iter().enumerate() {
            match resources.get(cat) {
                Ok(category_obj) => {
                    let category = self.resource_dict(category_obj)?;
                    let names = &used.0[index];
                    let actual: BTreeSet<Vec<u8>> =
                        category.iter().map(|(key, _)| key.clone()).collect();
                    if &actual != names {
                        let missing = names.iter().any(|name| !actual.contains(name));
                        let code = if missing {
                            C::MissingResource
                        } else {
                            C::UnusedResource
                        };
                        return fail(code, "resource category does not match the content");
                    }
                    for name in names {
                        let value = category.get(name.as_slice()).map_err(|_| {
                            refusal(C::MissingResource, "named resource is missing")
                        })?;
                        match index {
                            B_FONT => self.validate_font(value, depth + 1)?,
                            B_XOBJ => self.validate_xobject(value, depth + 1)?,
                            B_PAT => self.validate_pattern(value, depth + 1)?,
                            B_SHADE => self.validate_shading(value, depth + 1)?,
                            B_GS => self.validate_extgstate(value, depth + 1)?,
                            B_CS => self.validate_support(value, depth + 1)?,
                            B_PROP => self.validate_property(value, depth + 1)?,
                            _ => {}
                        }
                    }
                }
                Err(_) => {
                    need!(
                        MissingResource,
                        used.0[index].is_empty(),
                        "resource category is absent"
                    );
                }
            }
        }
        Ok(())
    }

    fn validate_font(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "font chain is too deep"
        );
        if self.begin(object)? {
            return Ok(());
        }
        let resolved = self.resolve(object)?;
        let dict = b_dict(resolved)?;
        let type3 = b_nm(dict, b"Subtype") == Some(b"Type3".as_slice());
        if !type3 {
            need!(
                UnexpectedEntry,
                b_nm(dict, b"Subtype").is_some(),
                "font lacks Subtype"
            );
            for (_, value) in dict.iter() {
                self.validate_support(value, depth + 1)?;
            }
            return Ok(());
        }
        b_allowed(
            dict,
            &[
                "Type",
                "Subtype",
                "Name",
                "FontBBox",
                "FontMatrix",
                "Encoding",
                "FirstChar",
                "LastChar",
                "Widths",
                "FontDescriptor",
                "ToUnicode",
                "CharProcs",
                "Resources",
            ],
        )?;
        let char_obj = b_req(
            dict,
            b"CharProcs",
            C::UnexpectedEntry,
            "Type3 font lacks CharProcs",
        )?;
        let char_procs = self.resource_dict(char_obj)?;
        let mut glyph_used = BUsedNames::default();
        for (_, glyph_obj) in char_procs.iter() {
            self.claim_ref(glyph_obj)?;
            let stream = b_stream(self.resolve(glyph_obj)?)?;
            b_allowed(&stream.dict, &["Length"])?;
            self.check_stream_fp(stream)?;
            let bytes = b_decode(stream)?;
            let ops = b_parse(&bytes)?;
            self.check_text_strings(&ops)?;
            glyph_used.merge(b_collect_used(&ops)?);
        }
        for (key, value) in dict.iter() {
            if !matches!(key.as_slice(), b"CharProcs" | b"Resources") {
                self.validate_support(value, depth + 1)?;
            }
        }
        match dict.get(b"Resources") {
            Ok(value) => {
                let res = self.resource_dict(value)?;
                self.validate_resources_dict(res, &glyph_used, depth + 1)?;
            }
            Err(_) => {
                need!(
                    MissingResource,
                    !glyph_used.has_any(),
                    "Type3 glyphs use resources but the font has none"
                );
            }
        }
        Ok(())
    }

    fn validate_xobject(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "XObject chain is too deep"
        );
        let resolved = self.resolve(object)?;
        let stream = b_stream(resolved)?;
        let subtype = b_nm(&stream.dict, b"Subtype").map(|name| name.to_vec());
        if subtype.as_deref() == Some(b"Form".as_slice()) {
            self.validate_form_object(object, depth)?;
            Ok(())
        } else if subtype.as_deref() == Some(b"Image".as_slice()) {
            if self.begin(object)? {
                return Ok(());
            }
            self.validate_image_body(stream, depth)
        } else {
            fail(C::UnexpectedEntry, "XObject is neither Form nor Image")
        }
    }

    fn validate_form_object(&mut self, object: &'a Object, depth: usize) -> Res<Vec<u8>> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "form chain is too deep or cyclic"
        );
        self.claim_ref(object)?;
        let resolved = self.resolve(object)?;
        let stream = b_stream(resolved)?;
        self.validate_form_stream(stream, depth)
    }

    fn validate_form_stream(&mut self, stream: &'a Stream, depth: usize) -> Res<Vec<u8>> {
        b_allowed(
            &stream.dict,
            &[
                "Type",
                "Subtype",
                "FormType",
                "BBox",
                "Matrix",
                "Group",
                "Resources",
                "Length",
            ],
        )?;
        need!(
            UnexpectedEntry,
            b_nm(&stream.dict, b"Type") == Some(b"XObject".as_slice()),
            "form Type is missing or wrong"
        );
        need!(
            UnexpectedEntry,
            b_nm(&stream.dict, b"Subtype") == Some(b"Form".as_slice()),
            "form Subtype is missing or wrong"
        );
        if let Ok(value) = stream.dict.get(b"FormType") {
            need!(
                UnexpectedStructure,
                matches!(value, Object::Integer(1)),
                "form FormType is not 1"
            );
        }
        let bbox = b_req(&stream.dict, b"BBox", C::UnexpectedEntry, "form lacks BBox")?;
        need!(
            UnexpectedEntry,
            valid_number_array(bbox, Some(4)),
            "form BBox is not four numbers"
        );
        if let Ok(value) = stream.dict.get(b"Matrix") {
            need!(
                UnexpectedStructure,
                valid_number_array(value, Some(6)),
                "form Matrix is not six numbers"
            );
        }
        if let Ok(value) = stream.dict.get(b"Group") {
            let group = b_dict(self.resolve(value)?)?;
            b_allowed(group, &["Type", "S", "CS", "I", "K"])?;
            clean_group_dict(group)?;
        }
        self.check_stream_fp(stream)?;
        let bytes = b_decode(stream)?;
        for (key, value) in stream.dict.iter() {
            match key.as_slice() {
                b"Type" | b"Subtype" | b"FormType" | b"BBox" | b"Matrix" | b"Group" => {
                    self.validate_support(value, depth + 1)?;
                }
                b"Resources" | b"Length" => {}
                _ => return fail(C::UnexpectedEntry, "unexpected form entry"),
            }
        }
        let ops = b_parse(&bytes)?;
        let res = match stream.dict.get(b"Resources") {
            Ok(value) => Some(self.resource_dict(value)?),
            Err(_) => None,
        };
        self.validate_ops_and_resources(&ops, res, depth + 1)?;
        Ok(bytes)
    }

    fn validate_image_body(&mut self, stream: &'a Stream, depth: usize) -> Res<()> {
        b_allowed(
            &stream.dict,
            &[
                "Type",
                "Subtype",
                "Width",
                "Height",
                "BitsPerComponent",
                "ColorSpace",
                "Decode",
                "DecodeParms",
                "Filter",
                "Intent",
                "Interpolate",
                "ImageMask",
                "Mask",
                "SMask",
                "Alternates",
                "Length",
            ],
        )?;
        need!(
            UnexpectedEntry,
            b_nm(&stream.dict, b"Subtype") == Some(b"Image".as_slice()),
            "image Subtype is missing or wrong"
        );
        need!(
            UnexpectedEntry,
            b_int(&stream.dict, b"Width").is_some() && b_int(&stream.dict, b"Height").is_some(),
            "image lacks Width or Height"
        );
        self.check_stream_fp(stream)?;
        for (_, value) in stream.dict.iter() {
            self.validate_support(value, depth + 1)?;
        }
        Ok(())
    }

    fn validate_pattern(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "pattern chain is too deep"
        );
        if self.begin(object)? {
            return Ok(());
        }
        let resolved = self.resolve(object)?;
        match resolved {
            Object::Stream(stream) => {
                b_allowed(
                    &stream.dict,
                    &[
                        "Type",
                        "PatternType",
                        "PaintType",
                        "TilingType",
                        "BBox",
                        "XStep",
                        "YStep",
                        "Matrix",
                        "Resources",
                        "Length",
                    ],
                )?;
                need!(
                    UnexpectedEntry,
                    b_nm(&stream.dict, b"Type") == Some(b"Pattern".as_slice()),
                    "pattern Type is missing or wrong"
                );
                need!(
                    UnexpectedEntry,
                    b_int(&stream.dict, b"PatternType") == Some(1),
                    "tiling pattern has the wrong PatternType"
                );
                for (key, allowed) in [
                    (b"PaintType".as_slice(), &[1, 2][..]),
                    (b"TilingType".as_slice(), &[1, 2, 3][..]),
                ] {
                    if let Ok(value) = stream.dict.get(key) {
                        need!(
                            UnexpectedStructure,
                            plain_int(value).is_some_and(|number| allowed.contains(&number)),
                            "tiling pattern integer field is out of range"
                        );
                    }
                }
                let bbox = b_req(
                    &stream.dict,
                    b"BBox",
                    C::UnexpectedEntry,
                    "tiling pattern lacks BBox",
                )?;
                need!(
                    UnexpectedStructure,
                    valid_number_array(bbox, Some(4)),
                    "tiling pattern BBox is not four numbers"
                );
                for key in [b"XStep".as_slice(), b"YStep"] {
                    let value = b_req(
                        &stream.dict,
                        key,
                        C::UnexpectedEntry,
                        "tiling pattern lacks step",
                    )?;
                    need!(
                        UnexpectedStructure,
                        non_zero_number(value),
                        "tiling pattern step is not a nonzero number"
                    );
                }
                if let Ok(value) = stream.dict.get(b"Matrix") {
                    need!(
                        UnexpectedStructure,
                        valid_number_array(value, Some(6)),
                        "tiling pattern Matrix is not six numbers"
                    );
                }
                self.check_stream_fp(stream)?;
                let bytes = b_decode(stream)?;
                for (key, value) in stream.dict.iter() {
                    if !matches!(key.as_slice(), b"Resources" | b"Length") {
                        self.validate_support(value, depth + 1)?;
                    }
                }
                let ops = b_parse(&bytes)?;
                let res = match stream.dict.get(b"Resources") {
                    Ok(value) => Some(self.resource_dict(value)?),
                    Err(_) => None,
                };
                self.validate_ops_and_resources(&ops, res, depth + 1)
            }
            Object::Dictionary(dict) => {
                b_allowed(
                    dict,
                    &["Type", "PatternType", "Shading", "Matrix", "ExtGState"],
                )?;
                need!(
                    UnexpectedEntry,
                    b_nm(dict, b"Type") == Some(b"Pattern".as_slice()),
                    "pattern Type is missing or wrong"
                );
                need!(
                    UnexpectedEntry,
                    b_int(dict, b"PatternType") == Some(2),
                    "shading pattern has the wrong PatternType"
                );
                let shading = b_req(
                    dict,
                    b"Shading",
                    C::UnexpectedEntry,
                    "shading pattern lacks Shading",
                )?;
                self.validate_shading(shading, depth + 1)?;
                if let Ok(value) = dict.get(b"ExtGState") {
                    self.validate_extgstate(value, depth + 1)?;
                }
                if let Ok(value) = dict.get(b"Matrix") {
                    need!(
                        UnexpectedStructure,
                        valid_number_array(value, Some(6)),
                        "shading pattern Matrix is not six numbers"
                    );
                    self.validate_support(value, depth + 1)?;
                }
                Ok(())
            }
            _ => fail(
                C::UnexpectedStructure,
                "pattern is not a stream or dictionary",
            ),
        }
    }

    fn validate_shading(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "shading chain is too deep"
        );
        if self.begin(object)? {
            return Ok(());
        }
        let resolved = self.resolve(object)?;
        let keys = [
            "Type",
            "ShadingType",
            "ColorSpace",
            "Background",
            "BBox",
            "AntiAlias",
            "Coords",
            "Domain",
            "Function",
            "Extend",
        ];
        match resolved {
            Object::Dictionary(dict) => {
                b_allowed(dict, &keys)?;
                need!(
                    UnexpectedEntry,
                    b_int(dict, b"ShadingType").is_some(),
                    "shading lacks ShadingType"
                );
                for (_, value) in dict.iter() {
                    self.validate_support(value, depth + 1)?;
                }
                Ok(())
            }
            Object::Stream(stream) => {
                let mut stream_keys = keys.to_vec();
                stream_keys.extend(["Filter", "DecodeParms", "Length"]);
                b_allowed(&stream.dict, &stream_keys)?;
                need!(
                    UnexpectedEntry,
                    b_int(&stream.dict, b"ShadingType").is_some(),
                    "shading lacks ShadingType"
                );
                self.check_stream_fp(stream)?;
                for (_, value) in stream.dict.iter() {
                    self.validate_support(value, depth + 1)?;
                }
                Ok(())
            }
            _ => fail(
                C::UnexpectedStructure,
                "shading is not a dictionary or stream",
            ),
        }
    }

    fn validate_extgstate(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "graphics state chain is too deep"
        );
        if self.begin(object)? {
            return Ok(());
        }
        let dict = b_dict(self.resolve(object)?)?;
        for (key, value) in dict.iter() {
            match key.as_slice() {
                b"SMask" => match self.resolve(value)? {
                    Object::Name(_) => self.validate_support(value, depth + 1)?,
                    Object::Dictionary(mask) => {
                        b_allowed(mask, &["S", "BC", "TR", "G"])?;
                        let g = b_req(mask, b"G", C::UnexpectedEntry, "soft mask lacks G")?;
                        self.validate_form_object(g, depth + 1)?;
                        for (mask_key, mask_value) in mask.iter() {
                            if mask_key.as_slice() != b"G" {
                                self.validate_support(mask_value, depth + 1)?;
                            }
                        }
                    }
                    _ => return fail(C::UnexpectedStructure, "soft mask has an unknown form"),
                },
                b"Font" => {
                    let array = self.resolve(value)?;
                    let Object::Array(items) = array else {
                        return fail(C::UnexpectedStructure, "ExtGState Font is not an array");
                    };
                    need!(
                        UnexpectedStructure,
                        items.len() == 2,
                        "ExtGState Font array has the wrong size"
                    );
                    self.validate_font(&items[0], depth + 1)?;
                    self.validate_support(&items[1], depth + 1)?;
                }
                _ => self.validate_support(value, depth + 1)?,
            }
        }
        Ok(())
    }

    fn validate_property(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "marked content property chain is too deep"
        );
        if self.begin(object)? {
            return Ok(());
        }
        let dict = b_dict(self.resolve(object)?)?;
        b_allowed(dict, &["MCID", "ActualText", "Alt", "E", "Lang"])?;
        for (_, value) in dict.iter() {
            self.validate_support(value, depth + 1)?;
        }
        Ok(())
    }

    fn validate_support(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "support graph is too deep or cyclic"
        );
        match object {
            Object::Reference(id) => {
                let id = *id;
                need!(
                    OutputUnreadable,
                    self.out.objects.contains_key(&id),
                    "missing finished object"
                );
                need!(
                    TooDeepOrCyclic,
                    !self.active.contains(&id),
                    "support graph forms a loop"
                );
                if self.visited.contains(&id) {
                    return Ok(());
                }
                self.visited.insert(id);
                self.active.insert(id);
                let target = b_out_get(self.out, id)?;
                let result = self.validate_support_body(target, depth + 1);
                self.active.remove(&id);
                result
            }
            other => self.validate_support_body(other, depth + 1),
        }
    }

    fn validate_support_body(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        match object {
            Object::Dictionary(dict) => {
                for (_, value) in dict.iter() {
                    self.validate_support(value, depth + 1)?;
                }
                Ok(())
            }
            Object::Array(items) => {
                for item in items {
                    self.validate_support(item, depth + 1)?;
                }
                Ok(())
            }
            Object::Stream(stream) => self.validate_support_stream(stream, depth),
            Object::String(bytes, _) => self.check_output_string(bytes),
            _ => Ok(()),
        }
    }

    fn validate_support_stream(&mut self, stream: &'a Stream, depth: usize) -> Res<()> {
        if let Some(name) = b_nm(&stream.dict, b"Type") {
            need!(
                UnexpectedEntry,
                name != b"ObjStm" && name != b"XRef",
                "object or cross-reference stream survived"
            );
        }
        self.check_stream_fp(stream)?;
        for (_, value) in stream.dict.iter() {
            self.validate_support(value, depth + 1)?;
        }
        Ok(())
    }
}
