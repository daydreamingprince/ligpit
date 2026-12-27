//! A small TrueType parser and subset writer for shared embedded fonts.

use super::{fail, Res, C};
use std::collections::{BTreeMap, BTreeSet};

const MAC_NAMES: &str = ".notdef .null nonmarkingreturn space exclam quotedbl numbersign dollar percent ampersand quotesingle parenleft parenright asterisk plus comma hyphen period slash zero one two three four five six seven eight nine colon semicolon less equal greater question at A B C D E F G H I J K L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright asciicircum underscore grave a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright asciitilde Adieresis Aring Ccedilla Eacute Ntilde Odieresis Udieresis aacute agrave acircumflex adieresis atilde aring ccedilla eacute egrave ecircumflex edieresis iacute igrave icircumflex idieresis ntilde oacute ograve ocircumflex odieresis otilde uacute ugrave ucircumflex udieresis dagger degree cent sterling section bullet paragraph germandbls registered copyright trademark acute dieresis notequal AE Oslash infinity plusminus lessequal greaterequal yen mu partialdiff summation product pi integral ordfeminine ordmasculine Omega ae oslash questiondown exclamdown logicalnot radical florin approxequal Delta guillemotleft guillemotright ellipsis nonbreakingspace Agrave Atilde Otilde OE oe endash emdash quotedblleft quotedblright quoteleft quoteright divide lozenge ydieresis Ydieresis fraction currency guilsinglleft guilsinglright fi fl daggerdbl periodcentered quotesinglbase quotedblbase perthousand Acircumflex Ecircumflex Aacute Edieresis Egrave Iacute Icircumflex Idieresis Igrave Oacute Ocircumflex apple Ograve Uacute Ucircumflex Ugrave dotlessi circumflex tilde macron breve dotaccent ring cedilla hungarumlaut ogonek caron Lslash lslash Scaron scaron Zcaron zcaron brokenbar Eth eth Yacute yacute Thorn thorn minus multiply onesuperior twosuperior threesuperior onehalf onequarter threequarters franc Gbreve gbreve Idotaccent Scedilla scedilla Cacute cacute Ccaron ccaron dcroat";

fn mac_names() -> Vec<&'static str> {
    MAC_NAMES.split(' ').collect()
}

pub(super) struct GlyphInfo {
    pub composite: bool,
    pub components: Vec<u16>,
    pub bbox: (i16, i16, i16, i16),
    pub points: u16,
    pub contours: u16,
}

pub(super) struct TrueTypeFont {
    num_glyphs: u16,
    glyf: Vec<u8>,
    loca: Vec<usize>,
    metrics: Vec<(u16, i16)>,
    head: Vec<u8>,
    hhea: Vec<u8>,
    post_names: Option<Vec<Option<Vec<u8>>>>,
    post_header: Vec<u8>,
    cmap_groups: Vec<(u32, u32, u16)>,
}

fn be_u16(bytes: &[u8], at: usize) -> Res<u16> {
    let slice = bytes
        .get(at..at + 2)
        .ok_or_else(|| super::refusal(C::UnsupportedFont, "TrueType table is too short"))?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

fn be_i16(bytes: &[u8], at: usize) -> Res<i16> {
    Ok(be_u16(bytes, at)? as i16)
}

fn be_u32(bytes: &[u8], at: usize) -> Res<u32> {
    let slice = bytes
        .get(at..at + 4)
        .ok_or_else(|| super::refusal(C::UnsupportedFont, "TrueType table is too short"))?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn tables<'a>(bytes: &'a [u8]) -> Res<BTreeMap<[u8; 4], &'a [u8]>> {
    if bytes.len() < 12 {
        return fail(C::UnsupportedFont, "TrueType file is too short");
    }
    let signature = be_u32(bytes, 0)?;
    if signature != 0x0001_0000 && signature != 0x7472_7565 {
        return fail(C::UnsupportedFont, "font program is not a TrueType sfnt");
    }
    let count = be_u16(bytes, 4)? as usize;
    if count == 0 || count > 512 || 12 + count * 16 > bytes.len() {
        return fail(C::UnsupportedFont, "TrueType table directory is malformed");
    }
    let mut out = BTreeMap::new();
    for index in 0..count {
        let record = 12 + index * 16;
        let tag: [u8; 4] = bytes[record..record + 4].try_into().unwrap();
        let offset = be_u32(bytes, record + 8)? as usize;
        let length = be_u32(bytes, record + 12)? as usize;
        let data = bytes
            .get(offset..offset.checked_add(length).unwrap_or(usize::MAX))
            .ok_or_else(|| super::refusal(C::UnsupportedFont, "TrueType table lies outside the file"))?;
        if out.insert(tag, data).is_some() {
            return fail(C::UnsupportedFont, "TrueType table directory repeats a tag");
        }
    }
    Ok(out)
}

fn required<'a>(map: &BTreeMap<[u8; 4], &'a [u8]>, tag: &[u8; 4]) -> Res<&'a [u8]> {
    map.get(tag)
        .copied()
        .ok_or_else(|| super::refusal(C::UnsupportedFont, "TrueType font lacks a required table"))
}

fn parse_cmap(bytes: &[u8], num_glyphs: u16) -> Res<Vec<(u32, u32, u16)>> {
    if bytes.len() < 4 {
        return fail(C::UnsupportedFont, "TrueType cmap is too short");
    }
    let count = be_u16(bytes, 2)? as usize;
    if 4 + count * 8 > bytes.len() {
        return fail(C::UnsupportedFont, "TrueType cmap directory is malformed");
    }
    let mut groups = Vec::new();
    let mut records = Vec::new();
    for index in 0..count {
        let record = 4 + index * 8;
        let platform = be_u16(bytes, record)?;
        let encoding = be_u16(bytes, record + 2)?;
        let offset = be_u32(bytes, record + 4)? as usize;
        records.push((platform, encoding, offset));
    }
    records.sort_by_key(|&(platform, encoding, _)| match (platform, encoding) {
        (3, 10) => 0,
        (0, _) => 1,
        (3, 1) => 2,
        _ => 3,
    });
    for (platform, encoding, offset) in records {
        if !matches!(platform, 0 | 3) || (platform == 3 && encoding != 1 && encoding != 10) {
            continue;
        }
        let page = bytes
            .get(offset..)
            .ok_or_else(|| super::refusal(C::UnsupportedFont, "TrueType cmap subtable is missing"))?;
        if groups.is_empty() || platform == 3 && encoding == 10 {
            let parsed = parse_subtable(page, num_glyphs)?;
            if !parsed.is_empty() {
                groups = parsed;
            }
        }
    }
    if groups.is_empty() {
        return fail(C::UnsupportedFont, "TrueType font has no usable cmap");
    }
    Ok(groups)
}

fn parse_subtable(bytes: &[u8], num_glyphs: u16) -> Res<Vec<(u32, u32, u16)>> {
    let format = be_u16(bytes, 0)?;
    let mut groups = Vec::new();
    match format {
        0 => {
            if bytes.len() < 6 + 256 {
                return fail(C::UnsupportedFont, "cmap format 0 is too short");
            }
            for code in 0..256usize {
                let gid = bytes[6 + code] as u16;
                if gid != 0 && gid < num_glyphs {
                    groups.push((code as u32, code as u32, gid));
                }
            }
        }
        4 => {
            let length = be_u16(bytes, 2)? as usize;
            if length > bytes.len() || length < 14 {
                return fail(C::UnsupportedFont, "cmap format 4 is malformed");
            }
            let sub = &bytes[..length];
            let seg_count = (be_u16(sub, 6)? / 2) as usize;
            let end_at = 14;
            let start_at = end_at + seg_count * 2 + 2;
            let delta_at = start_at + seg_count * 2;
            let range_at = delta_at + seg_count * 2;
            if seg_count == 0 || range_at + seg_count * 2 > sub.len() {
                return fail(C::UnsupportedFont, "cmap format 4 segments are malformed");
            }
            for seg in 0..seg_count {
                let end = be_u16(sub, end_at + seg * 2)?;
                let start = be_u16(sub, start_at + seg * 2)?;
                if start > end {
                    return fail(C::UnsupportedFont, "cmap format 4 segment is reversed");
                }
                let delta = be_u16(sub, delta_at + seg * 2)?;
                let range_offset = be_u16(sub, range_at + seg * 2)? as usize;
                if start == 0xffff && end == 0xffff {
                    continue;
                }
                for code in start..=end {
                    if code == 0xffff {
                        continue;
                    }
                    let gid = if range_offset == 0 {
                        code.wrapping_add(delta)
                    } else {
                        let addr = range_at + seg * 2 + range_offset + (code - start) as usize * 2;
                        if addr + 2 > sub.len() {
                            return fail(C::UnsupportedFont, "cmap format 4 glyph array is malformed");
                        }
                        let raw = be_u16(sub, addr)?;
                        if raw == 0 {
                            0
                        } else {
                            raw.wrapping_add(delta)
                        }
                    };
                    if gid != 0 && gid < num_glyphs {
                        groups.push((code as u32, code as u32, gid));
                    }
                }
            }
        }
        6 => {
            let length = be_u16(bytes, 2)? as usize;
            let first = be_u16(bytes, 6)? as u32;
            let count = be_u16(bytes, 8)? as usize;
            if length > bytes.len() || 10 + count * 2 > bytes.len() {
                return fail(C::UnsupportedFont, "cmap format 6 is malformed");
            }
            for index in 0..count {
                let gid = be_u16(bytes, 10 + index * 2)?;
                if gid != 0 && gid < num_glyphs {
                    let code = first + index as u32;
                    groups.push((code, code, gid));
                }
            }
        }
        12 => {
            let length = be_u32(bytes, 4)? as usize;
            let count = be_u32(bytes, 12)? as usize;
            if length > bytes.len() || 16 + count.saturating_mul(12) > bytes.len() {
                return fail(C::UnsupportedFont, "cmap format 12 is malformed");
            }
            for index in 0..count {
                let at = 16 + index * 12;
                let start = be_u32(bytes, at)?;
                let end = be_u32(bytes, at + 4)?;
                let start_gid = be_u32(bytes, at + 8)?;
                if start > end || end > 0x10ffff || start_gid > u16::MAX as u32 {
                    return fail(C::UnsupportedFont, "cmap format 12 group is malformed");
                }
                let span = end - start;
                if start_gid + span > num_glyphs as u32 {
                    return fail(C::UnsupportedFont, "cmap format 12 maps past the glyph count");
                }
                groups.push((start, end, start_gid as u16));
            }
        }
        _ => {}
    }
    groups.sort_by_key(|&(start, _, _)| start);
    Ok(groups)
}

fn parse_loca(bytes: &[u8], format: i16, num_glyphs: u16, glyf_len: usize) -> Res<Vec<usize>> {
    let count = num_glyphs as usize + 1;
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let offset = if format == 0 {
            be_u16(bytes, index * 2)? as usize * 2
        } else if format == 1 {
            be_u32(bytes, index * 4)? as usize
        } else {
            return fail(C::UnsupportedFont, "TrueType loca format is unknown");
        };
        if offset > glyf_len || out.last().is_some_and(|&last| offset < last) {
            return fail(C::UnsupportedFont, "TrueType loca offsets are out of order");
        }
        out.push(offset);
    }
    Ok(out)
}

fn parse_post(bytes: &[u8], num_glyphs: u16) -> Res<(Option<Vec<Option<Vec<u8>>>>, Vec<u8>)> {
    if bytes.len() < 32 {
        return Ok((None, Vec::new()));
    }
    let header = bytes[..32].to_vec();
    let version = be_u32(bytes, 0)?;
    let names = if version == 0x0002_0000 {
        let count = be_u16(bytes, 32)? as usize;
        if count == 0 || count > 0xffff || 34 + count * 2 > bytes.len() {
            return fail(C::UnsupportedFont, "post table is malformed");
        }
        let mut indexes = Vec::with_capacity(count);
        let mut max_custom = 0usize;
        for index in 0..count {
            let value = be_u16(bytes, 34 + index * 2)?;
            if value >= 258 {
                max_custom = max_custom.max(value as usize - 257);
            }
            indexes.push(value);
        }
        let mut custom = Vec::new();
        let mut cursor = 34 + count * 2;
        for _ in 0..max_custom {
            let len = *bytes
                .get(cursor)
                .ok_or_else(|| super::refusal(C::UnsupportedFont, "post table names are truncated"))?
                as usize;
            cursor += 1;
            let name = bytes
                .get(cursor..cursor + len)
                .ok_or_else(|| super::refusal(C::UnsupportedFont, "post table name is truncated"))?;
            custom.push(name.to_vec());
            cursor += len;
        }
        let standard = mac_names();
        let mut out = Vec::with_capacity(count);
        for index in indexes {
            if index < 258 {
                out.push(standard.get(index as usize).map(|name| name.as_bytes().to_vec()));
            } else {
                out.push(custom.get(index as usize - 258).cloned());
            }
        }
        Some(out)
    } else if version == 0x0001_0000 {
        let standard = mac_names();
        let mut out = Vec::new();
        for gid in 0..num_glyphs as usize {
            out.push(standard.get(gid).map(|name| name.as_bytes().to_vec()));
        }
        Some(out)
    } else if version == 0x0003_0000 {
        None
    } else {
        None
    };
    Ok((names, header))
}

impl TrueTypeFont {
    pub(super) fn parse(bytes: &[u8]) -> Res<Self> {
        let map = tables(bytes)?;
        let head = required(&map, b"head")?.to_vec();
        let hhea = required(&map, b"hhea")?.to_vec();
        let hmtx = required(&map, b"hmtx")?;
        let maxp = required(&map, b"maxp")?;
        let loca_table = required(&map, b"loca")?;
        let glyf = required(&map, b"glyf")?.to_vec();
        let cmap_table = required(&map, b"cmap")?;
        let post_table = map.get(b"post").copied();
        if head.len() < 54 || hhea.len() < 36 || maxp.len() < 6 {
            return fail(C::UnsupportedFont, "TrueType core tables are too short");
        }
        let num_glyphs = be_u16(maxp, 4)?;
        if num_glyphs == 0 {
            return fail(C::UnsupportedFont, "TrueType font has no glyphs");
        }
        let loca_format = be_i16(&head, 50)?;
        let loca = parse_loca(loca_table, loca_format, num_glyphs, glyf.len())?;
        let num_metrics = be_u16(&hhea, 34)? as usize;
        if num_metrics == 0 || num_metrics > num_glyphs as usize {
            return fail(C::UnsupportedFont, "hhea metric count is out of range");
        }
        let needed = num_metrics * 4 + (num_glyphs as usize - num_metrics) * 2;
        if hmtx.len() < needed {
            return fail(C::UnsupportedFont, "hmtx table is too short");
        }
        let mut metrics = Vec::with_capacity(num_glyphs as usize);
        let mut last_advance = 0u16;
        for gid in 0..num_glyphs as usize {
            if gid < num_metrics {
                let advance = be_u16(hmtx, gid * 4)?;
                let lsb = be_i16(hmtx, gid * 4 + 2)?;
                last_advance = advance;
                metrics.push((advance, lsb));
            } else {
                let lsb = be_i16(hmtx, num_metrics * 4 + (gid - num_metrics) * 2)?;
                metrics.push((last_advance, lsb));
            }
        }
        let cmap_groups = parse_cmap(cmap_table, num_glyphs)?;
        let (post_names, post_header) = match post_table {
            Some(table) => parse_post(table, num_glyphs)?,
            None => (None, Vec::new()),
        };
        Ok(Self {
            num_glyphs,
            glyf,
            loca,
            metrics,
            head,
            hhea,
            post_names,
            post_header,
            cmap_groups,
        })
    }

    pub(super) fn glyph_id_for_unicode(&self, code: u32) -> Option<u16> {
        for &(start, end, start_gid) in &self.cmap_groups {
            if code >= start && code <= end {
                let gid = start_gid as u32 + (code - start);
                if gid < self.num_glyphs as u32 {
                    return Some(gid as u16);
                }
            }
        }
        None
    }

    pub(super) fn glyph_id_for_name(&self, name: &[u8]) -> Option<u16> {
        let names = self.post_names.as_ref()?;
        names
            .iter()
            .position(|entry| entry.as_deref() == Some(name))
            .map(|index| index as u16)
    }

    fn raw_glyph(&self, gid: u16) -> &[u8] {
        let index = gid as usize;
        &self.glyf[self.loca[index]..self.loca[index + 1]]
    }

    fn parse_glyph(&self, gid: u16) -> Res<GlyphInfo> {
        let bytes = self.raw_glyph(gid);
        if bytes.is_empty() {
            return Ok(GlyphInfo {
                composite: false,
                components: Vec::new(),
                bbox: (0, 0, 0, 0),
                points: 0,
                contours: 0,
            });
        }
        if bytes.len() < 10 {
            return fail(C::UnsupportedFont, "glyph record is too short");
        }
        let contours = be_i16(bytes, 0)?;
        let bbox = (
            be_i16(bytes, 2)?,
            be_i16(bytes, 4)?,
            be_i16(bytes, 6)?,
            be_i16(bytes, 8)?,
        );
        if contours >= 0 {
            let count = contours as usize;
            let end_at = 10;
            let len_at = end_at + count * 2;
            let points = if count == 0 {
                0
            } else {
                be_u16(bytes, end_at + (count - 1) * 2)? as u16 + 1
            };
            let instruction_len = be_u16(bytes, len_at)? as usize;
            if len_at + 2 + instruction_len > bytes.len() {
                return fail(C::UnsupportedFont, "simple glyph instructions are truncated");
            }
            Ok(GlyphInfo {
                composite: false,
                components: Vec::new(),
                bbox,
                points,
                contours: contours as u16,
            })
        } else {
            let mut cursor = 10usize;
            let mut components = Vec::new();
            for _ in 0..1024 {
                if cursor + 4 > bytes.len() {
                    return fail(C::UnsupportedFont, "composite glyph is truncated");
                }
                let flags = be_u16(bytes, cursor)?;
                let component = be_u16(bytes, cursor + 2)?;
                if component >= self.num_glyphs {
                    return fail(C::UnsupportedFont, "composite glyph component is out of range");
                }
                components.push(component);
                cursor += 4;
                cursor += if flags & 0x0001 != 0 { 4 } else { 2 };
                cursor += if flags & 0x0008 != 0 {
                    2
                } else if flags & 0x0040 != 0 {
                    4
                } else if flags & 0x0080 != 0 {
                    8
                } else {
                    0
                };
                if cursor > bytes.len() {
                    return fail(C::UnsupportedFont, "composite glyph component is truncated");
                }
                if flags & 0x0020 == 0 {
                    if flags & 0x0100 != 0 {
                        let length = be_u16(bytes, cursor)? as usize;
                        if cursor + 2 + length > bytes.len() {
                            return fail(C::UnsupportedFont, "composite glyph instructions are truncated");
                        }
                    }
                    break;
                }
            }
            Ok(GlyphInfo {
                composite: true,
                components,
                bbox,
                points: 0,
                contours: 0,
            })
        }
    }

    fn closure(&self, used: &BTreeSet<u16>) -> Res<BTreeSet<u16>> {
        let mut out = BTreeSet::new();
        let mut pending: Vec<u16> = Vec::new();
        for &gid in used {
            if gid >= self.num_glyphs {
                return fail(C::FontMapping, "mapped glyph id is outside the TrueType font");
            }
            if out.insert(gid) {
                pending.push(gid);
            }
        }
        while let Some(gid) = pending.pop() {
            let info = self.parse_glyph(gid)?;
            for component in info.components {
                if component >= self.num_glyphs {
                    return fail(C::UnsupportedFont, "composite component is outside the font");
                }
                if out.insert(component) {
                    pending.push(component);
                }
            }
        }
        Ok(out)
    }

    fn strip_glyph(&self, gid: u16) -> Res<Vec<u8>> {
        let bytes = self.raw_glyph(gid);
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        let info = self.parse_glyph(gid)?;
        if !info.composite {
            let contours = be_i16(bytes, 0)? as usize;
            let len_at = 10 + contours * 2;
            let instruction_len = be_u16(bytes, len_at)? as usize;
            let tail_start = len_at + 2 + instruction_len;
            if tail_start > bytes.len() {
                return fail(C::UnsupportedFont, "simple glyph is truncated");
            }
            let mut out = Vec::with_capacity(bytes.len() - instruction_len);
            out.extend_from_slice(&bytes[..len_at]);
            out.extend_from_slice(&0u16.to_be_bytes());
            out.extend_from_slice(&bytes[tail_start..]);
            return Ok(out);
        }
        let mut out = Vec::with_capacity(bytes.len());
        out.extend_from_slice(&bytes[..10]);
        let mut cursor = 10usize;
        for _ in 0..1024 {
            if cursor + 4 > bytes.len() {
                return fail(C::UnsupportedFont, "composite glyph is truncated");
            }
            let flags = be_u16(bytes, cursor)?;
            let cleaned = flags & !0x0100;
            out.extend_from_slice(&cleaned.to_be_bytes());
            out.extend_from_slice(&bytes[cursor + 2..cursor + 4]);
            cursor += 4;
            let arg_len = if flags & 0x0001 != 0 { 4 } else { 2 };
            let transform_len = if flags & 0x0008 != 0 {
                2
            } else if flags & 0x0040 != 0 {
                4
            } else if flags & 0x0080 != 0 {
                8
            } else {
                0
            };
            let take = arg_len + transform_len;
            if cursor + take > bytes.len() {
                return fail(C::UnsupportedFont, "composite glyph component is truncated");
            }
            out.extend_from_slice(&bytes[cursor..cursor + take]);
            cursor += take;
            if flags & 0x0020 == 0 {
                break;
            }
        }
        Ok(out)
    }

    fn glyph_stats(
        &self,
        gid: u16,
        memo: &mut BTreeMap<u16, (u16, u16, u16)>,
        active: &mut BTreeSet<u16>,
    ) -> Res<(u16, u16, u16)> {
        if let Some(&value) = memo.get(&gid) {
            return Ok(value);
        }
        if !active.insert(gid) {
            return fail(C::UnsupportedFont, "composite glyphs form a cycle");
        }
        let info = self.parse_glyph(gid)?;
        let value = if !info.composite {
            (info.points, info.contours, 0)
        } else {
            let mut points = 0u32;
            let mut contours = 0u32;
            let mut depth = 0u16;
            for &component in &info.components {
                let (p, c, d) = self.glyph_stats(component, memo, active)?;
                points = points.saturating_add(p as u32);
                contours = contours.saturating_add(c as u32);
                depth = depth.max(d.saturating_add(1));
            }
            (
                points.min(u16::MAX as u32) as u16,
                contours.min(u16::MAX as u32) as u16,
                depth,
            )
        };
        active.remove(&gid);
        memo.insert(gid, value);
        Ok(value)
    }

    pub(super) fn subset(&self, requested: &BTreeSet<u16>) -> Res<Vec<u8>> {
        let used = self.closure(requested)?;
        let num_glyphs = self.num_glyphs as usize;
        let mut glyf = Vec::new();
        let mut loca = Vec::with_capacity(num_glyphs + 1);
        let mut x_min = i16::MAX;
        let mut y_min = i16::MAX;
        let mut x_max = i16::MIN;
        let mut y_max = i16::MIN;
        let mut any_box = false;
        let mut max_points = 0u16;
        let mut max_contours = 0u16;
        let mut max_composite_points = 0u16;
        let mut max_composite_contours = 0u16;
        let mut max_components = 0u16;
        let mut max_depth = 0u16;
        let mut stats_memo = BTreeMap::new();
        for gid in 0..self.num_glyphs {
            loca.push(glyf.len() as u32);
            if !used.contains(&gid) {
                continue;
            }
            let info = self.parse_glyph(gid)?;
            let (x0, y0, x1, y1) = info.bbox;
            if self.raw_glyph(gid).len() >= 10 {
                any_box = true;
                x_min = x_min.min(x0);
                y_min = y_min.min(y0);
                x_max = x_max.max(x1);
                y_max = y_max.max(y1);
            }
            let stripped = self.strip_glyph(gid)?;
            if !stripped.is_empty() {
                glyf.extend_from_slice(&stripped);
                while glyf.len() % 4 != 0 {
                    glyf.push(0);
                }
            }
            let mut active = BTreeSet::new();
            let (points, contours, depth) =
                self.glyph_stats(gid, &mut stats_memo, &mut active)?;
            if info.composite {
                max_composite_points = max_composite_points.max(points);
                max_composite_contours = max_composite_contours.max(contours);
                max_components = max_components.max(info.components.len() as u16);
                max_depth = max_depth.max(depth);
            } else {
                max_points = max_points.max(info.points);
                max_contours = max_contours.max(info.contours);
            }
        }
        loca.push(glyf.len() as u32);
        let mut loca_bytes = Vec::with_capacity(loca.len() * 4);
        for offset in &loca {
            loca_bytes.extend_from_slice(&offset.to_be_bytes());
        }
        let (hmtx, hhea) = self.build_hmtx(&used)?;
        let head = self.build_head(&used, any_box, x_min, y_min, x_max, y_max)?;
        let maxp = build_maxp(
            self.num_glyphs,
            max_points,
            max_contours,
            max_composite_points,
            max_composite_contours,
            max_components,
            max_depth,
        );
        let cmap = self.build_cmap(&used)?;
        let post = self.build_post(&used)?;
        let table_list: Vec<([u8; 4], Vec<u8>)> = vec![
            (*b"cmap", cmap),
            (*b"glyf", glyf),
            (*b"head", head),
            (*b"hhea", hhea),
            (*b"hmtx", hmtx),
            (*b"loca", loca_bytes),
            (*b"maxp", maxp),
            (*b"post", post),
        ];
        build_sfnt(table_list)
    }

    fn build_hmtx(&self, used: &BTreeSet<u16>) -> Res<(Vec<u8>, Vec<u8>)> {
        let mut hmtx = Vec::with_capacity(self.num_glyphs as usize * 4);
        let mut advance_max = 0u16;
        let mut min_lsb = i16::MAX;
        let mut min_rsb = i16::MAX;
        let mut max_extent = i16::MIN;
        let mut any = false;
        for gid in 0..self.num_glyphs {
            let (advance, lsb) = self.metrics[gid as usize];
            if used.contains(&gid) {
                hmtx.extend_from_slice(&advance.to_be_bytes());
                hmtx.extend_from_slice(&lsb.to_be_bytes());
                let info = self.parse_glyph(gid)?;
                let width = info.bbox.2.saturating_sub(info.bbox.0);
                advance_max = advance_max.max(advance);
                min_lsb = min_lsb.min(lsb);
                min_rsb = min_rsb.min((advance as i32 - lsb as i32 - width as i32) as i16);
                max_extent = max_extent.max(lsb.saturating_add(width));
                any = true;
            } else {
                hmtx.extend_from_slice(&0u16.to_be_bytes());
                hmtx.extend_from_slice(&0i16.to_be_bytes());
            }
        }
        let mut hhea = self.hhea.clone();
        hhea.resize(36, 0);
        hhea[10..12].copy_from_slice(&advance_max.to_be_bytes());
        hhea[12..14].copy_from_slice(&if any { min_lsb } else { 0 }.to_be_bytes());
        hhea[14..16].copy_from_slice(&if any { min_rsb } else { 0 }.to_be_bytes());
        hhea[16..18].copy_from_slice(&if any { max_extent } else { 0 }.to_be_bytes());
        hhea[34..36].copy_from_slice(&self.num_glyphs.to_be_bytes());
        Ok((hmtx, hhea))
    }

    fn build_head(
        &self,
        _used: &BTreeSet<u16>,
        any_box: bool,
        x_min: i16,
        y_min: i16,
        x_max: i16,
        y_max: i16,
    ) -> Res<Vec<u8>> {
        let mut head = self.head.clone();
        head.resize(54, 0);
        head[8..12].fill(0);
        head[36..38].copy_from_slice(&if any_box { x_min } else { 0 }.to_be_bytes());
        head[38..40].copy_from_slice(&if any_box { y_min } else { 0 }.to_be_bytes());
        head[40..42].copy_from_slice(&if any_box { x_max } else { 0 }.to_be_bytes());
        head[42..44].copy_from_slice(&if any_box { y_max } else { 0 }.to_be_bytes());
        head[50..52].copy_from_slice(&1i16.to_be_bytes());
        head[52..54].copy_from_slice(&0i16.to_be_bytes());
        Ok(head)
    }

    fn build_cmap(&self, used: &BTreeSet<u16>) -> Res<Vec<u8>> {
        let mut mappings: BTreeMap<u32, u16> = BTreeMap::new();
        for &(start, end, start_gid) in &self.cmap_groups {
            if end - start > 0x10ffff {
                continue;
            }
            for &gid in used {
                if gid < start_gid {
                    continue;
                }
                let offset = (gid - start_gid) as u32;
                if offset <= end - start {
                    let code = start + offset;
                    if code <= 0x10ffff && code != 0xffff {
                        mappings.insert(code, gid);
                    }
                }
            }
        }
        let use_12 = mappings.keys().any(|&code| code > 0xfffe);
        let subtable = if use_12 {
            let mut groups: Vec<(u32, u32, u16)> = Vec::new();
            for (&code, &gid) in &mappings {
                if let Some(last) = groups.last_mut() {
                    if last.1 + 1 == code && last.2 as u32 + (last.1 - last.0 + 1) == gid as u32 {
                        last.1 = code;
                        continue;
                    }
                }
                groups.push((code, code, gid));
            }
            let length = 16 + groups.len() * 12;
            let mut out = Vec::with_capacity(length);
            out.extend_from_slice(&12u16.to_be_bytes());
            out.extend_from_slice(&0u16.to_be_bytes());
            out.extend_from_slice(&(length as u32).to_be_bytes());
            out.extend_from_slice(&0u32.to_be_bytes());
            out.extend_from_slice(&(groups.len() as u32).to_be_bytes());
            for (start, end, gid) in groups {
                out.extend_from_slice(&start.to_be_bytes());
                out.extend_from_slice(&end.to_be_bytes());
                out.extend_from_slice(&(gid as u32).to_be_bytes());
            }
            (10u16, out)
        } else {
            let mut segments: Vec<(u16, u16, u16)> = Vec::new();
            for (&code, &gid) in &mappings {
                let code = code as u16;
                let delta = gid.wrapping_sub(code);
                if let Some(last) = segments.last_mut() {
                    if last.1 + 1 == code && last.1.wrapping_add(last.2) == gid {
                        last.1 = code;
                        let _ = delta;
                        continue;
                    }
                }
                segments.push((code, code, delta));
            }
            segments.push((0xffff, 0xffff, 1));
            let seg_count = segments.len() as u16;
            let mut power = 1u16;
            let mut selector = 0u16;
            while power * 2 <= seg_count {
                power *= 2;
                selector += 1;
            }
            let search_range = power * 2;
            let range_shift = seg_count * 2 - search_range;
            let length = 16 + 8 * seg_count as usize;
            let mut out = Vec::with_capacity(length);
            out.extend_from_slice(&4u16.to_be_bytes());
            out.extend_from_slice(&(length as u16).to_be_bytes());
            out.extend_from_slice(&0u16.to_be_bytes());
            out.extend_from_slice(&(seg_count * 2).to_be_bytes());
            out.extend_from_slice(&search_range.to_be_bytes());
            out.extend_from_slice(&selector.to_be_bytes());
            out.extend_from_slice(&range_shift.to_be_bytes());
            for &(_, end, _) in &segments {
                out.extend_from_slice(&end.to_be_bytes());
            }
            out.extend_from_slice(&0u16.to_be_bytes());
            for &(start, _, _) in &segments {
                out.extend_from_slice(&start.to_be_bytes());
            }
            for &(_, _, delta) in &segments {
                out.extend_from_slice(&delta.to_be_bytes());
            }
            for _ in &segments {
                out.extend_from_slice(&0u16.to_be_bytes());
            }
            (1u16, out)
        };
        let (encoding, body) = subtable;
        let mut table = Vec::new();
        table.extend_from_slice(&0u16.to_be_bytes());
        table.extend_from_slice(&1u16.to_be_bytes());
        table.extend_from_slice(&3u16.to_be_bytes());
        table.extend_from_slice(&encoding.to_be_bytes());
        table.extend_from_slice(&12u32.to_be_bytes());
        table.extend_from_slice(&body);
        Ok(table)
    }

    fn build_post(&self, used: &BTreeSet<u16>) -> Res<Vec<u8>> {
        let standard = mac_names();
        let Some(names) = self.post_names.as_ref() else {
            let mut out = if self.post_header.len() >= 32 {
                self.post_header[..32].to_vec()
            } else {
                vec![0u8; 32]
            };
            out[..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
            return Ok(out);
        };
        let mut out = if self.post_header.len() >= 32 {
            self.post_header[..32].to_vec()
        } else {
            vec![0u8; 32]
        };
        out[..4].copy_from_slice(&0x0002_0000u32.to_be_bytes());
        out.extend_from_slice(&self.num_glyphs.to_be_bytes());
        let mut custom: Vec<Vec<u8>> = Vec::new();
        let mut custom_index: BTreeMap<Vec<u8>, u16> = BTreeMap::new();
        for gid in 0..self.num_glyphs {
            let name = if used.contains(&gid) {
                names
                    .get(gid as usize)
                    .and_then(|entry| entry.clone())
                    .filter(|name| {
                        !name.is_empty()
                            && name.len() <= 255
                            && name.iter().all(|&byte| (0x21..=0x7e).contains(&byte))
                    })
            } else {
                None
            };
            let index = if let Some(name) = name {
                if let Some(position) = standard.iter().position(|&std| std.as_bytes() == name) {
                    position as u16
                } else {
                    let next = *custom_index.entry(name.clone()).or_insert_with(|| {
                        let value = 258u16 + custom.len() as u16;
                        custom.push(name);
                        value
                    });
                    next
                }
            } else {
                0
            };
            out.extend_from_slice(&index.to_be_bytes());
        }
        for name in custom {
            out.push(name.len() as u8);
            out.extend_from_slice(&name);
        }
        Ok(out)
    }
}

fn build_maxp(
    num_glyphs: u16,
    max_points: u16,
    max_contours: u16,
    max_composite_points: u16,
    max_composite_contours: u16,
    max_components: u16,
    max_depth: u16,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(32);
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    out.extend_from_slice(&num_glyphs.to_be_bytes());
    for value in [
        max_points,
        max_contours,
        max_composite_points,
        max_composite_contours,
        1u16,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        max_components,
        max_depth,
    ] {
        out.extend_from_slice(&value.to_be_bytes());
    }
    out
}

fn table_checksum(bytes: &[u8]) -> u32 {
    let mut sum = 0u32;
    let mut index = 0usize;
    while index < bytes.len() {
        let b0 = bytes[index] as u32;
        let b1 = bytes.get(index + 1).copied().unwrap_or(0) as u32;
        let b2 = bytes.get(index + 2).copied().unwrap_or(0) as u32;
        let b3 = bytes.get(index + 3).copied().unwrap_or(0) as u32;
        sum = sum.wrapping_add((b0 << 24) | (b1 << 16) | (b2 << 8) | b3);
        index += 4;
    }
    sum
}

fn pad4(bytes: &mut Vec<u8>) {
    while bytes.len() % 4 != 0 {
        bytes.push(0);
    }
}

fn build_sfnt(mut tables: Vec<([u8; 4], Vec<u8>)>) -> Res<Vec<u8>> {
    tables.sort_by(|left, right| left.0.cmp(&right.0));
    let count = tables.len();
    if count == 0 || count > 512 {
        return fail(C::UnsupportedFont, "TrueType output table count is invalid");
    }
    let mut power = 1usize;
    let mut selector = 0u16;
    while power * 2 <= count {
        power *= 2;
        selector += 1;
    }
    let search_range = (power * 16) as u16;
    let range_shift = (count * 16 - power * 16) as u16;
    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    out.extend_from_slice(&(count as u16).to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&selector.to_be_bytes());
    out.extend_from_slice(&range_shift.to_be_bytes());
    let directory = out.len();
    out.resize(directory + count * 16, 0);
    let mut head_offset = None;
    for (index, (tag, data)) in tables.iter().enumerate() {
        let mut data = data.clone();
        if tag == b"head" && data.len() >= 12 {
            data[8..12].fill(0);
        }
        let offset = out.len();
        out.extend_from_slice(&data);
        pad4(&mut out);
        let record = directory + index * 16;
        out[record..record + 4].copy_from_slice(tag);
        out[record + 4..record + 8].copy_from_slice(&table_checksum(&data).to_be_bytes());
        out[record + 8..record + 12].copy_from_slice(&(offset as u32).to_be_bytes());
        out[record + 12..record + 16].copy_from_slice(&(data.len() as u32).to_be_bytes());
        if tag == b"head" {
            head_offset = Some(offset);
        }
    }
    let Some(head_offset) = head_offset else {
        return fail(C::UnsupportedFont, "TrueType output lacks head");
    };
    let adjustment = 0xB1B0_AFBAu32.wrapping_sub(table_checksum(&out));
    out[head_offset + 8..head_offset + 12].copy_from_slice(&adjustment.to_be_bytes());
    Ok(out)
}
