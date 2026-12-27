//! Planning, tracking, and rewriting fonts used by kept pages.

use super::font_cmap::{parse_cmap, split_text_with_widths, write_embedded_cmap, write_to_unicode};
use super::font_encoding::{
    parse_encoding_object, DictionaryParts, EncodingObject, SimpleEncoding,
};
use super::font_glyph_names::{base_glyph_name, glyph_to_unicode};
use super::font_ttf::TrueTypeFont;
use super::font_type0::{build_cid_map, build_w, cid_map_gid, filter_cid_set, parse_w};
use super::*;
use lopdf::{dictionary, Dictionary, Object, Stream};

pub(super) struct FontPlan {
    source: Dictionary,
    out_id: ObjectId,
    text_inputs: Vec<Vec<u8>>,
}

#[derive(Clone, Default)]
pub(super) struct TextState {
    pub(super) font: Option<usize>,
}

fn differences_array(entries: &BTreeMap<u16, Vec<u8>>) -> Vec<Object> {
    let mut out = Vec::new();
    let mut previous: Option<u16> = None;
    for (&code, name) in entries {
        if previous.is_none_or(|prev| code != prev.saturating_add(1)) {
            out.push(Object::Integer(code as i64));
        }
        out.push(Object::Name(name.clone()));
        previous = Some(code);
    }
    out
}

fn destination_codepoint(bytes: &[u8]) -> Option<u32> {
    if bytes.len() == 1 {
        return Some(bytes[0] as u32);
    }
    if bytes.len() >= 2 && bytes.len() % 2 == 0 {
        let first = u16::from_be_bytes([bytes[0], bytes[1]]);
        if (0xd800..=0xdbff).contains(&first) && bytes.len() >= 4 {
            let second = u16::from_be_bytes([bytes[2], bytes[3]]);
            if (0xdc00..=0xdfff).contains(&second) {
                let high = (first as u32 - 0xd800) << 10;
                let low = second as u32 - 0xdc00;
                return Some(0x10000 + high + low);
            }
        }
        return Some(first as u32);
    }
    None
}

impl Cleaner<'_> {
    pub(super) fn font_plan_for(&mut self, value: &Object) -> Res<usize> {
        let (id, resolved) = self.deref_id(value)?;
        let dict = match resolved {
            Object::Dictionary(dict) => dict,
            _ => return fail(C::UnsupportedStructure, "font is not a dictionary"),
        };
        if let Some(id) = id {
            if let Some(&index) = self.font_by_id.get(&id) {
                return Ok(index);
            }
        } else {
            let key = format!("{dict:?}").into_bytes();
            if let Some(&index) = self.font_by_direct.get(&key) {
                return Ok(index);
            }
            let out_id = self.out_id()?;
            self.out
                .objects
                .insert(out_id, Object::Dictionary(Dictionary::new()));
            let index = self.font_plans.len();
            self.font_plans.push(FontPlan {
                source: dict,
                out_id,
                text_inputs: Vec::new(),
            });
            self.font_by_direct.insert(key, index);
            return Ok(index);
        }
        let id = id.unwrap();
        let out_id = self.out_id()?;
        self.out
            .objects
            .insert(out_id, Object::Dictionary(Dictionary::new()));
        let index = self.font_plans.len();
        self.font_plans.push(FontPlan {
            source: dict,
            out_id,
            text_inputs: Vec::new(),
        });
        self.font_by_id.insert(id, index);
        Ok(index)
    }

    pub(super) fn use_font(
        &mut self,
        name: &[u8],
        value: &Object,
        built: &mut BuiltResources,
    ) -> Res<usize> {
        let index = self.font_plan_for(value)?;
        if !built.fonts.contains_key(name) {
            built.fonts.insert(
                name.to_vec(),
                Object::Reference(self.font_plans[index].out_id),
            );
        }
        Ok(index)
    }

    pub(super) fn import_font(&mut self, value: &Object) -> Res<Object> {
        let index = self.font_plan_for(value)?;
        Ok(Object::Reference(self.font_plans[index].out_id))
    }

    pub(super) fn record_shown_text(&mut self, font: usize, text: &[u8]) {
        if let Some(plan) = self.font_plans.get_mut(font) {
            plan.text_inputs.push(text.to_vec());
        }
    }

    pub(super) fn finalize_fonts(&mut self) -> Res<()> {
        let mut index = 0usize;
        while index < self.font_plans.len() {
            let source = self.font_plans[index].source.clone();
            let out_id = self.font_plans[index].out_id;
            let inputs = self.font_plans[index].text_inputs.clone();
            need!(
                TooDeepOrCyclic,
                self.finalizing_fonts.insert(index),
                "font references form a loop"
            );
            let result = self.finalize_one_font(&source, &inputs);
            self.finalizing_fonts.remove(&index);
            let object = result?;
            self.out.objects.insert(out_id, object);
            index += 1;
        }
        Ok(())
    }

    fn finalize_one_font(&mut self, source: &Dictionary, inputs: &[Vec<u8>]) -> Res<Object> {
        let subtype = nm(source, b"Subtype")
            .ok_or_else(|| super::refusal(C::UnsupportedStructure, "font lacks Subtype"))?
            .to_vec();
        match subtype.as_slice() {
            b"Type0" => self.finalize_type0(source, inputs),
            b"Type3" => self.finalize_type3(source, inputs),
            b"TrueType" | b"Type1" | b"MMType1" => {
                self.finalize_simple(source, &subtype, inputs)
            }
            _ => fail(C::UnsupportedFont, "font subtype is not supported"),
        }
    }

    fn font_descriptor(&self, font: &Dictionary) -> Res<Option<Dictionary>> {
        let Ok(value) = font.get(b"FontDescriptor") else {
            return Ok(None);
        };
        match self.resolve_obj(value)? {
            Object::Dictionary(dict) => Ok(Some(dict)),
            Object::Null => Ok(None),
            _ => fail(C::UnsupportedStructure, "FontDescriptor is not a dictionary"),
        }
    }

    fn refuse_font_program(&self, descriptor: Option<&Dictionary>) -> Res<()> {
        let Some(descriptor) = descriptor else {
            return Ok(());
        };
        if descriptor
            .get(b"FontFile3")
            .ok()
            .is_some_and(|value| !matches!(value, Object::Null))
        {
            return fail(C::CffFont, "font uses a CFF or FontFile3 program");
        }
        if descriptor
            .get(b"FontFile")
            .ok()
            .is_some_and(|value| !matches!(value, Object::Null))
        {
            return fail(C::Type1Font, "font uses a Type 1 FontFile program");
        }
        Ok(())
    }

    fn stream_bytes(&self, value: &Object) -> Res<Vec<u8>> {
        match self.deref_id(value)?.1 {
            Object::Stream(stream) => self.decode(&stream),
            _ => fail(C::UnsupportedStructure, "expected a stream"),
        }
    }

    fn resolve_name_value(&self, value: &Object) -> Res<Vec<u8>> {
        match self.resolve_obj(value)? {
            Object::Name(name) => Ok(name),
            _ => fail(C::FontMapping, "expected a name in the font"),
        }
    }

    fn resolve_array_value(&self, value: &Object) -> Res<Vec<Object>> {
        match self.resolve_obj(value)? {
            Object::Array(items) => Ok(items),
            Object::Null => Ok(Vec::new()),
            _ => fail(C::FontMapping, "expected an array in the font"),
        }
    }

    fn read_encoding(&self, font: &Dictionary) -> Res<Option<EncodingObject>> {
        let Ok(value) = font.get(b"Encoding") else {
            return Ok(None);
        };
        match self.resolve_obj(value)? {
            Object::Name(name) => Ok(Some(EncodingObject::Name(name))),
            Object::Null => Ok(None),
            Object::Dictionary(dict) => {
                for (key, _) in dict.iter() {
                    if !matches!(
                        key.as_slice(),
                        b"Type" | b"BaseEncoding" | b"Differences"
                    ) {
                        return fail(
                            C::UnsupportedStructure,
                            "Encoding dictionary has an unexpected entry",
                        );
                    }
                }
                let typ = match dict.get(b"Type") {
                    Ok(value) => Some(self.resolve_name_value(value)?),
                    Err(_) => None,
                };
                let base = match dict.get(b"BaseEncoding") {
                    Ok(value) => Some(self.resolve_name_value(value)?),
                    Err(_) => None,
                };
                let differences = match dict.get(b"Differences") {
                    Ok(value) => match self.resolve_obj(value)? {
                        Object::Array(items) => Some(items),
                        _ => return fail(C::FontMapping, "Encoding Differences is not an array"),
                    },
                    Err(_) => None,
                };
                Ok(Some(EncodingObject::Dict(DictionaryParts {
                    typ,
                    base,
                    differences,
                })))
            }
            _ => fail(
                C::FontMapping,
                "font Encoding is neither a name nor a dictionary",
            ),
        }
    }

    fn source_to_unicode(&self, font: &Dictionary) -> Res<Option<super::font_cmap::CMapData>> {
        let Ok(value) = font.get(b"ToUnicode") else {
            return Ok(None);
        };
        let bytes = self.stream_bytes(value)?;
        Ok(Some(parse_cmap(&bytes)?))
    }

    fn write_cmap_stream(&mut self, entries: &BTreeMap<Vec<u8>, Vec<u8>>) -> Res<Object> {
        let bytes = write_to_unicode(entries);
        let id = self.out_add(Stream::new(dictionary! {}, bytes))?;
        Ok(Object::Reference(id))
    }

    fn rewrite_descriptor(
        &mut self,
        source: &Dictionary,
        font_file2: Option<Object>,
        cid_set: Option<Object>,
    ) -> Res<Option<Object>> {
        let keys = [
            "Type",
            "FontName",
            "FontFamily",
            "FontStretch",
            "FontWeight",
            "Flags",
            "FontBBox",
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
        ];
        let mut fresh = Dictionary::new();
        for key in keys {
            if let Ok(value) = source.get(key.as_bytes()) {
                if !matches!(value, Object::Null) {
                    fresh.set(key, self.plain(value)?);
                }
            }
        }
        if fresh.get(b"Type").is_err() {
            fresh.set("Type", Object::Name(b"FontDescriptor".to_vec()));
        }
        if let Some(file) = font_file2 {
            fresh.set("FontFile2", file);
        }
        if let Some(set) = cid_set {
            fresh.set("CIDSet", set);
        }
        let id = self.out_add(Object::Dictionary(fresh))?;
        Ok(Some(Object::Reference(id)))
    }

    fn rewrite_widths(
        &mut self,
        source: &Dictionary,
        used: &BTreeSet<u16>,
        fresh: &mut Dictionary,
    ) -> Res<()> {
        let Ok(widths_value) = source.get(b"Widths") else {
            return Ok(());
        };
        let widths = self.resolve_array_value(widths_value)?;
        let first = int(source, b"FirstChar").unwrap_or(0);
        let (min, max) = match (used.first(), used.last()) {
            (Some(&low), Some(&high)) => (low, high),
            _ => (0, 0),
        };
        let mut out = Vec::with_capacity(max as usize - min as usize + 1);
        for code in min..=max {
            if used.contains(&code) {
                let index = code as i64 - first;
                let width = usize::try_from(index)
                    .ok()
                    .and_then(|index| widths.get(index).cloned())
                    .unwrap_or(Object::Integer(0));
                out.push(width);
            } else {
                out.push(Object::Integer(0));
            }
        }
        fresh.set("FirstChar", Object::Integer(min as i64));
        fresh.set("LastChar", Object::Integer(max as i64));
        fresh.set("Widths", Object::Array(out));
        Ok(())
    }

    fn filtered_to_unicode(
        &mut self,
        source_map: Option<&super::font_cmap::CMapData>,
        used_codes: &BTreeSet<Vec<u8>>,
    ) -> Res<Option<Object>> {
        let Some(source_map) = source_map else {
            return Ok(None);
        };
        let mut entries = BTreeMap::new();
        for code in used_codes {
            if let Some(destination) = source_map.to_unicode.get(code) {
                entries.insert(code.clone(), destination.clone());
            }
        }
        Ok(Some(self.write_cmap_stream(&entries)?))
    }

    fn finalize_simple(
        &mut self,
        source: &Dictionary,
        subtype: &[u8],
        inputs: &[Vec<u8>],
    ) -> Res<Object> {
        let descriptor = self.font_descriptor(source)?;
        self.refuse_font_program(descriptor.as_ref())?;
        let mut used_codes = BTreeSet::new();
        for input in inputs {
            for byte in input {
                used_codes.insert(*byte as u16);
            }
        }
        let encoding_object = self.read_encoding(source)?;
        let encoding = match &encoding_object {
            Some(object) => parse_encoding_object(object)?,
            None => SimpleEncoding::default(),
        };
        let source_unicode = self.source_to_unicode(source)?;
        let mut new_font_file2 = None;
        if let Some(desc) = descriptor.as_ref() {
            if let Ok(file_value) = desc.get(b"FontFile2") {
                if !matches!(file_value, Object::Null) {
                    if subtype != b"TrueType" {
                        return fail(
                            C::UnsupportedFont,
                            "FontFile2 is attached to a non-TrueType simple font",
                        );
                    }
                    let bytes = self.stream_bytes(file_value)?;
                    let ttf = TrueTypeFont::parse(&bytes)?;
                    let mut used_gids = BTreeSet::new();
                    for &code in &used_codes {
                        let gid = map_simple_code_to_gid(
                            &ttf,
                            &encoding,
                            source_unicode.as_ref(),
                            code,
                        )?;
                        used_gids.insert(gid);
                    }
                    let subset = ttf.subset(&used_gids)?;
                    let id = self.out_add(Stream::new(dictionary! {}, subset))?;
                    new_font_file2 = Some(Object::Reference(id));
                }
            }
        }
        let mut fresh = Dictionary::new();
        fresh.set("Type", Object::Name(b"Font".to_vec()));
        fresh.set("Subtype", Object::Name(subtype.to_vec()));
        for key in [b"BaseFont".as_slice(), b"Name"] {
            if let Ok(value) = source.get(key) {
                if !matches!(value, Object::Null) {
                    fresh.set(key.to_vec(), self.plain(value)?);
                }
            }
        }
        self.rewrite_widths(source, &used_codes, &mut fresh)?;
        match &encoding_object {
            None | Some(EncodingObject::Absent) => {}
            Some(EncodingObject::Name(name)) => {
                fresh.set("Encoding", Object::Name(name.clone()));
            }
            Some(EncodingObject::Dict(_)) => {
                let mut out = Dictionary::new();
                out.set("Type", Object::Name(b"Encoding".to_vec()));
                if let Some(base) = &encoding.base {
                    out.set("BaseEncoding", Object::Name(base.clone()));
                }
                if encoding.had_differences {
                    let entries: BTreeMap<u16, Vec<u8>> = used_codes
                        .iter()
                        .filter_map(|code| {
                            encoding
                                .differences
                                .get(code)
                                .map(|name| (*code, name.clone()))
                        })
                        .collect();
                    if !entries.is_empty() {
                        out.set("Differences", Object::Array(differences_array(&entries)));
                    }
                }
                fresh.set("Encoding", Object::Dictionary(out));
            }
        }
        let used_byte_codes: BTreeSet<Vec<u8>> = used_codes
            .iter()
            .map(|code| vec![*code as u8])
            .collect();
        if let Some(to_unicode) =
            self.filtered_to_unicode(source_unicode.as_ref(), &used_byte_codes)?
        {
            fresh.set("ToUnicode", to_unicode);
        }
        if let Some(desc) = descriptor.as_ref() {
            if let Some(rewritten) =
                self.rewrite_descriptor(desc, new_font_file2, None)?
            {
                fresh.set("FontDescriptor", rewritten);
            }
        }
        Ok(Object::Dictionary(fresh))
    }

    fn finalize_type3(&mut self, source: &Dictionary, inputs: &[Vec<u8>]) -> Res<Object> {
        let descriptor = self.font_descriptor(source)?;
        self.refuse_font_program(descriptor.as_ref())?;
        let mut used_codes = BTreeSet::new();
        for input in inputs {
            for byte in input {
                used_codes.insert(*byte as u16);
            }
        }
        let encoding_object = self.read_encoding(source)?;
        let encoding = match &encoding_object {
            Some(object) => parse_encoding_object(object)?,
            None => SimpleEncoding::default(),
        };
        let char_obj = req(
            source,
            b"CharProcs",
            C::UnsupportedStructure,
            "Type3 font lacks CharProcs",
        )?;
        let char_procs = self.resolve_dict(char_obj)?;
        let mut used_names = BTreeMap::new();
        for &code in &used_codes {
            let name = if let Some(name) = encoding.differences.get(&code) {
                name.clone()
            } else if let Some(base) = &encoding.base {
                base_glyph_name(base, code as u8).ok_or_else(|| {
                    super::refusal(C::FontMapping, "Type3 code has no glyph name")
                })?
            } else {
                return fail(C::FontMapping, "Type3 code has no glyph name");
            };
            if char_procs.get(name.as_slice()).is_err() {
                return fail(C::FontMapping, "Type3 glyph name has no CharProc");
            }
            used_names.insert(code, name);
        }
        let unique_names: BTreeSet<Vec<u8>> = used_names.values().cloned().collect();
        let font_res = match source.get(b"Resources") {
            Ok(value) => Some(self.resolve_dict(value)?),
            Err(_) => None,
        };
        let mut built = BuiltResources::default();
        let mut procs = Dictionary::new();
        for name in &unique_names {
            let glyph_value = char_procs.get(name.as_slice()).map_err(|_| {
                super::refusal(C::FontMapping, "Type3 glyph name has no CharProc")
            })?;
            let glyph = match self.deref_id(glyph_value)?.1 {
                Object::Stream(stream) => stream,
                _ => return fail(C::UnsupportedStructure, "Type3 glyph is not a stream"),
            };
            let bytes = self.decode(&glyph)?;
            let operations = Self::parse_content(&bytes)?;
            let mut state = TextState::default();
            self.scan_content(&operations, font_res.as_ref(), &mut built, &mut state)?;
            let glyph_id = self.out_add(Stream::new(dictionary! {}, bytes))?;
            procs.set(name.clone(), Object::Reference(glyph_id));
        }
        let source_unicode = self.source_to_unicode(source)?;
        let mut fresh = Dictionary::new();
        fresh.set("Type", Object::Name(b"Font".to_vec()));
        fresh.set("Subtype", Object::Name(b"Type3".to_vec()));
        for key in [b"Name".as_slice(), b"FontBBox", b"FontMatrix"] {
            if let Ok(value) = source.get(key) {
                if !matches!(value, Object::Null) {
                    fresh.set(key.to_vec(), self.plain(value)?);
                }
            }
        }
        let mut out_encoding = Dictionary::new();
        out_encoding.set("Type", Object::Name(b"Encoding".to_vec()));
        if let Some(base) = &encoding.base {
            out_encoding.set("BaseEncoding", Object::Name(base.clone()));
        }
        if !used_names.is_empty() {
            out_encoding.set(
                "Differences",
                Object::Array(differences_array(&used_names)),
            );
        }
        fresh.set("Encoding", Object::Dictionary(out_encoding));
        self.rewrite_widths(source, &used_codes, &mut fresh)?;
        fresh.set("CharProcs", Object::Dictionary(procs));
        if let Some(resources) = built.into_dictionary() {
            fresh.set("Resources", Object::Dictionary(resources));
        }
        let used_byte_codes: BTreeSet<Vec<u8>> = used_codes
            .iter()
            .map(|code| vec![*code as u8])
            .collect();
        if let Some(to_unicode) =
            self.filtered_to_unicode(source_unicode.as_ref(), &used_byte_codes)?
        {
            fresh.set("ToUnicode", to_unicode);
        }
        if let Some(desc) = descriptor.as_ref() {
            if let Some(rewritten) = self.rewrite_descriptor(desc, None, None)? {
                fresh.set("FontDescriptor", rewritten);
            }
        }
        Ok(Object::Dictionary(fresh))
    }

    fn finalize_type0(&mut self, source: &Dictionary, inputs: &[Vec<u8>]) -> Res<Object> {
        let descendants_value = req(
            source,
            b"DescendantFonts",
            C::UnsupportedStructure,
            "Type0 font lacks DescendantFonts",
        )?;
        let descendants = self.resolve_array_value(descendants_value)?;
        need!(
            UnsupportedStructure,
            descendants.len() == 1,
            "Type0 font has a different number of descendants"
        );
        let descendant = match self.resolve_obj(&descendants[0])? {
            Object::Dictionary(dict) => dict,
            _ => return fail(C::UnsupportedStructure, "Type0 descendant is not a dictionary"),
        };
        let desc_subtype = nm(&descendant, b"Subtype").unwrap_or(b"");
        if desc_subtype == b"CIDFontType0" {
            return fail(C::CffFont, "Type0 descendant is a CFF CID font");
        }
        need!(
            UnsupportedFont,
            desc_subtype == b"CIDFontType2",
            "Type0 descendant is not CIDFontType2"
        );
        let desc_descriptor = self.font_descriptor(&descendant)?;
        self.refuse_font_program(desc_descriptor.as_ref())?;
        let encoding_value = req(
            source,
            b"Encoding",
            C::UnsupportedStructure,
            "Type0 font lacks Encoding",
        )?;
        let encoding_resolved = self.resolve_obj(encoding_value)?;
        let (out_encoding, pairs): (Object, BTreeMap<Vec<u8>, u32>) = match encoding_resolved {
            Object::Name(name)
                if name == b"Identity-H".as_slice() || name == b"Identity-V".as_slice() =>
            {
                let mut pairs = BTreeMap::new();
                for input in inputs {
                    if input.len() % 2 != 0 {
                        return fail(C::FontMapping, "Identity-H text has an odd byte count");
                    }
                    for chunk in input.chunks_exact(2) {
                        let cid = u16::from_be_bytes([chunk[0], chunk[1]]) as u32;
                        pairs.insert(chunk.to_vec(), cid);
                    }
                }
                (Object::Name(name), pairs)
            }
            Object::Stream(stream) => {
                let bytes = self.decode(&stream)?;
                let cmap = parse_cmap(&bytes)?;
                need!(
                    FontMapping,
                    !cmap.codespaces.is_empty(),
                    "Type0 embedded CMap has no code space"
                );
                let mut pairs = BTreeMap::new();
                for input in inputs {
                    let codes = split_text_with_widths(input, &cmap.codespaces)?;
                    for code in codes {
                        let cid = cmap.cid_for_code(&code).ok_or_else(|| {
                            super::refusal(C::FontMapping, "Type0 code has no CID mapping")
                        })?;
                        pairs.insert(code, cid);
                    }
                }
                let bytes = write_embedded_cmap(&pairs);
                let id = self.out_add(Stream::new(dictionary! {}, bytes))?;
                (Object::Reference(id), pairs)
            }
            _ => {
                return fail(
                    C::FontMapping,
                    "Type0 Encoding is not Identity-H, Identity-V or an embedded CMap stream",
                )
            }
        };
        let used_codes: BTreeSet<Vec<u8>> = pairs.keys().cloned().collect();
        let used_cids: BTreeSet<u32> = pairs.values().copied().collect();
        let cid_map_value = descendant.get(b"CIDToGIDMap").ok().cloned();
        let mut new_font_file2 = None;
        let mut out_cid_map = None;
        let has_font_file2 = desc_descriptor
            .as_ref()
            .is_some_and(|desc| desc.get(b"FontFile2").is_ok());
        if has_font_file2 {
            let file_value = desc_descriptor
                .as_ref()
                .unwrap()
                .get(b"FontFile2")
                .unwrap()
                .clone();
            let bytes = self.stream_bytes(&file_value)?;
            let ttf = TrueTypeFont::parse(&bytes)?;
            let mut used_gids = BTreeSet::new();
            match &cid_map_value {
                None => {
                    for &cid in &used_cids {
                        let gid = u16::try_from(cid).map_err(|_| {
                            super::refusal(C::FontMapping, "CID does not fit a glyph id")
                        })?;
                        used_gids.insert(gid);
                    }
                }
                Some(value) => match self.resolve_obj(value)? {
                    Object::Name(name) if name == b"Identity".as_slice() => {
                        for &cid in &used_cids {
                            let gid = u16::try_from(cid).map_err(|_| {
                                super::refusal(C::FontMapping, "CID does not fit a glyph id")
                            })?;
                            used_gids.insert(gid);
                        }
                        out_cid_map = Some(Object::Name(b"Identity".to_vec()));
                    }
                    Object::Stream(stream) => {
                        let map_bytes = self.decode(&stream)?;
                        let mut entries = BTreeMap::new();
                        for &cid in &used_cids {
                            let gid = cid_map_gid(&map_bytes, cid)?;
                            entries.insert(cid, gid);
                            used_gids.insert(gid);
                        }
                        let map = build_cid_map(&entries);
                        let id = self.out_add(Stream::new(dictionary! {}, map))?;
                        out_cid_map = Some(Object::Reference(id));
                    }
                    _ => {
                        return fail(
                            C::FontMapping,
                            "CIDToGIDMap is neither Identity nor a stream",
                        )
                    }
                },
            }
            let subset = ttf.subset(&used_gids)?;
            let id = self.out_add(Stream::new(dictionary! {}, subset))?;
            new_font_file2 = Some(Object::Reference(id));
        } else if let Some(value) = &cid_map_value {
            match self.resolve_obj(value)? {
                Object::Name(name) if name == b"Identity".as_slice() => {
                    out_cid_map = Some(Object::Name(b"Identity".to_vec()));
                }
                Object::Stream(stream) => {
                    let map_bytes = self.decode(&stream)?;
                    let mut entries = BTreeMap::new();
                    for &cid in &used_cids {
                        entries.insert(cid, cid_map_gid(&map_bytes, cid)?);
                    }
                    let map = build_cid_map(&entries);
                    let id = self.out_add(Stream::new(dictionary! {}, map))?;
                    out_cid_map = Some(Object::Reference(id));
                }
                _ => {
                    return fail(
                        C::FontMapping,
                        "CIDToGIDMap is neither Identity nor a stream",
                    )
                }
            }
        }
        let mut new_cid_set = None;
        if let Some(desc) = desc_descriptor.as_ref() {
            if let Ok(value) = desc.get(b"CIDSet") {
                if !matches!(value, Object::Null) {
                    let bytes = self.stream_bytes(value)?;
                    let filtered = filter_cid_set(&bytes, &used_cids);
                    let id = self.out_add(Stream::new(dictionary! {}, filtered))?;
                    new_cid_set = Some(Object::Reference(id));
                }
            }
        }
        let default_width = match descendant.get(b"DW") {
            Ok(value) if matches!(value, Object::Integer(_) | Object::Real(_)) => value.clone(),
            _ => Object::Integer(1000),
        };
        let widths = match descendant.get(b"W") {
            Ok(value) => {
                let array = self.resolve_array_value(value)?;
                parse_w(&array)?
            }
            Err(_) => BTreeMap::new(),
        };
        let out_w = build_w(&used_cids, &widths, &default_width);
        let source_unicode = self.source_to_unicode(source)?;
        let out_to_unicode =
            self.filtered_to_unicode(source_unicode.as_ref(), &used_codes)?;
        let out_descriptor = match desc_descriptor.as_ref() {
            Some(desc) => self.rewrite_descriptor(desc, new_font_file2, new_cid_set)?,
            None => None,
        };
        let mut descendant_out = Dictionary::new();
        descendant_out.set("Type", Object::Name(b"Font".to_vec()));
        descendant_out.set("Subtype", Object::Name(b"CIDFontType2".to_vec()));
        for key in [b"BaseFont".as_slice(), b"CIDSystemInfo"] {
            if let Ok(value) = descendant.get(key) {
                if !matches!(value, Object::Null) {
                    descendant_out.set(key.to_vec(), self.plain(value)?);
                }
            }
        }
        if let Some(desc) = out_descriptor {
            descendant_out.set("FontDescriptor", desc);
        }
        descendant_out.set("DW", Object::Integer(0));
        descendant_out.set("W", out_w);
        if let Some(map) = out_cid_map {
            descendant_out.set("CIDToGIDMap", map);
        }
        let descendant_id = self.out_add(Object::Dictionary(descendant_out))?;
        let mut fresh = Dictionary::new();
        fresh.set("Type", Object::Name(b"Font".to_vec()));
        fresh.set("Subtype", Object::Name(b"Type0".to_vec()));
        for key in [b"BaseFont".as_slice()] {
            if let Ok(value) = source.get(key) {
                if !matches!(value, Object::Null) {
                    fresh.set(key.to_vec(), self.plain(value)?);
                }
            }
        }
        fresh.set("Encoding", out_encoding);
        fresh.set(
            "DescendantFonts",
            Object::Array(vec![Object::Reference(descendant_id)]),
        );
        if let Some(to_unicode) = out_to_unicode {
            fresh.set("ToUnicode", to_unicode);
        }
        Ok(Object::Dictionary(fresh))
    }
}

fn name_gid(ttf: &TrueTypeFont, name: &[u8]) -> Option<u16> {
    if let Some(gid) = ttf.glyph_id_for_name(name) {
        return Some(gid);
    }
    glyph_to_unicode(name).and_then(|code| ttf.glyph_id_for_unicode(code))
}

fn unicode_gid(ttf: &TrueTypeFont, map: Option<&super::font_cmap::CMapData>, code: u16) -> Option<u16> {
    let map = map?;
    let key = vec![code as u8];
    let destination = map.to_unicode.get(&key)?;
    let point = destination_codepoint(destination)?;
    ttf.glyph_id_for_unicode(point)
}

fn map_simple_code_to_gid(
    ttf: &TrueTypeFont,
    encoding: &SimpleEncoding,
    to_unicode: Option<&super::font_cmap::CMapData>,
    code: u16,
) -> Res<u16> {
    if let Some(name) = encoding.differences.get(&code) {
        if let Some(gid) = name_gid(ttf, name) {
            return Ok(gid);
        }
        return fail(C::FontMapping, "embedded TrueType glyph name has no glyph");
    }
    if let Some(base) = &encoding.base {
        if encoding.base_is_known() {
            if let Some(name) = base_glyph_name(base, code as u8) {
                if let Some(gid) = name_gid(ttf, &name) {
                    return Ok(gid);
                }
                return fail(C::FontMapping, "embedded TrueType base glyph has no glyph");
            }
        }
    }
    if let Some(gid) = unicode_gid(ttf, to_unicode, code) {
        return Ok(gid);
    }
    fail(C::FontMapping, "embedded TrueType code could not be mapped")
}
