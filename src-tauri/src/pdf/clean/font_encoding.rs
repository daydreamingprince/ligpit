//! Parsing PDF font encodings, cmap-like streams and glyph names for the cleaner.

use super::font_glyph_names::base_glyph_name;
use super::{fail, Res, C};
use lopdf::Object;
use std::collections::BTreeMap;

#[derive(Clone)]
pub(super) enum EncodingObject {
    Absent,
    Name(Vec<u8>),
    Dict(DictionaryParts),
}

#[derive(Clone, Default)]
pub(super) struct DictionaryParts {
    pub typ: Option<Vec<u8>>,
    pub base: Option<Vec<u8>>,
    pub differences: Option<Vec<Object>>,
}

#[derive(Clone, Default)]
pub(super) struct SimpleEncoding {
    pub object: Option<EncodingObject>,
    pub base: Option<Vec<u8>>,
    pub differences: BTreeMap<u16, Vec<u8>>,
    pub had_differences: bool,
}

impl SimpleEncoding {
    pub(super) fn glyph_name(&self, code: u16) -> Option<Vec<u8>> {
        if let Some(name) = self.differences.get(&code) {
            return Some(name.clone());
        }
        let base = self.base.as_deref()?;
        base_glyph_name(base, code as u8)
    }

    pub(super) fn base_is_known(&self) -> bool {
        self.base
            .as_deref()
            .is_some_and(|name| matches!(name, b"WinAnsiEncoding" | b"MacRomanEncoding" | b"StandardEncoding"))
    }
}

pub(super) fn parse_differences(items: &[Object]) -> Res<BTreeMap<u16, Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut current: Option<u32> = None;
    for item in items {
        match item {
            Object::Integer(value) => {
                if !(0..=255).contains(value) {
                    return fail(C::FontMapping, "Encoding Differences code is out of range");
                }
                current = Some(*value as u32);
            }
            Object::Name(name) => {
                let Some(code) = current else {
                    return fail(C::FontMapping, "Encoding Differences starts with a name");
                };
                if code > 255 {
                    return fail(C::FontMapping, "Encoding Differences runs past code 255");
                }
                out.insert(code as u16, name.clone());
                current = Some(code + 1);
            }
            _ => return fail(C::FontMapping, "Encoding Differences holds an odd object"),
        }
    }
    Ok(out)
}

pub(super) fn parse_encoding_object(object: &EncodingObject) -> Res<SimpleEncoding> {
    match object {
        EncodingObject::Absent => Ok(SimpleEncoding::default()),
        EncodingObject::Name(name) => Ok(SimpleEncoding {
            object: Some(object.clone()),
            base: Some(name.clone()),
            ..SimpleEncoding::default()
        }),
        EncodingObject::Dict(parts) => {
            if let Some(typ) = parts.typ.as_deref() {
                if typ != b"Encoding" {
                    return fail(C::FontMapping, "Encoding dictionary has a different Type");
                }
            }
            let differences = match &parts.differences {
                Some(items) => parse_differences(items)?,
                None => BTreeMap::new(),
            };
            Ok(SimpleEncoding {
                object: Some(object.clone()),
                base: parts.base.clone(),
                differences,
                had_differences: parts.differences.is_some(),
            })
        }
    }
}

