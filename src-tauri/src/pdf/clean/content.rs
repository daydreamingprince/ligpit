//! Scanning kept content streams for the resources and shown text they use.

use super::fonts::TextState;
use super::*;
use lopdf::content::Operation;
use lopdf::Object;

impl Cleaner<'_> {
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
        state: &mut TextState,
    ) -> Res<()> {
        let mut saved: Vec<TextState> = Vec::new();
        for op in operations {
            match op.operator.as_str() {
                "q" => {
                    need!(
                        TooDeepOrCyclic,
                        saved.len() < MAX_DEPTH,
                        "graphics state stack is too deep"
                    );
                    saved.push(state.clone());
                }
                "Q" => {
                    if let Some(previous) = saved.pop() {
                        *state = previous;
                    }
                }
                "Do" => {
                    let name = Self::operand_name(op)?;
                    let inherited = state.clone();
                    let dst = &mut built.xobjects;
                    self.use_res(res, b"XObject", name, dst, move |s, v, r| {
                        s.import_xobject(v, r, Some(&inherited))
                    })?;
                }
                "Tf" => {
                    let name = Self::operand_name(op)?;
                    let value = self.resource(res, b"Font", name)?;
                    let index = self.use_font(name, &value, built)?;
                    state.font = Some(index);
                }
                "Tj" | "'" | "\"" => {
                    if let Some(Object::String(bytes, _)) =
                        op.operands.iter().rev().find(|operand| {
                            matches!(operand, Object::String(_, _))
                        })
                    {
                        if let Some(font) = state.font {
                            self.record_shown_text(font, bytes);
                        }
                    }
                }
                "TJ" => {
                    if let Some(Object::Array(items)) = op.operands.last() {
                        for item in items {
                            if let Object::String(bytes, _) = item {
                                if let Some(font) = state.font {
                                    self.record_shown_text(font, bytes);
                                }
                            }
                        }
                    }
                }
                "gs" => {
                    let name = Self::operand_name(op)?;
                    let inherited = state.clone();
                    let dst = &mut built.extgstates;
                    self.use_res(res, b"ExtGState", name, dst, move |s, v, r| {
                        s.import_extgstate(v, r, Some(&inherited))
                    })?;
                    let value = self.resource(res, b"ExtGState", name)?;
                    if let Object::Dictionary(dict) = self.deref_id(&value)?.1 {
                        if let Ok(font_value) = dict.get(b"Font") {
                            if let Object::Array(items) = self.deref_id(font_value)?.1 {
                                if items.len() == 2 {
                                    state.font = Some(self.font_plan_for(&items[0])?);
                                }
                            }
                        }
                    }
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
                        self.use_res(res, b"ColorSpace", name, dst, |s, v, _| s.plain(v))?;
                    }
                }
                "scn" | "SCN" => {
                    for operand in &op.operands {
                        if let Object::Name(name) = operand {
                            let inherited = state.clone();
                            let dst = &mut built.patterns;
                            self.use_res(res, b"Pattern", name, dst, move |s, v, r| {
                                s.import_pattern(v, r, Some(&inherited))
                            })?;
                        }
                    }
                }
                "BDC" | "DP" => {
                    if op.operands.len() >= 2 {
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
                                self.use_res(res, b"ColorSpace", name, dst, |s, v, _| s.plain(v))?;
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
