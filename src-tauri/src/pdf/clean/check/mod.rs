//! Part B: independent checking of the finished bytes.

use super::{
    check_cancel, clean_group_dict, decode_parm_key_allowed, fail, non_zero_number, plain_int,
    plain_number, positive_number, predefined_cmap_name, refusal, rotated_rotate,
    simple_encoding_name, standard_stream_filter, valid_cid_system_info, valid_cid_w2_array,
    valid_cid_w_array, valid_decode_parm, valid_even_number_array, valid_font_differences,
    valid_font_program_subtype, valid_font_widths, valid_font_widths_dict, valid_number_array,
    valid_user_unit, JoinPage, PageTurn, Res, C, MAX_DECOMP, MAX_DEPTH,
};
use lopdf::content::{Content, Operation};
use lopdf::xref::XrefType;
use lopdf::{Dictionary, Document, LoadOptions, Object, ObjectId, Stream};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

mod output;
mod scan;
mod visible;

use output::BOutputChecker;
use scan::{b_scan_source_page, BSourcePage};

pub(super) const B_CATS: [&[u8]; 7] = [
    b"Font",
    b"XObject",
    b"Pattern",
    b"Shading",
    b"ExtGState",
    b"ColorSpace",
    b"Properties",
];

pub(super) const B_FONT: usize = 0;

pub(super) const B_XOBJ: usize = 1;

pub(super) const B_PAT: usize = 2;

pub(super) const B_SHADE: usize = 3;

pub(super) const B_GS: usize = 4;

pub(super) const B_CS: usize = 5;

pub(super) const B_PROP: usize = 6;

#[derive(Default)]

pub(super) struct BUsedNames([BTreeSet<Vec<u8>>; 7]);

impl BUsedNames {
    fn has_any(&self) -> bool {
        self.0.iter().any(|set| !set.is_empty())
    }

    fn merge(&mut self, other: BUsedNames) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            a.extend(b);
        }
    }
}

// Compare streams by decoded bytes so a recompressed copy is still recognised.
pub(super) fn b_fingerprint(stream: &Stream) -> Vec<u8> {
    match stream.decompressed_content_with_limit(MAX_DECOMP) {
        Ok(bytes) => {
            let mut print = vec![0];
            print.extend_from_slice(&bytes);
            print
        }
        Err(_) => {
            let mut print = vec![1];
            print.extend_from_slice(&stream.content);
            print
        }
    }
}

pub(super) fn b_decode(stream: &Stream) -> Res<Vec<u8>> {
    stream
        .decompressed_content_with_limit(MAX_DECOMP)
        .map_err(|_| refusal(C::ContentUnreadable, "stream could not be decoded"))
}

pub(super) fn b_parse(bytes: &[u8]) -> Res<Vec<Operation>> {
    if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(Vec::new());
    }
    Content::decode_strict(bytes)
        .map(|c| c.operations)
        .map_err(|_| refusal(C::ContentParse, "content stream could not be parsed"))
}

pub(super) fn b_join(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in parts {
        out.extend_from_slice(part);
        out.push(b'\n');
    }
    out
}

pub(super) fn b_obj<'a>(doc: &'a Document, object: &'a Object) -> Res<&'a Object> {
    match object {
        Object::Reference(id) => doc
            .get_object(*id)
            .map_err(|_| refusal(C::MissingResource, "missing source object")),
        other => Ok(other),
    }
}

pub(super) fn b_out_obj<'a>(doc: &'a Document, object: &'a Object) -> Res<&'a Object> {
    match object {
        Object::Reference(id) => doc
            .get_object(*id)
            .map_err(|_| refusal(C::OutputUnreadable, "missing finished object")),
        other => Ok(other),
    }
}

pub(super) fn b_out_get(doc: &Document, id: ObjectId) -> Res<&Object> {
    doc.get_object(id)
        .map_err(|_| refusal(C::OutputUnreadable, "missing finished object"))
}

pub(super) fn b_obj_by_id(doc: &Document, id: ObjectId) -> Res<&Object> {
    doc.get_object(id)
        .map_err(|_| refusal(C::MissingResource, "missing source object"))
}

pub(super) fn b_dict(object: &Object) -> Res<&Dictionary> {
    match object {
        Object::Dictionary(dict) => Ok(dict),
        _ => fail(C::UnsupportedStructure, "expected a dictionary"),
    }
}

pub(super) fn b_stream(object: &Object) -> Res<&Stream> {
    match object {
        Object::Stream(stream) => Ok(stream),
        _ => fail(C::UnsupportedStructure, "expected a stream"),
    }
}

pub(super) fn b_req<'a>(
    dict: &'a Dictionary,
    key: &[u8],
    c: C,
    msg: &'static str,
) -> Res<&'a Object> {
    dict.get(key).map_err(|_| refusal(c, msg))
}

pub(super) fn b_nm<'a>(dict: &'a Dictionary, key: &[u8]) -> Option<&'a [u8]> {
    dict.get(key).ok().and_then(|v| v.as_name().ok())
}

pub(super) fn b_int(dict: &Dictionary, key: &[u8]) -> Option<i64> {
    dict.get(key).ok().and_then(|v| v.as_i64().ok())
}

pub(super) fn b_allowed(dict: &Dictionary, allowed: &[&str]) -> Res<()> {
    for (key, _) in dict.iter() {
        need!(
            UnexpectedEntry,
            allowed.iter().any(|name| key.as_slice() == name.as_bytes()),
            "unexpected dictionary entry"
        );
    }
    Ok(())
}

pub(super) fn b_operand_name(op: &Operation) -> Res<&[u8]> {
    for operand in op.operands.iter().rev() {
        if let Object::Name(name) = operand {
            return Ok(name);
        }
    }
    fail(C::UnsupportedStructure, "resource operator lacks a name")
}

pub(super) fn b_standard_cs(name: &[u8]) -> bool {
    matches!(
        name,
        b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern"
    )
}

pub(super) fn b_inline_cs(image: &Stream) -> Option<&[u8]> {
    image
        .dict
        .get(b"CS")
        .ok()
        .or_else(|| image.dict.get(b"ColorSpace").ok())
        .and_then(|value| value.as_name().ok())
}

pub(super) fn b_inherited<'a>(
    doc: &'a Document,
    page_id: ObjectId,
    key: &[u8],
) -> Res<Option<&'a Object>> {
    let mut current = Some(page_id);
    for _ in 0..MAX_DEPTH {
        let Some(id) = current else { return Ok(None) };
        let dict = doc
            .get_dictionary(id)
            .map_err(|_| refusal(C::MissingResource, "page tree object is missing"))?;
        if let Ok(value) = dict.get(key) {
            return Ok(Some(b_obj(doc, value)?));
        }
        current = match dict.get(b"Parent") {
            Ok(Object::Reference(parent)) => Some(*parent),
            _ => None,
        };
    }
    fail(C::TooDeepOrCyclic, "page tree is too deep or cyclic")
}

pub(super) fn b_resource<'a>(
    doc: &'a Document,
    resources: Option<&'a Dictionary>,
    cat: &[u8],
    name: &[u8],
) -> Res<&'a Object> {
    let Some(resources) = resources else {
        return fail(C::MissingResource, "resource dictionary is absent");
    };
    let cat_obj = resources
        .get(cat)
        .map_err(|_| refusal(C::MissingResource, "resource category is absent"))?;
    let cat_dict = b_dict(b_obj(doc, cat_obj)?)?;
    cat_dict
        .get(name)
        .map_err(|_| refusal(C::MissingResource, "named resource is absent"))
}

pub(super) fn b_collect_text_strings(ops: &[Operation], out: &mut BTreeSet<Vec<u8>>) {
    fn walk(object: &Object, out: &mut BTreeSet<Vec<u8>>) {
        match object {
            Object::String(bytes, _) => {
                out.insert(bytes.clone());
            }
            Object::Array(items) => {
                for item in items {
                    walk(item, out);
                }
            }
            _ => {}
        }
    }
    for op in ops {
        if matches!(op.operator.as_str(), "Tj" | "TJ" | "'" | "\"") {
            for operand in &op.operands {
                walk(operand, out);
            }
        }
    }
}

pub(super) fn b_collect_used(ops: &[Operation]) -> Res<BUsedNames> {
    let mut used = BUsedNames::default();
    for op in ops {
        match op.operator.as_str() {
            "Do" => {
                used.0[B_XOBJ].insert(b_operand_name(op)?.to_vec());
            }
            "Tf" => {
                used.0[B_FONT].insert(b_operand_name(op)?.to_vec());
            }
            "gs" => {
                used.0[B_GS].insert(b_operand_name(op)?.to_vec());
            }
            "sh" => {
                used.0[B_SHADE].insert(b_operand_name(op)?.to_vec());
            }
            "cs" | "CS" => {
                let name = b_operand_name(op)?;
                if !b_standard_cs(name) {
                    used.0[B_CS].insert(name.to_vec());
                }
            }
            "scn" | "SCN" => {
                for operand in &op.operands {
                    if let Object::Name(name) = operand {
                        used.0[B_PAT].insert(name.clone());
                    }
                }
            }
            "BDC" | "DP" => {
                if op.operands.len() >= 2 {
                    if let Some(Object::Name(name)) = op.operands.last() {
                        used.0[B_PROP].insert(name.clone());
                    }
                }
            }
            "BI" => {
                if let Some(Object::Stream(image)) = op.operands.first() {
                    if let Some(name) = b_inline_cs(image) {
                        if !b_standard_cs(name) && !matches!(name, b"G" | b"RGB" | b"CMYK" | b"I") {
                            used.0[B_CS].insert(name.to_vec());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(used)
}

pub(super) fn b_subset_font_name(name: &[u8]) -> bool {
    name.len() >= 7 && name[..6].iter().all(|byte| byte.is_ascii_uppercase()) && name[6] == b'+'
}

pub(super) fn b_key(prefix: u8, bytes: &[u8]) -> Vec<u8> {
    let mut key = vec![prefix];
    key.extend_from_slice(bytes);
    key
}

pub(super) fn b_font_id_key(id: ObjectId) -> Vec<u8> {
    let mut key = vec![b'i'];
    key.extend_from_slice(&id.0.to_be_bytes());
    key.extend_from_slice(&id.1.to_be_bytes());
    key
}

pub(super) struct BCheckFindings {
    pub(super) kept_shared_font: bool,
}

pub(super) fn check_finished(
    docs: Vec<Document>,
    output: &[u8],
    choices: &[JoinPage],
    cancel: Option<&AtomicBool>,
) -> Res<BCheckFindings> {
    check_cancel(cancel)?;
    let mut ids_by_source = Vec::with_capacity(docs.len());
    for source_doc in &docs {
        check_cancel(cancel)?;
        if source_doc.is_encrypted() || source_doc.trailer.get(b"Encrypt").is_ok() {
            return fail(C::EncryptedSource, "the source is still encrypted");
        }
        if source_doc.xref_recovery.is_some() {
            return fail(C::DamagedSource, "the source needed cross-reference repair");
        }
        let ids: Vec<ObjectId> = source_doc.get_pages().values().copied().collect();
        ids_by_source.push(ids);
    }
    let mut selected: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); docs.len()];
    for page in choices {
        check_cancel(cancel)?;
        let Some(ids) = ids_by_source.get(page.source) else {
            return fail(
                C::PageOutOfRange,
                "source index is outside the join during checking",
            );
        };
        need!(
            PageOutOfRange,
            page.index < ids.len(),
            "page index is outside the source during checking"
        );
        selected[page.source].insert(page.index);
    }
    let mut removed_infos: Vec<Vec<(usize, BSourcePage)>> =
        (0..docs.len()).map(|_| Vec::new()).collect();
    for (source_index, source_doc) in docs.iter().enumerate() {
        check_cancel(cancel)?;
        let source_selected = &selected[source_index];
        for (index, &id) in ids_by_source[source_index].iter().enumerate() {
            if !source_selected.contains(&index) {
                removed_infos[source_index]
                    .push((index, b_scan_source_page(source_doc, id, cancel)?));
            }
        }
    }
    let removed_prints: BTreeSet<&[u8]> = removed_infos
        .iter()
        .flat_map(|pages| pages.iter())
        .flat_map(|(_, info)| info.usage.streams.iter().map(Vec::as_slice))
        .collect();
    let mut kept_infos: Vec<Vec<(usize, BSourcePage)>> =
        (0..docs.len()).map(|_| Vec::new()).collect();
    for (source_index, source_doc) in docs.iter().enumerate() {
        check_cancel(cancel)?;
        let source_selected = &selected[source_index];
        for (index, &id) in ids_by_source[source_index].iter().enumerate() {
            check_cancel(cancel)?;
            if source_selected.contains(&index) {
                let mut info = b_scan_source_page(source_doc, id, cancel)?;
                info.usage
                    .streams
                    .retain(|print| removed_prints.contains(print.as_slice()));
                kept_infos[source_index].push((index, info));
            }
        }
    }
    drop(removed_prints);
    let mut infos_by_source = Vec::with_capacity(docs.len());
    for source_index in 0..docs.len() {
        check_cancel(cancel)?;
        let count = ids_by_source[source_index].len();
        let mut slots: Vec<Option<BSourcePage>> = (0..count).map(|_| None).collect();
        for (index, info) in removed_infos[source_index].drain(..) {
            slots[index] = Some(info);
        }
        for (index, info) in kept_infos[source_index].drain(..) {
            slots[index] = Some(info);
        }
        let mut pages = Vec::with_capacity(count);
        for slot in slots {
            pages.push(
                slot.ok_or_else(|| refusal(C::Verification, "a source page was not scanned"))?,
            );
        }
        infos_by_source.push(pages);
    }
    check_cancel(cancel)?;
    let out = Document::load_mem_with_options(
        output,
        LoadOptions {
            strict: true,
            ..LoadOptions::default()
        },
    )
    .map_err(|_| refusal(C::OutputUnreadable, "finished PDF does not load strictly"))?;
    check_cancel(cancel)?;
    let fresh = !out.is_encrypted()
        && !out.was_encrypted()
        && out.trailer.get(b"Encrypt").is_err()
        && out.xref_recovery.is_none()
        && out.revision_count() == 1
        && out.xref_section_count == 1
        && matches!(
            out.reference_table.cross_reference_type,
            XrefType::CrossReferenceTable
        );
    need!(
        Verification,
        fresh,
        "finished PDF is not one fresh plain revision"
    );
    for (index, doc) in docs.iter().enumerate() {
        check_cancel(cancel)?;
        visible::check_shared_view(
            doc,
            &ids_by_source[index],
            &infos_by_source[index],
            &selected[index],
            cancel,
        )?;
    }
    drop(docs);
    let mut kept_streams: BTreeSet<&[u8]> = BTreeSet::new();
    let mut kept_strings: BTreeSet<&[u8]> = BTreeSet::new();
    let mut removed_streams: BTreeSet<&[u8]> = BTreeSet::new();
    let mut removed_strings: BTreeSet<&[u8]> = BTreeSet::new();
    let mut kept_shared_font = false;
    for (source_index, infos) in infos_by_source.iter().enumerate() {
        check_cancel(cancel)?;
        let source_selected = &selected[source_index];
        let mut kept_fonts = BTreeSet::new();
        let mut kept_type3_fonts = BTreeSet::new();
        let mut removed_fonts = BTreeSet::new();
        let mut removed_type3_fonts = BTreeSet::new();
        for (index, info) in infos.iter().enumerate() {
            check_cancel(cancel)?;
            let choose_kept = source_selected.contains(&index);
            let (streams, strings, fonts, type3_fonts) = if choose_kept {
                (
                    &mut kept_streams,
                    &mut kept_strings,
                    &mut kept_fonts,
                    &mut kept_type3_fonts,
                )
            } else {
                (
                    &mut removed_streams,
                    &mut removed_strings,
                    &mut removed_fonts,
                    &mut removed_type3_fonts,
                )
            };
            streams.extend(info.usage.streams.iter().map(Vec::as_slice));
            strings.extend(info.usage.strings.iter().map(Vec::as_slice));
            fonts.extend(info.usage.font_keys.iter().cloned());
            type3_fonts.extend(info.usage.type3_font_keys.iter().cloned());
        }
        let shared_fonts: Vec<&Vec<u8>> = kept_fonts.intersection(&removed_fonts).collect();
        let shared_type3 = shared_fonts
            .iter()
            .any(|key| kept_type3_fonts.contains(*key) || removed_type3_fonts.contains(*key));
        need!(
            SharedEmbeddedFont,
            !shared_type3,
            "a Type 3 font is shared by kept and removed pages"
        );
        if shared_fonts
            .iter()
            .any(|key| !kept_type3_fonts.contains(*key) && !removed_type3_fonts.contains(*key))
        {
            kept_shared_font = true;
        }
    }
    let removed_only_streams: BTreeSet<&[u8]> =
        removed_streams.difference(&kept_streams).copied().collect();
    let removed_only_strings: BTreeSet<&[u8]> =
        removed_strings.difference(&kept_strings).copied().collect();
    let trailer_keys: BTreeSet<Vec<u8>> = out.trailer.iter().map(|(key, _)| key.clone()).collect();
    let allowed_trailer: BTreeSet<Vec<u8>> =
        [b"Root".to_vec(), b"Size".to_vec()].into_iter().collect();
    need!(
        UnexpectedEntry,
        trailer_keys == allowed_trailer,
        "finished trailer has entries beside Root and Size"
    );
    let root_id = match out.trailer.get(b"Root").ok() {
        Some(Object::Reference(id)) => *id,
        _ => {
            return fail(
                C::UnexpectedStructure,
                "finished trailer Root is not an indirect object",
            )
        }
    };
    let mut checker = BOutputChecker {
        out: &out,
        visited: BTreeSet::new(),
        active: BTreeSet::new(),
        removed_streams: &removed_only_streams,
        removed_strings: &removed_only_strings,
        cancel,
    };
    checker.visited.insert(root_id);
    let catalog = b_dict(b_out_get(&out, root_id)?)?;
    b_allowed(catalog, &["Type", "Pages"])?;
    need!(
        UnexpectedEntry,
        b_nm(catalog, b"Type") == Some(b"Catalog".as_slice()),
        "finished Catalog Type is missing or wrong"
    );
    let pages_id = match catalog.get(b"Pages").ok() {
        Some(Object::Reference(id)) => *id,
        _ => {
            return fail(
                C::UnexpectedStructure,
                "finished Catalog Pages is not an indirect object",
            )
        }
    };
    checker.visited.insert(pages_id);
    let pages_node = b_dict(b_out_get(&out, pages_id)?)?;
    b_allowed(pages_node, &["Type", "Kids", "Count"])?;
    need!(
        UnexpectedEntry,
        b_nm(pages_node, b"Type") == Some(b"Pages".as_slice()),
        "finished Pages Type is missing or wrong"
    );
    need!(
        Verification,
        b_int(pages_node, b"Count") == Some(choices.len() as i64),
        "finished Pages Count does not match the requested pages"
    );
    let kids = match pages_node.get(b"Kids").ok() {
        Some(Object::Array(kids)) => kids,
        _ => {
            return fail(
                C::UnexpectedStructure,
                "finished Pages Kids is not an array",
            )
        }
    };
    need!(
        Verification,
        kids.len() == choices.len(),
        "finished Pages Kids has the wrong length"
    );
    let mut page_ids = Vec::with_capacity(kids.len());
    for (kid, choice) in kids.iter().zip(choices.iter()) {
        check_cancel(cancel)?;
        let Object::Reference(id) = kid else {
            return fail(
                C::UnexpectedStructure,
                "finished page kid is not an indirect object",
            );
        };
        checker.claim_new_ref(kid)?;
        page_ids.push(*id);
        let expected = &infos_by_source[choice.source][choice.index];
        checker.validate_page(*id, expected, pages_id, choice.turn)?;
    }
    let finished_pages: Vec<ObjectId> = out.get_pages().values().copied().collect();
    need!(
        Verification,
        finished_pages == page_ids,
        "finished page order differs from the requested order"
    );
    for id in out.objects.keys() {
        check_cancel(cancel)?;
        need!(
            UnexpectedObject,
            checker.visited.contains(id),
            "finished object is not reached from a kept page"
        );
    }
    check_cancel(cancel)?;
    Ok(BCheckFindings { kept_shared_font })
}
