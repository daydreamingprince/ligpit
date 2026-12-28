//! Walking the finished file and checking every reached object on its own.

use super::scan::{BExpectedAnnot, BExpectedAnnotKind};
use super::*;
use lopdf::content::Operation;
use lopdf::{Dictionary, Object, ObjectId, Stream};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

#[derive(Clone, Copy)]
enum FontStreamKind {
    Program { font_file3: bool },
    ToUnicode,
    CMap,
    CidToGidMap,
    CidSet,
}

pub(super) struct BOutputChecker<'a, 'b, 'c> {
    pub(super) out: &'a Document,
    pub(super) visited: BTreeSet<ObjectId>,
    pub(super) active: BTreeSet<ObjectId>,
    pub(super) removed_streams: &'b BTreeSet<&'b [u8]>,
    pub(super) removed_strings: &'b BTreeSet<&'b [u8]>,
    pub(super) cancel: Option<&'c AtomicBool>,
}

impl<'a, 'b, 'c> BOutputChecker<'a, 'b, 'c> {
    fn check_cancel(&self) -> Res<()> {
        super::super::check_cancel(self.cancel)
    }

    fn resolve(&self, object: &'a Object) -> Res<&'a Object> {
        self.check_cancel()?;
        match object {
            Object::Reference(id) => b_out_get(self.out, *id),
            other => Ok(other),
        }
    }

    fn begin(&mut self, object: &'a Object) -> Res<bool> {
        self.check_cancel()?;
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
        self.check_cancel()?;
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
        self.check_cancel()?;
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
        self.check_cancel()?;
        self.claim_ref(object)?;
        b_dict(b_out_obj(self.out, object)?)
    }

    fn check_stream_fp(&mut self, stream: &Stream) -> Res<()> {
        self.check_cancel()?;
        let fingerprint = b_fingerprint(stream);
        need!(
            RemovedStreamContent,
            !self.removed_streams.contains(fingerprint.as_slice()),
            "a stream used only by removed pages is still present"
        );
        Ok(())
    }

    fn check_output_string(&mut self, bytes: &[u8]) -> Res<()> {
        self.check_cancel()?;
        need!(
            RemovedTextString,
            !self.removed_strings.contains(bytes),
            "a text string used only by removed pages is still present"
        );
        Ok(())
    }

    fn check_text_strings(&mut self, ops: &[Operation]) -> Res<()> {
        self.check_cancel()?;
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
        self.check_cancel()?;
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
            return fail(
                C::Verification,
                "page UserUnit differs from the source page",
            );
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
        self.check_cancel()?;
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
        self.check_cancel()?;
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
        self.check_cancel()?;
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
        self.check_cancel()?;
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
                            B_CS => self.validate_colorspace(value, depth + 1)?,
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
        self.check_cancel()?;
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
        need!(
            UnexpectedEntry,
            b_nm(dict, b"Type") == Some(b"Font".as_slice()),
            "font Type is missing or wrong"
        );
        let subtype_obj = b_req(dict, b"Subtype", C::UnexpectedEntry, "font lacks Subtype")?;
        let subtype = subtype_obj
            .as_name()
            .map_err(|_| refusal(C::UnexpectedStructure, "font Subtype is not a name"))?
            .to_vec();
        match subtype.as_slice() {
            b"Type1" | b"MMType1" | b"TrueType" => {
                self.validate_simple_font(dict, depth)?;
            }
            b"Type3" => {
                self.validate_type3_font(dict, depth)?;
            }
            b"Type0" => {
                self.validate_type0_font(dict, depth)?;
            }
            b"CIDFontType0" | b"CIDFontType2" => {
                self.validate_cidfont(dict, &subtype, depth)?;
            }
            _ => return fail(C::UnexpectedStructure, "font Subtype is not supported"),
        }
        Ok(())
    }

    fn validate_simple_font(&mut self, dict: &'a Dictionary, depth: usize) -> Res<()> {
        self.check_cancel()?;
        b_allowed(
            dict,
            &[
                "Type",
                "Subtype",
                "BaseFont",
                "FirstChar",
                "LastChar",
                "Widths",
                "FontDescriptor",
                "Encoding",
                "ToUnicode",
            ],
        )?;
        let base = b_req(dict, b"BaseFont", C::UnexpectedEntry, "font lacks BaseFont")?;
        need!(
            UnexpectedStructure,
            base.as_name().is_ok(),
            "font BaseFont is not a name"
        );
        need!(
            UnexpectedStructure,
            valid_font_widths_dict(dict, false),
            "font Widths are invalid"
        );
        if let Ok(value) = dict.get(b"FontDescriptor") {
            self.validate_font_descriptor(value, depth + 1)?;
        }
        if let Ok(value) = dict.get(b"Encoding") {
            self.validate_simple_encoding(value)?;
        }
        if let Ok(value) = dict.get(b"ToUnicode") {
            self.validate_font_stream(value, FontStreamKind::ToUnicode, depth + 1)?;
        }
        Ok(())
    }

    fn validate_simple_encoding(&self, object: &'a Object) -> Res<()> {
        self.check_cancel()?;
        match object {
            Object::Name(name) => {
                need!(
                    UnexpectedStructure,
                    simple_encoding_name(name),
                    "font Encoding name is not supported"
                );
                Ok(())
            }
            Object::Dictionary(dict) => {
                b_allowed(dict, &["Type", "BaseEncoding", "Differences"])?;
                if let Ok(value) = dict.get(b"Type") {
                    need!(
                        UnexpectedStructure,
                        value.as_name().ok() == Some(b"Encoding".as_slice()),
                        "font Encoding Type is not Encoding"
                    );
                }
                if let Ok(value) = dict.get(b"BaseEncoding") {
                    let name = value.as_name().map_err(|_| {
                        refusal(C::UnexpectedStructure, "BaseEncoding is not a name")
                    })?;
                    need!(
                        UnexpectedStructure,
                        simple_encoding_name(name),
                        "BaseEncoding name is not supported"
                    );
                }
                if let Ok(value) = dict.get(b"Differences") {
                    need!(
                        UnexpectedStructure,
                        valid_font_differences(value),
                        "font Encoding Differences is invalid"
                    );
                }
                Ok(())
            }
            _ => fail(
                C::UnexpectedStructure,
                "font Encoding is not a name or dictionary",
            ),
        }
    }

    fn validate_font_descriptor(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "font descriptor graph is too deep"
        );
        need!(
            UnexpectedStructure,
            self.claim_new_ref(object)?.is_some(),
            "font descriptor is not an indirect object"
        );
        let dict = b_dict(self.resolve(object)?)?;
        b_allowed(
            dict,
            &[
                "Type",
                "FontName",
                "FontFamily",
                "CharSet",
                "FontStretch",
                "Style",
                "Flags",
                "FontWeight",
                "ItalicAngle",
                "Ascent",
                "Descent",
                "Leading",
                "CapHeight",
                "XHeight",
                "StemV",
                "StemH",
                "AvgWidth",
                "MaxWidth",
                "MissingWidth",
                "FontBBox",
                "FontFile",
                "FontFile2",
                "FontFile3",
                "CIDSet",
            ],
        )?;
        need!(
            UnexpectedEntry,
            b_nm(dict, b"Type") == Some(b"FontDescriptor".as_slice()),
            "FontDescriptor Type is missing or wrong"
        );
        let name = b_req(
            dict,
            b"FontName",
            C::UnexpectedEntry,
            "FontDescriptor lacks FontName",
        )?;
        need!(
            UnexpectedStructure,
            name.as_name().is_ok(),
            "FontName is not a name"
        );
        for key in [b"FontFamily".as_slice(), b"CharSet"] {
            if let Ok(value) = dict.get(key) {
                let Object::String(bytes, _) = value else {
                    return fail(C::UnexpectedStructure, "FontDescriptor string is invalid");
                };
                self.check_output_string(bytes)?;
            }
        }
        for key in [b"FontStretch".as_slice(), b"Style"] {
            if let Ok(value) = dict.get(key) {
                need!(
                    UnexpectedStructure,
                    value.as_name().is_ok(),
                    "FontDescriptor name is invalid"
                );
            }
        }
        if let Ok(value) = dict.get(b"Flags") {
            need!(
                UnexpectedStructure,
                plain_int(value).is_some(),
                "FontDescriptor Flags is invalid"
            );
        }
        for key in [
            b"FontWeight".as_slice(),
            b"ItalicAngle",
            b"Ascent",
            b"Descent",
            b"Leading",
            b"CapHeight",
            b"XHeight",
            b"StemV",
            b"StemH",
            b"AvgWidth",
            b"MaxWidth",
            b"MissingWidth",
        ] {
            if let Ok(value) = dict.get(key) {
                need!(
                    UnexpectedStructure,
                    plain_number(value),
                    "FontDescriptor number is invalid"
                );
            }
        }
        if let Ok(value) = dict.get(b"FontBBox") {
            need!(
                UnexpectedStructure,
                valid_number_array(value, Some(4)),
                "FontDescriptor FontBBox is invalid"
            );
        }
        for (key, font_file3) in [
            (b"FontFile".as_slice(), false),
            (b"FontFile2", false),
            (b"FontFile3", true),
        ] {
            if let Ok(value) = dict.get(key) {
                self.validate_font_stream(
                    value,
                    FontStreamKind::Program { font_file3 },
                    depth + 1,
                )?;
            }
        }
        if let Ok(value) = dict.get(b"CIDSet") {
            self.validate_font_stream(value, FontStreamKind::CidSet, depth + 1)?;
        }
        Ok(())
    }

    fn validate_font_filter(&self, object: &'a Object) -> Res<()> {
        self.check_cancel()?;
        match object {
            Object::Name(name) => {
                need!(
                    UnexpectedStructure,
                    standard_stream_filter(name),
                    "font stream Filter is not supported"
                );
                Ok(())
            }
            Object::Array(items) => {
                need!(
                    UnexpectedStructure,
                    !items.is_empty(),
                    "font stream Filter array is empty"
                );
                for item in items {
                    let Object::Name(name) = item else {
                        return fail(
                            C::UnexpectedStructure,
                            "font stream Filter entry is not a name",
                        );
                    };
                    need!(
                        UnexpectedStructure,
                        standard_stream_filter(name),
                        "font stream Filter is not supported"
                    );
                }
                Ok(())
            }
            _ => fail(
                C::UnexpectedStructure,
                "font stream Filter is not a name or array",
            ),
        }
    }

    fn validate_font_decode_parms_dict(&self, dict: &'a Dictionary) -> Res<()> {
        self.check_cancel()?;
        for (key, value) in dict.iter() {
            need!(
                UnexpectedEntry,
                decode_parm_key_allowed(key),
                "unexpected DecodeParms entry"
            );
            need!(
                UnexpectedStructure,
                valid_decode_parm(key, value),
                "DecodeParms field has the wrong type"
            );
        }
        Ok(())
    }

    fn validate_font_decode_parms(&self, object: &'a Object) -> Res<()> {
        self.check_cancel()?;
        match object {
            Object::Null => Ok(()),
            Object::Dictionary(dict) => self.validate_font_decode_parms_dict(dict),
            Object::Array(items) => {
                for item in items {
                    match item {
                        Object::Null => {}
                        Object::Dictionary(dict) => {
                            self.validate_font_decode_parms_dict(dict)?;
                        }
                        _ => {
                            return fail(
                                C::UnexpectedStructure,
                                "DecodeParms array entry is not a dictionary or null",
                            )
                        }
                    }
                }
                Ok(())
            }
            _ => fail(
                C::UnexpectedStructure,
                "DecodeParms is not a dictionary or array",
            ),
        }
    }

    fn validate_font_stream(
        &mut self,
        object: &'a Object,
        kind: FontStreamKind,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "font stream graph is too deep"
        );
        need!(
            UnexpectedStructure,
            self.claim_new_ref(object)?.is_some(),
            "font stream is not an indirect object"
        );
        let stream = b_stream(self.resolve(object)?)?;
        let mut allowed = vec!["Length", "Filter", "DecodeParms"];
        if let FontStreamKind::Program { font_file3 } = kind {
            allowed.extend(["Length1", "Length2", "Length3"]);
            if font_file3 {
                allowed.push("Subtype");
            }
        }
        b_allowed(&stream.dict, &allowed)?;
        if let Ok(value) = stream.dict.get(b"Filter") {
            self.validate_font_filter(value)?;
        }
        if let Ok(value) = stream.dict.get(b"DecodeParms") {
            self.validate_font_decode_parms(value)?;
        }
        match kind {
            FontStreamKind::Program { font_file3 } => {
                for key in [b"Length1".as_slice(), b"Length2", b"Length3"] {
                    if let Ok(value) = stream.dict.get(key) {
                        need!(
                            UnexpectedStructure,
                            plain_int(value).is_some_and(|number| number >= 0),
                            "font program length is invalid"
                        );
                    }
                }
                if font_file3 {
                    if let Ok(value) = stream.dict.get(b"Subtype") {
                        let name = value.as_name().map_err(|_| {
                            refusal(C::UnexpectedStructure, "FontFile3 Subtype is not a name")
                        })?;
                        need!(
                            UnexpectedStructure,
                            valid_font_program_subtype(name),
                            "FontFile3 Subtype is not supported"
                        );
                    }
                }
            }
            FontStreamKind::CidToGidMap => {
                let bytes = b_decode(stream)?;
                need!(
                    UnexpectedStructure,
                    bytes.len() % 2 == 0 && bytes.len() <= 131_072,
                    "CIDToGIDMap stream has an invalid length"
                );
            }
            FontStreamKind::ToUnicode | FontStreamKind::CMap | FontStreamKind::CidSet => {}
        }
        self.check_stream_fp(stream)
    }

    fn validate_cid_system_info(&mut self, object: &'a Object) -> Res<()> {
        self.check_cancel()?;
        let Object::Dictionary(dict) = object else {
            return fail(C::UnexpectedStructure, "CIDSystemInfo is not a dictionary");
        };
        b_allowed(dict, &["Registry", "Ordering", "Supplement"])?;
        need!(
            UnexpectedStructure,
            valid_cid_system_info(dict),
            "CIDSystemInfo is invalid"
        );
        for key in [b"Registry".as_slice(), b"Ordering"] {
            let value = dict
                .get(key)
                .map_err(|_| refusal(C::UnexpectedStructure, "CIDSystemInfo string is invalid"))?;
            let Object::String(bytes, _) = value else {
                return fail(C::UnexpectedStructure, "CIDSystemInfo string is invalid");
            };
            self.check_output_string(bytes)?;
        }
        Ok(())
    }

    fn validate_type0_font(&mut self, dict: &'a Dictionary, depth: usize) -> Res<()> {
        self.check_cancel()?;
        b_allowed(
            dict,
            &[
                "Type",
                "Subtype",
                "BaseFont",
                "Encoding",
                "DescendantFonts",
                "ToUnicode",
            ],
        )?;
        let base = b_req(dict, b"BaseFont", C::UnexpectedEntry, "font lacks BaseFont")?;
        need!(
            UnexpectedStructure,
            base.as_name().is_ok(),
            "font BaseFont is not a name"
        );
        let encoding = b_req(
            dict,
            b"Encoding",
            C::UnexpectedEntry,
            "Type0 font lacks Encoding",
        )?;
        if let Object::Name(name) = encoding {
            need!(
                UnexpectedStructure,
                predefined_cmap_name(name),
                "Type0 Encoding name is not supported"
            );
        } else {
            self.validate_font_stream(encoding, FontStreamKind::CMap, depth + 1)?;
        }
        let descendants = b_req(
            dict,
            b"DescendantFonts",
            C::UnexpectedEntry,
            "Type0 font lacks DescendantFonts",
        )?;
        let Object::Array(items) = descendants else {
            return fail(
                C::UnexpectedStructure,
                "Type0 DescendantFonts is not an array",
            );
        };
        need!(
            UnexpectedStructure,
            items.len() == 1,
            "Type0 DescendantFonts must hold one font"
        );
        let Object::Reference(_) = &items[0] else {
            return fail(
                C::UnexpectedStructure,
                "Type0 descendant font is not an indirect object",
            );
        };
        let target = b_dict(self.resolve(&items[0])?)?;
        need!(
            UnexpectedStructure,
            matches!(
                b_nm(target, b"Subtype"),
                Some(b"CIDFontType0" | b"CIDFontType2")
            ),
            "Type0 descendant is not a CIDFont"
        );
        self.validate_font(&items[0], depth + 1)?;
        if let Ok(value) = dict.get(b"ToUnicode") {
            self.validate_font_stream(value, FontStreamKind::ToUnicode, depth + 1)?;
        }
        Ok(())
    }

    fn validate_cidfont(&mut self, dict: &'a Dictionary, subtype: &[u8], depth: usize) -> Res<()> {
        self.check_cancel()?;
        let mut allowed = vec![
            "Type",
            "Subtype",
            "BaseFont",
            "CIDSystemInfo",
            "FontDescriptor",
            "DW",
            "DW2",
            "W",
            "W2",
            "CIDFontVersion",
            "CIDFontRevision",
            "CIDFontType",
            "CIDCount",
        ];
        if subtype == b"CIDFontType2" {
            allowed.push("CIDToGIDMap");
        }
        b_allowed(dict, &allowed)?;
        let base = b_req(
            dict,
            b"BaseFont",
            C::UnexpectedEntry,
            "CIDFont lacks BaseFont",
        )?;
        need!(
            UnexpectedStructure,
            base.as_name().is_ok(),
            "font BaseFont is not a name"
        );
        let info = b_req(
            dict,
            b"CIDSystemInfo",
            C::UnexpectedEntry,
            "CIDFont lacks CIDSystemInfo",
        )?;
        self.validate_cid_system_info(info)?;
        if let Ok(value) = dict.get(b"FontDescriptor") {
            self.validate_font_descriptor(value, depth + 1)?;
        }
        if let Ok(value) = dict.get(b"DW") {
            need!(
                UnexpectedStructure,
                plain_number(value),
                "CIDFont DW is not a number"
            );
        }
        if let Ok(value) = dict.get(b"DW2") {
            need!(
                UnexpectedStructure,
                valid_number_array(value, Some(2)),
                "CIDFont DW2 is not two numbers"
            );
        }
        if let Ok(value) = dict.get(b"W") {
            need!(
                UnexpectedStructure,
                valid_cid_w_array(value),
                "CIDFont W is invalid"
            );
        }
        if let Ok(value) = dict.get(b"W2") {
            need!(
                UnexpectedStructure,
                valid_cid_w2_array(value),
                "CIDFont W2 is invalid"
            );
        }
        if subtype == b"CIDFontType2" {
            if let Ok(value) = dict.get(b"CIDToGIDMap") {
                if let Object::Name(name) = value {
                    need!(
                        UnexpectedStructure,
                        name == b"Identity",
                        "CIDToGIDMap name is not Identity"
                    );
                } else {
                    self.validate_font_stream(value, FontStreamKind::CidToGidMap, depth + 1)?;
                }
            }
        }
        for key in [
            b"CIDFontVersion".as_slice(),
            b"CIDFontRevision",
            b"CIDFontType",
            b"CIDCount",
        ] {
            if let Ok(value) = dict.get(key) {
                need!(
                    UnexpectedStructure,
                    plain_int(value).is_some(),
                    "CIDFont integer field is invalid"
                );
            }
        }
        Ok(())
    }

    fn validate_type3_font(&mut self, dict: &'a Dictionary, depth: usize) -> Res<()> {
        self.check_cancel()?;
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
        if let Ok(value) = dict.get(b"Name") {
            need!(
                UnexpectedStructure,
                value.as_name().is_ok(),
                "Type3 Name is not a name"
            );
        }
        let bbox = b_req(
            dict,
            b"FontBBox",
            C::UnexpectedEntry,
            "Type3 font lacks FontBBox",
        )?;
        need!(
            UnexpectedStructure,
            valid_number_array(bbox, Some(4)),
            "Type3 FontBBox is not four numbers"
        );
        let matrix = b_req(
            dict,
            b"FontMatrix",
            C::UnexpectedEntry,
            "Type3 font lacks FontMatrix",
        )?;
        need!(
            UnexpectedStructure,
            valid_number_array(matrix, Some(6)),
            "Type3 FontMatrix is not six numbers"
        );
        need!(
            UnexpectedStructure,
            valid_font_widths_dict(dict, true),
            "Type3 font Widths are invalid"
        );
        let encoding = b_req(
            dict,
            b"Encoding",
            C::UnexpectedEntry,
            "Type3 font lacks Encoding",
        )?;
        self.validate_simple_encoding(encoding)?;
        if let Ok(value) = dict.get(b"FontDescriptor") {
            self.validate_font_descriptor(value, depth + 1)?;
        }
        if let Ok(value) = dict.get(b"ToUnicode") {
            self.validate_font_stream(value, FontStreamKind::ToUnicode, depth + 1)?;
        }
        let char_obj = b_req(
            dict,
            b"CharProcs",
            C::UnexpectedEntry,
            "Type3 font lacks CharProcs",
        )?;
        let char_procs = self.resource_dict(char_obj)?;
        let mut glyph_used = BUsedNames::default();
        for (_, glyph_obj) in char_procs.iter() {
            need!(
                UnexpectedStructure,
                self.claim_new_ref(glyph_obj)?.is_some(),
                "Type3 glyph is not an indirect stream"
            );
            let stream = b_stream(self.resolve(glyph_obj)?)?;
            b_allowed(&stream.dict, &["Length"])?;
            self.check_stream_fp(stream)?;
            let bytes = b_decode(stream)?;
            let ops = b_parse(&bytes)?;
            self.check_text_strings(&ops)?;
            glyph_used.merge(b_collect_used(&ops)?);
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
        self.check_cancel()?;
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
            self.validate_image_object(object, depth)
        } else {
            fail(C::UnexpectedEntry, "XObject is neither Form nor Image")
        }
    }

    fn validate_image_object(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "image chain is too deep or cyclic"
        );
        if self.begin(object)? {
            return Ok(());
        }
        let stream = b_stream(self.resolve(object)?)?;
        self.validate_image_body(stream, depth)
    }

    fn validate_image_filter(&mut self, object: &'a Object) -> Res<()> {
        self.check_cancel()?;
        self.mark_ref(object)?;
        match self.resolve(object)? {
            Object::Name(_) => Ok(()),
            Object::Array(items) => {
                need!(
                    UnexpectedStructure,
                    !items.is_empty(),
                    "image Filter array is empty"
                );
                for item in items {
                    self.mark_ref(item)?;
                    need!(
                        UnexpectedStructure,
                        self.resolve(item)?.as_name().is_ok(),
                        "image Filter entry is not a name"
                    );
                }
                Ok(())
            }
            _ => fail(
                C::UnexpectedStructure,
                "image Filter is not a name or array",
            ),
        }
    }

    fn validate_decode_parms_dict(&mut self, dict: &'a Dictionary) -> Res<()> {
        self.check_cancel()?;
        for (key, value) in dict.iter() {
            need!(
                UnexpectedEntry,
                decode_parm_key_allowed(key),
                "unexpected DecodeParms entry"
            );
            self.mark_ref(value)?;
            need!(
                UnexpectedStructure,
                valid_decode_parm(key, self.resolve(value)?),
                "DecodeParms field has the wrong type"
            );
        }
        Ok(())
    }

    fn validate_decode_parms(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "DecodeParms graph is too deep"
        );
        self.mark_ref(object)?;
        match self.resolve(object)? {
            Object::Null => Ok(()),
            Object::Dictionary(dict) => self.validate_decode_parms_dict(dict),
            Object::Array(items) => {
                for item in items {
                    self.mark_ref(item)?;
                    match self.resolve(item)? {
                        Object::Null => {}
                        Object::Dictionary(dict) => self.validate_decode_parms_dict(dict)?,
                        _ => {
                            return fail(
                                C::UnexpectedStructure,
                                "DecodeParms array entry is not a dictionary or null",
                            )
                        }
                    }
                }
                Ok(())
            }
            _ => fail(
                C::UnexpectedStructure,
                "DecodeParms is not a dictionary or array",
            ),
        }
    }

    fn validate_image_alternates(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "image alternate graph is too deep"
        );
        self.mark_ref(object)?;
        let Object::Array(entries) = self.resolve(object)? else {
            return fail(C::UnexpectedStructure, "image Alternates is not an array");
        };
        for entry in entries {
            self.mark_ref(entry)?;
            let Object::Dictionary(entry) = self.resolve(entry)? else {
                return fail(
                    C::UnexpectedStructure,
                    "image alternate is not a dictionary",
                );
            };
            b_allowed(entry, &["Image", "DefaultForPrinting"])?;
            let image = b_req(
                entry,
                b"Image",
                C::UnexpectedEntry,
                "image alternate lacks Image",
            )?;
            self.validate_image_object(image, depth + 1)?;
            if let Ok(flag) = entry.get(b"DefaultForPrinting") {
                self.mark_ref(flag)?;
                need!(
                    UnexpectedStructure,
                    matches!(self.resolve(flag)?, Object::Boolean(_)),
                    "image alternate DefaultForPrinting is not boolean"
                );
            }
        }
        Ok(())
    }

    fn validate_form_object(&mut self, object: &'a Object, depth: usize) -> Res<Vec<u8>> {
        self.check_cancel()?;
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
        self.check_cancel()?;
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
        self.check_cancel()?;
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
        if let Ok(kind) = stream.dict.get(b"Type") {
            self.mark_ref(kind)?;
            need!(
                UnexpectedEntry,
                self.resolve(kind)?.as_name().ok() == Some(b"XObject".as_slice()),
                "image Type is missing or wrong"
            );
        }
        let mut has_width = false;
        let mut has_height = false;
        let mut has_bpc = false;
        let mut image_mask = false;
        for (key, value) in stream.dict.iter() {
            match key.as_slice() {
                b"Type" | b"Subtype" | b"Length" => {}
                b"Width" | b"Height" => {
                    self.mark_ref(value)?;
                    need!(
                        UnexpectedStructure,
                        plain_int(self.resolve(value)?).is_some_and(|number| number > 0),
                        "image Width or Height is not a positive integer"
                    );
                    if key.as_slice() == b"Width" {
                        has_width = true;
                    } else {
                        has_height = true;
                    }
                }
                b"BitsPerComponent" => {
                    self.mark_ref(value)?;
                    need!(
                        UnexpectedStructure,
                        plain_int(self.resolve(value)?)
                            .is_some_and(|number| matches!(number, 1 | 2 | 4 | 8 | 16)),
                        "image BitsPerComponent is invalid"
                    );
                    has_bpc = true;
                }
                b"ImageMask" => {
                    self.mark_ref(value)?;
                    let Object::Boolean(flag) = self.resolve(value)? else {
                        return fail(C::UnexpectedStructure, "image ImageMask is not boolean");
                    };
                    image_mask = *flag;
                }
                b"ColorSpace" => self.validate_colorspace(value, depth + 1)?,
                b"Decode" => {
                    self.mark_ref(value)?;
                    need!(
                        UnexpectedStructure,
                        valid_even_number_array(self.resolve(value)?),
                        "image Decode is not a paired number array"
                    );
                }
                b"DecodeParms" => self.validate_decode_parms(value, depth + 1)?,
                b"Filter" => self.validate_image_filter(value)?,
                b"Intent" => {
                    self.mark_ref(value)?;
                    need!(
                        UnexpectedStructure,
                        self.resolve(value)?.as_name().is_ok(),
                        "image Intent is not a name"
                    );
                }
                b"Interpolate" => {
                    self.mark_ref(value)?;
                    need!(
                        UnexpectedStructure,
                        matches!(self.resolve(value)?, Object::Boolean(_)),
                        "image Interpolate is not boolean"
                    );
                }
                b"Mask" => {
                    if matches!(self.resolve(value)?, Object::Array(_)) {
                        self.mark_ref(value)?;
                        let Object::Array(items) = self.resolve(value)? else {
                            unreachable!("checked above");
                        };
                        need!(
                            UnexpectedStructure,
                            !items.is_empty() && items.iter().all(plain_number),
                            "image Mask is not a number array"
                        );
                    } else if matches!(self.resolve(value)?, Object::Stream(_)) {
                        self.validate_image_object(value, depth + 1)?;
                    } else {
                        return fail(
                            C::UnexpectedStructure,
                            "image Mask is not a number array or image",
                        );
                    }
                }
                b"SMask" => {
                    need!(
                        UnexpectedStructure,
                        matches!(self.resolve(value)?, Object::Stream(_)),
                        "image SMask is not an image"
                    );
                    self.validate_image_object(value, depth + 1)?;
                }
                b"Alternates" => self.validate_image_alternates(value, depth + 1)?,
                _ => return fail(C::UnexpectedEntry, "unexpected image entry"),
            }
        }
        need!(
            UnexpectedEntry,
            has_width && has_height,
            "image lacks Width or Height"
        );
        need!(
            UnexpectedEntry,
            has_bpc || image_mask,
            "image lacks BitsPerComponent"
        );
        self.check_stream_fp(stream)?;
        Ok(())
    }

    fn validate_pattern(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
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

    fn mark_ref(&mut self, object: &'a Object) -> Res<()> {
        self.check_cancel()?;
        if let Object::Reference(id) = object {
            need!(
                OutputUnreadable,
                self.out.objects.contains_key(id),
                "missing finished object"
            );
            self.visited.insert(*id);
        }
        Ok(())
    }

    fn validate_shading(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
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
        let (dict, stream) = match resolved {
            Object::Dictionary(dict) => {
                b_allowed(dict, &keys)?;
                (dict, None)
            }
            Object::Stream(stream) => {
                let mut stream_keys = keys.to_vec();
                stream_keys.extend(["Filter", "DecodeParms", "Length"]);
                b_allowed(&stream.dict, &stream_keys)?;
                (&stream.dict, Some(stream))
            }
            _ => {
                return fail(
                    C::UnexpectedStructure,
                    "shading is not a dictionary or stream",
                )
            }
        };
        if let Ok(value) = dict.get(b"Type") {
            need!(
                UnexpectedEntry,
                value.as_name().ok() == Some(b"Shading".as_slice()),
                "shading Type is missing or wrong"
            );
        }
        let shading_type = match dict.get(b"ShadingType") {
            Ok(value) => plain_int(value)
                .filter(|number| (1..=7).contains(number))
                .ok_or_else(|| refusal(C::UnexpectedStructure, "shading ShadingType is invalid"))?,
            Err(_) => return fail(C::UnexpectedEntry, "shading lacks ShadingType"),
        };
        if stream.is_some() != (4..=7).contains(&shading_type) {
            return fail(
                C::UnexpectedStructure,
                "shading container does not match ShadingType",
            );
        }
        let colorspace = b_req(
            dict,
            b"ColorSpace",
            C::UnexpectedEntry,
            "shading lacks ColorSpace",
        )?;
        self.validate_colorspace(colorspace, depth + 1)?;
        if let Ok(value) = dict.get(b"Background") {
            need!(
                UnexpectedStructure,
                valid_number_array(value, None),
                "shading Background is not a number array"
            );
        }
        if let Ok(value) = dict.get(b"BBox") {
            need!(
                UnexpectedStructure,
                valid_number_array(value, Some(4)),
                "shading BBox is not four numbers"
            );
        }
        if let Ok(value) = dict.get(b"AntiAlias") {
            need!(
                UnexpectedStructure,
                matches!(value, Object::Boolean(_)),
                "shading AntiAlias is not boolean"
            );
        }
        if let Ok(value) = dict.get(b"Coords") {
            let expected = match shading_type {
                2 => Some(4),
                3 => Some(6),
                _ => None,
            };
            need!(
                UnexpectedStructure,
                valid_number_array(value, expected),
                "shading Coords is not a number array of the right size"
            );
        }
        if let Ok(value) = dict.get(b"Domain") {
            need!(
                UnexpectedStructure,
                valid_even_number_array(value),
                "shading Domain is not a paired number array"
            );
        }
        match dict.get(b"Function") {
            Ok(value) => self.validate_function(value, depth + 1)?,
            Err(_) if (1..=3).contains(&shading_type) => {
                return fail(C::UnexpectedEntry, "shading lacks Function")
            }
            Err(_) => {}
        }
        if let Ok(value) = dict.get(b"Extend") {
            let Object::Array(items) = value else {
                return fail(C::UnexpectedStructure, "shading Extend is not an array");
            };
            need!(
                UnexpectedStructure,
                items.len() == 2 && items.iter().all(|item| matches!(item, Object::Boolean(_))),
                "shading Extend is not two booleans"
            );
        }
        if let Some(stream) = stream {
            self.check_stream_fp(stream)?;
            b_decode(stream)?;
        }
        for (_, value) in dict.iter() {
            self.validate_support(value, depth + 1)?;
        }
        Ok(())
    }

    fn validate_function(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "function chain is too deep or cyclic"
        );
        if self.begin(object)? {
            return Ok(());
        }
        let resolved = self.resolve(object)?;
        match resolved {
            Object::Array(items) => {
                for item in items {
                    self.validate_function(item, depth + 1)?;
                }
                Ok(())
            }
            Object::Dictionary(dict) => {
                let function_type = self.function_type(dict)?;
                need!(
                    UnexpectedStructure,
                    matches!(function_type, 1..=3),
                    "function dictionary has a stream-only type"
                );
                let keys: &[&str] = match function_type {
                    1 | 2 => &["FunctionType", "Domain", "Range", "C0", "C1", "N"],
                    3 => &[
                        "FunctionType",
                        "Domain",
                        "Range",
                        "Functions",
                        "Bounds",
                        "Encode",
                    ],
                    _ => &[],
                };
                b_allowed(dict, keys)?;
                self.validate_function_dict(dict, function_type, depth)
            }
            Object::Stream(stream) => {
                let function_type = self.function_type(&stream.dict)?;
                need!(
                    UnexpectedStructure,
                    matches!(function_type, 0 | 4),
                    "function stream has a dictionary-only type"
                );
                let keys: &[&str] = match function_type {
                    0 => &[
                        "FunctionType",
                        "Domain",
                        "Range",
                        "Size",
                        "BitsPerSample",
                        "Encode",
                        "Decode",
                        "Length",
                    ],
                    _ => &["FunctionType", "Domain", "Range", "Length"],
                };
                b_allowed(&stream.dict, keys)?;
                self.validate_function_dict(&stream.dict, function_type, depth)?;
                self.check_stream_fp(stream)?;
                b_decode(stream)?;
                for (_, value) in stream.dict.iter() {
                    self.validate_support(value, depth + 1)?;
                }
                Ok(())
            }
            _ => fail(
                C::UnexpectedStructure,
                "function is not a dictionary or stream",
            ),
        }
    }

    fn function_type(&self, dict: &Dictionary) -> Res<i64> {
        self.check_cancel()?;
        match dict.get(b"FunctionType") {
            Ok(value) => plain_int(value)
                .filter(|kind| (0..=4).contains(kind))
                .ok_or_else(|| refusal(C::UnexpectedStructure, "function type is invalid")),
            Err(_) => fail(C::UnexpectedEntry, "function lacks FunctionType"),
        }
    }

    fn validate_function_dict(
        &mut self,
        dict: &'a Dictionary,
        function_type: i64,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
        let domain = b_req(dict, b"Domain", C::UnexpectedEntry, "function lacks Domain")?;
        need!(
            UnexpectedStructure,
            valid_even_number_array(domain),
            "function Domain is not a paired number array"
        );
        if let Ok(value) = dict.get(b"Range") {
            need!(
                UnexpectedStructure,
                valid_even_number_array(value),
                "function Range is not a paired number array"
            );
        }
        match function_type {
            0 => {
                let size = b_req(
                    dict,
                    b"Size",
                    C::UnexpectedEntry,
                    "sampled function lacks Size",
                )?;
                let Object::Array(size_items) = size else {
                    return fail(
                        C::UnexpectedStructure,
                        "sampled function Size is not an array",
                    );
                };
                need!(
                    UnexpectedStructure,
                    !size_items.is_empty()
                        && size_items
                            .iter()
                            .all(|item| plain_int(item).is_some_and(|value| value > 0)),
                    "sampled function Size is invalid"
                );
                let bits = b_req(
                    dict,
                    b"BitsPerSample",
                    C::UnexpectedEntry,
                    "sampled function lacks BitsPerSample",
                )?;
                need!(
                    UnexpectedStructure,
                    plain_int(bits).is_some_and(|value| (1..=32).contains(&value)),
                    "sampled function BitsPerSample is invalid"
                );
                if let Ok(value) = dict.get(b"Encode") {
                    need!(
                        UnexpectedStructure,
                        valid_number_array(value, Some(2 * size_items.len())),
                        "sampled function Encode has the wrong size"
                    );
                }
                if let Ok(value) = dict.get(b"Decode") {
                    need!(
                        UnexpectedStructure,
                        valid_even_number_array(value),
                        "sampled function Decode is invalid"
                    );
                }
            }
            1 | 2 => {
                for key in [b"C0".as_slice(), b"C1"] {
                    if let Ok(value) = dict.get(key) {
                        need!(
                            UnexpectedStructure,
                            valid_number_array(value, None)
                                && !value.as_array().expect("checked").is_empty(),
                            "function colour array is invalid"
                        );
                    }
                }
                let exponent = b_req(
                    dict,
                    b"N",
                    C::UnexpectedEntry,
                    "exponential function lacks N",
                )?;
                need!(
                    UnexpectedStructure,
                    positive_number(exponent),
                    "exponential function N is invalid"
                );
            }
            3 => {
                let functions = b_req(
                    dict,
                    b"Functions",
                    C::UnexpectedEntry,
                    "stitching function lacks Functions",
                )?;
                let Object::Array(items) = functions else {
                    return fail(
                        C::UnexpectedStructure,
                        "stitching function Functions is not an array",
                    );
                };
                need!(
                    UnexpectedStructure,
                    !items.is_empty() && items.len() <= 64,
                    "stitching function has the wrong number of functions"
                );
                for item in items {
                    self.validate_function(item, depth + 1)?;
                }
                let bounds = b_req(
                    dict,
                    b"Bounds",
                    C::UnexpectedEntry,
                    "stitching function lacks Bounds",
                )?;
                need!(
                    UnexpectedStructure,
                    valid_number_array(bounds, Some(items.len() - 1)),
                    "stitching function Bounds has the wrong size"
                );
                let encode = b_req(
                    dict,
                    b"Encode",
                    C::UnexpectedEntry,
                    "stitching function lacks Encode",
                )?;
                need!(
                    UnexpectedStructure,
                    valid_number_array(encode, Some(2 * items.len())),
                    "stitching function Encode has the wrong size"
                );
            }
            4 => {}
            _ => return fail(C::UnexpectedStructure, "function type is invalid"),
        }
        for (_, value) in dict.iter() {
            self.validate_support(value, depth + 1)?;
        }
        Ok(())
    }

    fn validate_colorspace(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "colour space chain is too deep"
        );
        if self.begin(object)? {
            return Ok(());
        }
        let resolved = self.resolve(object)?;
        let items = match resolved {
            Object::Name(_) => return Ok(()),
            Object::Array(items) => items,
            _ => {
                return fail(
                    C::UnexpectedStructure,
                    "colour space is not a name or array",
                )
            }
        };
        let Some(first) = items.first().and_then(|item| item.as_name().ok()) else {
            return fail(
                C::UnexpectedStructure,
                "colour space array lacks a leading name",
            );
        };
        let family = first.to_vec();
        match family.as_slice() {
            b"ICCBased" => {
                need!(
                    UnexpectedStructure,
                    items.len() == 2,
                    "ICCBased colour space has the wrong size"
                );
                self.validate_icc_stream(&items[1], depth + 1)?;
            }
            b"Separation" => {
                need!(
                    UnexpectedStructure,
                    items.len() == 4,
                    "Separation colour space has the wrong size"
                );
                need!(
                    UnexpectedStructure,
                    items[1].as_name().is_ok(),
                    "Separation colorant is not a name"
                );
                self.validate_colorspace(&items[2], depth + 1)?;
                self.validate_function(&items[3], depth + 1)?;
            }
            b"DeviceN" => {
                need!(
                    UnexpectedStructure,
                    items.len() == 4 || items.len() == 5,
                    "DeviceN colour space has the wrong size"
                );
                let Object::Array(names) = &items[1] else {
                    return fail(
                        C::UnexpectedStructure,
                        "DeviceN colorant names are not an array",
                    );
                };
                need!(
                    UnexpectedStructure,
                    !names.is_empty() && names.iter().all(|item| item.as_name().is_ok()),
                    "DeviceN colorant names are invalid"
                );
                self.validate_colorspace(&items[2], depth + 1)?;
                self.validate_function(&items[3], depth + 1)?;
                if let Some(attrs) = items.get(4) {
                    self.validate_device_n_attrs(attrs, depth + 1)?;
                }
            }
            b"Indexed" => {
                need!(
                    UnexpectedStructure,
                    items.len() == 4,
                    "Indexed colour space has the wrong size"
                );
                self.validate_colorspace(&items[1], depth + 1)?;
                need!(
                    UnexpectedStructure,
                    plain_int(&items[2]).is_some_and(|value| (0..=255).contains(&value)),
                    "Indexed hival is invalid"
                );
                match &items[3] {
                    Object::String(bytes, _) => self.check_output_string(bytes)?,
                    Object::Stream(stream) => {
                        self.mark_ref(&items[3])?;
                        b_allowed(&stream.dict, &["Length"])?;
                        self.check_stream_fp(stream)?;
                        b_decode(stream)?;
                        for (_, value) in stream.dict.iter() {
                            self.validate_support(value, depth + 1)?;
                        }
                    }
                    Object::Reference(_) => {
                        self.validate_indexed_lookup_stream(&items[3], depth + 1)?
                    }
                    _ => {
                        return fail(
                            C::UnexpectedStructure,
                            "Indexed lookup is not a string or stream",
                        )
                    }
                }
            }
            b"Pattern" => {
                need!(
                    UnexpectedStructure,
                    items.len() == 1 || items.len() == 2,
                    "Pattern colour space has the wrong size"
                );
                if let Some(base) = items.get(1) {
                    self.validate_colorspace(base, depth + 1)?;
                }
            }
            b"CalGray" | b"CalRGB" | b"Lab" => {
                need!(
                    UnexpectedStructure,
                    items.len() == 2,
                    "calibrated colour space has the wrong size"
                );
                self.mark_ref(&items[1])?;
                let Object::Dictionary(params) = self.resolve(&items[1])? else {
                    return fail(
                        C::UnexpectedStructure,
                        "calibrated colour space parameters are not a dictionary",
                    );
                };
                self.validate_calibrated(&family, params, depth + 1)?;
            }
            b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" => {
                need!(
                    UnexpectedStructure,
                    items.len() == 1,
                    "device colour space array has extra entries"
                );
            }
            _ => return fail(C::UnexpectedStructure, "unknown colour space family"),
        }
        Ok(())
    }

    fn validate_indexed_lookup_stream(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        if self.begin(object)? {
            return Ok(());
        }
        let stream = b_stream(self.resolve(object)?)?;
        b_allowed(&stream.dict, &["Length"])?;
        self.check_stream_fp(stream)?;
        b_decode(stream)?;
        for (_, value) in stream.dict.iter() {
            self.validate_support(value, depth + 1)?;
        }
        Ok(())
    }

    fn validate_calibrated(
        &mut self,
        family: &[u8],
        params: &'a Dictionary,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
        let allowed: &[&str] = match family {
            b"CalGray" => &["WhitePoint", "BlackPoint", "Gamma"],
            b"CalRGB" => &["WhitePoint", "BlackPoint", "Gamma", "Matrix"],
            _ => &["WhitePoint", "BlackPoint", "Range"],
        };
        b_allowed(params, allowed)?;
        let white = b_req(
            params,
            b"WhitePoint",
            C::UnexpectedEntry,
            "calibrated colour space lacks WhitePoint",
        )?;
        need!(
            UnexpectedStructure,
            valid_number_array(white, Some(3)),
            "WhitePoint is not three numbers"
        );
        if let Ok(value) = params.get(b"BlackPoint") {
            need!(
                UnexpectedStructure,
                valid_number_array(value, Some(3)),
                "BlackPoint is not three numbers"
            );
        }
        if family == b"CalGray" {
            if let Ok(value) = params.get(b"Gamma") {
                need!(
                    UnexpectedStructure,
                    positive_number(value),
                    "CalGray Gamma is not a positive number"
                );
            }
        } else if family == b"CalRGB" {
            if let Ok(value) = params.get(b"Gamma") {
                need!(
                    UnexpectedStructure,
                    valid_number_array(value, Some(3)),
                    "CalRGB Gamma is not three numbers"
                );
            }
            if let Ok(value) = params.get(b"Matrix") {
                need!(
                    UnexpectedStructure,
                    valid_number_array(value, Some(9)),
                    "CalRGB Matrix is not nine numbers"
                );
            }
        } else if let Ok(value) = params.get(b"Range") {
            need!(
                UnexpectedStructure,
                valid_number_array(value, Some(4)),
                "Lab Range is not four numbers"
            );
        }
        for (_, value) in params.iter() {
            self.validate_support(value, depth + 1)?;
        }
        Ok(())
    }

    fn validate_device_n_attrs(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "DeviceN attributes are too deep"
        );
        self.mark_ref(object)?;
        let Object::Dictionary(attrs) = self.resolve(object)? else {
            return fail(
                C::UnexpectedStructure,
                "DeviceN attributes are not a dictionary",
            );
        };
        b_allowed(attrs, &["Subtype", "Colorants", "Process", "MixingHints"])?;
        if let Ok(value) = attrs.get(b"Subtype") {
            need!(
                UnexpectedStructure,
                value.as_name().is_ok(),
                "DeviceN Subtype is not a name"
            );
        }
        if let Ok(value) = attrs.get(b"Colorants") {
            self.mark_ref(value)?;
            let Object::Dictionary(colorants) = self.resolve(value)? else {
                return fail(
                    C::UnexpectedStructure,
                    "DeviceN Colorants is not a dictionary",
                );
            };
            for (_, space) in colorants.iter() {
                self.validate_colorspace(space, depth + 1)?;
            }
        }
        if let Ok(value) = attrs.get(b"Process") {
            self.mark_ref(value)?;
            let Object::Dictionary(process) = self.resolve(value)? else {
                return fail(
                    C::UnexpectedStructure,
                    "DeviceN Process is not a dictionary",
                );
            };
            b_allowed(process, &["ColorSpace", "Components"])?;
            if let Ok(space) = process.get(b"ColorSpace") {
                self.validate_colorspace(space, depth + 1)?;
            }
            if let Ok(components) = process.get(b"Components") {
                let Object::Array(items) = components else {
                    return fail(
                        C::UnexpectedStructure,
                        "DeviceN Process Components is not an array",
                    );
                };
                need!(
                    UnexpectedStructure,
                    items.iter().all(|item| item.as_name().is_ok()),
                    "DeviceN Process Components is invalid"
                );
            }
        }
        if let Ok(value) = attrs.get(b"MixingHints") {
            self.mark_ref(value)?;
            let Object::Dictionary(hints) = self.resolve(value)? else {
                return fail(
                    C::UnexpectedStructure,
                    "DeviceN MixingHints is not a dictionary",
                );
            };
            b_allowed(hints, &["Background", "Opacity", "Knockout"])?;
            for (_, flag) in hints.iter() {
                need!(
                    UnexpectedStructure,
                    matches!(flag, Object::Boolean(_)),
                    "DeviceN mixing hint is not boolean"
                );
                self.validate_support(flag, depth + 1)?;
            }
        }
        for (_, value) in attrs.iter() {
            self.validate_support(value, depth + 1)?;
        }
        Ok(())
    }

    fn validate_icc_stream(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "ICCBased stream chain is too deep"
        );
        if self.begin(object)? {
            return Ok(());
        }
        let stream = b_stream(self.resolve(object)?)?;
        b_allowed(&stream.dict, &["N", "Alternate", "Range", "Length"])?;
        let n = match stream.dict.get(b"N") {
            Ok(value) => plain_int(value)
                .filter(|count| (1..=4).contains(count))
                .ok_or_else(|| refusal(C::UnexpectedStructure, "ICCBased N is invalid"))?,
            Err(_) => return fail(C::UnexpectedEntry, "ICCBased stream lacks N"),
        };
        if let Ok(value) = stream.dict.get(b"Alternate") {
            self.validate_colorspace(value, depth + 1)?;
        }
        if let Ok(value) = stream.dict.get(b"Range") {
            need!(
                UnexpectedStructure,
                valid_number_array(value, Some((2 * n) as usize)),
                "ICCBased Range does not match N"
            );
        }
        self.check_stream_fp(stream)?;
        let bytes = b_decode(stream)?;
        need!(
            UnexpectedStructure,
            bytes.len() >= 128,
            "ICC profile is too short"
        );
        need!(
            UnexpectedStructure,
            &bytes[36..40] == b"acsp",
            "ICC profile signature is wrong"
        );
        let declared = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        need!(
            UnexpectedStructure,
            declared == bytes.len(),
            "ICC profile size does not match its stream"
        );
        for (key, value) in stream.dict.iter() {
            if key.as_slice() != b"N" {
                self.validate_support(value, depth + 1)?;
            }
        }
        Ok(())
    }

    fn validate_extgstate(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "graphics state chain is too deep"
        );
        if self.begin(object)? {
            return Ok(());
        }
        let dict = b_dict(self.resolve(object)?)?;
        b_allowed(
            dict,
            &[
                "Type", "LW", "LC", "LJ", "ML", "D", "RI", "OP", "op", "OPM", "Font", "BG", "BG2",
                "UCR", "UCR2", "TR", "TR2", "FL", "SM", "SA", "BM", "SMask", "CA", "ca", "AIS",
                "TK",
            ],
        )?;
        for (key, value) in dict.iter() {
            match key.as_slice() {
                b"Type" => {
                    self.mark_ref(value)?;
                    need!(
                        UnexpectedEntry,
                        self.resolve(value)?.as_name().ok() == Some(b"ExtGState".as_slice()),
                        "ExtGState Type is missing or wrong"
                    );
                }
                b"LW" | b"ML" | b"FL" | b"SM" | b"CA" | b"ca" => {
                    self.mark_ref(value)?;
                    need!(
                        UnexpectedStructure,
                        plain_number(self.resolve(value)?),
                        "ExtGState numeric field is not a number"
                    );
                }
                b"LC" | b"LJ" | b"OPM" => {
                    self.mark_ref(value)?;
                    need!(
                        UnexpectedStructure,
                        plain_int(self.resolve(value)?).is_some(),
                        "ExtGState integer field is not an integer"
                    );
                }
                b"OP" | b"op" | b"SA" | b"AIS" | b"TK" => {
                    self.mark_ref(value)?;
                    need!(
                        UnexpectedStructure,
                        matches!(self.resolve(value)?, Object::Boolean(_)),
                        "ExtGState boolean field is not a boolean"
                    );
                }
                b"RI" => {
                    self.mark_ref(value)?;
                    need!(
                        UnexpectedStructure,
                        self.resolve(value)?.as_name().is_ok(),
                        "ExtGState RI is not a name"
                    );
                }
                b"D" => {
                    self.mark_ref(value)?;
                    let Object::Array(items) = self.resolve(value)? else {
                        return fail(C::UnexpectedStructure, "ExtGState D is not an array");
                    };
                    need!(
                        UnexpectedStructure,
                        items.len() == 2,
                        "ExtGState D has the wrong size"
                    );
                    let Object::Array(dashes) = self.resolve(&items[0])? else {
                        return fail(
                            C::UnexpectedStructure,
                            "ExtGState dash array is not an array",
                        );
                    };
                    need!(
                        UnexpectedStructure,
                        dashes
                            .iter()
                            .all(|item| matches!(item, Object::Integer(_) | Object::Real(_)))
                            && plain_number(self.resolve(&items[1])?),
                        "ExtGState dash entries are not numbers"
                    );
                }
                b"BM" => {
                    self.mark_ref(value)?;
                    match self.resolve(value)? {
                        Object::Name(_) => {}
                        Object::Array(items) => {
                            need!(
                                UnexpectedStructure,
                                !items.is_empty()
                                    && items.iter().all(|item| item.as_name().is_ok()),
                                "ExtGState BM array is invalid"
                            );
                        }
                        _ => {
                            return fail(
                                C::UnexpectedStructure,
                                "ExtGState BM is not a name or array",
                            )
                        }
                    }
                }
                b"Font" => {
                    self.mark_ref(value)?;
                    let Object::Array(items) = self.resolve(value)? else {
                        return fail(C::UnexpectedStructure, "ExtGState Font is not an array");
                    };
                    need!(
                        UnexpectedStructure,
                        items.len() == 2,
                        "ExtGState Font array has the wrong size"
                    );
                    self.validate_font(&items[0], depth + 1)?;
                    self.mark_ref(&items[1])?;
                    need!(
                        UnexpectedStructure,
                        plain_number(self.resolve(&items[1])?),
                        "ExtGState Font size is not a number"
                    );
                }
                b"SMask" => {
                    self.mark_ref(value)?;
                    match self.resolve(value)? {
                        Object::Name(_) => {}
                        Object::Dictionary(mask) => {
                            b_allowed(mask, &["S", "G", "BC", "TR"])?;
                            if let Ok(value) = mask.get(b"S") {
                                self.mark_ref(value)?;
                                need!(
                                    UnexpectedStructure,
                                    self.resolve(value)?.as_name().is_ok(),
                                    "soft mask S is not a name"
                                );
                            }
                            let g = b_req(mask, b"G", C::UnexpectedEntry, "soft mask lacks G")?;
                            self.validate_form_object(g, depth + 1)?;
                            if let Ok(value) = mask.get(b"BC") {
                                self.mark_ref(value)?;
                                need!(
                                    UnexpectedStructure,
                                    valid_number_array(self.resolve(value)?, None),
                                    "soft mask BC is not a number array"
                                );
                            }
                            if let Ok(value) = mask.get(b"TR") {
                                self.validate_function(value, depth + 1)?;
                            }
                        }
                        _ => return fail(C::UnexpectedStructure, "soft mask has an unknown form"),
                    }
                }
                b"BG" | b"BG2" | b"UCR" | b"UCR2" | b"TR2" => {
                    self.validate_function(value, depth + 1)?;
                }
                b"TR" => {
                    if self.resolve(value)?.as_name().is_ok() {
                        self.mark_ref(value)?;
                    } else {
                        self.validate_function(value, depth + 1)?;
                    }
                }
                _ => return fail(C::UnexpectedEntry, "unexpected graphics state entry"),
            }
        }
        Ok(())
    }

    fn validate_property(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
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
        for (key, value) in dict.iter() {
            match key.as_slice() {
                b"MCID" => need!(
                    UnexpectedStructure,
                    plain_int(self.resolve(value)?).is_some(),
                    "marked content property MCID is not an integer"
                ),
                b"ActualText" | b"Alt" | b"E" | b"Lang" => need!(
                    UnexpectedStructure,
                    matches!(self.resolve(value)?, Object::String(_, _)),
                    "marked content property text is not a string"
                ),
                _ => {}
            }
            self.validate_support(value, depth + 1)?;
        }
        Ok(())
    }

    fn validate_support(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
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
        self.check_cancel()?;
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
        self.check_cancel()?;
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
