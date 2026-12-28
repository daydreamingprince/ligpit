//! Scanning each source page independently to learn what it uses.

use super::*;
use crate::pdf::clean::is_web_uri;
use lopdf::content::Operation;
use lopdf::{Dictionary, Document, Object, ObjectId};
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

fn source_function_type(dict: &Dictionary) -> Res<i64> {
    match dict.get(b"FunctionType") {
        Ok(value) => plain_int(value)
            .filter(|kind| (0..=4).contains(kind))
            .ok_or_else(|| refusal(C::UnsupportedStructure, "function type is invalid")),
        Err(_) => fail(C::UnsupportedStructure, "function lacks FunctionType"),
    }
}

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
    cancel: Option<&'a AtomicBool>,
    usage: BUsage,
    active: BTreeSet<ObjectId>,
}

impl<'a> SrcScan<'a> {
    fn new(doc: &'a Document, cancel: Option<&'a AtomicBool>) -> Self {
        Self {
            doc,
            cancel,
            usage: BUsage::default(),
            active: BTreeSet::new(),
        }
    }

    fn check_cancel(&self) -> Res<()> {
        super::super::check_cancel(self.cancel)
    }

    // Follow every support object so strings and streams used by removed pages are known.
    fn support(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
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
        self.check_cancel()?;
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
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "graphics state graph is too deep"
        );
        let doc = self.doc;
        let dict = b_dict(b_obj(doc, object)?)?;
        for (key, value) in dict.iter() {
            match key.as_slice() {
                b"Type" => {
                    let resolved = b_obj(doc, value)?;
                    need!(
                        UnsupportedStructure,
                        resolved.as_name().ok() == Some(b"ExtGState".as_slice()),
                        "ExtGState Type is not ExtGState"
                    );
                }
                b"LW" | b"ML" | b"FL" | b"SM" | b"CA" | b"ca" => {
                    need!(
                        UnsupportedStructure,
                        plain_number(b_obj(doc, value)?),
                        "ExtGState numeric field is not a number"
                    );
                }
                b"LC" | b"LJ" | b"OPM" => {
                    need!(
                        UnsupportedStructure,
                        plain_int(b_obj(doc, value)?).is_some(),
                        "ExtGState integer field is not an integer"
                    );
                }
                b"OP" | b"op" | b"SA" | b"AIS" | b"TK" => {
                    need!(
                        UnsupportedStructure,
                        matches!(b_obj(doc, value)?, Object::Boolean(_)),
                        "ExtGState boolean field is not a boolean"
                    );
                }
                b"RI" => {
                    need!(
                        UnsupportedStructure,
                        b_obj(doc, value)?.as_name().is_ok(),
                        "ExtGState RI is not a name"
                    );
                }
                b"D" => {
                    let Object::Array(items) = b_obj(doc, value)? else {
                        return fail(C::UnsupportedStructure, "ExtGState D is not an array");
                    };
                    need!(
                        UnsupportedStructure,
                        items.len() == 2,
                        "ExtGState D has the wrong size"
                    );
                    let Object::Array(dashes) = b_obj(doc, &items[0])? else {
                        return fail(
                            C::UnsupportedStructure,
                            "ExtGState dash array is not an array",
                        );
                    };
                    need!(
                        UnsupportedStructure,
                        dashes.iter().all(plain_number) && plain_number(b_obj(doc, &items[1])?),
                        "ExtGState dash entries are not numbers"
                    );
                }
                b"BM" => match b_obj(doc, value)? {
                    Object::Name(_) => {}
                    Object::Array(items) => {
                        need!(
                            UnsupportedStructure,
                            !items.is_empty() && items.iter().all(|item| item.as_name().is_ok()),
                            "ExtGState BM array is invalid"
                        );
                    }
                    _ => {
                        return fail(
                            C::UnsupportedStructure,
                            "ExtGState BM is not a name or array",
                        )
                    }
                },
                b"Font" => match b_obj(doc, value)? {
                    Object::Array(items) => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 2,
                            "ExtGState Font array has the wrong size"
                        );
                        let _ = self.font(&items[0], depth + 1)?;
                        need!(
                            UnsupportedStructure,
                            plain_number(b_obj(doc, &items[1])?),
                            "ExtGState Font size is not a number"
                        );
                    }
                    _ => return fail(C::UnsupportedStructure, "ExtGState Font is not an array"),
                },
                b"SMask" => match b_obj(doc, value)? {
                    Object::Name(_) => {}
                    Object::Dictionary(mask) => {
                        let mut has_g = false;
                        for (mask_key, mask_value) in mask.iter() {
                            match mask_key.as_slice() {
                                b"S" => {
                                    need!(
                                        UnsupportedStructure,
                                        b_obj(doc, mask_value)?.as_name().is_ok(),
                                        "soft mask S is not a name"
                                    );
                                }
                                b"G" => {
                                    has_g = true;
                                    self.xobject(mask_value, caller, depth + 1)?;
                                }
                                b"BC" => {
                                    need!(
                                        UnsupportedStructure,
                                        valid_number_array(b_obj(doc, mask_value)?, None),
                                        "soft mask BC is not a number array"
                                    );
                                }
                                b"TR" => self.function(mask_value, depth + 1)?,
                                _ => self.support(mask_value, depth + 1)?,
                            }
                        }
                        need!(UnsupportedStructure, has_g, "soft mask lacks G");
                    }
                    _ => return fail(C::UnsupportedStructure, "soft mask has an unknown form"),
                },
                b"BG" | b"BG2" | b"UCR" | b"UCR2" | b"TR2" => {
                    self.function(value, depth + 1)?;
                }
                b"TR" => match b_obj(doc, value)? {
                    Object::Name(_) => {}
                    _ => self.function(value, depth + 1)?,
                },
                b"HT" => {
                    return fail(
                        C::UnsupportedStructure,
                        "halftone dictionaries are not supported",
                    )
                }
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
        self.check_cancel()?;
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
                        b"Shading" => self.shading(value, depth + 1)?,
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

    fn function(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "function graph is too deep or cyclic"
        );
        let doc = self.doc;
        match b_obj(doc, object)? {
            Object::Array(items) => {
                for item in items {
                    self.function(item, depth + 1)?;
                }
            }
            Object::Dictionary(dict) => {
                let function_type = source_function_type(dict)?;
                need!(
                    UnsupportedStructure,
                    matches!(function_type, 1..=3),
                    "function dictionary has a stream-only type"
                );
                self.function_dict(dict, function_type, depth)?;
            }
            Object::Stream(stream) => {
                let function_type = source_function_type(&stream.dict)?;
                need!(
                    UnsupportedStructure,
                    matches!(function_type, 0 | 4),
                    "function stream has a dictionary-only type"
                );
                self.function_dict(&stream.dict, function_type, depth)?;
            }
            _ => {
                return fail(
                    C::UnsupportedStructure,
                    "function is not a dictionary or stream",
                )
            }
        }
        self.support(object, depth + 1)
    }

    fn function_dict(&mut self, dict: &'a Dictionary, function_type: i64, depth: usize) -> Res<()> {
        self.check_cancel()?;
        let domain = b_req(
            dict,
            b"Domain",
            C::UnsupportedStructure,
            "function lacks Domain",
        )?;
        need!(
            UnsupportedStructure,
            valid_even_number_array(domain),
            "function Domain is not a paired number array"
        );
        if let Ok(value) = dict.get(b"Range") {
            need!(
                UnsupportedStructure,
                valid_even_number_array(value),
                "function Range is not a paired number array"
            );
        }
        match function_type {
            0 => {
                let size = b_req(
                    dict,
                    b"Size",
                    C::UnsupportedStructure,
                    "sampled function lacks Size",
                )?;
                let Object::Array(size_items) = size else {
                    return fail(
                        C::UnsupportedStructure,
                        "sampled function Size is not an array",
                    );
                };
                need!(
                    UnsupportedStructure,
                    !size_items.is_empty()
                        && size_items
                            .iter()
                            .all(|item| plain_int(item).is_some_and(|value| value > 0)),
                    "sampled function Size is invalid"
                );
                let bits = b_req(
                    dict,
                    b"BitsPerSample",
                    C::UnsupportedStructure,
                    "sampled function lacks BitsPerSample",
                )?;
                need!(
                    UnsupportedStructure,
                    plain_int(bits).is_some_and(|value| (1..=32).contains(&value)),
                    "sampled function BitsPerSample is invalid"
                );
                if let Ok(value) = dict.get(b"Encode") {
                    need!(
                        UnsupportedStructure,
                        valid_number_array(value, Some(2 * size_items.len())),
                        "sampled function Encode has the wrong size"
                    );
                }
                if let Ok(value) = dict.get(b"Decode") {
                    need!(
                        UnsupportedStructure,
                        valid_even_number_array(value),
                        "sampled function Decode is invalid"
                    );
                }
            }
            1 | 2 => {
                for key in [b"C0".as_slice(), b"C1"] {
                    if let Ok(value) = dict.get(key) {
                        need!(
                            UnsupportedStructure,
                            valid_number_array(value, None)
                                && !value.as_array().expect("checked").is_empty(),
                            "function colour array is invalid"
                        );
                    }
                }
                let exponent = b_req(
                    dict,
                    b"N",
                    C::UnsupportedStructure,
                    "exponential function lacks N",
                )?;
                need!(
                    UnsupportedStructure,
                    positive_number(exponent),
                    "exponential function N is invalid"
                );
            }
            3 => {
                let functions = b_req(
                    dict,
                    b"Functions",
                    C::UnsupportedStructure,
                    "stitching function lacks Functions",
                )?;
                let Object::Array(items) = functions else {
                    return fail(
                        C::UnsupportedStructure,
                        "stitching function Functions is not an array",
                    );
                };
                need!(
                    UnsupportedStructure,
                    !items.is_empty() && items.len() <= 64,
                    "stitching function has the wrong number of functions"
                );
                for item in items {
                    self.function(item, depth + 1)?;
                }
                let bounds = b_req(
                    dict,
                    b"Bounds",
                    C::UnsupportedStructure,
                    "stitching function lacks Bounds",
                )?;
                need!(
                    UnsupportedStructure,
                    valid_number_array(bounds, Some(items.len() - 1)),
                    "stitching function Bounds has the wrong size"
                );
                let encode = b_req(
                    dict,
                    b"Encode",
                    C::UnsupportedStructure,
                    "stitching function lacks Encode",
                )?;
                need!(
                    UnsupportedStructure,
                    valid_number_array(encode, Some(2 * items.len())),
                    "stitching function Encode has the wrong size"
                );
            }
            4 => {}
            _ => return fail(C::UnsupportedStructure, "function type is invalid"),
        }
        Ok(())
    }

    fn calibrated(&self, family: &[u8], params: &Dictionary) -> Res<()> {
        self.check_cancel()?;
        let white = b_req(
            params,
            b"WhitePoint",
            C::UnsupportedStructure,
            "calibrated colour space lacks WhitePoint",
        )?;
        need!(
            UnsupportedStructure,
            valid_number_array(white, Some(3)),
            "WhitePoint is not three numbers"
        );
        if let Ok(value) = params.get(b"BlackPoint") {
            need!(
                UnsupportedStructure,
                valid_number_array(value, Some(3)),
                "BlackPoint is not three numbers"
            );
        }
        if family == b"CalGray" {
            if let Ok(value) = params.get(b"Gamma") {
                need!(
                    UnsupportedStructure,
                    positive_number(value),
                    "CalGray Gamma is not a positive number"
                );
            }
        } else if family == b"CalRGB" {
            if let Ok(value) = params.get(b"Gamma") {
                need!(
                    UnsupportedStructure,
                    valid_number_array(value, Some(3)),
                    "CalRGB Gamma is not three numbers"
                );
            }
            if let Ok(value) = params.get(b"Matrix") {
                need!(
                    UnsupportedStructure,
                    valid_number_array(value, Some(9)),
                    "CalRGB Matrix is not nine numbers"
                );
            }
        } else if let Ok(value) = params.get(b"Range") {
            need!(
                UnsupportedStructure,
                valid_number_array(value, Some(4)),
                "Lab Range is not four numbers"
            );
        }
        Ok(())
    }

    fn device_n_attrs(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "DeviceN attributes are too deep"
        );
        let doc = self.doc;
        let Object::Dictionary(attrs) = b_obj(doc, object)? else {
            return fail(
                C::UnsupportedStructure,
                "DeviceN attributes are not a dictionary",
            );
        };
        if let Ok(value) = attrs.get(b"Subtype") {
            need!(
                UnsupportedStructure,
                value.as_name().is_ok(),
                "DeviceN Subtype is not a name"
            );
        }
        if let Ok(value) = attrs.get(b"Colorants") {
            let Object::Dictionary(colorants) = b_obj(doc, value)? else {
                return fail(
                    C::UnsupportedStructure,
                    "DeviceN Colorants is not a dictionary",
                );
            };
            for (_, space) in colorants.iter() {
                self.colorspace(space, depth + 1)?;
            }
        }
        if let Ok(value) = attrs.get(b"Process") {
            let Object::Dictionary(process) = b_obj(doc, value)? else {
                return fail(
                    C::UnsupportedStructure,
                    "DeviceN Process is not a dictionary",
                );
            };
            if let Ok(space) = process.get(b"ColorSpace") {
                self.colorspace(space, depth + 1)?;
            }
            if let Ok(components) = process.get(b"Components") {
                let Object::Array(items) = components else {
                    return fail(
                        C::UnsupportedStructure,
                        "DeviceN Process Components is not an array",
                    );
                };
                need!(
                    UnsupportedStructure,
                    items.iter().all(|item| item.as_name().is_ok()),
                    "DeviceN Process Components is invalid"
                );
            }
        }
        if let Ok(value) = attrs.get(b"MixingHints") {
            let Object::Dictionary(hints) = b_obj(doc, value)? else {
                return fail(
                    C::UnsupportedStructure,
                    "DeviceN MixingHints is not a dictionary",
                );
            };
            for key in [b"Background".as_slice(), b"Opacity", b"Knockout"] {
                if let Ok(flag) = hints.get(key) {
                    need!(
                        UnsupportedStructure,
                        matches!(flag, Object::Boolean(_)),
                        "DeviceN mixing hint is not boolean"
                    );
                }
            }
        }
        Ok(())
    }

    fn colorspace(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "colour space graph is too deep"
        );
        let doc = self.doc;
        match b_obj(doc, object)? {
            Object::Name(_) => {}
            Object::Array(items) => {
                let Some(first) = items.first().and_then(|item| item.as_name().ok()) else {
                    return fail(
                        C::UnsupportedStructure,
                        "colour space array lacks a leading name",
                    );
                };
                let family = first.to_vec();
                match family.as_slice() {
                    b"ICCBased" => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 2,
                            "ICCBased colour space has the wrong size"
                        );
                        let Object::Stream(stream) = b_obj(doc, &items[1])? else {
                            return fail(
                                C::UnsupportedStructure,
                                "ICCBased colour space is not a stream",
                            );
                        };
                        let n = match stream.dict.get(b"N") {
                            Ok(value) => plain_int(value)
                                .filter(|count| (1..=4).contains(count))
                                .ok_or_else(|| {
                                refusal(C::UnsupportedStructure, "ICCBased N is invalid")
                            })?,
                            Err(_) => {
                                return fail(C::UnsupportedStructure, "ICCBased stream lacks N")
                            }
                        };
                        let bytes = b_decode(stream)?;
                        need!(
                            UnsupportedStructure,
                            bytes.len() >= 128,
                            "ICC profile is too short"
                        );
                        need!(
                            UnsupportedStructure,
                            &bytes[36..40] == b"acsp",
                            "ICC profile signature is wrong"
                        );
                        let declared =
                            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
                        need!(
                            UnsupportedStructure,
                            declared >= 128 && declared <= bytes.len(),
                            "ICC profile size does not fit its stream"
                        );
                        if let Ok(value) = stream.dict.get(b"Alternate") {
                            self.colorspace(value, depth + 1)?;
                        }
                        if let Ok(value) = stream.dict.get(b"Range") {
                            need!(
                                UnsupportedStructure,
                                valid_number_array(value, Some((2 * n) as usize)),
                                "ICCBased Range does not match N"
                            );
                        }
                    }
                    b"Separation" => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 4,
                            "Separation colour space has the wrong size"
                        );
                        need!(
                            UnsupportedStructure,
                            items[1].as_name().is_ok(),
                            "Separation colorant is not a name"
                        );
                        self.colorspace(&items[2], depth + 1)?;
                        self.function(&items[3], depth + 1)?;
                    }
                    b"DeviceN" => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 4 || items.len() == 5,
                            "DeviceN colour space has the wrong size"
                        );
                        let Object::Array(names) = &items[1] else {
                            return fail(
                                C::UnsupportedStructure,
                                "DeviceN colorant names are not an array",
                            );
                        };
                        need!(
                            UnsupportedStructure,
                            !names.is_empty() && names.iter().all(|item| item.as_name().is_ok()),
                            "DeviceN colorant names are invalid"
                        );
                        self.colorspace(&items[2], depth + 1)?;
                        self.function(&items[3], depth + 1)?;
                        if let Some(attrs) = items.get(4) {
                            self.device_n_attrs(attrs, depth + 1)?;
                        }
                    }
                    b"Indexed" => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 4,
                            "Indexed colour space has the wrong size"
                        );
                        self.colorspace(&items[1], depth + 1)?;
                        need!(
                            UnsupportedStructure,
                            plain_int(&items[2]).is_some_and(|value| (0..=255).contains(&value)),
                            "Indexed hival is invalid"
                        );
                        match &items[3] {
                            Object::String(_, _) => {}
                            Object::Stream(stream) => {
                                let _ = b_decode(stream)?;
                            }
                            _ => {
                                return fail(
                                    C::UnsupportedStructure,
                                    "Indexed lookup is not a string or stream",
                                )
                            }
                        }
                    }
                    b"Pattern" => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 1 || items.len() == 2,
                            "Pattern colour space has the wrong size"
                        );
                        if let Some(base) = items.get(1) {
                            self.colorspace(base, depth + 1)?;
                        }
                    }
                    b"CalGray" | b"CalRGB" | b"Lab" => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 2,
                            "calibrated colour space has the wrong size"
                        );
                        let Object::Dictionary(params) = b_obj(doc, &items[1])? else {
                            return fail(
                                C::UnsupportedStructure,
                                "calibrated colour space parameters are not a dictionary",
                            );
                        };
                        self.calibrated(&family, params)?;
                    }
                    b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 1,
                            "device colour space array has extra entries"
                        );
                    }
                    _ => return fail(C::UnsupportedStructure, "unknown colour space family"),
                }
            }
            _ => {
                return fail(
                    C::UnsupportedStructure,
                    "colour space is not a name or array",
                )
            }
        }
        self.support(object, depth + 1)
    }

    fn shading(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "shading graph is too deep"
        );
        let doc = self.doc;
        let dict = match b_obj(doc, object)? {
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => {
                return fail(
                    C::UnsupportedStructure,
                    "shading is not a dictionary or stream",
                )
            }
        };
        if let Ok(value) = dict.get(b"Type") {
            need!(
                UnsupportedStructure,
                value.as_name().ok() == Some(b"Shading".as_slice()),
                "shading Type is not Shading"
            );
        }
        let shading_type = match dict.get(b"ShadingType") {
            Ok(value) => plain_int(value)
                .filter(|number| (1..=7).contains(number))
                .ok_or_else(|| {
                    refusal(C::UnsupportedStructure, "shading ShadingType is invalid")
                })?,
            Err(_) => return fail(C::UnsupportedStructure, "shading lacks ShadingType"),
        };
        let colorspace = b_req(
            dict,
            b"ColorSpace",
            C::UnsupportedStructure,
            "shading lacks ColorSpace",
        )?;
        self.colorspace(colorspace, depth + 1)?;
        if let Ok(value) = dict.get(b"Background") {
            need!(
                UnsupportedStructure,
                valid_number_array(value, None),
                "shading Background is not a number array"
            );
        }
        if let Ok(value) = dict.get(b"BBox") {
            need!(
                UnsupportedStructure,
                valid_number_array(value, Some(4)),
                "shading BBox is not four numbers"
            );
        }
        if let Ok(value) = dict.get(b"AntiAlias") {
            need!(
                UnsupportedStructure,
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
                UnsupportedStructure,
                valid_number_array(value, expected),
                "shading Coords is not a number array of the right size"
            );
        }
        if let Ok(value) = dict.get(b"Domain") {
            need!(
                UnsupportedStructure,
                valid_even_number_array(value),
                "shading Domain is not a paired number array"
            );
        }
        match dict.get(b"Function") {
            Ok(value) => self.function(value, depth + 1)?,
            Err(_) if (1..=3).contains(&shading_type) => {
                return fail(C::UnsupportedStructure, "shading lacks Function")
            }
            Err(_) => {}
        }
        if let Ok(value) = dict.get(b"Extend") {
            let Object::Array(items) = value else {
                return fail(C::UnsupportedStructure, "shading Extend is not an array");
            };
            need!(
                UnsupportedStructure,
                items.len() == 2 && items.iter().all(|item| matches!(item, Object::Boolean(_))),
                "shading Extend is not two booleans"
            );
        }
        self.support(object, depth + 1)
    }

    fn xobject(
        &mut self,
        object: &'a Object,
        caller: Option<&'a Dictionary>,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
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
            self.image(object, depth + 1)
        } else {
            fail(C::UnsupportedStructure, "XObject is neither Form nor Image")
        }
    }

    fn image_filter(&mut self, object: &'a Object) -> Res<()> {
        self.check_cancel()?;
        let doc = self.doc;
        match b_obj(doc, object)? {
            Object::Name(_) => Ok(()),
            Object::Array(items) => {
                need!(
                    UnsupportedStructure,
                    !items.is_empty(),
                    "image Filter array is empty"
                );
                for item in items {
                    need!(
                        UnsupportedStructure,
                        b_obj(doc, item)?.as_name().is_ok(),
                        "image Filter entry is not a name"
                    );
                }
                Ok(())
            }
            _ => fail(
                C::UnsupportedStructure,
                "image Filter is not a name or array",
            ),
        }
    }

    fn image_decode_parms_dict(&self, dict: &'a Dictionary) -> Res<()> {
        self.check_cancel()?;
        let doc = self.doc;
        for (key, value) in dict.iter() {
            if !decode_parm_key_allowed(key) {
                continue;
            }
            need!(
                UnsupportedStructure,
                valid_decode_parm(key, b_obj(doc, value)?),
                "DecodeParms field has the wrong type"
            );
        }
        Ok(())
    }

    fn image_decode_parms(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "DecodeParms graph is too deep"
        );
        let doc = self.doc;
        match b_obj(doc, object)? {
            Object::Null => Ok(()),
            Object::Dictionary(dict) => self.image_decode_parms_dict(dict),
            Object::Array(items) => {
                for item in items {
                    match b_obj(doc, item)? {
                        Object::Null => {}
                        Object::Dictionary(dict) => self.image_decode_parms_dict(dict)?,
                        _ => {
                            return fail(
                                C::UnsupportedStructure,
                                "DecodeParms array entry is not a dictionary or null",
                            )
                        }
                    }
                }
                Ok(())
            }
            _ => fail(
                C::UnsupportedStructure,
                "DecodeParms is not a dictionary or array",
            ),
        }
    }

    fn image(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "image graph is too deep"
        );
        let doc = self.doc;
        let stream = b_stream(b_obj(doc, object)?)?;
        need!(
            UnsupportedStructure,
            b_nm(&stream.dict, b"Subtype") == Some(b"Image".as_slice()),
            "XObject is not an Image"
        );
        if let Ok(kind) = stream.dict.get(b"Type") {
            let resolved = b_obj(doc, kind)?;
            need!(
                UnsupportedStructure,
                resolved.as_name().ok() == Some(b"XObject".as_slice()),
                "image Type is not XObject"
            );
        }
        let mut has_width = false;
        let mut has_height = false;
        let mut has_bpc = false;
        let mut image_mask = false;
        for (key, value) in stream.dict.iter() {
            match key.as_slice() {
                b"Type" | b"Subtype" => {}
                b"Width" | b"Height" => {
                    let resolved = b_obj(doc, value)?;
                    need!(
                        UnsupportedStructure,
                        plain_int(resolved).is_some_and(|number| number > 0),
                        "image Width or Height is not a positive integer"
                    );
                    if key.as_slice() == b"Width" {
                        has_width = true;
                    } else {
                        has_height = true;
                    }
                }
                b"BitsPerComponent" => {
                    let resolved = b_obj(doc, value)?;
                    need!(
                        UnsupportedStructure,
                        plain_int(resolved)
                            .is_some_and(|number| matches!(number, 1 | 2 | 4 | 8 | 16)),
                        "image BitsPerComponent is invalid"
                    );
                    has_bpc = true;
                }
                b"ImageMask" => {
                    let Object::Boolean(flag) = b_obj(doc, value)? else {
                        return fail(C::UnsupportedStructure, "image ImageMask is not boolean");
                    };
                    image_mask = *flag;
                }
                b"ColorSpace" => self.colorspace(value, depth + 1)?,
                b"Decode" => {
                    need!(
                        UnsupportedStructure,
                        valid_even_number_array(b_obj(doc, value)?),
                        "image Decode is not a paired number array"
                    );
                }
                b"DecodeParms" => self.image_decode_parms(value, depth + 1)?,
                b"Filter" => self.image_filter(value)?,
                b"Intent" => {
                    need!(
                        UnsupportedStructure,
                        b_obj(doc, value)?.as_name().is_ok(),
                        "image Intent is not a name"
                    );
                }
                b"Interpolate" => {
                    need!(
                        UnsupportedStructure,
                        matches!(b_obj(doc, value)?, Object::Boolean(_)),
                        "image Interpolate is not boolean"
                    );
                }
                b"Mask" => match b_obj(doc, value)? {
                    Object::Array(items) => {
                        need!(
                            UnsupportedStructure,
                            !items.is_empty() && items.iter().all(plain_number),
                            "image Mask is not a number array"
                        );
                    }
                    Object::Stream(_) => self.image(value, depth + 1)?,
                    _ => {
                        return fail(
                            C::UnsupportedStructure,
                            "image Mask is not a number array or image",
                        )
                    }
                },
                b"SMask" => {
                    need!(
                        UnsupportedStructure,
                        matches!(b_obj(doc, value)?, Object::Stream(_)),
                        "image SMask is not an image"
                    );
                    self.image(value, depth + 1)?;
                }
                b"Alternates" => {
                    let Object::Array(entries) = b_obj(doc, value)? else {
                        return fail(C::UnsupportedStructure, "image Alternates is not an array");
                    };
                    for entry in entries {
                        let Object::Dictionary(entry) = b_obj(doc, entry)? else {
                            return fail(
                                C::UnsupportedStructure,
                                "image alternate is not a dictionary",
                            );
                        };
                        for (entry_key, _) in entry.iter() {
                            match entry_key.as_slice() {
                                b"Image" | b"DefaultForPrinting" => {}
                                b"OC" => {
                                    return fail(
                                        C::UnsupportedStructure,
                                        "image alternates optional content is not supported",
                                    )
                                }
                                _ => {}
                            }
                        }
                        let image = b_req(
                            entry,
                            b"Image",
                            C::UnsupportedStructure,
                            "image alternate lacks Image",
                        )?;
                        self.image(image, depth + 1)?;
                        if let Ok(flag) = entry.get(b"DefaultForPrinting") {
                            need!(
                                UnsupportedStructure,
                                matches!(b_obj(doc, flag)?, Object::Boolean(_)),
                                "image alternate DefaultForPrinting is not boolean"
                            );
                        }
                    }
                }
                b"OPI" => return fail(C::UnsupportedStructure, "image OPI is not supported"),
                _ => {}
            }
        }
        need!(
            UnsupportedStructure,
            has_width && has_height,
            "image lacks Width or Height"
        );
        need!(
            UnsupportedStructure,
            has_bpc || image_mask,
            "image lacks BitsPerComponent"
        );
        self.support(object, depth + 1)
    }

    fn font_base(&self, dict: &'a Dictionary) -> Res<(Vec<u8>, bool)> {
        self.check_cancel()?;
        let doc = self.doc;
        let value = b_req(
            dict,
            b"BaseFont",
            C::UnsupportedStructure,
            "font lacks BaseFont",
        )?;
        let name = b_obj(doc, value)?
            .as_name()
            .map_err(|_| refusal(C::UnsupportedStructure, "font BaseFont is not a name"))?;
        Ok((name.to_vec(), b_subset_font_name(name)))
    }

    fn font_filter(&self, object: &'a Object) -> Res<()> {
        self.check_cancel()?;
        let doc = self.doc;
        match b_obj(doc, object)? {
            Object::Name(name) => {
                need!(
                    UnsupportedStructure,
                    standard_stream_filter(name),
                    "font stream Filter is not supported"
                );
                Ok(())
            }
            Object::Array(items) => {
                need!(
                    UnsupportedStructure,
                    !items.is_empty(),
                    "font stream Filter array is empty"
                );
                for item in items {
                    let Object::Name(name) = b_obj(doc, item)? else {
                        return fail(
                            C::UnsupportedStructure,
                            "font stream Filter entry is not a name",
                        );
                    };
                    need!(
                        UnsupportedStructure,
                        standard_stream_filter(name),
                        "font stream Filter is not supported"
                    );
                }
                Ok(())
            }
            _ => fail(
                C::UnsupportedStructure,
                "font stream Filter is not a name or array",
            ),
        }
    }

    fn font_stream(
        &mut self,
        value: &'a Object,
        kind: FontStreamKind,
        depth: usize,
    ) -> Res<Vec<u8>> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "font stream graph is too deep"
        );
        let doc = self.doc;
        let Object::Stream(stream) = b_obj(doc, value)? else {
            return fail(C::UnsupportedStructure, "font stream is not a stream");
        };
        if let Ok(filter) = stream.dict.get(b"Filter") {
            self.font_filter(filter)?;
        }
        if let Ok(params) = stream.dict.get(b"DecodeParms") {
            self.image_decode_parms(params, depth + 1)?;
        }
        match kind {
            FontStreamKind::Program { font_file3 } => {
                for key in [b"Length1".as_slice(), b"Length2", b"Length3"] {
                    if let Ok(length) = stream.dict.get(key) {
                        need!(
                            UnsupportedStructure,
                            plain_int(b_obj(doc, length)?).is_some_and(|number| number >= 0),
                            "font program length is invalid"
                        );
                    }
                }
                if font_file3 {
                    if let Ok(subtype) = stream.dict.get(b"Subtype") {
                        let name = b_obj(doc, subtype)?.as_name().map_err(|_| {
                            refusal(C::UnsupportedStructure, "FontFile3 Subtype is not a name")
                        })?;
                        need!(
                            UnsupportedStructure,
                            valid_font_program_subtype(name),
                            "FontFile3 Subtype is not supported"
                        );
                    }
                }
            }
            FontStreamKind::CidToGidMap => {
                let bytes = b_decode(stream)?;
                need!(
                    UnsupportedStructure,
                    bytes.len() % 2 == 0 && bytes.len() <= 131_072,
                    "CIDToGIDMap stream has an invalid length"
                );
            }
            FontStreamKind::ToUnicode | FontStreamKind::CMap | FontStreamKind::CidSet => {}
        }
        let print = b_fingerprint(stream);
        self.usage.streams.insert(print.clone());
        Ok(print)
    }

    fn font_descriptor(
        &mut self,
        value: &'a Object,
        prints: &mut Vec<Vec<u8>>,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "font descriptor graph is too deep"
        );
        let doc = self.doc;
        let Object::Dictionary(dict) = b_obj(doc, value)? else {
            return fail(
                C::UnsupportedStructure,
                "FontDescriptor is not a dictionary",
            );
        };
        if let Ok(kind) = dict.get(b"Type") {
            need!(
                UnsupportedStructure,
                b_obj(doc, kind)?.as_name().ok() == Some(b"FontDescriptor".as_slice()),
                "FontDescriptor Type is not FontDescriptor"
            );
        }
        let name_obj = b_req(
            dict,
            b"FontName",
            C::UnsupportedStructure,
            "FontDescriptor lacks FontName",
        )?;
        need!(
            UnsupportedStructure,
            b_obj(doc, name_obj)?.as_name().is_ok(),
            "FontName is not a name"
        );
        for key in [b"FontFamily".as_slice(), b"CharSet"] {
            if let Ok(string_obj) = dict.get(key) {
                let Object::String(bytes, _) = b_obj(doc, string_obj)? else {
                    return fail(C::UnsupportedStructure, "FontDescriptor string is invalid");
                };
                self.usage.strings.insert(bytes.clone());
            }
        }
        for key in [b"FontStretch".as_slice(), b"Style"] {
            if let Ok(name_obj) = dict.get(key) {
                need!(
                    UnsupportedStructure,
                    b_obj(doc, name_obj)?.as_name().is_ok(),
                    "FontDescriptor name is invalid"
                );
            }
        }
        if let Ok(flags) = dict.get(b"Flags") {
            need!(
                UnsupportedStructure,
                plain_int(b_obj(doc, flags)?).is_some(),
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
            if let Ok(number) = dict.get(key) {
                need!(
                    UnsupportedStructure,
                    plain_number(b_obj(doc, number)?),
                    "FontDescriptor number is invalid"
                );
            }
        }
        if let Ok(bbox) = dict.get(b"FontBBox") {
            need!(
                UnsupportedStructure,
                valid_number_array(b_obj(doc, bbox)?, Some(4)),
                "FontDescriptor FontBBox is invalid"
            );
        }
        for (key, font_file3) in [
            (b"FontFile".as_slice(), false),
            (b"FontFile2", false),
            (b"FontFile3", true),
        ] {
            if let Ok(stream) = dict.get(key) {
                let print =
                    self.font_stream(stream, FontStreamKind::Program { font_file3 }, depth + 1)?;
                prints.push(print);
            }
        }
        if let Ok(stream) = dict.get(b"CIDSet") {
            let _ = self.font_stream(stream, FontStreamKind::CidSet, depth + 1)?;
        }
        Ok(())
    }

    fn font_widths(&self, dict: &'a Dictionary, required: bool) -> Res<()> {
        self.check_cancel()?;
        let doc = self.doc;
        let present = [b"FirstChar".as_slice(), b"LastChar", b"Widths"]
            .into_iter()
            .filter(|key| dict.get(key).is_ok())
            .count();
        if !required && present == 0 {
            return Ok(());
        }
        need!(
            UnsupportedStructure,
            present == 3,
            "font width fields are incomplete"
        );
        let first = b_obj(
            doc,
            b_req(
                dict,
                b"FirstChar",
                C::UnsupportedStructure,
                "font lacks FirstChar",
            )?,
        )?;
        let last = b_obj(
            doc,
            b_req(
                dict,
                b"LastChar",
                C::UnsupportedStructure,
                "font lacks LastChar",
            )?,
        )?;
        let widths = b_obj(
            doc,
            b_req(
                dict,
                b"Widths",
                C::UnsupportedStructure,
                "font lacks Widths",
            )?,
        )?;
        need!(
            UnsupportedStructure,
            valid_font_widths(first, last, widths),
            "font Widths are invalid"
        );
        Ok(())
    }

    fn simple_encoding(&self, value: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "font encoding graph is too deep"
        );
        let doc = self.doc;
        match b_obj(doc, value)? {
            Object::Name(name) => {
                need!(
                    UnsupportedStructure,
                    simple_encoding_name(name),
                    "font Encoding name is not supported"
                );
                Ok(())
            }
            Object::Dictionary(encoding) => {
                if let Ok(kind) = encoding.get(b"Type") {
                    need!(
                        UnsupportedStructure,
                        b_obj(doc, kind)?.as_name().ok() == Some(b"Encoding".as_slice()),
                        "font Encoding Type is not Encoding"
                    );
                }
                if let Ok(base) = encoding.get(b"BaseEncoding") {
                    let name = b_obj(doc, base)?.as_name().map_err(|_| {
                        refusal(C::UnsupportedStructure, "BaseEncoding is not a name")
                    })?;
                    need!(
                        UnsupportedStructure,
                        simple_encoding_name(name),
                        "BaseEncoding name is not supported"
                    );
                }
                if let Ok(differences) = encoding.get(b"Differences") {
                    need!(
                        UnsupportedStructure,
                        valid_font_differences(b_obj(doc, differences)?),
                        "font Encoding Differences is invalid"
                    );
                }
                Ok(())
            }
            _ => fail(
                C::UnsupportedStructure,
                "font Encoding is not a name or dictionary",
            ),
        }
    }

    fn cid_system_info(&mut self, value: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "CIDSystemInfo graph is too deep"
        );
        let doc = self.doc;
        let Object::Dictionary(dict) = b_obj(doc, value)? else {
            return fail(C::UnsupportedStructure, "CIDSystemInfo is not a dictionary");
        };
        need!(
            UnsupportedStructure,
            valid_cid_system_info(dict),
            "CIDSystemInfo is invalid"
        );
        for key in [b"Registry".as_slice(), b"Ordering"] {
            let Ok(Object::String(bytes, _)) = dict.get(key) else {
                return fail(C::UnsupportedStructure, "CIDSystemInfo string is invalid");
            };
            self.usage.strings.insert(bytes.clone());
        }
        Ok(())
    }

    fn simple_font_fields(
        &mut self,
        dict: &'a Dictionary,
        prints: &mut Vec<Vec<u8>>,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
        self.font_widths(dict, false)?;
        if let Ok(descriptor) = dict.get(b"FontDescriptor") {
            self.font_descriptor(descriptor, prints, depth + 1)?;
        }
        if let Ok(encoding) = dict.get(b"Encoding") {
            self.simple_encoding(encoding, depth + 1)?;
        }
        if let Ok(stream) = dict.get(b"ToUnicode") {
            let _ = self.font_stream(stream, FontStreamKind::ToUnicode, depth + 1)?;
        }
        Ok(())
    }

    fn type0_font_fields(
        &mut self,
        dict: &'a Dictionary,
        prints: &mut Vec<Vec<u8>>,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
        let doc = self.doc;
        let encoding = b_req(
            dict,
            b"Encoding",
            C::UnsupportedStructure,
            "Type0 font lacks Encoding",
        )?;
        match b_obj(doc, encoding)? {
            Object::Name(name) => {
                need!(
                    UnsupportedStructure,
                    predefined_cmap_name(name),
                    "Type0 Encoding name is not supported"
                );
            }
            Object::Stream(_) => {
                let _ = self.font_stream(encoding, FontStreamKind::CMap, depth + 1)?;
            }
            _ => {
                return fail(
                    C::UnsupportedStructure,
                    "Type0 font Encoding is not a name or CMap stream",
                )
            }
        }
        let descendants_obj = b_req(
            dict,
            b"DescendantFonts",
            C::UnsupportedStructure,
            "Type0 font lacks DescendantFonts",
        )?;
        let Object::Array(items) = b_obj(doc, descendants_obj)? else {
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
        let Object::Dictionary(target) = b_obj(doc, &items[0])? else {
            return fail(
                C::UnsupportedStructure,
                "Type0 descendant is not a dictionary",
            );
        };
        need!(
            UnsupportedStructure,
            matches!(
                b_nm(target, b"Subtype"),
                Some(b"CIDFontType0" | b"CIDFontType2")
            ),
            "Type0 descendant is not a CIDFont"
        );
        let child_prints = self.font(&items[0], depth + 1)?;
        prints.extend(child_prints);
        if let Ok(stream) = dict.get(b"ToUnicode") {
            let _ = self.font_stream(stream, FontStreamKind::ToUnicode, depth + 1)?;
        }
        Ok(())
    }

    fn cidfont_fields(
        &mut self,
        dict: &'a Dictionary,
        subtype: &[u8],
        prints: &mut Vec<Vec<u8>>,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
        let doc = self.doc;
        let info = b_req(
            dict,
            b"CIDSystemInfo",
            C::UnsupportedStructure,
            "CIDFont lacks CIDSystemInfo",
        )?;
        self.cid_system_info(info, depth + 1)?;
        if let Ok(descriptor) = dict.get(b"FontDescriptor") {
            self.font_descriptor(descriptor, prints, depth + 1)?;
        }
        if let Ok(dw) = dict.get(b"DW") {
            need!(
                UnsupportedStructure,
                plain_number(b_obj(doc, dw)?),
                "CIDFont DW is not a number"
            );
        }
        if let Ok(dw2) = dict.get(b"DW2") {
            need!(
                UnsupportedStructure,
                valid_number_array(b_obj(doc, dw2)?, Some(2)),
                "CIDFont DW2 is not two numbers"
            );
        }
        if let Ok(w) = dict.get(b"W") {
            need!(
                UnsupportedStructure,
                valid_cid_w_array(b_obj(doc, w)?),
                "CIDFont W is invalid"
            );
        }
        if let Ok(w2) = dict.get(b"W2") {
            need!(
                UnsupportedStructure,
                valid_cid_w2_array(b_obj(doc, w2)?),
                "CIDFont W2 is invalid"
            );
        }
        if subtype == b"CIDFontType2" {
            if let Ok(map) = dict.get(b"CIDToGIDMap") {
                match b_obj(doc, map)? {
                    Object::Name(name) => {
                        need!(
                            UnsupportedStructure,
                            name == b"Identity",
                            "CIDToGIDMap name is not Identity"
                        );
                    }
                    Object::Stream(_) => {
                        let _ = self.font_stream(map, FontStreamKind::CidToGidMap, depth + 1)?;
                    }
                    _ => {
                        return fail(
                            C::UnsupportedStructure,
                            "CIDToGIDMap is not a name or stream",
                        )
                    }
                }
            }
        }
        for key in [
            b"CIDFontVersion".as_slice(),
            b"CIDFontRevision",
            b"CIDFontType",
            b"CIDCount",
        ] {
            if let Ok(number) = dict.get(key) {
                need!(
                    UnsupportedStructure,
                    plain_int(b_obj(doc, number)?).is_some(),
                    "CIDFont integer field is invalid"
                );
            }
        }
        Ok(())
    }

    fn type3_font_fields(
        &mut self,
        dict: &'a Dictionary,
        prints: &mut Vec<Vec<u8>>,
        depth: usize,
    ) -> Res<()> {
        self.check_cancel()?;
        let doc = self.doc;
        if let Ok(name_obj) = dict.get(b"Name") {
            need!(
                UnsupportedStructure,
                b_obj(doc, name_obj)?.as_name().is_ok(),
                "Type3 Name is not a name"
            );
        }
        let bbox = b_req(
            dict,
            b"FontBBox",
            C::UnsupportedStructure,
            "Type3 font lacks FontBBox",
        )?;
        need!(
            UnsupportedStructure,
            valid_number_array(b_obj(doc, bbox)?, Some(4)),
            "Type3 FontBBox is not four numbers"
        );
        let matrix = b_req(
            dict,
            b"FontMatrix",
            C::UnsupportedStructure,
            "Type3 font lacks FontMatrix",
        )?;
        need!(
            UnsupportedStructure,
            valid_number_array(b_obj(doc, matrix)?, Some(6)),
            "Type3 FontMatrix is not six numbers"
        );
        self.font_widths(dict, true)?;
        let encoding = b_req(
            dict,
            b"Encoding",
            C::UnsupportedStructure,
            "Type3 font lacks Encoding",
        )?;
        self.simple_encoding(encoding, depth + 1)?;
        if let Ok(descriptor) = dict.get(b"FontDescriptor") {
            self.font_descriptor(descriptor, prints, depth + 1)?;
        }
        if let Ok(stream) = dict.get(b"ToUnicode") {
            let _ = self.font_stream(stream, FontStreamKind::ToUnicode, depth + 1)?;
        }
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
        let Object::Dictionary(char_procs) = b_obj(doc, char_obj)? else {
            return fail(
                C::UnsupportedStructure,
                "Type3 CharProcs is not a dictionary",
            );
        };
        for (_, glyph_obj) in char_procs.iter() {
            let Object::Stream(glyph) = b_obj(doc, glyph_obj)? else {
                return fail(C::UnsupportedStructure, "Type3 glyph is not a stream");
            };
            let print = b_fingerprint(glyph);
            self.usage.streams.insert(print.clone());
            prints.push(print);
            let bytes = b_decode(glyph)?;
            let ops = b_parse(&bytes)?;
            self.content(&ops, font_res, depth + 1)?;
        }
        Ok(())
    }

    fn font(&mut self, object: &'a Object, depth: usize) -> Res<Vec<Vec<u8>>> {
        self.check_cancel()?;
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
        let Object::Dictionary(dict) = b_obj(doc, object)? else {
            return fail(C::UnsupportedStructure, "font is not a dictionary");
        };
        if let Ok(kind) = dict.get(b"Type") {
            need!(
                UnsupportedStructure,
                b_obj(doc, kind)?.as_name().ok() == Some(b"Font".as_slice()),
                "font Type is not Font"
            );
        }
        let subtype_obj = b_req(
            dict,
            b"Subtype",
            C::UnsupportedStructure,
            "font lacks Subtype",
        )?;
        let subtype = b_obj(doc, subtype_obj)?
            .as_name()
            .map_err(|_| refusal(C::UnsupportedStructure, "font Subtype is not a name"))?
            .to_vec();
        let type3 = subtype == b"Type3".as_slice();
        let mut base_name = None;
        let mut subset = false;
        let mut prints = Vec::new();
        match subtype.as_slice() {
            b"Type1" | b"MMType1" | b"TrueType" => {
                let (name, is_subset) = self.font_base(dict)?;
                base_name = Some(name);
                subset = is_subset;
                self.simple_font_fields(dict, &mut prints, depth)?;
            }
            b"Type3" => {
                self.type3_font_fields(dict, &mut prints, depth)?;
            }
            b"Type0" => {
                let (name, is_subset) = self.font_base(dict)?;
                base_name = Some(name);
                subset = is_subset;
                self.type0_font_fields(dict, &mut prints, depth)?;
            }
            b"CIDFontType0" | b"CIDFontType2" => {
                let (name, is_subset) = self.font_base(dict)?;
                base_name = Some(name);
                subset = is_subset;
                self.cidfont_fields(dict, &subtype, &mut prints, depth)?;
            }
            _ => return fail(C::UnsupportedStructure, "font Subtype is not supported"),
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
                if let Some(name) = base_name.as_deref() {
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
        Ok(prints)
    }

    fn property(&mut self, object: &'a Object, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "marked content property graph is too deep"
        );
        let doc = self.doc;
        let dict = b_dict(b_obj(doc, object)?)?;
        for (key, value) in dict.iter() {
            match key.as_slice() {
                b"MCID" => {
                    need!(
                        UnsupportedStructure,
                        plain_int(b_obj(doc, value)?).is_some(),
                        "marked content property MCID is not an integer"
                    );
                }
                b"ActualText" | b"Alt" | b"E" | b"Lang" => {
                    let Object::String(bytes, _) = b_obj(doc, value)? else {
                        return fail(
                            C::UnsupportedStructure,
                            "marked content property text is not a string",
                        );
                    };
                    self.usage.strings.insert(bytes.clone());
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn inline_property(&mut self, dict: &Dictionary, depth: usize) -> Res<()> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "marked content property graph is too deep"
        );
        for (key, value) in dict.iter() {
            match key.as_slice() {
                b"MCID" => {
                    need!(
                        UnsupportedStructure,
                        plain_int(value).is_some(),
                        "inline marked content MCID is not an integer"
                    );
                }
                b"ActualText" | b"Alt" | b"E" | b"Lang" => {
                    let Object::String(bytes, _) = value else {
                        return fail(
                            C::UnsupportedStructure,
                            "inline marked content text is not a string",
                        );
                    };
                    self.usage.strings.insert(bytes.clone());
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn content(&mut self, ops: &[Operation], res: Option<&'a Dictionary>, depth: usize) -> Res<()> {
        self.check_cancel()?;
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
                    let _ = self.font(value, depth + 1)?;
                }
                "gs" => {
                    let name = b_operand_name(op)?;
                    let value = b_resource(doc, res, b"ExtGState", name)?;
                    self.extgstate(value, res, depth + 1)?;
                }
                "sh" => {
                    let name = b_operand_name(op)?;
                    let value = b_resource(doc, res, b"Shading", name)?;
                    self.shading(value, depth + 1)?;
                }
                "cs" | "CS" => {
                    let name = b_operand_name(op)?;
                    if !b_standard_cs(name) {
                        let value = b_resource(doc, res, b"ColorSpace", name)?;
                        self.colorspace(value, depth + 1)?;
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
                        match op.operands.last() {
                            Some(Object::Name(name)) => {
                                let value = b_resource(doc, res, b"Properties", name)?;
                                self.property(value, depth + 1)?;
                            }
                            Some(Object::Dictionary(dict)) => {
                                self.inline_property(dict, depth + 1)?;
                            }
                            _ => {}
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
                                self.colorspace(value, depth + 1)?;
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
        self.check_cancel()?;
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
        self.check_cancel()?;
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

pub(super) fn b_expected_annots(
    doc: &Document,
    page: &Dictionary,
    cancel: Option<&AtomicBool>,
) -> Res<Vec<BExpectedAnnot>> {
    super::super::check_cancel(cancel)?;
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
        super::super::check_cancel(cancel)?;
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

pub(super) fn b_scan_source_page(
    doc: &Document,
    page_id: ObjectId,
    cancel: Option<&AtomicBool>,
) -> Res<BSourcePage> {
    super::super::check_cancel(cancel)?;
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
    let mut scan = SrcScan::new(doc, cancel);
    let mut parts = Vec::new();
    if let Ok(contents) = page.get(b"Contents") {
        match b_obj(doc, contents)? {
            Object::Stream(stream) => {
                super::super::check_cancel(cancel)?;
                scan.usage.streams.insert(b_fingerprint(stream));
                parts.push(b_decode(stream)?);
            }
            Object::Array(items) => {
                for item in items {
                    super::super::check_cancel(cancel)?;
                    let stream = b_stream(b_obj(doc, item)?)?;
                    scan.usage.streams.insert(b_fingerprint(stream));
                    parts.push(b_decode(stream)?);
                }
            }
            Object::Null => {}
            _ => return fail(C::UnsupportedStructure, "Contents is not a stream or array"),
        }
    }
    super::super::check_cancel(cancel)?;
    let joined = b_join(&parts);
    let ops = b_parse(&joined)?;
    scan.content(&ops, res, 0)?;
    if let Ok(annots) = page.get(b"Annots") {
        if let Object::Array(items) = b_obj(doc, annots)? {
            let mut seen = BTreeSet::new();
            for item in items {
                super::super::check_cancel(cancel)?;
                scan.annot(item, res, 0, &mut seen)?;
            }
        }
    }
    let expected_annots = b_expected_annots(doc, page, cancel)?;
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
