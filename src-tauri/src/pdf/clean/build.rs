//! Building fresh page, annotation and resource dictionaries from the source.

use super::*;
use lopdf::{dictionary, Dictionary, Object};

fn function_type(dict: &Dictionary) -> Res<i64> {
    match dict.get(b"FunctionType") {
        Ok(value) => plain_int(value)
            .filter(|kind| (0..=4).contains(kind))
            .ok_or_else(|| refusal(C::UnsupportedStructure, "function type is invalid")),
        Err(_) => fail(C::UnsupportedStructure, "function lacks FunctionType"),
    }
}

impl Cleaner<'_, '_, '_> {
    pub(super) fn import_page(
        &mut self,
        page_id: ObjectId,
        pages_root_id: ObjectId,
        turn: PageTurn,
    ) -> Res<Dictionary> {
        self.check_cancel()?;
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
        let joined = self.join_content(&parts)?;
        let operations = self.parse_content(&joined)?;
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
        self.check_cancel()?;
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
        self.check_cancel()?;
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
        self.check_cancel()?;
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
        self.check_cancel()?;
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
        self.check_cancel()?;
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
            let operations = self.parse_content(&bytes)?;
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

    pub(super) fn import_filter(&mut self, value: &Object) -> Res<Object> {
        self.check_cancel()?;
        let (_, resolved) = self.deref_id(value)?;
        match resolved {
            Object::Name(name) => Ok(Object::Name(name)),
            Object::Array(items) => {
                need!(
                    UnsupportedStructure,
                    !items.is_empty(),
                    "image Filter array is empty"
                );
                let mut clean = Vec::with_capacity(items.len());
                for item in &items {
                    let (_, resolved) = self.deref_id(item)?;
                    let name = resolved.as_name().map_err(|_| {
                        refusal(C::UnsupportedStructure, "image Filter entry is not a name")
                    })?;
                    clean.push(Object::Name(name.to_vec()));
                }
                Ok(Object::Array(clean))
            }
            _ => fail(
                C::UnsupportedStructure,
                "image Filter is not a name or array",
            ),
        }
    }

    fn clean_decode_parms_dict(&self, dict: &Dictionary) -> Res<Object> {
        self.check_cancel()?;
        let mut fresh = Dictionary::new();
        for (key, value) in dict.iter() {
            if !decode_parm_key_allowed(key) {
                continue;
            }
            let (_, resolved) = self.deref_id(value)?;
            need!(
                UnsupportedStructure,
                valid_decode_parm(key, &resolved),
                "DecodeParms field has the wrong type"
            );
            fresh.set(key.clone(), resolved);
        }
        Ok(Object::Dictionary(fresh))
    }

    pub(super) fn import_decode_parms(&mut self, value: &Object, depth: usize) -> Res<Object> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "DecodeParms graph is too deep"
        );
        let (_, resolved) = self.deref_id(value)?;
        match resolved {
            Object::Null => Ok(Object::Null),
            Object::Dictionary(dict) => self.clean_decode_parms_dict(&dict),
            Object::Array(items) => {
                let mut clean = Vec::with_capacity(items.len());
                for item in &items {
                    let (_, entry) = self.deref_id(item)?;
                    match entry {
                        Object::Null => clean.push(Object::Null),
                        Object::Dictionary(dict) => {
                            clean.push(self.clean_decode_parms_dict(&dict)?);
                        }
                        _ => {
                            return fail(
                                C::UnsupportedStructure,
                                "DecodeParms array entry is not a dictionary or null",
                            )
                        }
                    }
                }
                Ok(Object::Array(clean))
            }
            _ => fail(
                C::UnsupportedStructure,
                "DecodeParms is not a dictionary or array",
            ),
        }
    }

    // Keep picture data and its original filter so pixels and embedded metadata stay unchanged.
    pub(super) fn import_image(&mut self, value: &Object) -> Res<Object> {
        self.check_cancel()?;
        self.import_image_at(value, 0)
    }

    fn import_image_at(&mut self, value: &Object, depth: usize) -> Res<Object> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "image graph is too deep"
        );
        let (id, resolved) = self.deref_id(value)?;
        let Object::Stream(stream) = resolved else {
            return fail(C::UnsupportedStructure, "image XObject is not a stream");
        };
        need!(
            UnsupportedStructure,
            nm(&stream.dict, b"Subtype") == Some(b"Image".as_slice()),
            "XObject is not an Image"
        );
        if let Ok(kind) = stream.dict.get(b"Type") {
            let (_, kind) = self.deref_id(kind)?;
            need!(
                UnsupportedStructure,
                kind.as_name().ok() == Some(b"XObject".as_slice()),
                "image Type is not XObject"
            );
        }
        self.enter_content(id)?;
        let result = (|| {
            let mut fresh = Dictionary::new();
            if stream.dict.get(b"Type").is_ok() {
                fresh.set("Type", Object::Name(b"XObject".to_vec()));
            }
            fresh.set("Subtype", Object::Name(b"Image".to_vec()));
            let mut has_width = false;
            let mut has_height = false;
            let mut has_bpc = false;
            let mut image_mask = false;
            for (key, value) in stream.dict.iter() {
                match key.as_slice() {
                    b"Type" | b"Subtype" => {}
                    b"Width" | b"Height" => {
                        let (_, resolved) = self.deref_id(value)?;
                        need!(
                            UnsupportedStructure,
                            plain_int(&resolved).is_some_and(|number| number > 0),
                            "image Width or Height is not a positive integer"
                        );
                        if key.as_slice() == b"Width" {
                            has_width = true;
                        } else {
                            has_height = true;
                        }
                        fresh.set(key.clone(), resolved);
                    }
                    b"BitsPerComponent" => {
                        let (_, resolved) = self.deref_id(value)?;
                        need!(
                            UnsupportedStructure,
                            plain_int(&resolved)
                                .is_some_and(|number| matches!(number, 1 | 2 | 4 | 8 | 16)),
                            "image BitsPerComponent is invalid"
                        );
                        has_bpc = true;
                        fresh.set("BitsPerComponent", resolved);
                    }
                    b"ImageMask" => {
                        let (_, resolved) = self.deref_id(value)?;
                        let Object::Boolean(flag) = resolved else {
                            return fail(C::UnsupportedStructure, "image ImageMask is not boolean");
                        };
                        image_mask = flag;
                        fresh.set("ImageMask", Object::Boolean(flag));
                    }
                    b"ColorSpace" => {
                        let colorspace = self.import_colorspace_at(value, depth + 1)?;
                        fresh.set("ColorSpace", colorspace);
                    }
                    b"Decode" => {
                        let (_, resolved) = self.deref_id(value)?;
                        need!(
                            UnsupportedStructure,
                            valid_even_number_array(&resolved),
                            "image Decode is not a paired number array"
                        );
                        fresh.set("Decode", resolved);
                    }
                    b"DecodeParms" => {
                        let decoded = self.import_decode_parms(value, depth + 1)?;
                        fresh.set("DecodeParms", decoded);
                    }
                    b"Filter" => {
                        let filter = self.import_filter(value)?;
                        fresh.set("Filter", filter);
                    }
                    b"Intent" => {
                        let (_, resolved) = self.deref_id(value)?;
                        let name = resolved.as_name().map_err(|_| {
                            refusal(C::UnsupportedStructure, "image Intent is not a name")
                        })?;
                        fresh.set("Intent", Object::Name(name.to_vec()));
                    }
                    b"Interpolate" => {
                        let (_, resolved) = self.deref_id(value)?;
                        need!(
                            UnsupportedStructure,
                            matches!(resolved, Object::Boolean(_)),
                            "image Interpolate is not boolean"
                        );
                        fresh.set("Interpolate", resolved);
                    }
                    b"Mask" => {
                        let (_, resolved) = self.deref_id(value)?;
                        match resolved {
                            Object::Array(items) => {
                                need!(
                                    UnsupportedStructure,
                                    !items.is_empty() && items.iter().all(plain_number),
                                    "image Mask is not a number array"
                                );
                                fresh.set("Mask", Object::Array(items));
                            }
                            Object::Stream(_) => {
                                let mask = self.import_image_at(value, depth + 1)?;
                                fresh.set("Mask", mask);
                            }
                            _ => {
                                return fail(
                                    C::UnsupportedStructure,
                                    "image Mask is not a number array or image",
                                )
                            }
                        }
                    }
                    b"SMask" => {
                        let (_, resolved) = self.deref_id(value)?;
                        need!(
                            UnsupportedStructure,
                            matches!(resolved, Object::Stream(_)),
                            "image SMask is not an image"
                        );
                        let mask = self.import_image_at(value, depth + 1)?;
                        fresh.set("SMask", mask);
                    }
                    b"Alternates" => {
                        let (_, resolved) = self.deref_id(value)?;
                        let Object::Array(entries) = resolved else {
                            return fail(
                                C::UnsupportedStructure,
                                "image Alternates is not an array",
                            );
                        };
                        let mut clean = Vec::with_capacity(entries.len());
                        for entry in entries {
                            let (_, entry) = self.deref_id(&entry)?;
                            let Object::Dictionary(entry) = entry else {
                                return fail(
                                    C::UnsupportedStructure,
                                    "image alternate is not a dictionary",
                                );
                            };
                            let mut out = Dictionary::new();
                            let image = req(
                                &entry,
                                b"Image",
                                C::UnsupportedStructure,
                                "image alternate lacks Image",
                            )?;
                            out.set("Image", self.import_image_at(image, depth + 1)?);
                            if let Ok(flag) = entry.get(b"DefaultForPrinting") {
                                let (_, flag) = self.deref_id(flag)?;
                                need!(
                                    UnsupportedStructure,
                                    matches!(flag, Object::Boolean(_)),
                                    "image alternate DefaultForPrinting is not boolean"
                                );
                                out.set("DefaultForPrinting", flag);
                            }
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
                            clean.push(Object::Dictionary(out));
                        }
                        fresh.set("Alternates", Object::Array(clean));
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
            let id = self.out_add(Stream::new(fresh, stream.content.clone()))?;
            Ok(Object::Reference(id))
        })();
        self.leave_content(id);
        result
    }

    pub(super) fn import_pattern(
        &mut self,
        value: &Object,
        caller: Option<&Dictionary>,
    ) -> Res<Object> {
        self.check_cancel()?;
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
                            plain_int(value).is_some_and(|number| allowed.contains(&number)),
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
                    let operations = self.parse_content(&bytes)?;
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
        self.check_cancel()?;
        self.import_shading_at(value, 0)
    }

    fn import_shading_at(&mut self, value: &Object, depth: usize) -> Res<Object> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "shading graph is too deep"
        );
        let (dict, raw) = match self.deref_id(value)?.1 {
            Object::Dictionary(dict) => (dict, None),
            Object::Stream(stream) => {
                let content = self.decode(&stream)?;
                (stream.dict.clone(), Some(content))
            }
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
        let mut fresh = Dictionary::new();
        if let Ok(value) = dict.get(b"Type") {
            if value.as_name().ok() == Some(b"Shading".as_slice()) {
                fresh.set("Type", Object::Name(b"Shading".to_vec()));
            }
        }
        fresh.set("ShadingType", Object::Integer(shading_type));
        let colorspace = req(
            &dict,
            b"ColorSpace",
            C::UnsupportedStructure,
            "shading lacks ColorSpace",
        )?;
        fresh.set(
            "ColorSpace",
            self.import_colorspace_at(colorspace, depth + 1)?,
        );
        if let Ok(value) = dict.get(b"Background") {
            need!(
                UnsupportedStructure,
                valid_number_array(value, None),
                "shading Background is not a number array"
            );
            fresh.set("Background", value.clone());
        }
        if let Ok(value) = dict.get(b"BBox") {
            need!(
                UnsupportedStructure,
                valid_number_array(value, Some(4)),
                "shading BBox is not four numbers"
            );
            fresh.set("BBox", value.clone());
        }
        if let Ok(value) = dict.get(b"AntiAlias") {
            need!(
                UnsupportedStructure,
                matches!(value, Object::Boolean(_)),
                "shading AntiAlias is not boolean"
            );
            fresh.set("AntiAlias", value.clone());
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
            fresh.set("Coords", value.clone());
        }
        if let Ok(value) = dict.get(b"Domain") {
            need!(
                UnsupportedStructure,
                valid_even_number_array(value),
                "shading Domain is not a paired number array"
            );
            fresh.set("Domain", value.clone());
        }
        match dict.get(b"Function") {
            Ok(value) => {
                fresh.set("Function", self.import_function_at(value, depth + 1)?);
            }
            Err(_) if (1..=3).contains(&shading_type) => {
                return fail(C::UnsupportedStructure, "shading lacks Function");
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
            fresh.set("Extend", value.clone());
        }
        if let Some(content) = raw {
            need!(
                UnsupportedStructure,
                (4..=7).contains(&shading_type),
                "shading stream has a dictionary-only type"
            );
            Ok(Object::Reference(
                self.out_add(Stream::new(fresh, content))?,
            ))
        } else {
            need!(
                UnsupportedStructure,
                !(4..=7).contains(&shading_type),
                "shading stream type is not a stream"
            );
            Ok(Object::Reference(self.out_add(Object::Dictionary(fresh))?))
        }
    }

    pub(super) fn import_colorspace(&mut self, value: &Object) -> Res<Object> {
        self.check_cancel()?;
        self.import_colorspace_at(value, 0)
    }

    fn import_colorspace_at(&mut self, value: &Object, depth: usize) -> Res<Object> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "colour space graph is too deep"
        );
        let (_, resolved) = self.deref_id(value)?;
        match resolved {
            Object::Name(name) => Ok(Object::Name(name)),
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
                        let stream = self.import_icc_stream(&items[1], depth + 1)?;
                        Ok(Object::Array(vec![
                            Object::Name(b"ICCBased".to_vec()),
                            stream,
                        ]))
                    }
                    b"Separation" => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 4,
                            "Separation colour space has the wrong size"
                        );
                        let colorant = items[1]
                            .as_name()
                            .map_err(|_| {
                                refusal(
                                    C::UnsupportedStructure,
                                    "Separation colorant is not a name",
                                )
                            })?
                            .to_vec();
                        let base = self.import_colorspace_at(&items[2], depth + 1)?;
                        let tint = self.import_function_at(&items[3], depth + 1)?;
                        Ok(Object::Array(vec![
                            Object::Name(b"Separation".to_vec()),
                            Object::Name(colorant),
                            base,
                            tint,
                        ]))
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
                        let mut clean_names = Vec::with_capacity(names.len());
                        for name in names {
                            clean_names
                                .push(Object::Name(name.as_name().expect("checked").to_vec()));
                        }
                        let base = self.import_colorspace_at(&items[2], depth + 1)?;
                        let tint = self.import_function_at(&items[3], depth + 1)?;
                        let mut out = vec![
                            Object::Name(b"DeviceN".to_vec()),
                            Object::Array(clean_names),
                            base,
                            tint,
                        ];
                        if let Some(attrs) = items.get(4) {
                            out.push(self.import_device_n_attrs(attrs, depth + 1)?);
                        }
                        Ok(Object::Array(out))
                    }
                    b"Indexed" => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 4,
                            "Indexed colour space has the wrong size"
                        );
                        let base = self.import_colorspace_at(&items[1], depth + 1)?;
                        let hival = plain_int(&items[2])
                            .filter(|value| (0..=255).contains(value))
                            .ok_or_else(|| {
                                refusal(C::UnsupportedStructure, "Indexed hival is invalid")
                            })?;
                        let lookup = match &items[3] {
                            Object::String(bytes, format) => Object::String(bytes.clone(), *format),
                            Object::Stream(stream) => {
                                let bytes = self.decode(stream)?;
                                let id = self.out_add(Stream::new(Dictionary::new(), bytes))?;
                                Object::Reference(id)
                            }
                            _ => {
                                return fail(
                                    C::UnsupportedStructure,
                                    "Indexed lookup is not a string or stream",
                                )
                            }
                        };
                        Ok(Object::Array(vec![
                            Object::Name(b"Indexed".to_vec()),
                            base,
                            Object::Integer(hival),
                            lookup,
                        ]))
                    }
                    b"Pattern" => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 1 || items.len() == 2,
                            "Pattern colour space has the wrong size"
                        );
                        let mut out = vec![Object::Name(b"Pattern".to_vec())];
                        if let Some(base) = items.get(1) {
                            out.push(self.import_colorspace_at(base, depth + 1)?);
                        }
                        Ok(Object::Array(out))
                    }
                    b"CalGray" | b"CalRGB" | b"Lab" => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 2,
                            "calibrated colour space has the wrong size"
                        );
                        let (_, params) = self.deref_id(&items[1])?;
                        let Object::Dictionary(params) = params else {
                            return fail(
                                C::UnsupportedStructure,
                                "calibrated colour space parameters are not a dictionary",
                            );
                        };
                        let clean = self.clean_calibrated(&family, &params)?;
                        Ok(Object::Array(vec![
                            Object::Name(family),
                            Object::Dictionary(clean),
                        ]))
                    }
                    b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" => {
                        need!(
                            UnsupportedStructure,
                            items.len() == 1,
                            "device colour space array has extra entries"
                        );
                        Ok(Object::Array(vec![Object::Name(family)]))
                    }
                    _ => fail(C::UnsupportedStructure, "unknown colour space family"),
                }
            }
            _ => fail(
                C::UnsupportedStructure,
                "colour space is not a name or array",
            ),
        }
    }

    fn clean_calibrated(&self, family: &[u8], params: &Dictionary) -> Res<Dictionary> {
        self.check_cancel()?;
        let mut fresh = Dictionary::new();
        let white = req(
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
        fresh.set("WhitePoint", white.clone());
        if let Ok(value) = params.get(b"BlackPoint") {
            need!(
                UnsupportedStructure,
                valid_number_array(value, Some(3)),
                "BlackPoint is not three numbers"
            );
            fresh.set("BlackPoint", value.clone());
        }
        if family == b"CalGray" {
            if let Ok(value) = params.get(b"Gamma") {
                need!(
                    UnsupportedStructure,
                    positive_number(value),
                    "CalGray Gamma is not a positive number"
                );
                fresh.set("Gamma", value.clone());
            }
        } else if family == b"CalRGB" {
            if let Ok(value) = params.get(b"Gamma") {
                need!(
                    UnsupportedStructure,
                    valid_number_array(value, Some(3)),
                    "CalRGB Gamma is not three numbers"
                );
                fresh.set("Gamma", value.clone());
            }
            if let Ok(value) = params.get(b"Matrix") {
                need!(
                    UnsupportedStructure,
                    valid_number_array(value, Some(9)),
                    "CalRGB Matrix is not nine numbers"
                );
                fresh.set("Matrix", value.clone());
            }
        } else if let Ok(value) = params.get(b"Range") {
            need!(
                UnsupportedStructure,
                valid_number_array(value, Some(4)),
                "Lab Range is not four numbers"
            );
            fresh.set("Range", value.clone());
        }
        Ok(fresh)
    }

    fn import_device_n_attrs(&mut self, value: &Object, depth: usize) -> Res<Object> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "DeviceN attributes are too deep"
        );
        let (_, resolved) = self.deref_id(value)?;
        let Object::Dictionary(attrs) = resolved else {
            return fail(
                C::UnsupportedStructure,
                "DeviceN attributes are not a dictionary",
            );
        };
        let mut fresh = Dictionary::new();
        if let Ok(value) = attrs.get(b"Subtype") {
            let name = value
                .as_name()
                .map_err(|_| refusal(C::UnsupportedStructure, "DeviceN Subtype is not a name"))?;
            fresh.set("Subtype", Object::Name(name.to_vec()));
        }
        if let Ok(value) = attrs.get(b"Colorants") {
            let (_, resolved) = self.deref_id(value)?;
            let Object::Dictionary(colorants) = resolved else {
                return fail(
                    C::UnsupportedStructure,
                    "DeviceN Colorants is not a dictionary",
                );
            };
            let mut clean = Dictionary::new();
            for (name, space) in colorants.iter() {
                clean.set(name.clone(), self.import_colorspace_at(space, depth + 1)?);
            }
            fresh.set("Colorants", Object::Dictionary(clean));
        }
        if let Ok(value) = attrs.get(b"Process") {
            let (_, resolved) = self.deref_id(value)?;
            let Object::Dictionary(process) = resolved else {
                return fail(
                    C::UnsupportedStructure,
                    "DeviceN Process is not a dictionary",
                );
            };
            let mut clean = Dictionary::new();
            if let Ok(space) = process.get(b"ColorSpace") {
                clean.set("ColorSpace", self.import_colorspace_at(space, depth + 1)?);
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
                clean.set(
                    "Components",
                    Object::Array(
                        items
                            .iter()
                            .map(|item| Object::Name(item.as_name().expect("checked").to_vec()))
                            .collect(),
                    ),
                );
            }
            fresh.set("Process", Object::Dictionary(clean));
        }
        if let Ok(value) = attrs.get(b"MixingHints") {
            let (_, resolved) = self.deref_id(value)?;
            let Object::Dictionary(hints) = resolved else {
                return fail(
                    C::UnsupportedStructure,
                    "DeviceN MixingHints is not a dictionary",
                );
            };
            let mut clean = Dictionary::new();
            for key in [b"Background".as_slice(), b"Opacity", b"Knockout"] {
                if let Ok(flag) = hints.get(key) {
                    need!(
                        UnsupportedStructure,
                        matches!(flag, Object::Boolean(_)),
                        "DeviceN mixing hint is not boolean"
                    );
                    clean.set(key.to_vec(), flag.clone());
                }
            }
            fresh.set("MixingHints", Object::Dictionary(clean));
        }
        Ok(Object::Dictionary(fresh))
    }

    fn import_icc_stream(&mut self, value: &Object, depth: usize) -> Res<Object> {
        self.check_cancel()?;
        let (_, resolved) = self.deref_id(value)?;
        let Object::Stream(stream) = resolved else {
            return fail(
                C::UnsupportedStructure,
                "ICCBased colour space is not a stream",
            );
        };
        let n = match stream.dict.get(b"N") {
            Ok(value) => plain_int(value)
                .filter(|count| (1..=4).contains(count))
                .ok_or_else(|| refusal(C::UnsupportedStructure, "ICCBased N is invalid"))?,
            Err(_) => return fail(C::UnsupportedStructure, "ICCBased stream lacks N"),
        };
        let bytes = self.decode(&stream)?;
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
        let declared = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        need!(
            UnsupportedStructure,
            declared >= 128 && declared <= bytes.len(),
            "ICC profile size does not fit its stream"
        );
        let content = bytes[..declared].to_vec();
        let mut fresh = Dictionary::new();
        fresh.set("N", Object::Integer(n));
        if let Ok(value) = stream.dict.get(b"Alternate") {
            fresh.set("Alternate", self.import_colorspace_at(value, depth + 1)?);
        }
        if let Ok(value) = stream.dict.get(b"Range") {
            need!(
                UnsupportedStructure,
                valid_number_array(value, Some((2 * n) as usize)),
                "ICCBased Range does not match N"
            );
            fresh.set("Range", value.clone());
        }
        let id = self.out_add(Stream::new(fresh, content))?;
        Ok(Object::Reference(id))
    }

    pub(super) fn import_function_at(&mut self, value: &Object, depth: usize) -> Res<Object> {
        self.check_cancel()?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "function graph is too deep or cyclic"
        );
        let (_, resolved) = self.deref_id(value)?;
        match resolved {
            Object::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in &items {
                    out.push(self.import_function_at(item, depth + 1)?);
                }
                Ok(Object::Array(out))
            }
            Object::Dictionary(dict) => {
                let function_type = function_type(&dict)?;
                need!(
                    UnsupportedStructure,
                    matches!(function_type, 1..=3),
                    "function dictionary has a stream-only type"
                );
                let fresh = self.clean_function_dict(&dict, function_type, None, depth)?;
                let id = self.out_add(Object::Dictionary(fresh))?;
                Ok(Object::Reference(id))
            }
            Object::Stream(stream) => {
                let function_type = function_type(&stream.dict)?;
                need!(
                    UnsupportedStructure,
                    matches!(function_type, 0 | 4),
                    "function stream has a dictionary-only type"
                );
                let content = self.decode(&stream)?;
                let fresh =
                    self.clean_function_dict(&stream.dict, function_type, Some(&content), depth)?;
                let id = self.out_add(Stream::new(fresh, content))?;
                Ok(Object::Reference(id))
            }
            _ => fail(
                C::UnsupportedStructure,
                "function is not a dictionary or stream",
            ),
        }
    }

    fn clean_function_dict(
        &mut self,
        dict: &Dictionary,
        function_type: i64,
        _stream: Option<&[u8]>,
        depth: usize,
    ) -> Res<Dictionary> {
        self.check_cancel()?;
        let mut fresh = Dictionary::new();
        fresh.set("FunctionType", Object::Integer(function_type));
        let domain = req(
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
        fresh.set("Domain", domain.clone());
        if let Ok(value) = dict.get(b"Range") {
            need!(
                UnsupportedStructure,
                valid_even_number_array(value),
                "function Range is not a paired number array"
            );
            fresh.set("Range", value.clone());
        }
        match function_type {
            0 => {
                let size = req(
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
                fresh.set("Size", size.clone());
                let bits = req(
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
                fresh.set("BitsPerSample", bits.clone());
                if let Ok(value) = dict.get(b"Encode") {
                    need!(
                        UnsupportedStructure,
                        valid_number_array(value, Some(2 * size_items.len())),
                        "sampled function Encode has the wrong size"
                    );
                    fresh.set("Encode", value.clone());
                }
                if let Ok(value) = dict.get(b"Decode") {
                    need!(
                        UnsupportedStructure,
                        valid_even_number_array(value),
                        "sampled function Decode is invalid"
                    );
                    fresh.set("Decode", value.clone());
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
                        fresh.set(key.to_vec(), value.clone());
                    }
                }
                let exponent = req(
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
                fresh.set("N", exponent.clone());
            }
            3 => {
                let functions = req(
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
                let mut clean = Vec::with_capacity(items.len());
                for item in items {
                    clean.push(self.import_function_at(item, depth + 1)?);
                }
                fresh.set("Functions", Object::Array(clean));
                let bounds = req(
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
                fresh.set("Bounds", bounds.clone());
                let encode = req(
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
                fresh.set("Encode", encode.clone());
            }
            4 => {}
            _ => return fail(C::UnsupportedStructure, "function type is invalid"),
        }
        Ok(fresh)
    }

    pub(super) fn import_property(&mut self, value: &Object) -> Res<Object> {
        self.check_cancel()?;
        let (_, resolved) = self.deref_id(value)?;
        let Object::Dictionary(dict) = resolved else {
            return fail(
                C::UnsupportedStructure,
                "marked content property is not a dictionary",
            );
        };
        let mut fresh = Dictionary::new();
        if let Ok(value) = dict.get(b"MCID") {
            let (_, resolved) = self.deref_id(value)?;
            need!(
                UnsupportedStructure,
                plain_int(&resolved).is_some(),
                "marked content property MCID is not an integer"
            );
            fresh.set("MCID", resolved);
        }
        for key in ["ActualText", "Alt", "E", "Lang"] {
            if let Ok(value) = dict.get(key.as_bytes()) {
                let (_, resolved) = self.deref_id(value)?;
                let Object::String(bytes, format) = resolved else {
                    return fail(
                        C::UnsupportedStructure,
                        "marked content property text is not a string",
                    );
                };
                fresh.set(key, Object::String(bytes, format));
            }
        }
        Ok(Object::Dictionary(fresh))
    }

    pub(super) fn import_extgstate(
        &mut self,
        value: &Object,
        caller: Option<&Dictionary>,
    ) -> Res<Object> {
        self.check_cancel()?;
        let dict = match self.deref_id(value)?.1 {
            Object::Dictionary(dict) => dict,
            _ => return fail(C::UnsupportedStructure, "ExtGState is not a dictionary"),
        };
        let mut fresh = Dictionary::new();
        for (key, value) in dict.iter() {
            match key.as_slice() {
                b"Type" => {
                    let (_, resolved) = self.deref_id(value)?;
                    need!(
                        UnsupportedStructure,
                        resolved.as_name().ok() == Some(b"ExtGState".as_slice()),
                        "ExtGState Type is not ExtGState"
                    );
                    fresh.set("Type", Object::Name(b"ExtGState".to_vec()));
                }
                b"LW" | b"ML" | b"FL" | b"SM" | b"CA" | b"ca" => {
                    let resolved = self.deref_id(value)?.1;
                    need!(
                        UnsupportedStructure,
                        plain_number(&resolved),
                        "ExtGState numeric field is not a number"
                    );
                    fresh.set(key.clone(), resolved);
                }
                b"LC" | b"LJ" | b"OPM" => {
                    let resolved = self.deref_id(value)?.1;
                    need!(
                        UnsupportedStructure,
                        plain_int(&resolved).is_some(),
                        "ExtGState integer field is not an integer"
                    );
                    fresh.set(key.clone(), resolved);
                }
                b"OP" | b"op" | b"SA" | b"AIS" | b"TK" => {
                    let resolved = self.deref_id(value)?.1;
                    need!(
                        UnsupportedStructure,
                        matches!(resolved, Object::Boolean(_)),
                        "ExtGState boolean field is not a boolean"
                    );
                    fresh.set(key.clone(), resolved);
                }
                b"RI" => {
                    let resolved = self.deref_id(value)?.1;
                    need!(
                        UnsupportedStructure,
                        resolved.as_name().is_ok(),
                        "ExtGState RI is not a name"
                    );
                    fresh.set("RI", resolved);
                }
                b"D" => {
                    let (_, resolved) = self.deref_id(value)?;
                    let Object::Array(items) = &resolved else {
                        return fail(C::UnsupportedStructure, "ExtGState D is not an array");
                    };
                    need!(
                        UnsupportedStructure,
                        items.len() == 2,
                        "ExtGState D has the wrong size"
                    );
                    let Object::Array(dashes) = &items[0] else {
                        return fail(
                            C::UnsupportedStructure,
                            "ExtGState dash array is not an array",
                        );
                    };
                    need!(
                        UnsupportedStructure,
                        dashes.iter().all(plain_number) && plain_number(&items[1]),
                        "ExtGState dash entries are not numbers"
                    );
                    fresh.set("D", resolved);
                }
                b"BM" => {
                    let (_, resolved) = self.deref_id(value)?;
                    match &resolved {
                        Object::Name(_) => {}
                        Object::Array(items) => {
                            need!(
                                UnsupportedStructure,
                                !items.is_empty()
                                    && items.iter().all(|item| item.as_name().is_ok()),
                                "ExtGState BM array is invalid"
                            );
                        }
                        _ => {
                            return fail(
                                C::UnsupportedStructure,
                                "ExtGState BM is not a name or array",
                            )
                        }
                    }
                    fresh.set("BM", resolved);
                }
                b"Font" => {
                    let (_, resolved) = self.deref_id(value)?;
                    let Object::Array(items) = resolved else {
                        return fail(C::UnsupportedStructure, "ExtGState Font is not an array");
                    };
                    need!(
                        UnsupportedStructure,
                        items.len() == 2,
                        "ExtGState Font array has the wrong size"
                    );
                    let font = self.import_font(&items[0])?;
                    let size = self.deref_id(&items[1])?.1;
                    need!(
                        UnsupportedStructure,
                        plain_number(&size),
                        "ExtGState Font size is not a number"
                    );
                    fresh.set("Font", Object::Array(vec![font, size]));
                }
                b"SMask" => {
                    let (_, resolved) = self.deref_id(value)?;
                    match resolved {
                        Object::Name(name) => {
                            fresh.set("SMask", Object::Name(name));
                        }
                        Object::Dictionary(mask) => {
                            let mut out = Dictionary::new();
                            for (mask_key, mask_value) in mask.iter() {
                                match mask_key.as_slice() {
                                    b"S" => {
                                        let (_, resolved) = self.deref_id(mask_value)?;
                                        let name = resolved.as_name().map_err(|_| {
                                            refusal(
                                                C::UnsupportedStructure,
                                                "soft mask S is not a name",
                                            )
                                        })?;
                                        out.set("S", Object::Name(name.to_vec()));
                                    }
                                    b"G" => {
                                        let form = self.import_form(mask_value, caller)?;
                                        out.set("G", Object::Reference(form));
                                    }
                                    b"BC" => {
                                        let (_, resolved) = self.deref_id(mask_value)?;
                                        need!(
                                            UnsupportedStructure,
                                            valid_number_array(&resolved, None),
                                            "soft mask BC is not a number array"
                                        );
                                        out.set("BC", resolved);
                                    }
                                    b"TR" => {
                                        out.set("TR", self.import_function_at(mask_value, 0)?);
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
                    }
                }
                b"BG" | b"BG2" | b"UCR" | b"UCR2" | b"TR2" => {
                    fresh.set(key.clone(), self.import_function_at(value, 0)?);
                }
                b"TR" => {
                    let (_, resolved) = self.deref_id(value)?;
                    if let Object::Name(name) = resolved {
                        fresh.set("TR", Object::Name(name));
                    } else {
                        fresh.set("TR", self.import_function_at(value, 0)?);
                    }
                }
                b"HT" => {
                    return fail(
                        C::UnsupportedStructure,
                        "halftone dictionaries are not supported",
                    )
                }
                _ => {}
            }
        }
        Ok(Object::Reference(self.out_add(Object::Dictionary(fresh))?))
    }
}
