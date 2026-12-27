//! Width, CID map, and CIDSet helpers for Type 0 fonts.

use super::{fail, Res, C};
use lopdf::Object;
use std::collections::{BTreeMap, BTreeSet};

fn numeric(object: &Object) -> bool {
    matches!(object, Object::Integer(_) | Object::Real(_))
}

pub(super) fn parse_w(array: &[Object]) -> Res<BTreeMap<u32, Object>> {
    let mut out = BTreeMap::new();
    let mut index = 0usize;
    while index < array.len() {
        let start = array[index]
            .as_i64()
            .map_err(|_| super::refusal(C::FontMapping, "Type 0 W array starts with a non-integer"))?;
        if !(0..=0xffff).contains(&start) {
            return fail(C::FontMapping, "Type 0 W CID is out of range");
        }
        let start = start as u32;
        index += 1;
        if index >= array.len() {
            return fail(C::FontMapping, "Type 0 W array ends early");
        }
        match &array[index] {
            Object::Array(widths) => {
                if widths.is_empty() {
                    return fail(C::FontMapping, "Type 0 W width array is empty");
                }
                for (offset, width) in widths.iter().enumerate() {
                    let cid = start as u64 + offset as u64;
                    if cid > 0xffff || !numeric(width) {
                        return fail(C::FontMapping, "Type 0 W width entry is invalid");
                    }
                    out.insert(cid as u32, width.clone());
                }
                index += 1;
            }
            other => {
                let end = other
                    .as_i64()
                    .map_err(|_| super::refusal(C::FontMapping, "Type 0 W range end is not an integer"))?;
                if end < start as i64 || end > 0xffff {
                    return fail(C::FontMapping, "Type 0 W range is invalid");
                }
                if index + 1 >= array.len() {
                    return fail(C::FontMapping, "Type 0 W range lacks a width");
                }
                let width = &array[index + 1];
                if !numeric(width) {
                    return fail(C::FontMapping, "Type 0 W range width is invalid");
                }
                for cid in start..=end as u32 {
                    out.insert(cid, width.clone());
                }
                index += 2;
            }
        }
    }
    Ok(out)
}

pub(super) fn build_w(
    used: &BTreeSet<u32>,
    widths: &BTreeMap<u32, Object>,
    default_width: &Object,
) -> Object {
    let mut array = Vec::new();
    let cids: Vec<u32> = used.iter().copied().collect();
    let mut index = 0usize;
    while index < cids.len() {
        let start = cids[index];
        let mut end = index + 1;
        while end < cids.len() && cids[end] == cids[end - 1] + 1 {
            end += 1;
        }
        array.push(Object::Integer(start as i64));
        let mut run = Vec::with_capacity(end - index);
        for &cid in &cids[index..end] {
            run.push(widths.get(&cid).cloned().unwrap_or_else(|| default_width.clone()));
        }
        array.push(Object::Array(run));
        index = end;
    }
    Object::Array(array)
}

pub(super) fn cid_map_gid(bytes: &[u8], cid: u32) -> Res<u16> {
    if bytes.len() % 2 != 0 {
        return fail(C::FontMapping, "CIDToGIDMap stream has an odd length");
    }
    let at = cid as usize * 2;
    if at + 2 > bytes.len() {
        return fail(C::FontMapping, "CIDToGIDMap stream does not cover a used CID");
    }
    Ok(u16::from_be_bytes([bytes[at], bytes[at + 1]]))
}

pub(super) fn build_cid_map(entries: &BTreeMap<u32, u16>) -> Vec<u8> {
    let Some((&max_cid, _)) = entries.iter().next_back() else {
        return Vec::new();
    };
    let mut out = vec![0u8; (max_cid as usize + 1) * 2];
    for (&cid, &gid) in entries {
        let at = cid as usize * 2;
        out[at] = (gid >> 8) as u8;
        out[at + 1] = gid as u8;
    }
    out
}

pub(super) fn filter_cid_set(bytes: &[u8], used: &BTreeSet<u32>) -> Vec<u8> {
    let Some(&max_cid) = used.iter().next_back() else {
        return Vec::new();
    };
    let mut out = vec![0u8; (max_cid as usize / 8) + 1];
    for &cid in used {
        let at = cid as usize / 8;
        if at < bytes.len() {
            let bit = 7 - (cid as usize % 8);
            out[at] |= 1 << bit;
        }
    }
    out
}
