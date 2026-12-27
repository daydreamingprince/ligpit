//! Scanning kept content streams for the resources they use.

use super::*;
use lopdf::content::Operation;
use lopdf::Object;

impl Cleaner<'_, '_> {
    fn refuse_hidden_optional_content(
        &self,
        res: Option<&Dictionary>,
        property: &Object,
    ) -> Res<()> {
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
        for op in operations {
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
                        if let Some(Object::Name(name)) = op.operands.last() {
                            let dst = &mut built.properties;
                            self.use_res(res, b"Properties", name, dst, |s, v, _| {
                                s.import_property(v)
                            })?;
                        }
                    }
                }
                "BI" => {
                    if let Some(Object::Stream(image)) = op.operands.first() {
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
