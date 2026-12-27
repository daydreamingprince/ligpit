//! A kept page can carry more than it shows: two halves of a scan can share one
//! picture, each page showing its own half. Anything shared with a removed page
//! is accepted only when a kept page shows at least as much of it.

use super::{b_decode, b_dict, b_fingerprint, b_inherited, b_obj, b_parse, b_resource};
use super::{fail, BSourcePage, Res, C, MAX_DEPTH};
use lopdf::content::Operation;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::Hasher;
use std::sync::atomic::AtomicBool;

/// Left, bottom, right, top.
type Rect = [f64; 4];
type Matrix = [f64; 6];

const UNIT: Rect = [0.0, 0.0, 1.0, 1.0];
const SLACK: f64 = 0.002;
const MAX_DRAWS: usize = 100_000;

fn then(m: Matrix, n: Matrix) -> Matrix {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

fn straight(m: Matrix) -> bool {
    (m[1] == 0.0 && m[2] == 0.0) || (m[0] == 0.0 && m[3] == 0.0)
}

fn corners(m: Matrix, r: Rect) -> [(f64, f64); 4] {
    [(r[0], r[1]), (r[2], r[1]), (r[0], r[3]), (r[2], r[3])]
        .map(|(x, y)| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]))
}

fn bounds(points: [(f64, f64); 4]) -> Rect {
    let mut out = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for (x, y) in points {
        out = [out[0].min(x), out[1].min(y), out[2].max(x), out[3].max(y)];
    }
    out
}

fn meet(a: Rect, b: Rect) -> Rect {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

fn empty(r: Rect) -> bool {
    r[2] <= r[0] || r[3] <= r[1]
}

fn holds(outer: Rect, inner: Rect, slack: f64) -> bool {
    empty(inner)
        || (outer[0] <= inner[0] + slack
            && outer[1] <= inner[1] + slack
            && outer[2] >= inner[2] - slack
            && outer[3] >= inner[3] - slack)
}

/// The part of `local` that can be seen, as fractions of `local`.
/// `None` means it cannot be worked out.
fn seen(m: Matrix, local: Rect, clip: Option<Rect>) -> Option<Rect> {
    let clip = clip?;
    let (w, h) = (local[2] - local[0], local[3] - local[1]);
    let det = m[0] * m[3] - m[1] * m[2];
    if w <= 0.0 || h <= 0.0 || det == 0.0 {
        return None;
    }
    if !straight(m) {
        let inside = corners(m, local)
            .iter()
            .all(|&(x, y)| holds(clip, [x, y, x + 1.0, y + 1.0], 1.5));
        return inside.then_some(UNIT);
    }
    let back = [
        m[3] / det,
        -m[1] / det,
        -m[2] / det,
        m[0] / det,
        (m[2] * m[5] - m[3] * m[4]) / det,
        (m[1] * m[4] - m[0] * m[5]) / det,
    ];
    let part = meet(bounds(corners(back, clip)), local);
    Some([
        (part[0] - local[0]) / w,
        (part[1] - local[1]) / h,
        (part[2] - local[0]) / w,
        (part[3] - local[1]) / h,
    ])
}

fn narrow(clip: Option<Rect>, m: Matrix, local: Rect) -> Option<Rect> {
    let clip = clip?;
    let area = bounds(corners(m, local));
    if straight(m) || holds(area, clip, 0.0) {
        Some(meet(clip, area))
    } else if holds(clip, area, 0.5) {
        Some(area)
    } else {
        None
    }
}

fn number(doc: &Document, object: &Object) -> Option<f64> {
    match b_obj(doc, object).ok()? {
        Object::Integer(v) => Some(*v as f64),
        Object::Real(v) => Some(*v),
        _ => None,
    }
}

fn numbers<const N: usize>(doc: &Document, items: &[Object]) -> Option<[f64; N]> {
    if items.len() != N {
        return None;
    }
    let mut out = [0.0; N];
    for (slot, item) in out.iter_mut().zip(items) {
        *slot = number(doc, item)?;
    }
    Some(out)
}

fn rect(doc: &Document, object: &Object) -> Option<Rect> {
    let r: [f64; 4] = numbers(doc, b_obj(doc, object).ok()?.as_array().ok()?)?;
    Some([
        r[0].min(r[2]),
        r[1].min(r[3]),
        r[0].max(r[2]),
        r[1].max(r[3]),
    ])
}

fn matrix_of(doc: &Document, dict: &Dictionary) -> Matrix {
    dict.get(b"Matrix")
        .ok()
        .and_then(|v| b_obj(doc, v).ok()?.as_array().ok())
        .and_then(|a| numbers(doc, a))
        .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
}

/// An extended graphics state that can hide or fade what is drawn.
fn hides(doc: &Document, state: &Dictionary) -> bool {
    state.iter().any(|(key, value)| match key.as_slice() {
        b"SMask" => !matches!(b_obj(doc, value), Ok(Object::Name(n)) if n == b"None"),
        b"ca" | b"CA" => number(doc, value).is_none_or(|v| v < 1.0),
        b"BM" => !matches!(b_obj(doc, value), Ok(Object::Name(n)) if n == b"Normal"),
        _ => false,
    })
}

#[derive(Default)]
struct View {
    draws: BTreeMap<Vec<u8>, Vec<Option<Rect>>>,
    text: Vec<u8>,
    hidden_text: bool,
    parts: Vec<Vec<u8>>,
    word_streams: BTreeSet<Vec<u8>>,
    env: BTreeMap<Vec<u8>, Vec<u8>>,
    area: Rect,
}

impl View {
    /// Everything `other` can show of its content, this page shows too.
    fn covers(&self, other: &View) -> bool {
        self.parts == other.parts
            && holds(self.area, other.area, 0.5)
            && (!self.hidden_text || other.hidden_text)
            && self.env == other.env
    }
}

fn object_digest(doc: &Document, object: &Object, cancel: Option<&AtomicBool>) -> Res<Vec<u8>> {
    fn walk(
        doc: &Document,
        object: &Object,
        depth: usize,
        active: &mut BTreeSet<ObjectId>,
        hasher: &mut DefaultHasher,
        cancel: Option<&AtomicBool>,
    ) -> Res<()> {
        super::super::check_cancel(cancel)?;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH,
            "resource graph is too deep"
        );
        match object {
            Object::Null => hasher.write_u8(0),
            Object::Boolean(value) => {
                hasher.write_u8(1);
                hasher.write_u8(u8::from(*value));
            }
            Object::Integer(value) => {
                hasher.write_u8(2);
                hasher.write_i64(*value);
            }
            Object::Real(value) => {
                hasher.write_u8(3);
                hasher.write_u64(value.to_bits());
            }
            Object::Name(name) => {
                hasher.write_u8(4);
                hasher.write_usize(name.len());
                hasher.write(name);
            }
            Object::String(bytes, format) => {
                hasher.write_u8(5);
                hasher.write_u8(match format {
                    lopdf::StringFormat::Literal => 0,
                    lopdf::StringFormat::Hexadecimal => 1,
                });
                hasher.write_usize(bytes.len());
                hasher.write(bytes);
            }
            Object::Array(items) => {
                hasher.write_u8(6);
                hasher.write_usize(items.len());
                for item in items {
                    walk(doc, item, depth + 1, active, hasher, cancel)?;
                }
            }
            Object::Dictionary(dict) => {
                hasher.write_u8(7);
                hasher.write_usize(dict.len());
                let mut entries: Vec<_> = dict.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                for (key, value) in entries {
                    super::super::check_cancel(cancel)?;
                    hasher.write_usize(key.len());
                    hasher.write(key);
                    walk(doc, value, depth + 1, active, hasher, cancel)?;
                }
            }
            Object::Stream(stream) => {
                hasher.write_u8(8);
                walk(
                    doc,
                    &Object::Dictionary(stream.dict.clone()),
                    depth + 1,
                    active,
                    hasher,
                    cancel,
                )?;
                super::super::check_cancel(cancel)?;
                let print = b_fingerprint(stream);
                super::super::check_cancel(cancel)?;
                hasher.write_usize(print.len());
                hasher.write(&print);
            }
            Object::Reference(id) => {
                if !active.insert(*id) {
                    hasher.write_u8(9);
                    return Ok(());
                }
                let target = doc
                    .get_object(*id)
                    .map_err(|_| super::refusal(C::MissingResource, "missing resource object"))?;
                walk(doc, target, depth + 1, active, hasher, cancel)?;
                active.remove(id);
            }
        }
        Ok(())
    }
    super::super::check_cancel(cancel)?;
    let mut hasher = DefaultHasher::new();
    let mut active = BTreeSet::new();
    walk(doc, object, 0, &mut active, &mut hasher, cancel)?;
    super::super::check_cancel(cancel)?;
    Ok(hasher.finish().to_be_bytes().to_vec())
}

#[derive(Clone, Copy)]
struct State {
    ctm: Matrix,
    clip: Option<Rect>,
}

struct Walker<'a> {
    doc: &'a Document,
    cancel: Option<&'a AtomicBool>,
    draws: usize,
}

impl<'a> Walker<'a> {
    fn check_cancel(&self) -> Res<()> {
        super::super::check_cancel(self.cancel)
    }

    fn record_resource(
        &self,
        view: &mut View,
        res: Option<&'a Dictionary>,
        cat: &[u8],
        name: &[u8],
    ) -> Res<()> {
        self.check_cancel()?;
        let value = b_resource(self.doc, res, cat, name)?;
        let digest = object_digest(self.doc, value, self.cancel)?;
        let mut key = cat.to_vec();
        key.push(0);
        key.extend_from_slice(name);
        view.env.insert(key, digest);
        Ok(())
    }

    fn content(
        &mut self,
        ops: &[Operation],
        res: Option<&'a Dictionary>,
        mut state: State,
        view: &mut View,
        depth: usize,
        record_env: bool,
    ) -> Res<()> {
        self.check_cancel()?;
        let doc = self.doc;
        let mut saved = Vec::new();
        let mut path: Vec<Option<Rect>> = Vec::new();
        let mut clipping = false;
        for op in ops {
            self.check_cancel()?;
            match op.operator.as_str() {
                "q" => saved.push(state),
                "Q" => state = saved.pop().unwrap_or(state),
                "cm" => match numbers(doc, &op.operands) {
                    Some(m) => state.ctm = then(m, state.ctm),
                    None => state.clip = None,
                },
                "re" => path.push(
                    numbers::<4>(doc, &op.operands)
                        .filter(|_| straight(state.ctm))
                        .map(|[x, y, w, h]| bounds(corners(state.ctm, [x, y, x + w, y + h]))),
                ),
                "m" | "l" | "c" | "v" | "y" => path.push(None),
                "W" | "W*" => clipping = true,
                "n" | "f" | "F" | "f*" | "S" | "s" | "B" | "B*" | "b" | "b*" => {
                    if clipping {
                        state.clip = match (state.clip, path.as_slice()) {
                            (Some(clip), [Some(area)]) => Some(meet(clip, *area)),
                            _ => None,
                        };
                    }
                    clipping = false;
                    path.clear();
                }
                "gs" => {
                    let name = super::b_operand_name(op)?;
                    if record_env {
                        self.record_resource(view, res, b"ExtGState", name)?;
                    }
                    let value = b_resource(doc, res, b"ExtGState", name)?;
                    if hides(doc, b_dict(b_obj(doc, value)?)?) {
                        state.clip = None;
                    }
                }
                "Tf" => {
                    if record_env {
                        let name = super::b_operand_name(op)?;
                        self.record_resource(view, res, b"Font", name)?;
                    }
                }
                "sh" => {
                    if record_env {
                        let name = super::b_operand_name(op)?;
                        self.record_resource(view, res, b"Shading", name)?;
                    }
                }
                "cs" | "CS" => {
                    if record_env {
                        let name = super::b_operand_name(op)?;
                        if !super::b_standard_cs(name) {
                            self.record_resource(view, res, b"ColorSpace", name)?;
                        }
                    }
                }
                "scn" | "SCN" => {
                    if record_env {
                        for operand in &op.operands {
                            if let Object::Name(name) = operand {
                                self.record_resource(view, res, b"Pattern", name)?;
                            }
                        }
                    }
                }
                "BDC" | "DP" => {
                    if record_env {
                        if let Some(Object::Name(name)) = op.operands.get(1) {
                            if b_resource(doc, res, b"Properties", name).is_ok() {
                                self.record_resource(view, res, b"Properties", name)?;
                            }
                        }
                    }
                }
                "BI" => {
                    if record_env {
                        if let Some(Object::Stream(image)) = op.operands.first() {
                            let space = image
                                .dict
                                .get(b"CS")
                                .ok()
                                .or_else(|| image.dict.get(b"ColorSpace").ok());
                            if let Some(Object::Name(name)) = space {
                                if !matches!(name.as_slice(), b"G" | b"RGB" | b"CMYK" | b"I")
                                    && !super::b_standard_cs(name)
                                    && b_resource(doc, res, b"ColorSpace", name).is_ok()
                                {
                                    self.record_resource(view, res, b"ColorSpace", name)?;
                                }
                            }
                        }
                    }
                }
                "Tj" | "TJ" | "'" | "\"" => {
                    let mut has_text = false;
                    for operand in &op.operands {
                        let items = match operand {
                            Object::Array(items) => items.as_slice(),
                            one => std::slice::from_ref(one),
                        };
                        for item in items {
                            if let Object::String(bytes, _) = item {
                                has_text = true;
                                view.text.extend_from_slice(bytes);
                            }
                        }
                    }
                    if has_text && state.clip.is_none() {
                        view.hidden_text = true;
                    }
                }
                "Do" => {
                    let name = super::b_operand_name(op)?;
                    if record_env {
                        self.record_resource(view, res, b"XObject", name)?;
                    }
                    let value = b_resource(doc, res, b"XObject", name)?;
                    if let Object::Stream(stream) = b_obj(doc, value)? {
                        self.draw(stream, res, state, view, depth + 1, record_env)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn draw(
        &mut self,
        stream: &'a Stream,
        caller: Option<&'a Dictionary>,
        state: State,
        view: &mut View,
        depth: usize,
        record_env: bool,
    ) -> Res<()> {
        self.check_cancel()?;
        self.draws += 1;
        need!(
            TooDeepOrCyclic,
            depth <= MAX_DEPTH && self.draws <= MAX_DRAWS,
            "pages draw too many nested forms"
        );
        let doc = self.doc;
        let print = b_fingerprint(stream);
        if super::b_nm(&stream.dict, b"Subtype") != Some(b"Form".as_slice()) {
            let part = seen(state.ctm, UNIT, state.clip);
            view.draws.entry(print).or_default().push(part);
            // A mask is shown exactly where its picture is.
            for key in [b"SMask".as_slice(), b"Mask"] {
                if let Ok(value) = stream.dict.get(key) {
                    if let Object::Stream(mask) = b_obj(doc, value)? {
                        let print = b_fingerprint(mask);
                        view.draws.entry(print).or_default().push(part);
                    }
                }
            }
            return Ok(());
        }
        let ctm = then(matrix_of(doc, &stream.dict), state.ctm);
        let area = stream.dict.get(b"BBox").ok().and_then(|v| rect(doc, v));
        let part = area.and_then(|area| seen(ctm, area, state.clip));
        view.draws.entry(print).or_default().push(part);
        let clip = area.and_then(|area| narrow(state.clip, ctm, area));
        let own = match stream.dict.get(b"Resources") {
            Ok(value) => Some(b_dict(b_obj(doc, value)?)?),
            Err(_) => None,
        };
        let bytes = b_decode(stream)?;
        let ops = b_parse(&bytes)?;
        if record_env && has_words(&bytes, self.cancel)? {
            view.word_streams.insert(bytes);
        }
        self.content(
            &ops,
            own.or(caller),
            State { ctm, clip },
            view,
            depth,
            record_env,
        )
    }

    /// The visible form of a kept annotation, stretched into its rectangle.
    fn annotations(
        &mut self,
        page: &'a Dictionary,
        res: Option<&'a Dictionary>,
        area: Rect,
        view: &mut View,
    ) -> Res<()> {
        self.check_cancel()?;
        let doc = self.doc;
        let Ok(value) = page.get(b"Annots") else {
            return Ok(());
        };
        let Ok(items) = b_obj(doc, value)?.as_array() else {
            return Ok(());
        };
        for item in items {
            self.check_cancel()?;
            let annot = b_dict(b_obj(doc, item)?)?;
            if matches!(super::b_nm(annot, b"Subtype"), Some(b"Link" | b"Popup")) {
                continue;
            }
            if let Ok(object) = annot.get(b"F") {
                let flags = b_obj(doc, object)?.as_i64().unwrap_or(0);
                if flags & (2 | 32) != 0 {
                    continue;
                }
            }
            let target = annot.get(b"Rect").ok().and_then(|v| rect(doc, v));
            let normal = annot
                .get(b"AP")
                .ok()
                .and_then(|v| b_obj(doc, v).ok()?.as_dict().ok())
                .and_then(|ap| ap.get(b"N").ok());
            let (Some(target), Some(normal)) = (target, normal) else {
                continue;
            };
            let stream = match b_obj(doc, normal)? {
                Object::Stream(stream) => stream,
                Object::Dictionary(states) => {
                    let chosen = super::b_nm(annot, b"AS").and_then(|n| states.get(n).ok());
                    let Some(Ok(Object::Stream(stream))) = chosen.map(|v| b_obj(doc, v)) else {
                        continue;
                    };
                    stream
                }
                _ => continue,
            };
            let Some(form) = stream.dict.get(b"BBox").ok().and_then(|v| rect(doc, v)) else {
                continue;
            };
            let drawn = bounds(corners(matrix_of(doc, &stream.dict), form));
            if empty(drawn) {
                continue;
            }
            let sx = (target[2] - target[0]) / (drawn[2] - drawn[0]);
            let sy = (target[3] - target[1]) / (drawn[3] - drawn[1]);
            let ctm = [
                sx,
                0.0,
                0.0,
                sy,
                target[0] - drawn[0] * sx,
                target[1] - drawn[1] * sy,
            ];
            let state = State {
                ctm,
                clip: Some(area),
            };
            self.draw(stream, res, state, view, 1, false)?;
        }
        Ok(())
    }

    fn page(&mut self, id: ObjectId) -> Res<View> {
        self.check_cancel()?;
        let doc = self.doc;
        let page = b_dict(super::b_obj_by_id(doc, id)?)?;
        let media = b_inherited(doc, id, b"MediaBox")?.and_then(|v| rect(doc, v));
        let Some(media) = media else {
            return fail(C::UnsupportedStructure, "page has no readable MediaBox");
        };
        let crop = b_inherited(doc, id, b"CropBox")?.and_then(|v| rect(doc, v));
        let mut view = View {
            area: crop.map_or(media, |crop| meet(media, crop)),
            ..View::default()
        };
        if let Ok(contents) = page.get(b"Contents") {
            let items = match b_obj(doc, contents)? {
                Object::Array(items) => items.as_slice(),
                _ => std::slice::from_ref(contents),
            };
            for item in items {
                self.check_cancel()?;
                if let Object::Stream(stream) = b_obj(doc, item)? {
                    let decoded = b_decode(stream)?;
                    if has_words(&decoded, self.cancel)? {
                        view.word_streams.insert(decoded.clone());
                    }
                    view.parts.push(decoded);
                }
            }
        }
        let res = match b_inherited(doc, id, b"Resources")? {
            Some(value) => Some(b_dict(value)?),
            None => None,
        };
        let ops = b_parse(&super::b_join(&view.parts))?;
        let state = State {
            ctm: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            clip: Some(view.area),
        };
        self.content(&ops, res, state, &mut view, 0, true)?;
        self.annotations(page, res, view.area, &mut view)?;
        Ok(view)
    }
}

fn has_words(part: &[u8], cancel: Option<&AtomicBool>) -> Res<bool> {
    super::super::check_cancel(cancel)?;
    let words = b_parse(part)?
        .iter()
        .any(|op| matches!(op.operator.as_str(), "Tj" | "TJ" | "'" | "\"" | "BI"));
    super::super::check_cancel(cancel)?;
    Ok(words)
}

pub(super) fn check_shared_view(
    doc: &Document,
    ids: &[ObjectId],
    infos: &[BSourcePage],
    selected: &BTreeSet<usize>,
    cancel: Option<&AtomicBool>,
) -> Res<()> {
    super::super::check_cancel(cancel)?;
    let has_removed = ids
        .iter()
        .enumerate()
        .any(|(index, _)| !selected.contains(&index));
    if !has_removed {
        let mut walker = Walker {
            doc,
            cancel,
            draws: 0,
        };
        for &id in ids {
            super::super::check_cancel(cancel)?;
            let _ = walker.page(id)?;
        }
        return Ok(());
    }
    let gone_streams: BTreeSet<&[u8]> = infos
        .iter()
        .enumerate()
        .filter(|(index, _)| !selected.contains(index))
        .flat_map(|(_, info)| info.usage.streams.iter().map(Vec::as_slice))
        .collect();
    let mut walker = Walker {
        doc,
        cancel,
        draws: 0,
    };
    let mut kept = Vec::new();
    let mut removed = Vec::new();
    for (index, &id) in ids.iter().enumerate() {
        super::super::check_cancel(cancel)?;
        let mut view = walker.page(id)?;
        if selected.contains(&index) {
            view.draws
                .retain(|print, _| gone_streams.contains(print.as_slice()));
            kept.push((view, &infos[index]));
        } else {
            removed.push((view, &infos[index]));
        }
    }
    let mut pictures: BTreeSet<Vec<u8>> = BTreeSet::new();
    for object in doc.objects.values() {
        super::super::check_cancel(cancel)?;
        let Object::Stream(stream) = object else {
            continue;
        };
        if matches!(
            super::b_nm(&stream.dict, b"Subtype"),
            Some(b"Image" | b"Form")
        ) || matches!(super::b_nm(&stream.dict, b"Type"), Some(b"Pattern"))
            || stream.dict.get(b"PatternType").is_ok()
        {
            let print = b_fingerprint(stream);
            super::super::check_cancel(cancel)?;
            if gone_streams.contains(print.as_slice()) {
                pictures.insert(print);
            }
        }
    }
    for (gone, gone_info) in &removed {
        super::super::check_cancel(cancel)?;
        for print in gone_info.usage.streams.intersection(&pictures) {
            super::super::check_cancel(cancel)?;
            if !kept.iter().any(|(_, k)| k.usage.streams.contains(print)) {
                continue;
            }
            // Used but never drawn directly (a pattern or mask): assume all of it.
            let wanted = match gone.draws.get(print) {
                Some(list) => list.iter().map(|part| part.unwrap_or(UNIT)).collect(),
                None => vec![UNIT],
            };
            let shown = wanted.iter().all(|&need| {
                empty(need)
                    || kept.iter().any(|(k, _)| {
                        k.draws.get(print).is_some_and(|list| {
                            list.iter().flatten().any(|&have| holds(have, need, SLACK))
                        })
                    })
            });
            need!(
                SharedHiddenContent,
                shown,
                "a picture shared with a removed page is not shown whole enough"
            );
        }
        for part in &gone.parts {
            super::super::check_cancel(cancel)?;
            if has_words(part, cancel)? && kept.iter().any(|(k, _)| k.parts.contains(part)) {
                need!(
                    SharedHiddenContent,
                    kept.iter().any(|(k, _)| k.covers(gone)),
                    "page text is shared with a removed page that shows it differently"
                );
            }
        }
        for words in &gone.word_streams {
            super::super::check_cancel(cancel)?;
            if kept.iter().any(|(k, _)| k.word_streams.contains(words)) {
                need!(
                    SharedHiddenContent,
                    kept.iter()
                        .any(|(k, _)| k.word_streams.contains(words) && k.env == gone.env),
                    "shared text is rendered with different resources on a removed page"
                );
            }
        }
        if !gone.text.is_empty() && kept.iter().any(|(k, _)| k.text == gone.text) {
            need!(
                SharedHiddenContent,
                kept.iter()
                    .any(|(k, _)| k.text == gone.text && k.covers(gone)),
                "a kept page holds the same text as a removed page but shows it differently"
            );
        }
    }
    Ok(())
}
