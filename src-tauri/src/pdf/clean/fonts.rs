//! Importing fonts used by kept pages.

use super::*;
use lopdf::{dictionary, Dictionary, Object};

#[derive(Clone, Copy)]
enum FontStreamKind {
    Program { font_file3: bool },
    ToUnicode,
    CMap,
    CidToGidMap,
    CidSet,
}

impl Cleaner<'_, '_, '_> {
    pub(super) fn import_font(&mut self, value: &Object) -> Res<Object> {
        self.check_cancel()?;
        self.import_font_at(value, 0)
    }

    fn import_font_at(&mut self, value: &Object, depth: usize) -> Res<Object> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "font graph is too deep"
        );
        let (id, resolved) = self.deref_id(value)?;
        let Object::Dictionary(dict) = resolved else {
            return fail(C::UnsupportedStructure, "font is not a dictionary");
        };
        if let Some(id) = id {
            if let Some(&new_id) = self.font_cache.get(&id) {
                return Ok(Object::Reference(new_id));
            }
            need!(
                TooDeepOrCyclic,
                self.active_fonts.insert(id),
                "font references form a loop"
            );
        }
        let result = self.import_font_dict(&dict, depth);
        if let Some(id) = id {
            self.active_fonts.remove(&id);
        }
        let new_id = result?;
        if let Some(id) = id {
            self.font_cache.insert(id, new_id);
        }
        Ok(Object::Reference(new_id))
    }

    fn import_font_dict(&mut self, dict: &Dictionary, depth: usize) -> Res<ObjectId> {
        self.check_cancel()?;
        if let Ok(value) = dict.get(b"Type") {
            let (_, value) = self.deref_id(value)?;
            need!(
                UnsupportedStructure,
                value.as_name().ok() == Some(b"Font".as_slice()),
                "font Type is not Font"
            );
        }
        let subtype_obj = req(
            dict,
            b"Subtype",
            C::UnsupportedStructure,
            "font lacks Subtype",
        )?;
        let (_, subtype_obj) = self.deref_id(subtype_obj)?;
        let subtype = subtype_obj
            .as_name()
            .map_err(|_| refusal(C::UnsupportedStructure, "font Subtype is not a name"))?
            .to_vec();
        let mut fresh = Dictionary::new();
        fresh.set("Type", Object::Name(b"Font".to_vec()));
        fresh.set("Subtype", Object::Name(subtype.clone()));
        match subtype.as_slice() {
            b"Type1" | b"MMType1" | b"TrueType" => {
                self.import_simple_font(dict, &mut fresh, depth)?;
            }
            b"Type3" => {
                self.import_type3_font(dict, &mut fresh, depth)?;
            }
            b"Type0" => {
                self.import_type0_font(dict, &mut fresh, depth)?;
            }
            b"CIDFontType0" | b"CIDFontType2" => {
                self.import_cidfont(dict, &subtype, &mut fresh, depth)?;
            }
            _ => return fail(C::UnsupportedStructure, "font Subtype is not supported"),
        }
        self.out_add(Object::Dictionary(fresh))
    }

    fn import_base_font(&mut self, dict: &Dictionary, fresh: &mut Dictionary) -> Res<()> {
        self.check_cancel()?;
        let value = req(
            dict,
            b"BaseFont",
            C::UnsupportedStructure,
            "font lacks BaseFont",
        )?;
        let (_, value) = self.deref_id(value)?;
        let name = value
            .as_name()
            .map_err(|_| refusal(C::UnsupportedStructure, "font BaseFont is not a name"))?;
        fresh.set("BaseFont", Object::Name(name.to_vec()));
        Ok(())
    }

    fn import_simple_widths(
        &mut self,
        dict: &Dictionary,
        required: bool,
        depth: usize,
    ) -> Res<Option<(Object, Object, Object)>> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "font width graph is too deep"
        );
        let present = [b"FirstChar".as_slice(), b"LastChar", b"Widths"]
            .into_iter()
            .filter(|key| dict.get(key).is_ok())
            .count();
        if !required && present == 0 {
            return Ok(None);
        }
        need!(
            UnsupportedStructure,
            present == 3,
            "font width fields are incomplete"
        );
        let first = req(
            dict,
            b"FirstChar",
            C::UnsupportedStructure,
            "font lacks FirstChar",
        )?;
        let last = req(
            dict,
            b"LastChar",
            C::UnsupportedStructure,
            "font lacks LastChar",
        )?;
        let widths = req(
            dict,
            b"Widths",
            C::UnsupportedStructure,
            "font lacks Widths",
        )?;
        let (_, first) = self.deref_id(first)?;
        let (_, last) = self.deref_id(last)?;
        let (_, widths) = self.deref_id(widths)?;
        need!(
            UnsupportedStructure,
            valid_font_widths(&first, &last, &widths),
            "font Widths are invalid"
        );
        Ok(Some((first, last, widths)))
    }

    fn import_simple_encoding(
        &mut self,
        dict: &Dictionary,
        required: bool,
        depth: usize,
    ) -> Res<Option<Object>> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "font encoding graph is too deep"
        );
        let Ok(value) = dict.get(b"Encoding") else {
            if required {
                return fail(C::UnsupportedStructure, "font lacks Encoding");
            }
            return Ok(None);
        };
        let (_, value) = self.deref_id(value)?;
        match value {
            Object::Name(name) => {
                need!(
                    UnsupportedStructure,
                    simple_encoding_name(&name),
                    "font Encoding name is not supported"
                );
                Ok(Some(Object::Name(name)))
            }
            Object::Dictionary(encoding) => {
                let mut fresh = Dictionary::new();
                if let Ok(kind) = encoding.get(b"Type") {
                    let (_, kind) = self.deref_id(kind)?;
                    need!(
                        UnsupportedStructure,
                        kind.as_name().ok() == Some(b"Encoding".as_slice()),
                        "font Encoding Type is not Encoding"
                    );
                    fresh.set("Type", Object::Name(b"Encoding".to_vec()));
                }
                if let Ok(base) = encoding.get(b"BaseEncoding") {
                    let (_, base) = self.deref_id(base)?;
                    let name = base.as_name().map_err(|_| {
                        refusal(C::UnsupportedStructure, "BaseEncoding is not a name")
                    })?;
                    need!(
                        UnsupportedStructure,
                        simple_encoding_name(name),
                        "BaseEncoding name is not supported"
                    );
                    fresh.set("BaseEncoding", Object::Name(name.to_vec()));
                }
                if let Ok(differences) = encoding.get(b"Differences") {
                    let (_, differences) = self.deref_id(differences)?;
                    need!(
                        UnsupportedStructure,
                        valid_font_differences(&differences),
                        "font Encoding Differences is invalid"
                    );
                    fresh.set("Differences", differences);
                }
                Ok(Some(Object::Dictionary(fresh)))
            }
            _ => fail(
                C::UnsupportedStructure,
                "font Encoding is not a name or dictionary",
            ),
        }
    }

    fn import_font_descriptor(&mut self, value: &Object, depth: usize) -> Res<Object> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "font descriptor graph is too deep"
        );
        let (_, value) = self.deref_id(value)?;
        let Object::Dictionary(dict) = value else {
            return fail(
                C::UnsupportedStructure,
                "FontDescriptor is not a dictionary",
            );
        };
        if let Ok(kind) = dict.get(b"Type") {
            let (_, kind) = self.deref_id(kind)?;
            need!(
                UnsupportedStructure,
                kind.as_name().ok() == Some(b"FontDescriptor".as_slice()),
                "FontDescriptor Type is not FontDescriptor"
            );
        }
        let mut fresh = dictionary! { "Type" => "FontDescriptor" };
        let name_obj = req(
            &dict,
            b"FontName",
            C::UnsupportedStructure,
            "FontDescriptor lacks FontName",
        )?;
        let (_, name_obj) = self.deref_id(name_obj)?;
        let name = name_obj
            .as_name()
            .map_err(|_| refusal(C::UnsupportedStructure, "FontName is not a name"))?;
        fresh.set("FontName", Object::Name(name.to_vec()));
        for key in [b"FontFamily".as_slice(), b"CharSet"] {
            if let Ok(value) = dict.get(key) {
                let (_, value) = self.deref_id(value)?;
                if !matches!(&value, Object::String(_, _)) {
                    return fail(C::UnsupportedStructure, "FontDescriptor string is invalid");
                }
                fresh.set(key.to_vec(), value);
            }
        }
        for key in [b"FontStretch".as_slice(), b"Style"] {
            if let Ok(value) = dict.get(key) {
                let (_, value) = self.deref_id(value)?;
                let name = value.as_name().map_err(|_| {
                    refusal(C::UnsupportedStructure, "FontDescriptor name is invalid")
                })?;
                fresh.set(key.to_vec(), Object::Name(name.to_vec()));
            }
        }
        if let Ok(value) = dict.get(b"Flags") {
            let (_, value) = self.deref_id(value)?;
            let number = plain_int(&value).ok_or_else(|| {
                refusal(C::UnsupportedStructure, "FontDescriptor Flags is invalid")
            })?;
            fresh.set("Flags", Object::Integer(number));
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
                let (_, value) = self.deref_id(value)?;
                need!(
                    UnsupportedStructure,
                    plain_number(&value),
                    "FontDescriptor number is invalid"
                );
                fresh.set(key.to_vec(), value);
            }
        }
        if let Ok(value) = dict.get(b"FontBBox") {
            let (_, value) = self.deref_id(value)?;
            need!(
                UnsupportedStructure,
                valid_number_array(&value, Some(4)),
                "FontDescriptor FontBBox is invalid"
            );
            fresh.set("FontBBox", value);
        }
        for (key, font_file3) in [
            (b"FontFile".as_slice(), false),
            (b"FontFile2", false),
            (b"FontFile3", true),
        ] {
            if let Ok(value) = dict.get(key) {
                let stream = self.import_font_stream(
                    value,
                    FontStreamKind::Program { font_file3 },
                    depth + 1,
                )?;
                fresh.set(key.to_vec(), stream);
            }
        }
        if let Ok(value) = dict.get(b"CIDSet") {
            let stream = self.import_font_stream(value, FontStreamKind::CidSet, depth + 1)?;
            fresh.set("CIDSet", stream);
        }
        let id = self.out_add(Object::Dictionary(fresh))?;
        Ok(Object::Reference(id))
    }

    fn import_font_stream(
        &mut self,
        value: &Object,
        kind: FontStreamKind,
        depth: usize,
    ) -> Res<Object> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "font stream graph is too deep"
        );
        let (_, value) = self.deref_id(value)?;
        let Object::Stream(stream) = value else {
            return fail(C::UnsupportedStructure, "font stream is not a stream");
        };
        let mut fresh = Dictionary::new();
        if let Ok(filter) = stream.dict.get(b"Filter") {
            let filter = self.import_filter(filter)?;
            match &filter {
                Object::Name(name) => {
                    need!(
                        UnsupportedStructure,
                        standard_stream_filter(name),
                        "font stream Filter is not supported"
                    );
                }
                Object::Array(items) => {
                    for item in items {
                        let Object::Name(name) = item else {
                            return fail(C::UnsupportedStructure, "font stream Filter is invalid");
                        };
                        need!(
                            UnsupportedStructure,
                            standard_stream_filter(name),
                            "font stream Filter is not supported"
                        );
                    }
                }
                _ => return fail(C::UnsupportedStructure, "font stream Filter is invalid"),
            }
            fresh.set("Filter", filter);
        }
        if let Ok(params) = stream.dict.get(b"DecodeParms") {
            let params = self.import_decode_parms(params, depth + 1)?;
            fresh.set("DecodeParms", params);
        }
        match kind {
            FontStreamKind::Program { font_file3 } => {
                for key in [b"Length1".as_slice(), b"Length2", b"Length3"] {
                    if let Ok(value) = stream.dict.get(key) {
                        let (_, value) = self.deref_id(value)?;
                        need!(
                            UnsupportedStructure,
                            plain_int(&value).is_some_and(|number| number >= 0),
                            "font program length is invalid"
                        );
                        fresh.set(key.to_vec(), value);
                    }
                }
                if font_file3 {
                    if let Ok(value) = stream.dict.get(b"Subtype") {
                        let (_, value) = self.deref_id(value)?;
                        let name = value.as_name().map_err(|_| {
                            refusal(C::UnsupportedStructure, "FontFile3 Subtype is not a name")
                        })?;
                        need!(
                            UnsupportedStructure,
                            valid_font_program_subtype(name),
                            "FontFile3 Subtype is not supported"
                        );
                        fresh.set("Subtype", Object::Name(name.to_vec()));
                    }
                }
            }
            FontStreamKind::CidToGidMap => {
                let bytes = self.decode(&stream)?;
                need!(
                    UnsupportedStructure,
                    bytes.len() % 2 == 0 && bytes.len() <= 131_072,
                    "CIDToGIDMap stream has an invalid length"
                );
            }
            FontStreamKind::ToUnicode | FontStreamKind::CMap | FontStreamKind::CidSet => {}
        }
        let id = self.out_add(Stream::new(fresh, stream.content.clone()))?;
        Ok(Object::Reference(id))
    }

    fn import_simple_font(
        &mut self,
        dict: &Dictionary,
        fresh: &mut Dictionary,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
        self.import_base_font(dict, fresh)?;
        if let Some((first, last, widths)) = self.import_simple_widths(dict, false, depth)? {
            fresh.set("FirstChar", first);
            fresh.set("LastChar", last);
            fresh.set("Widths", widths);
        }
        if let Ok(value) = dict.get(b"FontDescriptor") {
            let descriptor = self.import_font_descriptor(value, depth + 1)?;
            fresh.set("FontDescriptor", descriptor);
        }
        if let Some(encoding) = self.import_simple_encoding(dict, false, depth)? {
            fresh.set("Encoding", encoding);
        }
        if let Ok(value) = dict.get(b"ToUnicode") {
            let stream = self.import_font_stream(value, FontStreamKind::ToUnicode, depth + 1)?;
            fresh.set("ToUnicode", stream);
        }
        Ok(())
    }

    fn import_type0_font(
        &mut self,
        dict: &Dictionary,
        fresh: &mut Dictionary,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
        self.import_base_font(dict, fresh)?;
        let encoding = req(
            dict,
            b"Encoding",
            C::UnsupportedStructure,
            "Type0 font lacks Encoding",
        )?;
        let (_, encoding) = self.deref_id(encoding)?;
        let encoding_out = match encoding {
            Object::Name(name) => {
                need!(
                    UnsupportedStructure,
                    predefined_cmap_name(&name),
                    "Type0 Encoding name is not supported"
                );
                Object::Name(name)
            }
            Object::Stream(_) => {
                let stream = self.import_font_stream(
                    dict.get(b"Encoding").expect("Encoding exists"),
                    FontStreamKind::CMap,
                    depth + 1,
                )?;
                stream
            }
            _ => {
                return fail(
                    C::UnsupportedStructure,
                    "Type0 font Encoding is not a name or CMap stream",
                )
            }
        };
        fresh.set("Encoding", encoding_out);
        let descendants_obj = req(
            dict,
            b"DescendantFonts",
            C::UnsupportedStructure,
            "Type0 font lacks DescendantFonts",
        )?;
        let (_, descendants) = self.deref_id(descendants_obj)?;
        let Object::Array(items) = descendants else {
            return fail(
                C::UnsupportedStructure,
                "Type0 DescendantFonts is not an array",
            );
        };
        need!(
            UnsupportedStructure,
            items.len() == 1,
            "Type0 DescendantFonts must hold one font"
        );
        let Object::Reference(_) = &items[0] else {
            return fail(
                C::UnsupportedStructure,
                "Type0 descendant font is not an indirect object",
            );
        };
        let (_, target) = self.deref_id(&items[0])?;
        let Object::Dictionary(target) = target else {
            return fail(
                C::UnsupportedStructure,
                "Type0 descendant is not a dictionary",
            );
        };
        need!(
            UnsupportedStructure,
            matches!(
                nm(&target, b"Subtype"),
                Some(b"CIDFontType0" | b"CIDFontType2")
            ),
            "Type0 descendant is not a CIDFont"
        );
        let descendant = self.import_font_at(&items[0], depth + 1)?;
        fresh.set("DescendantFonts", Object::Array(vec![descendant]));
        if let Ok(value) = dict.get(b"ToUnicode") {
            let stream = self.import_font_stream(value, FontStreamKind::ToUnicode, depth + 1)?;
            fresh.set("ToUnicode", stream);
        }
        Ok(())
    }

    fn import_cid_system_info(&mut self, value: &Object, depth: usize) -> Res<Object> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "CIDSystemInfo graph is too deep"
        );
        let (_, value) = self.deref_id(value)?;
        let Object::Dictionary(dict) = value else {
            return fail(C::UnsupportedStructure, "CIDSystemInfo is not a dictionary");
        };
        need!(
            UnsupportedStructure,
            valid_cid_system_info(&dict),
            "CIDSystemInfo is invalid"
        );
        let mut fresh = Dictionary::new();
        for key in [b"Registry".as_slice(), b"Ordering"] {
            let Ok(value @ Object::String(_, _)) = dict.get(key) else {
                return fail(C::UnsupportedStructure, "CIDSystemInfo string is invalid");
            };
            fresh.set(key.to_vec(), value.clone());
        }
        let Some(supplement) = dict.get(b"Supplement").ok().and_then(plain_int) else {
            return fail(
                C::UnsupportedStructure,
                "CIDSystemInfo Supplement is invalid",
            );
        };
        fresh.set("Supplement", Object::Integer(supplement));
        Ok(Object::Dictionary(fresh))
    }

    fn import_cidfont(
        &mut self,
        dict: &Dictionary,
        subtype: &[u8],
        fresh: &mut Dictionary,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
        self.import_base_font(dict, fresh)?;
        let info = req(
            dict,
            b"CIDSystemInfo",
            C::UnsupportedStructure,
            "CIDFont lacks CIDSystemInfo",
        )?;
        let info = self.import_cid_system_info(info, depth + 1)?;
        fresh.set("CIDSystemInfo", info);
        if let Ok(value) = dict.get(b"FontDescriptor") {
            let descriptor = self.import_font_descriptor(value, depth + 1)?;
            fresh.set("FontDescriptor", descriptor);
        }
        if let Ok(value) = dict.get(b"DW") {
            let (_, value) = self.deref_id(value)?;
            need!(
                UnsupportedStructure,
                plain_number(&value),
                "CIDFont DW is not a number"
            );
            fresh.set("DW", value);
        }
        if let Ok(value) = dict.get(b"DW2") {
            let (_, value) = self.deref_id(value)?;
            need!(
                UnsupportedStructure,
                valid_number_array(&value, Some(2)),
                "CIDFont DW2 is not two numbers"
            );
            fresh.set("DW2", value);
        }
        if let Ok(value) = dict.get(b"W") {
            let (_, value) = self.deref_id(value)?;
            need!(
                UnsupportedStructure,
                valid_cid_w_array(&value),
                "CIDFont W is invalid"
            );
            fresh.set("W", value);
        }
        if let Ok(value) = dict.get(b"W2") {
            let (_, value) = self.deref_id(value)?;
            need!(
                UnsupportedStructure,
                valid_cid_w2_array(&value),
                "CIDFont W2 is invalid"
            );
            fresh.set("W2", value);
        }
        if subtype == b"CIDFontType2" {
            if let Ok(value) = dict.get(b"CIDToGIDMap") {
                let (_, resolved) = self.deref_id(value)?;
                let map = match resolved {
                    Object::Name(name) => {
                        need!(
                            UnsupportedStructure,
                            name == b"Identity",
                            "CIDToGIDMap name is not Identity"
                        );
                        Object::Name(b"Identity".to_vec())
                    }
                    Object::Stream(_) => {
                        self.import_font_stream(value, FontStreamKind::CidToGidMap, depth + 1)?
                    }
                    _ => {
                        return fail(
                            C::UnsupportedStructure,
                            "CIDToGIDMap is not a name or stream",
                        )
                    }
                };
                fresh.set("CIDToGIDMap", map);
            }
        }
        for key in [
            b"CIDFontVersion".as_slice(),
            b"CIDFontRevision",
            b"CIDFontType",
            b"CIDCount",
        ] {
            if let Ok(value) = dict.get(key) {
                let (_, value) = self.deref_id(value)?;
                let number = plain_int(&value).ok_or_else(|| {
                    refusal(C::UnsupportedStructure, "CIDFont integer field is invalid")
                })?;
                fresh.set(key.to_vec(), Object::Integer(number));
            }
        }
        Ok(())
    }

    fn import_type3_font(
        &mut self,
        dict: &Dictionary,
        fresh: &mut Dictionary,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
        if let Ok(value) = dict.get(b"Name") {
            let (_, value) = self.deref_id(value)?;
            let name = value
                .as_name()
                .map_err(|_| refusal(C::UnsupportedStructure, "Type3 Name is not a name"))?;
            fresh.set("Name", Object::Name(name.to_vec()));
        }
        let bbox = req(
            dict,
            b"FontBBox",
            C::UnsupportedStructure,
            "Type3 font lacks FontBBox",
        )?;
        let (_, bbox) = self.deref_id(bbox)?;
        need!(
            UnsupportedStructure,
            valid_number_array(&bbox, Some(4)),
            "Type3 FontBBox is not four numbers"
        );
        fresh.set("FontBBox", bbox);
        let matrix = req(
            dict,
            b"FontMatrix",
            C::UnsupportedStructure,
            "Type3 font lacks FontMatrix",
        )?;
        let (_, matrix) = self.deref_id(matrix)?;
        need!(
            UnsupportedStructure,
            valid_number_array(&matrix, Some(6)),
            "Type3 FontMatrix is not six numbers"
        );
        fresh.set("FontMatrix", matrix);
        if let Some((first, last, widths)) = self.import_simple_widths(dict, true, depth)? {
            fresh.set("FirstChar", first);
            fresh.set("LastChar", last);
            fresh.set("Widths", widths);
        }
        if let Some(encoding) = self.import_simple_encoding(dict, true, depth)? {
            fresh.set("Encoding", encoding);
        }
        if let Ok(value) = dict.get(b"FontDescriptor") {
            let descriptor = self.import_font_descriptor(value, depth + 1)?;
            fresh.set("FontDescriptor", descriptor);
        }
        if let Ok(value) = dict.get(b"ToUnicode") {
            let stream = self.import_font_stream(value, FontStreamKind::ToUnicode, depth + 1)?;
            fresh.set("ToUnicode", stream);
        }
        let font_res = match dict.get(b"Resources") {
            Ok(value) => Some(self.resolve_dict(value)?),
            Err(_) => None,
        };
        let char_obj = req(
            dict,
            b"CharProcs",
            C::UnsupportedStructure,
            "Type3 font lacks CharProcs",
        )?;
        let char_procs = self.resolve_dict(char_obj)?;
        let mut built = BuiltResources::default();
        let mut procs = Dictionary::new();
        for (name, glyph_value) in char_procs.iter() {
            let glyph = match self.deref_id(glyph_value)?.1 {
                Object::Stream(stream) => stream,
                _ => return fail(C::UnsupportedStructure, "Type3 glyph is not a stream"),
            };
            let bytes = self.decode(&glyph)?;
            let operations = self.parse_content(&bytes)?;
            self.scan_content(&operations, font_res.as_ref(), &mut built)?;
            let glyph_id = self.out_add(Stream::new(dictionary! {}, bytes))?;
            procs.set(name.clone(), Object::Reference(glyph_id));
        }
        fresh.set("CharProcs", Object::Dictionary(procs));
        if let Some(resources) = built.into_dictionary() {
            fresh.set("Resources", Object::Dictionary(resources));
        }
        Ok(())
    }
}
