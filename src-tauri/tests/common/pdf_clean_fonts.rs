//! Made-up font programs and PDFs for the shared-font page-removal tests.
#![allow(dead_code)]

use crate::common::pdf_clean_fixtures::{
    add_helvetica, compressed_stream, escape_text, page_object, real, save, stream_text,
};
use crate::common::pdf_clean_fixtures_ui::CleanFixture;
use lopdf::{dictionary, Document, Object};

fn pad4(bytes: &mut Vec<u8>) {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
}

fn checksum(bytes: &[u8]) -> u32 {
    let mut sum = 0u32;
    let mut index = 0;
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

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_i16(out: &mut Vec<u8>, value: i16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn simple_glyph(points: &[(i16, i16)], instructions: &[u8]) -> Vec<u8> {
    let xs: Vec<i16> = points.iter().map(|point| point.0).collect();
    let ys: Vec<i16> = points.iter().map(|point| point.1).collect();
    let mut out = Vec::new();
    push_i16(&mut out, 1);
    push_i16(&mut out, *xs.iter().min().unwrap_or(&0));
    push_i16(&mut out, *ys.iter().min().unwrap_or(&0));
    push_i16(&mut out, *xs.iter().max().unwrap_or(&0));
    push_i16(&mut out, *ys.iter().max().unwrap_or(&0));
    push_u16(&mut out, (points.len() - 1) as u16);
    push_u16(&mut out, instructions.len() as u16);
    out.extend_from_slice(instructions);
    out.extend(std::iter::repeat_n(0x01, points.len()));
    let mut previous = 0i16;
    for &x in &xs {
        push_i16(&mut out, x - previous);
        previous = x;
    }
    let mut previous = 0i16;
    for &y in &ys {
        push_i16(&mut out, y - previous);
        previous = y;
    }
    while out.len() % 2 != 0 {
        out.push(0);
    }
    out
}

fn composite_glyph(component_gid: u16, instructions: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    push_i16(&mut out, -1);
    push_i16(&mut out, 50);
    push_i16(&mut out, 0);
    push_i16(&mut out, 600);
    push_i16(&mut out, 750);
    let flags = 0x0001u16 | 0x0002 | 0x0100;
    push_u16(&mut out, flags);
    push_u16(&mut out, component_gid);
    push_i16(&mut out, 100);
    push_i16(&mut out, 0);
    push_u16(&mut out, instructions.len() as u16);
    out.extend_from_slice(instructions);
    while out.len() % 2 != 0 {
        out.push(0);
    }
    out
}

fn cmap_format4(mapping: &[(u16, u16)]) -> Vec<u8> {
    let mut segments: Vec<(u16, u16, u16)> = mapping
        .iter()
        .map(|&(code, gid)| (code, code, (gid as i32 - code as i32) as u16))
        .collect();
    segments.push((0xFFFF, 0xFFFF, 1));
    let seg_count = segments.len() as u16;
    let mut seg_count_pow = 1u16;
    let mut selector = 0u16;
    while seg_count_pow * 2 <= seg_count {
        seg_count_pow *= 2;
        selector += 1;
    }
    let search_range = seg_count_pow * 2;
    let range_shift = seg_count * 2 - search_range;
    let length = 16 + 8 * seg_count;
    let mut out = Vec::new();
    push_u16(&mut out, 4);
    push_u16(&mut out, length);
    push_u16(&mut out, 0);
    push_u16(&mut out, seg_count * 2);
    push_u16(&mut out, search_range);
    push_u16(&mut out, selector);
    push_u16(&mut out, range_shift);
    for &(_, end, _) in &segments {
        push_u16(&mut out, end);
    }
    push_u16(&mut out, 0);
    for &(start, _, _) in &segments {
        push_u16(&mut out, start);
    }
    for &(_, _, delta) in &segments {
        push_u16(&mut out, delta);
    }
    for _ in &segments {
        push_u16(&mut out, 0);
    }
    out
}

fn cmap_table(mapping: &[(u16, u16)]) -> Vec<u8> {
    let subtable = cmap_format4(mapping);
    let mut out = Vec::new();
    push_u16(&mut out, 0);
    push_u16(&mut out, 1);
    push_u16(&mut out, 3);
    push_u16(&mut out, 1);
    push_u32(&mut out, 12);
    out.extend_from_slice(&subtable);
    out
}

fn post_format2(names: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    push_u32(&mut out, 0x0002_0000);
    push_u32(&mut out, 0);
    push_i16(&mut out, -100);
    push_i16(&mut out, 50);
    push_u32(&mut out, 0);
    push_u32(&mut out, 0);
    push_u32(&mut out, 0);
    push_u32(&mut out, 0);
    push_u32(&mut out, 0);
    push_u16(&mut out, names.len() as u16);
    for index in 0..names.len() {
        push_u16(&mut out, 258 + index as u16);
    }
    for name in names {
        out.push(name.len() as u8);
        out.extend_from_slice(name.as_bytes());
    }
    out
}

fn name_table(marker: &str) -> Vec<u8> {
    let mut text = Vec::new();
    for unit in "MadeUp Test Font".encode_utf16() {
        push_u16(&mut text, unit);
    }
    let mut extra = Vec::new();
    for unit in format!("MADEUP-NAME-{marker}").encode_utf16() {
        push_u16(&mut extra, unit);
    }
    let mut out = Vec::new();
    push_u16(&mut out, 0);
    push_u16(&mut out, 2);
    push_u16(&mut out, 6 + 24);
    push_u16(&mut out, 3);
    push_u16(&mut out, 1);
    push_u16(&mut out, 0x0409);
    push_u16(&mut out, 1);
    push_u16(&mut out, text.len() as u16);
    push_u16(&mut out, 0);
    push_u16(&mut out, 3);
    push_u16(&mut out, 1);
    push_u16(&mut out, 0x0409);
    push_u16(&mut out, 10);
    push_u16(&mut out, extra.len() as u16);
    push_u16(&mut out, text.len() as u16);
    out.extend_from_slice(&text);
    out.extend_from_slice(&extra);
    out
}

fn build_sfnt(tables: &mut [([u8; 4], Vec<u8>)]) -> Vec<u8> {
    tables.sort_by(|left, right| left.0.cmp(&right.0));
    let num_tables = tables.len() as u16;
    let mut entry_selector = 0u16;
    let mut search_range = 1u16;
    while search_range * 2 <= num_tables {
        search_range *= 2;
        entry_selector += 1;
    }
    search_range *= 16;
    let range_shift = num_tables * 16 - search_range;
    let mut out = Vec::new();
    push_u32(&mut out, 0x0001_0000);
    push_u16(&mut out, num_tables);
    push_u16(&mut out, search_range);
    push_u16(&mut out, entry_selector);
    push_u16(&mut out, range_shift);
    let directory_start = out.len();
    out.resize(directory_start + tables.len() * 16, 0);
    let mut head_offset = 0usize;
    for (index, (tag, data)) in tables.iter().enumerate() {
        let offset = out.len();
        out.extend_from_slice(data);
        pad4(&mut out);
        let record = directory_start + index * 16;
        out[record..record + 4].copy_from_slice(tag);
        let sum = checksum(data);
        out[record + 4..record + 8].copy_from_slice(&sum.to_be_bytes());
        out[record + 8..record + 12].copy_from_slice(&(offset as u32).to_be_bytes());
        out[record + 12..record + 16].copy_from_slice(&(data.len() as u32).to_be_bytes());
        if tag == b"head" {
            head_offset = offset;
        }
    }
    if head_offset != 0 {
        out[head_offset + 8..head_offset + 12].fill(0);
        let adjustment = 0xB1B0_AFBAu32.wrapping_sub(checksum(&out));
        out[head_offset + 8..head_offset + 12].copy_from_slice(&adjustment.to_be_bytes());
    }
    out
}

/// Builds a small invented TrueType font with six glyph slots:
/// 0 empty, 1 A, 2 B (removed-only), 3 C (composite using 4), 4 accent-only
/// component, 5 D (removed-only). The tables not on the subsetter's allowed
/// list and the removed glyph names carry `marker`.
pub fn test_truetype_font(marker: &str) -> Vec<u8> {
    let glyphs = vec![
        Vec::new(),
        simple_glyph(&[(100, 0), (500, 0), (300, 700)], &[]),
        simple_glyph(
            &[(80, 0), (520, 0), (520, 700), (80, 700)],
            marker.as_bytes(),
        ),
        composite_glyph(4, b"COMPOSITE-INSTRUCTIONS"),
        simple_glyph(&[(180, 520), (320, 520), (250, 700)], &[]),
        simple_glyph(&[(120, 80), (480, 80), (300, 620)], marker.as_bytes()),
    ];
    let mut glyf = Vec::new();
    let mut offsets = Vec::new();
    for glyph in &glyphs {
        offsets.push((glyf.len() as u32 / 2) as u16);
        glyf.extend_from_slice(glyph);
    }
    offsets.push((glyf.len() as u32 / 2) as u16);
    let mut loca = Vec::new();
    for offset in &offsets {
        push_u16(&mut loca, *offset);
    }
    let num_glyphs = glyphs.len() as u16;
    let metrics: [(u16, i16); 6] = [
        (500, 0),
        (600, 100),
        (610, 80),
        (620, 50),
        (630, 180),
        (640, 120),
    ];
    let mut hmtx = Vec::new();
    for (advance, lsb) in metrics {
        push_u16(&mut hmtx, advance);
        push_i16(&mut hmtx, lsb);
    }
    let mut maxp = Vec::new();
    push_u32(&mut maxp, 0x0001_0000);
    push_u16(&mut maxp, num_glyphs);
    for value in [24u16, 4, 24, 4, 2, 0, 0, 0, 0, 64, 64, 2, 2] {
        push_u16(&mut maxp, value);
    }
    let mut head = Vec::new();
    push_u32(&mut head, 0x0001_0000);
    push_u32(&mut head, 0x0001_0000);
    push_u32(&mut head, 0);
    push_u32(&mut head, 0x5F0F_3CF5);
    push_u16(&mut head, 0);
    push_u16(&mut head, 1000);
    push_u32(&mut head, 0);
    push_u32(&mut head, 0);
    push_u32(&mut head, 0);
    push_u32(&mut head, 0);
    for value in [50i16, 0, 620, 750, 0, 8, 2] {
        push_i16(&mut head, value);
    }
    push_i16(&mut head, 0);
    push_i16(&mut head, 0);
    let mut hhea = Vec::new();
    push_u32(&mut hhea, 0x0001_0000);
    push_i16(&mut hhea, 800);
    push_i16(&mut hhea, -200);
    push_i16(&mut hhea, 0);
    push_u16(&mut hhea, 640);
    push_i16(&mut hhea, 0);
    push_i16(&mut hhea, 0);
    push_i16(&mut hhea, 620);
    push_i16(&mut hhea, 1);
    push_i16(&mut hhea, 0);
    push_i16(&mut hhea, 0);
    for _ in 0..4 {
        push_i16(&mut hhea, 0);
    }
    push_i16(&mut hhea, 0);
    push_u16(&mut hhea, num_glyphs);
    let names = [
        ".notdef".to_string(),
        "A".to_string(),
        format!("{marker}B"),
        "C".to_string(),
        "accentOnly".to_string(),
        format!("{marker}D"),
    ];
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut tables = vec![
        (*b"glyf", glyf),
        (*b"loca", loca),
        (*b"hmtx", hmtx),
        (*b"maxp", maxp),
        (*b"head", head),
        (*b"hhea", hhea),
        (
            *b"cmap",
            cmap_table(&[(0x41, 1), (0x42, 2), (0x43, 3), (0x44, 5)]),
        ),
        (*b"post", post_format2(&name_refs)),
        (*b"name", name_table(marker)),
        (*b"JUNK", marker.as_bytes().to_vec()),
        (*b"cvt ", vec![0, 0, 0, 0]),
        (*b"fpgm", Vec::new()),
        (*b"prep", Vec::new()),
    ];
    build_sfnt(&mut tables)
}

fn to_unicode_for(entries: &[(u16, u16)]) -> Vec<u8> {
    let mut out = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n",
    );
    let max_bytes = if entries.iter().any(|&(code, _)| code > 255) {
        2
    } else {
        1
    };
    if max_bytes == 1 {
        out.push_str("<00> <FF>\nendcodespacerange\n");
    } else {
        out.push_str("<0000> <FFFF>\nendcodespacerange\n");
    }
    out.push_str(&format!("{} beginbfchar\n", entries.len()));
    for &(code, unicode) in entries {
        if max_bytes == 1 {
            out.push_str(&format!("<{code:02X}> <{unicode:04X}>\n"));
        } else {
            out.push_str(&format!("<{code:04X}> <{unicode:04X}>\n"));
        }
    }
    out.push_str("endbfchar\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out.into_bytes()
}

fn unicode_stream(doc: &mut Document, entries: &[(u16, u16)]) -> Object {
    doc.add_object(stream_text(
        &String::from_utf8(to_unicode_for(entries)).expect("cmap text"),
    ))
    .into()
}

fn simple_truetype_font(doc: &mut Document, ttf: &[u8], base_name: &str) -> Object {
    let font_file = doc.add_object(compressed_stream(ttf));
    let descriptor = doc.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => base_name,
        "Flags" => 32,
        "FontBBox" => vec![real(0.0), real(0.0), real(640.0), real(750.0)],
        "ItalicAngle" => 0,
        "Ascent" => 800,
        "Descent" => -200,
        "CapHeight" => 700,
        "StemV" => 80,
        "FontFile2" => font_file,
    });
    let encoding = dictionary! {
        "Type" => "Encoding",
        "Differences" => vec![
            Object::Integer(1),
            Object::Name(b"A".to_vec()),
            Object::Name(b"B".to_vec()),
            Object::Name(b"C".to_vec()),
            Object::Name(b"D".to_vec()),
        ],
    };
    let to_unicode = unicode_stream(doc, &[(1, 0x41), (2, 0x42), (3, 0x43), (4, 0x44)]);
    Object::Reference(doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "TrueType",
        "BaseFont" => base_name,
        "FirstChar" => 1,
        "LastChar" => 4,
        "Widths" => vec![600.into(), 610.into(), 620.into(), 640.into()],
        "Encoding" => encoding,
        "FontDescriptor" => descriptor,
        "ToUnicode" => to_unicode,
    }))
}

/// Three pages share a valid embedded TrueType font. Page 0 shows A and C,
/// page 1 shows the removed-only B and D, page 2 shows A again.
pub fn build_shared_truetype_fixture() -> CleanFixture {
    let marker = "REMOVED-TTF-TABLE-MARK";
    let ttf = test_truetype_font(marker);
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let helvetica = add_helvetica(&mut doc);
    let shared = simple_truetype_font(&mut doc, &ttf, "AAAAAA+MadeUpSharedTrueType");
    let mut kids = Vec::new();
    let contents = [
        ("BT /F1 12 Tf 48 760 Td (KEEP-TTF-PAGE-ZERO) Tj ET\nBT /FS 24 Tf 48 700 Td <0103> Tj ET", true),
        ("BT /F1 12 Tf 48 760 Td (REMOVED-TTF-PAGE-ONE) Tj ET\nBT /FS 24 Tf 48 700 Td <0204> Tj ET", false),
        ("BT /F1 12 Tf 48 760 Td (KEEP-TTF-PAGE-TWO) Tj ET\nBT /FS 24 Tf 48 700 Td <01> Tj ET", true),
    ];
    for (text, _) in contents {
        let content = doc.add_object(stream_text(text));
        let page = doc.add_object(page_object(
            pages_id,
            Some(
                dictionary! {
                    "Font" => dictionary! { "F1" => helvetica, "FS" => shared.clone() },
                }
                .into(),
            ),
            Object::Reference(content),
            None,
        ));
        kids.push(Object::Reference(page));
    }
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 3 }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    CleanFixture {
        source: save(&mut doc),
        keep: vec![0, 2],
        removed_markers: vec![marker, "REMOVED-TTF-PAGE-ONE", "COMPOSITE-INSTRUCTIONS"],
        kept_markers: vec!["KEEP-TTF-PAGE-ZERO", "KEEP-TTF-PAGE-TWO"],
    }
}

/// One shared Type 3 font with three glyph procedures; page 1 uses only the
/// middle glyph and is removed, while pages 0 and 2 keep the other two.
pub fn build_shared_type3_fixture() -> CleanFixture {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let helvetica = add_helvetica(&mut doc);
    let keep_image = doc.add_object(crate::common::pdf_clean_fixtures::marker_image(
        "TYPE3-KEEP-IMAGE-MARK",
        8,
        8,
    ));
    let removed_image = doc.add_object(crate::common::pdf_clean_fixtures::marker_image(
        "TYPE3-REMOVED-IMAGE-MARK",
        8,
        8,
    ));
    let proc_a = doc.add_object(stream_text(
        "% TYPE3-GLYPH-A-MARK\n600 0 0 0 600 700 d1 0 0.5 1 rg 60 60 480 580 re f",
    ));
    let proc_b = doc.add_object(stream_text(
        "% TYPE3-GLYPH-B-REMOVED-MARK\n700 0 0 0 700 700 d1 1 0 0 rg 60 60 580 580 re f",
    ));
    let proc_c = doc.add_object(stream_text(
        "% TYPE3-GLYPH-C-MARK\n500 0 0 0 500 700 d1 0 0.7 0 rg 60 60 380 580 re f",
    ));
    let cmap = doc.add_object(stream_text(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /MadeUp def\n/CMapType 2 def\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n\
         3 beginbfchar\n<01> <0041>\n<02> <0042>\n<03> <0043>\nendbfchar\nendcmap\n\
         CMapName currentdict /CMap defineresource pop\nend\nend\n",
    ));
    let shared = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type3",
        "FontBBox" => vec![real(0.0), real(0.0), real(700.0), real(700.0)],
        "FontMatrix" => vec![real(0.001), real(0.0), real(0.0), real(0.001), real(0.0), real(0.0)],
        "CharProcs" => dictionary! { "ga" => proc_a, "gb" => proc_b, "gc" => proc_c },
        "Encoding" => dictionary! {
            "Type" => "Encoding",
            "Differences" => vec![
                Object::Integer(1),
                Object::Name(b"ga".to_vec()),
                Object::Name(b"gb".to_vec()),
                Object::Name(b"gc".to_vec()),
            ],
        },
        "FirstChar" => 1,
        "LastChar" => 3,
        "Widths" => vec![600.into(), 700.into(), 500.into()],
        "Resources" => dictionary! {
            "XObject" => dictionary! {
                "KeepImage" => keep_image,
                "RemovedImage" => removed_image,
            },
        },
        "ToUnicode" => cmap,
    });
    let mut kids = Vec::new();
    let contents = [
        ("BT /F1 12 Tf 48 760 Td (KEEP-TYPE3-PAGE-ZERO) Tj ET\nBT /T3 30 Tf 48 700 Td <0103> Tj ET", true),
        ("BT /F1 12 Tf 48 760 Td (REMOVED-TYPE3-PAGE-ONE) Tj ET\nBT /T3 30 Tf 48 700 Td <02> Tj ET", false),
        ("BT /F1 12 Tf 48 760 Td (KEEP-TYPE3-PAGE-TWO) Tj ET\nBT /T3 30 Tf 48 700 Td <01> Tj ET", true),
    ];
    for (text, _) in contents {
        let content = doc.add_object(stream_text(text));
        let page = doc.add_object(page_object(
            pages_id,
            Some(
                dictionary! {
                    "Font" => dictionary! { "F1" => helvetica, "T3" => shared },
                }
                .into(),
            ),
            Object::Reference(content),
            None,
        ));
        kids.push(Object::Reference(page));
    }
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 3 }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    CleanFixture {
        source: save(&mut doc),
        keep: vec![0, 2],
        removed_markers: vec![
            "TYPE3-GLYPH-B-REMOVED-MARK",
            "TYPE3-REMOVED-IMAGE-MARK",
            "REMOVED-TYPE3-PAGE-ONE",
        ],
        kept_markers: vec![
            "TYPE3-GLYPH-A-MARK",
            "TYPE3-GLYPH-C-MARK",
            "KEEP-TYPE3-PAGE-ZERO",
            "KEEP-TYPE3-PAGE-TWO",
        ],
    }
}

/// A shared font that is not embedded: its Encoding Differences, Widths and
/// ToUnicode still name codes used only by the removed page.
pub fn build_shared_nonembedded_font_fixture() -> CleanFixture {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let cmap = doc.add_object(stream_text(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /MadeUp def\n/CMapType 2 def\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n\
         4 beginbfchar\n<41> <0041>\n<42> <0042>\n<43> <0043>\n<44> <0044>\nendbfchar\n\
         endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n",
    ));
    let shared = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "MadeUpUnembeddedSans",
        "FirstChar" => 65,
        "LastChar" => 68,
        "Widths" => vec![500.into(), 510.into(), 520.into(), 530.into()],
        "Encoding" => dictionary! {
            "Type" => "Encoding",
            "BaseEncoding" => "WinAnsiEncoding",
            "Differences" => vec![
                Object::Integer(65),
                Object::Name(b"A".to_vec()),
                Object::Name(b"B".to_vec()),
                Object::Name(b"C".to_vec()),
                Object::Name(b"D".to_vec()),
            ],
        },
        "ToUnicode" => cmap,
    });
    let mut kids = Vec::new();
    let contents = [
        ("BT /FS 20 Tf 48 720 Td (AB) Tj ET\nBT /F1 12 Tf 48 760 Td (KEEP-UNEMBEDDED-PAGE-ZERO) Tj ET", true),
        ("BT /FS 20 Tf 48 720 Td (CD) Tj ET\nBT /F1 12 Tf 48 760 Td (REMOVED-UNEMBEDDED-PAGE-ONE) Tj ET", false),
    ];
    for (text, _) in contents {
        let helvetica = add_helvetica(&mut doc);
        let content = doc.add_object(stream_text(text));
        let page = doc.add_object(page_object(
            pages_id,
            Some(
                dictionary! {
                    "Font" => dictionary! { "F1" => helvetica, "FS" => shared },
                }
                .into(),
            ),
            Object::Reference(content),
            None,
        ));
        kids.push(Object::Reference(page));
    }
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    CleanFixture {
        source: save(&mut doc),
        keep: vec![0],
        removed_markers: vec!["REMOVED-UNEMBEDDED-PAGE-ONE"],
        kept_markers: vec!["KEEP-UNEMBEDDED-PAGE-ZERO"],
    }
}

pub fn build_cff_font_fixture() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_file = doc.add_object(compressed_stream(b"CFF-PROGRAM-MARK"));
    let descriptor = doc.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => "AAAAAA+MadeUpCff",
        "Flags" => 32,
        "FontBBox" => vec![0.into(), 0.into(), 1000.into(), 1000.into()],
        "ItalicAngle" => 0,
        "Ascent" => 800,
        "Descent" => -200,
        "CapHeight" => 700,
        "StemV" => 80,
        "FontFile3" => font_file,
    });
    let font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "AAAAAA+MadeUpCff",
        "FirstChar" => 65,
        "LastChar" => 65,
        "Widths" => vec![500.into()],
        "FontDescriptor" => descriptor,
    });
    let content = doc.add_object(stream_text("BT /F1 20 Tf 48 700 Td (A) Tj ET"));
    let page = doc.add_object(page_object(
        pages_id,
        Some(dictionary! { "Font" => dictionary! { "F1" => font } }.into()),
        Object::Reference(content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 }
            .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

pub fn build_type1_font_fixture() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_file = doc.add_object(compressed_stream(b"TYPE1-PROGRAM-MARK"));
    let descriptor = doc.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => "AAAAAA+MadeUpType1",
        "Flags" => 32,
        "FontBBox" => vec![0.into(), real(0.0), 1000.into(), 1000.into()],
        "ItalicAngle" => 0,
        "Ascent" => 800,
        "Descent" => -200,
        "CapHeight" => 700,
        "StemV" => 80,
        "FontFile" => font_file,
    });
    let font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "AAAAAA+MadeUpType1",
        "FirstChar" => 65,
        "LastChar" => 65,
        "Widths" => vec![500.into()],
        "FontDescriptor" => descriptor,
    });
    let content = doc.add_object(stream_text("BT /F1 20 Tf 48 700 Td (A) Tj ET"));
    let page = doc.add_object(page_object(
        pages_id,
        Some(dictionary! { "Font" => dictionary! { "F1" => font } }.into()),
        Object::Reference(content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 }
            .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

/// Type0/CIDFontType2 with an embedded one-byte CMap and a CIDToGIDMap
/// stream mapping CIDs 1..4 to glyphs A, B, C composite, D.
pub fn build_shared_type0_stream_fixture() -> CleanFixture {
    let marker = "REMOVED-TYPE0-TTF-MARK";
    let ttf = test_truetype_font(marker);
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let helvetica = add_helvetica(&mut doc);
    let font_file = doc.add_object(compressed_stream(&ttf));
    let descriptor = doc.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => "AAAAAA+MadeUpType0",
        "Flags" => 32,
        "FontBBox" => vec![real(0.0), real(0.0), real(650.0), real(750.0)],
        "ItalicAngle" => 0,
        "Ascent" => 800,
        "Descent" => -200,
        "CapHeight" => 700,
        "StemV" => 80,
        "FontFile2" => font_file,
    });
    let cmap_bytes = b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
        /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> def\n\
        /CMapName /MadeUpCodeMap def\n/CMapType 1 def\n\
        1 begincodespacerange\n<00> <FF>\nendcodespacerange\n\
        1 begincidrange\n<01> <04> 1\nendcidrange\n\
        endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
    let encoding = doc.add_object(stream_text(std::str::from_utf8(cmap_bytes).unwrap()));
    let mut cid_map = vec![0u8; 10];
    for (cid, gid) in [(1u16, 1u16), (2, 2), (3, 3), (4, 5)] {
        cid_map[cid as usize * 2] = (gid >> 8) as u8;
        cid_map[cid as usize * 2 + 1] = gid as u8;
    }
    let cid_to_gid = doc.add_object(compressed_stream(&cid_map));
    let descendant = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "CIDFontType2",
        "BaseFont" => "AAAAAA+MadeUpType0",
        "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"), "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
        "FontDescriptor" => descriptor,
        "CIDToGIDMap" => cid_to_gid,
        "DW" => 1000,
        "W" => vec![1.into(), vec![600.into(), 610.into(), 620.into(), 640.into()].into()],
    });
    let to_unicode = unicode_stream(&mut doc, &[(1, 0x41), (2, 0x42), (3, 0x43), (4, 0x44)]);
    let font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type0",
        "BaseFont" => "AAAAAA+MadeUpType0",
        "Encoding" => encoding,
        "DescendantFonts" => vec![Object::Reference(descendant)],
        "ToUnicode" => to_unicode,
    });
    let mut kids = Vec::new();
    let contents = [
        ("BT /F1 12 Tf 48 760 Td (KEEP-TYPE0-PAGE-ZERO) Tj ET\nBT /FS 24 Tf 48 700 Td <0103> Tj ET", true),
        ("BT /F1 12 Tf 48 760 Td (REMOVED-TYPE0-PAGE-ONE) Tj ET\nBT /FS 24 Tf 48 700 Td <0204> Tj ET", false),
    ];
    for (text, _) in contents {
        let content = doc.add_object(stream_text(text));
        let page = doc.add_object(page_object(
            pages_id,
            Some(
                dictionary! {
                    "Font" => dictionary! { "F1" => helvetica, "FS" => font },
                }
                .into(),
            ),
            Object::Reference(content),
            None,
        ));
        kids.push(Object::Reference(page));
    }
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    CleanFixture {
        source: save(&mut doc),
        keep: vec![0],
        removed_markers: vec![marker, "REMOVED-TYPE0-PAGE-ONE", "COMPOSITE-INSTRUCTIONS"],
        kept_markers: vec!["KEEP-TYPE0-PAGE-ZERO"],
    }
}

pub fn escape_helvetica_text(text: &str) -> String {
    escape_text(text)
}

fn simple_truetype_font_marked(
    doc: &mut Document,
    ttf: &[u8],
    base_name: &str,
    to_unicode_mark: &str,
) -> Object {
    let font_file = doc.add_object(compressed_stream(ttf));
    let descriptor = doc.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => base_name,
        "Flags" => 32,
        "FontBBox" => vec![real(0.0), real(0.0), real(640.0), real(750.0)],
        "ItalicAngle" => 0,
        "Ascent" => 800,
        "Descent" => -200,
        "CapHeight" => 700,
        "StemV" => 80,
        "FontFile2" => font_file,
    });
    let encoding = dictionary! {
        "Type" => "Encoding",
        "Differences" => vec![
            Object::Integer(1),
            Object::Name(b"A".to_vec()),
            Object::Name(b"B".to_vec()),
            Object::Name(b"C".to_vec()),
            Object::Name(b"D".to_vec()),
        ],
    };
    let mut cmap = format!("% {to_unicode_mark}\n").into_bytes();
    cmap.extend_from_slice(&to_unicode_for(&[
        (1, 0x41),
        (2, 0x42),
        (3, 0x43),
        (4, 0x44),
    ]));
    let to_unicode = doc.add_object(stream_text(
        std::str::from_utf8(&cmap).expect("made-up cmap is text"),
    ));
    Object::Reference(doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "TrueType",
        "BaseFont" => base_name,
        "FirstChar" => 1,
        "LastChar" => 4,
        "Widths" => vec![600.into(), 610.into(), 620.into(), 640.into()],
        "Encoding" => encoding,
        "FontDescriptor" => descriptor,
        "ToUnicode" => to_unicode,
    }))
}

fn pdf_utf16_bytes(text: &str, little_endian: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + text.len() * 2);
    if little_endian {
        out.extend_from_slice(&[0xff, 0xfe]);
    } else {
        out.extend_from_slice(&[0xfe, 0xff]);
    }
    for unit in text.encode_utf16() {
        if little_endian {
            out.extend_from_slice(&unit.to_le_bytes());
        } else {
            out.extend_from_slice(&unit.to_be_bytes());
        }
    }
    out
}

fn hex_ascii(text: &str) -> String {
    text.bytes().map(|byte| format!("{byte:02X}")).collect()
}

/// Three pages share one whole embedded TrueType font. Kept pages 0 and 2 use
/// the font and Helvetica. Removed page 1 holds words in raw, compressed,
/// hex-encoded and UTF-16 annotations, a picture, and notes. The shared font's
/// own ToUnicode and glyph-name markers are part of the font and must stay.
pub fn build_shared_truetype_removed_encodings_fixture() -> CleanFixture {
    let font_mark = "SHARED-FONT-INTERNAL-MARK";
    let ttf = test_truetype_font(font_mark);
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let helvetica = add_helvetica(&mut doc);
    let shared = simple_truetype_font_marked(
        &mut doc,
        &ttf,
        "AAAAAA+MadeUpWholeShared",
        "SHARED-FONT-TOUNICODE-MARK",
    );
    let removed_picture = doc.add_object(crate::common::pdf_clean_fixtures::marker_image(
        "REMOVED-PICTURE-IMAGE-MARK",
        12,
        12,
    ));
    let removed_resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => helvetica, "FS" => shared.clone() },
        "XObject" => dictionary! { "ImRemoved" => removed_picture },
    });

    let mut kids = Vec::new();
    for index in 0..3usize {
        let page = if index == 1 {
            let raw_content = format!(
                "BT /F1 12 Tf 48 760 Td (REMOVED-RAW-TEXT-MARK) Tj ET\n\
                 BT /F1 12 Tf 48 730 Td <{}> Tj ET\n\
                 q 20 0 0 20 20 20 cm /ImRemoved Do Q\n\
                 BT /FS 24 Tf 48 680 Td <0204> Tj ET",
                hex_ascii("REMOVED-HEX-TEXT-MARK")
            );
            let packed_content = "BT /F1 12 Tf 48 650 Td (REMOVED-PACKED-TEXT-MARK) Tj ET";
            let raw_id = doc.add_object(stream_text(&raw_content));
            let packed_id = doc.add_object(compressed_stream(packed_content.as_bytes()));
            let notes = vec![
                Object::Reference(doc.add_object(dictionary! {
                    "Type" => "Annot",
                    "Subtype" => "Text",
                    "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
                    "T" => Object::string_literal("REMOVED-NOTE-TITLE-MARK"),
                    "Contents" => Object::string_literal("REMOVED-ASCII-NOTE-MARK"),
                })),
                Object::Reference(doc.add_object(dictionary! {
                    "Type" => "Annot",
                    "Subtype" => "Text",
                    "Rect" => vec![40.into(), 10.into(), 60.into(), 30.into()],
                    "Contents" => Object::string_literal(pdf_utf16_bytes("REMOVED-UTF16BE-NOTE-MARK", false)),
                })),
                Object::Reference(doc.add_object(dictionary! {
                    "Type" => "Annot",
                    "Subtype" => "Text",
                    "Rect" => vec![70.into(), 10.into(), 90.into(), 30.into()],
                    "Contents" => Object::String(
                        pdf_utf16_bytes("REMOVED-UTF16LE-NOTE-MARK", true),
                        lopdf::StringFormat::Hexadecimal,
                    ),
                })),
            ];
            let mut page = page_object(
                pages_id,
                Some(Object::Reference(removed_resources)),
                Object::Array(vec![
                    Object::Reference(raw_id),
                    Object::Reference(packed_id),
                ]),
                Some(notes),
            );
            page.set(
                "Contents",
                Object::Array(vec![
                    Object::Reference(raw_id),
                    Object::Reference(packed_id),
                ]),
            );
            page
        } else {
            let name = if index == 0 {
                "KEEP-FONT-PAGE-ZERO"
            } else {
                "KEEP-FONT-PAGE-TWO"
            };
            let glyphs = if index == 0 { "<0103>" } else { "<01>" };
            let content = doc.add_object(stream_text(&format!(
                "BT /F1 12 Tf 48 760 Td ({name}) Tj ET\n\
                 BT /FS 24 Tf 48 700 Td {glyphs} Tj ET"
            )));
            page_object(
                pages_id,
                Some(
                    dictionary! {
                        "Font" => dictionary! { "F1" => helvetica, "FS" => shared.clone() },
                    }
                    .into(),
                ),
                Object::Reference(content),
                None,
            )
        };
        kids.push(Object::Reference(doc.add_object(page)));
    }
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 3 }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    CleanFixture {
        source: save(&mut doc),
        keep: vec![0, 2],
        removed_markers: vec![
            "REMOVED-RAW-TEXT-MARK",
            "REMOVED-PACKED-TEXT-MARK",
            "REMOVED-HEX-TEXT-MARK",
            "REMOVED-PICTURE-IMAGE-MARK",
            "REMOVED-ASCII-NOTE-MARK",
            "REMOVED-NOTE-TITLE-MARK",
            "REMOVED-UTF16BE-NOTE-MARK",
            "REMOVED-UTF16LE-NOTE-MARK",
        ],
        kept_markers: vec![
            "KEEP-FONT-PAGE-ZERO",
            "KEEP-FONT-PAGE-TWO",
            "SHARED-FONT-INTERNAL-MARK",
            "SHARED-FONT-TOUNICODE-MARK",
        ],
    }
}

/// The removed page lists the shared embedded font in its resources but does
/// not select it with Tf, so the font is not really shared with that page.
pub fn build_font_listed_but_unused_on_removed_fixture() -> CleanFixture {
    let ttf = test_truetype_font("KEPT-FONT-INTERNAL-MARK");
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let helvetica = add_helvetica(&mut doc);
    let shared = simple_truetype_font_marked(
        &mut doc,
        &ttf,
        "AAAAAA+MadeUpListedOnly",
        "KEPT-FONT-TOUNICODE-MARK",
    );
    let kept_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 48 760 Td (KEPT-LISTED-FONT-PAGE) Tj ET\n\
         BT /FS 24 Tf 48 700 Td <01> Tj ET",
    ));
    let removed_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 48 760 Td (REMOVED-LISTED-FONT-PAGE) Tj ET",
    ));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => helvetica, "FS" => shared },
    });
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(kept_content),
        None,
    ));
    let removed_page = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(removed_content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(kept_page), Object::Reference(removed_page)],
            "Count" => 2,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    CleanFixture {
        source: save(&mut doc),
        keep: vec![0],
        removed_markers: vec!["REMOVED-LISTED-FONT-PAGE"],
        kept_markers: vec!["KEPT-LISTED-FONT-PAGE"],
    }
}
