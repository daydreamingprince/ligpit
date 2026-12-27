//! Scanning kept content streams for the resources they use.

use super::*;
use lopdf::content::Operation;
use lopdf::Object;

impl Cleaner<'_, '_, '_> {
    fn validate_inline_property(&self, dict: &Dictionary) -> Res<()> {
        self.check_cancel()?;
        for (key, value) in dict.iter() {
            match key.as_slice() {
                b"MCID" => need!(
                    UnsupportedStructure,
                    plain_int(value).is_some(),
                    "inline marked content MCID is not an integer"
                ),
                b"ActualText" | b"Alt" | b"E" | b"Lang" => need!(
                    UnsupportedStructure,
                    matches!(value, Object::String(_, _)),
                    "inline marked content text is not a string"
                ),
                _ => {
                    return fail(
                        C::UnsupportedStructure,
                        "inline marked content has an unsupported entry",
                    )
                }
            }
        }
        Ok(())
    }

    fn validate_inline_image(&self, image: &Stream) -> Res<()> {
        self.check_cancel()?;
        let has_width = image.dict.get(b"W").is_ok() || image.dict.get(b"Width").is_ok();
        let has_height = image.dict.get(b"H").is_ok() || image.dict.get(b"Height").is_ok();
        let mut image_mask = false;
        let mut has_bpc = false;
        for (key, value) in image.dict.iter() {
            // lopdf stores a decoded inline image as a Stream and sets this
            // synthetic length entry itself; the source inline dictionary
            // cannot supply or retain it.
            if key.as_slice() == b"Length" {
                continue;
            }
            match key.as_slice() {
                b"W" | b"Width" | b"H" | b"Height" => need!(
                    UnsupportedStructure,
                    plain_int(value).is_some_and(|number| number > 0),
                    "inline image size is invalid"
                ),
                b"BPC" | b"BitsPerComponent" => {
                    has_bpc = true;
                    need!(
                        UnsupportedStructure,
                        plain_int(value).is_some_and(|number| matches!(number, 1 | 2 | 4 | 8 | 16)),
                        "inline image BitsPerComponent is invalid"
                    );
                }
                b"CS" | b"ColorSpace" => need!(
                    UnsupportedStructure,
                    value.as_name().is_ok(),
                    "inline image ColorSpace is not a name"
                ),
                b"D" | b"Decode" => need!(
                    UnsupportedStructure,
                    valid_even_number_array(value),
                    "inline image Decode is invalid"
                ),
                b"DP" | b"DecodeParms" => {
                    let valid = match value {
                        Object::Null => true,
                        Object::Dictionary(dict) => dict.iter().all(|(key, value)| {
                            decode_parm_key_allowed(key) && valid_decode_parm(key, value)
                        }),
                        Object::Array(items) => items.iter().all(|item| match item {
                            Object::Null => true,
                            Object::Dictionary(dict) => dict.iter().all(|(key, value)| {
                                decode_parm_key_allowed(key) && valid_decode_parm(key, value)
                            }),
                            _ => false,
                        }),
                        _ => false,
                    };
                    need!(
                        UnsupportedStructure,
                        valid,
                        "inline image DecodeParms is invalid"
                    );
                }
                b"F" | b"Filter" => {
                    let valid_name = |name: &[u8]| {
                        standard_stream_filter(name)
                            || matches!(
                                name,
                                b"Fl" | b"LZW" | b"A85" | b"AHx" | b"RL" | b"CCF" | b"DCT"
                            )
                    };
                    let valid = match value {
                        Object::Name(name) => valid_name(name),
                        Object::Array(items) => {
                            !items.is_empty()
                                && items
                                    .iter()
                                    .all(|item| item.as_name().is_ok_and(valid_name))
                        }
                        _ => false,
                    };
                    need!(
                        UnsupportedStructure,
                        valid,
                        "inline image Filter is invalid"
                    );
                }
                b"IM" | b"ImageMask" => {
                    let Object::Boolean(flag) = value else {
                        return fail(
                            C::UnsupportedStructure,
                            "inline image ImageMask is not a boolean",
                        );
                    };
                    image_mask = *flag;
                }
                b"I" | b"Interpolate" => need!(
                    UnsupportedStructure,
                    matches!(value, Object::Boolean(_)),
                    "inline image Interpolate is not a boolean"
                ),
                _ => {
                    return fail(
                        C::UnsupportedStructure,
                        "inline image has an unsupported entry",
                    )
                }
            }
        }
        need!(
            UnsupportedStructure,
            has_width && has_height && (has_bpc || image_mask),
            "inline image lacks size or component fields"
        );
        Ok(())
    }

    fn refuse_hidden_optional_content(
        &self,
        res: Option<&Dictionary>,
        property: &Object,
    ) -> Res<()> {
        self.check_cancel()?;
        let has_config = self
            .src
            .catalog()
            .ok()
            .is_some_and(|catalog| catalog.get(b"OCProperties").is_ok());
        need!(
            UnsupportedStructure,
            !has_config,
            "optional content configuration on kept pages is not supported"
        );
        let value = match property {
            Object::Name(name) => self.resource(res, b"Properties", name)?,
            other => other.clone(),
        };
        let (_, resolved) = self.deref_id(&value)?;
        if let Object::Dictionary(dict) = resolved {
            for (key, _) in dict.iter() {
                need!(
                    UnsupportedStructure,
                    matches!(
                        key.as_slice(),
                        b"Type" | b"Name" | b"MCID" | b"ActualText" | b"Alt" | b"E" | b"Lang"
                    ),
                    "optional content fields on kept pages are not supported"
                );
            }
        }
        Ok(())
    }

    fn use_res<F>(
        &mut self,
        resources: Option<&Dictionary>,
        cat: &[u8],
        name: &[u8],
        dst: &mut BTreeMap<Vec<u8>, Object>,
        import: F,
    ) -> Res<()>
    where
        F: FnOnce(&mut Self, &Object, Option<&Dictionary>) -> Res<Object>,
    {
        self.check_cancel()?;
        if dst.contains_key(name) {
            return Ok(());
        }
        let value = self.resource(resources, cat, name)?;
        let imported = import(self, &value, resources)?;
        dst.insert(name.to_vec(), imported);
        Ok(())
    }

    // Walk parsed operators and pull in only the named resources each operator uses.
    pub(super) fn scan_content(
        &mut self,
        operations: &[Operation],
        res: Option<&Dictionary>,
        built: &mut BuiltResources,
    ) -> Res<()> {
        self.check_cancel()?;
        for op in operations {
            self.check_cancel()?;
            match op.operator.as_str() {
                "Do" => {
                    let name = Self::operand_name(op)?;
                    let dst = &mut built.xobjects;
                    self.use_res(res, b"XObject", name, dst, |s, v, r| s.import_xobject(v, r))?;
                }
                "Tf" => {
                    let name = Self::operand_name(op)?;
                    let dst = &mut built.fonts;
                    self.use_res(res, b"Font", name, dst, |s, v, _| s.import_font(v))?;
                }
                "gs" => {
                    let name = Self::operand_name(op)?;
                    let dst = &mut built.extgstates;
                    self.use_res(res, b"ExtGState", name, dst, |s, v, r| {
                        s.import_extgstate(v, r)
                    })?;
                }
                "sh" => {
                    let name = Self::operand_name(op)?;
                    let dst = &mut built.shadings;
                    self.use_res(res, b"Shading", name, dst, |s, v, _| s.import_shading(v))?;
                }
                "cs" | "CS" => {
                    let name = Self::operand_name(op)?;
                    if !Self::is_standard_cs(name) {
                        let dst = &mut built.colorspaces;
                        self.use_res(res, b"ColorSpace", name, dst, |s, v, _| {
                            s.import_colorspace(v)
                        })?;
                    }
                }
                "scn" | "SCN" => {
                    for operand in &op.operands {
                        if let Object::Name(name) = operand {
                            let dst = &mut built.patterns;
                            self.use_res(res, b"Pattern", name, dst, |s, v, r| {
                                s.import_pattern(v, r)
                            })?;
                        }
                    }
                }
                "BDC" | "DP" => {
                    if op.operands.len() >= 2 {
                        if matches!(
                            op.operands.first(),
                            Some(Object::Name(tag)) if tag == b"OC"
                        ) {
                            self.refuse_hidden_optional_content(res, &op.operands[1])?;
                        }
                        match op.operands.last() {
                            Some(Object::Name(name)) => {
                                let dst = &mut built.properties;
                                self.use_res(res, b"Properties", name, dst, |s, v, _| {
                                    s.import_property(v)
                                })?;
                            }
                            Some(Object::Dictionary(dict)) => {
                                self.validate_inline_property(dict)?;
                            }
                            _ => {}
                        }
                    }
                }
                "BI" => {
                    let [Object::Stream(image)] = op.operands.as_slice() else {
                        return fail(
                            C::UnsupportedStructure,
                            "inline image dictionary could not be validated",
                        );
                    };
                    self.validate_inline_image(image)?;
                    let space = image
                        .dict
                        .get(b"CS")
                        .ok()
                        .or_else(|| image.dict.get(b"ColorSpace").ok());
                    if let Some(Object::Name(name)) = space {
                        if !Self::is_standard_cs(name)
                            && !matches!(name.as_slice(), b"G" | b"RGB" | b"CMYK" | b"I")
                        {
                            let dst = &mut built.colorspaces;
                            self.use_res(res, b"ColorSpace", name, dst, |s, v, _| {
                                s.import_colorspace(v)
                            })?;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn operand_name(op: &Operation) -> Res<&[u8]> {
        for operand in op.operands.iter().rev() {
            if let Object::Name(name) = operand {
                return Ok(name);
            }
        }
        fail(C::UnsupportedStructure, "resource operator lacks a name")
    }

    fn is_standard_cs(name: &[u8]) -> bool {
        matches!(
            name,
            b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern"
        )
    }
}
