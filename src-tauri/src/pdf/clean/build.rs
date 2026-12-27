//! Building fresh page, annotation and resource dictionaries from the source.

use super::*;
use lopdf::{dictionary, Dictionary, Object};

impl Cleaner<'_, '_> {
    pub(super) fn import_page(
        &mut self,
        page_id: ObjectId,
        pages_root_id: ObjectId,
        turn: PageTurn,
    ) -> Res<Dictionary> {
        let page_dict = self
            .src
            .get_dictionary(page_id)
            .cloned()
            .map_err(|_| refusal(C::MissingResource, "missing page object"))?;
        let media = match self.inherited(page_id, b"MediaBox")? {
            Some(value) => value,
            None => return fail(C::UnsupportedStructure, "page has no MediaBox"),
        };
        need!(
            UnsupportedStructure,
            valid_number_array(&media, Some(4)),
            "MediaBox is not four numbers"
        );
        let crop = self.inherited(page_id, b"CropBox")?;
        need!(
            UnsupportedStructure,
            crop.as_ref().is_none_or(|v| valid_number_array(v, Some(4))),
            "CropBox is not four numbers"
        );
        let user_unit = match page_dict.get(b"UserUnit") {
            Ok(value) => Some(self.deref_id(value)?.1),
            Err(_) => None,
        };
        if let Some(value) = &user_unit {
            need!(
                UnsupportedStructure,
                valid_user_unit(value),
                "UserUnit is not a positive number"
            );
        }
        let group = match page_dict.get(b"Group") {
            Ok(value) => match self.deref_id(value)?.1 {
                Object::Dictionary(dict) => Some(Object::Dictionary(clean_group_dict(&dict)?)),
                _ => return fail(C::UnsupportedStructure, "page Group is not a dictionary"),
            },
            Err(_) => None,
        };
        let rotate = self.inherited(page_id, b"Rotate")?;
        need!(
            UnsupportedStructure,
            rotate.as_ref().is_none_or(|v| v.as_i64().is_ok()),
            "Rotate is not an integer"
        );
        let res = match self.inherited(page_id, b"Resources")? {
            Some(Object::Dictionary(dict)) => Some(dict),
            Some(_) => return fail(C::UnsupportedStructure, "Resources is not a dictionary"),
            None => None,
        };
        let parts = self.read_contents(&page_dict)?;
        let joined = Self::join_content(&parts);
        let operations = Self::parse_content(&joined)?;
        let mut built = BuiltResources::default();
        self.scan_content(&operations, res.as_ref(), &mut built)?;
        let mut fresh = dictionary! {
        "Type" => "Page", "Parent" => Object::Reference(pages_root_id), "MediaBox" => media,};
        if let Some(value) = crop {
            fresh.set("CropBox", value);
        }
        if let Some(value) = rotated_rotate(rotate.as_ref(), turn)? {
            fresh.set("Rotate", value);
        }
        if let Some(value) = user_unit {
            fresh.set("UserUnit", value);
        }
        if let Some(value) = group {
            fresh.set("Group", value);
        }
        if let Some(resources) = built.into_dictionary() {
            fresh.set("Resources", Object::Dictionary(resources));
        }
        if !parts.is_empty() {
            let mut ids = Vec::with_capacity(parts.len());
            for bytes in parts {
                let id = self.out_add(Stream::new(dictionary! {}, bytes))?;
                ids.push(Object::Reference(id));
            }
            fresh.set("Contents", Object::Array(ids));
        }
        if let Some(annots) = self.import_annots(&page_dict, res.as_ref())? {
            fresh.set("Annots", Object::Array(annots));
        }
        Ok(fresh)
    }

    fn import_annots(
        &mut self,
        page: &Dictionary,
        page_resources: Option<&Dictionary>,
    ) -> Res<Option<Vec<Object>>> {
        let Ok(annots) = page.get(b"Annots") else {
            return Ok(None);
        };
        let items = match self.deref_id(annots)?.1 {
            Object::Array(items) => items,
            Object::Null => return Ok(None),
            _ => return fail(C::UnsupportedStructure, "Annots is not an array"),
        };
        let mut kept = Vec::new();
        for item in &items {
            let annot = match self.deref_id(item)?.1 {
                Object::Dictionary(dict) => dict,
                _ => return fail(C::UnsupportedStructure, "annotation is not a dictionary"),
            };
            let Some(subtype) = nm(&annot, b"Subtype").map(|name| name.to_vec()) else {
                return fail(C::UnsupportedStructure, "annotation lacks Subtype");
            };
            if subtype == b"Popup" {
                continue;
            }
            if subtype == b"Link" {
                if let Some(uri) = self.web_link_uri(&annot)? {
                    if let Some(rect) = self.link_rect(&annot)? {
                        let fresh = dictionary! {
                            "Type" => "Annot",
                            "Subtype" => "Link",
                            "Rect" => rect,
                            "A" => Object::Dictionary(dictionary! {
                                "S" => Object::Name(b"URI".to_vec()),
                                "URI" => uri,
                            }),
                        };
                        kept.push(Object::Reference(self.out_add(Object::Dictionary(fresh))?));
                    }
                }
                continue;
            }
            let Ok(ap_obj) = annot.get(b"AP") else {
                continue;
            };
            let ap = match self.deref_id(ap_obj)?.1 {
                Object::Dictionary(dict) => dict,
                _ => return fail(C::UnsupportedStructure, "AP is not a dictionary"),
            };
            let Ok(n_obj) = ap.get(b"N") else { continue };
            let chosen = match self.deref_id(n_obj)?.1 {
                Object::Stream(_) => Some(n_obj.clone()),
                Object::Dictionary(states) => {
                    nm(&annot, b"AS").and_then(|name| states.get(name).ok().cloned())
                }
                _ => None,
            };
            let Some(chosen) = chosen else { continue };
            let form_id = self.import_form(&chosen, page_resources)?;
            let mut fresh = dictionary! {
            "Type" => "Annot", "Subtype" => Object::Name(subtype),};
            let rect = req(
                &annot,
                b"Rect",
                C::UnsupportedStructure,
                "annotation lacks Rect",
            )?;
            let (_, rect) = self.deref_id(rect)?;
            need!(
                UnsupportedStructure,
                valid_number_array(&rect, Some(4)),
                "annotation Rect is not four numbers"
            );
            fresh.set("Rect", rect);
            fresh.set(
                "AP",
                Object::Dictionary(dictionary! { "N" => Object::Reference(form_id) }),
            );
            for key in [b"AS".as_slice(), b"C", b"F"] {
                if let Ok(value) = annot.get(key) {
                    let resolved = self.deref_id(value)?.1;
                    if key == b"AS".as_slice() {
                        need!(
                            UnsupportedStructure,
                            matches!(resolved, Object::Name(_)),
                            "annotation AS is not a name"
                        );
                    } else if key == b"C".as_slice() {
                        need!(
                            UnsupportedStructure,
                            valid_number_array(&resolved, None),
                            "annotation C is not a number array"
                        );
                    } else {
                        need!(
                            UnsupportedStructure,
                            matches!(resolved, Object::Integer(_)),
                            "annotation F is not an integer"
                        );
                    }
                    fresh.set(key.to_vec(), resolved);
                }
            }
            kept.push(Object::Reference(self.out_add(Object::Dictionary(fresh))?));
        }
        Ok(if kept.is_empty() { None } else { Some(kept) })
    }

    fn web_link_uri(&self, annot: &Dictionary) -> Res<Option<Object>> {
        let Ok(action_obj) = annot.get(b"A") else {
            return Ok(None);
        };
        let (_, action) = self.deref_id(action_obj)?;
        let Object::Dictionary(action) = action else {
            return Ok(None);
        };
        if nm(&action, b"S") != Some(b"URI".as_slice()) {
            return Ok(None);
        }
        let Ok(uri_obj) = action.get(b"URI") else {
            return Ok(None);
        };
        let (_, uri) = self.deref_id(uri_obj)?;
        let Object::String(bytes, _) = &uri else {
            return Ok(None);
        };
        if !is_web_uri(bytes) {
            return Ok(None);
        }
        Ok(Some(uri))
    }

    fn link_rect(&self, annot: &Dictionary) -> Res<Option<Object>> {
        let Ok(rect_obj) = annot.get(b"Rect") else {
            return Ok(None);
        };
        let (_, rect) = self.deref_id(rect_obj)?;
        need!(
            UnsupportedStructure,
            valid_number_array(&rect, Some(4)),
            "link Rect is not four numbers"
        );
        Ok(Some(rect))
    }

    pub(super) fn import_xobject(
        &mut self,
        value: &Object,
        caller: Option<&Dictionary>,
    ) -> Res<Object> {
        let stream = match self.deref_id(value)?.1 {
            Object::Stream(stream) => stream,
            _ => return fail(C::UnsupportedStructure, "XObject is not a stream"),
        };
        let subtype = nm(&stream.dict, b"Subtype").map(|n| n.to_vec());
        match subtype.as_deref() {
            Some(b"Form") => Ok(Object::Reference(self.import_form(value, caller)?)),
            Some(b"Image") => self.import_image(value),
            _ => fail(C::UnsupportedStructure, "XObject is neither Form nor Image"),
        }
    }

    // A form without its own resources inherits the caller resources.
    pub(super) fn import_form(
        &mut self,
        value: &Object,
        caller: Option<&Dictionary>,
    ) -> Res<ObjectId> {
        let (id, resolved) = self.deref_id(value)?;
        let stream = match resolved {
            Object::Stream(stream) => stream,
            _ => return fail(C::UnsupportedStructure, "Form XObject is not a stream"),
        };
        need!(
            UnsupportedStructure,
            nm(&stream.dict, b"Subtype") == Some(b"Form".as_slice()),
            "XObject is not a Form"
        );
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
        let bbox = req(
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
        let group = match stream.dict.get(b"Group") {
            Ok(value) => match self.deref_id(value)?.1 {
                Object::Dictionary(dict) => Some(clean_group_dict(&dict)?),
                _ => return fail(C::UnsupportedStructure, "Form Group is not a dictionary"),
            },
            Err(_) => None,
        };
        self.enter_content(id)?;
        let result = (|| {
            let bytes = self.decode(&stream)?;
            let own = match stream.dict.get(b"Resources") {
                Ok(value) => Some(self.resolve_dict(value)?),
                Err(_) => None,
            };
            let resources = own.as_ref().or(caller);
            let operations = Self::parse_content(&bytes)?;
            let mut built = BuiltResources::default();
            self.scan_content(&operations, resources, &mut built)?;
            let mut fresh = Dictionary::new();
            fresh.set("Type", Object::Name(b"XObject".to_vec()));
            fresh.set("Subtype", Object::Name(b"Form".to_vec()));
            if let Ok(value) = stream.dict.get(b"FormType") {
                fresh.set("FormType", Object::Integer(plain_int(value).unwrap_or(1)));
            }
            fresh.set("BBox", bbox.clone());
            if let Ok(value) = stream.dict.get(b"Matrix") {
                fresh.set("Matrix", value.clone());
            }
            if let Some(group) = group {
                fresh.set("Group", Object::Dictionary(group));
            }
            if let Some(resources) = built.into_dictionary() {
                fresh.set("Resources", Object::Dictionary(resources));
            }
            self.out_add(Stream::new(fresh, bytes))
        })();
        self.leave_content(id);
        result
    }

    // Keep picture data and its original filter so pixels and embedded metadata stay unchanged.
    pub(super) fn import_image(&mut self, value: &Object) -> Res<Object> {
        let stream = match self.deref_id(value)?.1 {
            Object::Stream(stream) => stream,
            _ => return fail(C::UnsupportedStructure, "image XObject is not a stream"),
        };
        need!(
            UnsupportedStructure,
            nm(&stream.dict, b"Subtype") == Some(b"Image".as_slice()),
            "XObject is not an Image"
        );
        let mut fresh = Dictionary::new();
        self.copy_keys(
            &mut fresh,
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
            ],
        )?;
        let id = self.out_add(Stream::new(fresh, stream.content.clone()))?;
        Ok(Object::Reference(id))
    }

    pub(super) fn import_pattern(
        &mut self,
        value: &Object,
        caller: Option<&Dictionary>,
    ) -> Res<Object> {
        let (id, resolved) = self.deref_id(value)?;
        match resolved {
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
                            plain_int(value)
                                .is_some_and(|number| allowed.contains(&number)),
                            "pattern integer field is out of range"
                        );
                    }
                }
                let bbox = req(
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
                    let value = req(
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
                self.enter_content(id)?;
                let result = (|| {
                    let bytes = self.decode(&stream)?;
                    let own = match stream.dict.get(b"Resources") {
                        Ok(value) => Some(self.resolve_dict(value)?),
                        Err(_) => None,
                    };
                    let resources = own.as_ref().or(caller);
                    let operations = Self::parse_content(&bytes)?;
                    let mut built = BuiltResources::default();
                    self.scan_content(&operations, resources, &mut built)?;
                    let mut fresh = dictionary! { "Type" => "Pattern", "PatternType" => 1 };
                    for key in [
                        b"PaintType".as_slice(),
                        b"TilingType",
                        b"BBox",
                        b"XStep",
                        b"YStep",
                        b"Matrix",
                    ] {
                        if let Ok(value) = stream.dict.get(key) {
                            fresh.set(key.to_vec(), value.clone());
                        }
                    }
                    if let Some(resources) = built.into_dictionary() {
                        fresh.set("Resources", Object::Dictionary(resources));
                    }
                    self.out_add(Stream::new(fresh, bytes))
                })();
                self.leave_content(id);
                result.map(Object::Reference)
            }
            Object::Dictionary(pattern) => {
                if let Ok(value) = pattern.get(b"Type") {
                    need!(
                        UnsupportedStructure,
                        value.as_name().ok() == Some(b"Pattern".as_slice()),
                        "pattern Type is not Pattern"
                    );
                }
                if let Ok(value) = pattern.get(b"PatternType") {
                    need!(
                        UnsupportedStructure,
                        plain_int(value) == Some(2),
                        "pattern dictionary has an unsupported type"
                    );
                }
                if let Ok(value) = pattern.get(b"Matrix") {
                    need!(
                        UnsupportedStructure,
                        valid_number_array(value, Some(6)),
                        "pattern Matrix is not six numbers"
                    );
                }
                let mut fresh = dictionary! { "Type" => "Pattern", "PatternType" => 2 };
                let shading = req(
                    &pattern,
                    b"Shading",
                    C::UnsupportedStructure,
                    "shading pattern lacks Shading",
                )?;
                let shading = self.import_shading(shading)?;
                fresh.set("Shading", shading);
                if let Ok(value) = pattern.get(b"Matrix") {
                    fresh.set("Matrix", value.clone());
                }
                if let Ok(value) = pattern.get(b"ExtGState") {
                    fresh.set("ExtGState", self.import_extgstate(value, caller)?);
                }
                Ok(Object::Reference(self.out_add(Object::Dictionary(fresh))?))
            }
            _ => fail(
                C::UnsupportedStructure,
                "pattern is not a stream or dictionary",
            ),
        }
    }

    pub(super) fn import_shading(&mut self, value: &Object) -> Res<Object> {
        let (dict, raw) = match self.deref_id(value)?.1 {
            Object::Dictionary(dict) => (dict, None),
            Object::Stream(stream) => (stream.dict.clone(), Some(stream.content)),
            _ => {
                return fail(
                    C::UnsupportedStructure,
                    "shading is not a dictionary or stream",
                )
            }
        };
        let mut fresh = Dictionary::new();
        self.copy_keys(
            &mut fresh,
            &dict,
            &[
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
            ],
        )?;
        need!(
            UnsupportedStructure,
            fresh.get(b"ShadingType").is_ok(),
            "shading lacks ShadingType"
        );
        if let Some(content) = raw {
            self.copy_keys(&mut fresh, &dict, &["Filter", "DecodeParms"])?;
            Ok(Object::Reference(
                self.out_add(Stream::new(fresh, content))?,
            ))
        } else {
            Ok(Object::Reference(self.out_add(Object::Dictionary(fresh))?))
        }
    }

    pub(super) fn import_property(&mut self, value: &Object) -> Res<Object> {
        let dict = match self.deref_id(value)?.1 {
            Object::Dictionary(dict) => dict,
            _ => {
                return fail(
                    C::UnsupportedStructure,
                    "marked content property is not a dictionary",
                )
            }
        };
        let mut fresh = Dictionary::new();
        self.copy_keys(
            &mut fresh,
            &dict,
            &["MCID", "ActualText", "Alt", "E", "Lang"],
        )?;
        Ok(Object::Dictionary(fresh))
    }

    pub(super) fn import_extgstate(
        &mut self,
        value: &Object,
        caller: Option<&Dictionary>,
    ) -> Res<Object> {
        let dict = match self.deref_id(value)?.1 {
            Object::Dictionary(dict) => dict,
            _ => return fail(C::UnsupportedStructure, "ExtGState is not a dictionary"),
        };
        let mut fresh = Dictionary::new();
        for (key, value) in dict.iter() {
            match key.as_slice() {
                b"SMask" => match self.deref_id(value)?.1 {
                    Object::Name(_) => fresh.set(key.clone(), self.plain(value)?),
                    Object::Dictionary(mask) => {
                        let mut out = Dictionary::new();
                        for (mask_key, mask_value) in mask.iter() {
                            match mask_key.as_slice() {
                                b"G" => {
                                    let form = self.import_form(mask_value, caller)?;
                                    out.set("G", Object::Reference(form));
                                }
                                b"S" | b"BC" | b"TR" => {
                                    out.set(mask_key.clone(), self.plain(mask_value)?);
                                }
                                _ => {}
                            }
                        }
                        need!(
                            UnsupportedStructure,
                            out.get(b"G").is_ok(),
                            "soft mask lacks G"
                        );
                        fresh.set("SMask", Object::Dictionary(out));
                    }
                    _ => return fail(C::UnsupportedStructure, "soft mask has an unknown form"),
                },
                b"Font" => {
                    let fonts = match self.deref_id(value)?.1 {
                        Object::Array(items) => items,
                        _ => {
                            return fail(C::UnsupportedStructure, "ExtGState Font is not an array")
                        }
                    };
                    need!(
                        UnsupportedStructure,
                        fonts.len() == 2,
                        "ExtGState Font array has the wrong size"
                    );
                    let font = self.import_font(&fonts[0])?;
                    let size = self.plain(&fonts[1])?;
                    fresh.set("Font", Object::Array(vec![font, size]));
                }
                _ => fresh.set(key.clone(), self.plain(value)?),
            }
        }
        Ok(Object::Reference(self.out_add(Object::Dictionary(fresh))?))
    }
}
