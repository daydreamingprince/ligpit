//! Importing fonts used by kept pages.

use super::*;
use lopdf::{dictionary, Dictionary, Object};

impl Cleaner<'_, '_> {
    // Type 3 fonts carry glyph procedures; other fonts are copied until shared font handling runs.
    pub(super) fn import_font(&mut self, value: &Object) -> Res<Object> {
        let (id, resolved) = self.deref_id(value)?;
        let dict = match resolved {
            Object::Dictionary(dict) => dict,
            _ => return fail(C::UnsupportedStructure, "font is not a dictionary"),
        };
        let type3 = nm(&dict, b"Subtype") == Some(b"Type3".as_slice());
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
        let result = (|| {
            if !type3 {
                let new_id = self.plain_to_id(value)?;
                if let Some(id) = id {
                    self.font_cache.insert(id, new_id);
                }
                return Ok(Object::Reference(new_id));
            }
            let mut fresh = Dictionary::new();
            fresh.set("Type", Object::Name(b"Font".to_vec()));
            fresh.set("Subtype", Object::Name(b"Type3".to_vec()));
            self.copy_keys(
                &mut fresh,
                &dict,
                &[
                    "Name",
                    "FontBBox",
                    "FontMatrix",
                    "Encoding",
                    "FirstChar",
                    "LastChar",
                    "Widths",
                    "FontDescriptor",
                    "ToUnicode",
                ],
            )?;
            let font_res = match dict.get(b"Resources") {
                Ok(value) => Some(self.resolve_dict(value)?),
                Err(_) => None,
            };
            let char_obj = req(
                &dict,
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
                let operations = Self::parse_content(&bytes)?;
                self.scan_content(&operations, font_res.as_ref(), &mut built)?;
                let glyph_id = self.out_add(Stream::new(dictionary! {}, bytes))?;
                procs.set(name.clone(), Object::Reference(glyph_id));
            }
            fresh.set("CharProcs", Object::Dictionary(procs));
            if let Some(resources) = built.into_dictionary() {
                fresh.set("Resources", Object::Dictionary(resources));
            }
            let new_id = self.out_add(Object::Dictionary(fresh))?;
            if let Some(id) = id {
                self.font_cache.insert(id, new_id);
            }
            Ok(Object::Reference(new_id))
        })();
        if let Some(id) = id {
            self.active_fonts.remove(&id);
        }
        result
    }
}
