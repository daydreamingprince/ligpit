//! Shared-font and everyday-PDF page-removal tests for q103b.

mod common;

use common::pdf_clean_fonts::*;
use common::pdf_clean_fixtures_ui::CleanFixture;
use common::pdf_clean_support::{
    assert_kept_pages_render_same, marker_places, marker_places_many, pdfium_page_texts,
};
use ligpit_lib::pdf::clean::{clean_pdf, CleanRefusalCode};
use lopdf::{Document, LoadOptions, Object};

const BROWSER_PLEX: &[u8] = include_bytes!("fixtures/pdf/browser-plex.pdf");

fn strict_doc(bytes: &[u8]) -> Document {
    Document::load_mem_with_options(
        bytes,
        LoadOptions {
            strict: true,
            ..LoadOptions::default()
        },
    )
    .expect("finished PDF loads strictly")
}

fn assert_clean_fixture_behavior(fixture: &CleanFixture, label: &str) -> Vec<u8> {
    let source_texts = pdfium_page_texts(&fixture.source);
    let output = clean_pdf(&fixture.source, &fixture.keep).expect("fixture cleans");
    let places = marker_places_many(&output, &fixture.removed_markers);
    for (marker, found) in fixture.removed_markers.iter().zip(places) {
        assert!(
            found.is_empty(),
            "{label}: removed marker {marker} appears in {found:?}"
        );
    }
    let places = marker_places_many(&output, &fixture.kept_markers);
    for (marker, found) in fixture.kept_markers.iter().zip(places) {
        assert!(
            !found.is_empty(),
            "{label}: kept marker {marker} is missing"
        );
    }
    let output_texts = pdfium_page_texts(&output);
    assert_eq!(output_texts.len(), fixture.keep.len(), "{label}: text pages");
    for (new_index, &source_index) in fixture.keep.iter().enumerate() {
        assert_eq!(
            output_texts[new_index], source_texts[source_index],
            "{label}: selectable text of kept page {new_index}"
        );
    }
    assert_kept_pages_render_same(&fixture.source, &fixture.keep, &output, label);
    assert_eq!(strict_doc(&output).get_pages().len(), fixture.keep.len());
    output
}

fn resolve_dict<'a>(doc: &'a Document, object: &'a Object) -> &'a lopdf::Dictionary {
    match object {
        Object::Reference(id) => doc
            .get_object(*id)
            .expect("object resolves")
            .as_dict()
            .expect("dictionary"),
        other => other.as_dict().expect("dictionary"),
    }
}

fn font_stream(doc: &Document, font: &Object, key: &[u8]) -> Vec<u8> {
    let dict = resolve_dict(doc, font);
    let value = if let Ok(value) = dict.get(key) {
        value.clone()
    } else if let Ok(descriptor) = dict.get(b"FontDescriptor") {
        resolve_dict(doc, descriptor)
            .get(key)
            .expect("descriptor key")
            .clone()
    } else if let Ok(descendants) = dict.get(b"DescendantFonts") {
        let descendant = resolve_dict(doc, &descendants.as_array().expect("descendants")[0]);
        let descriptor = descendant
            .get(b"FontDescriptor")
            .expect("descendant descriptor");
        resolve_dict(doc, descriptor)
            .get(key)
            .expect("descendant descriptor key")
            .clone()
    } else {
        panic!("font key");
    };
    let stream = match &value {
        Object::Reference(id) => doc.get_object(*id).expect("font stream resolves"),
        other => other,
    };
    stream
        .as_stream()
        .expect("font stream")
        .decompressed_content()
        .expect("font stream decodes")
}

fn page_font(doc: &Document, page_index: usize, resource_name: &[u8]) -> Object {
    let pages = doc.get_pages();
    let page_id = *pages
        .get(&((page_index + 1) as u32))
        .expect("output page exists");
    let page = doc.get_dictionary(page_id).expect("page dictionary");
    let resources = match page.get(b"Resources").expect("page resources") {
        Object::Reference(id) => doc.get_dictionary(*id).expect("resources resolve"),
        Object::Dictionary(dict) => dict,
        _ => panic!("resources dictionary"),
    };
    let fonts = match resources.get(b"Font").expect("Font resource") {
        Object::Reference(id) => doc.get_dictionary(*id).expect("fonts resolve"),
        Object::Dictionary(dict) => dict,
        _ => panic!("fonts dictionary"),
    };
    fonts.get(resource_name).expect("font resource").clone()
}

fn ttf_table_names(ttf: &[u8]) -> Vec<String> {
    let count = u16::from_be_bytes([ttf[4], ttf[5]]) as usize;
    let mut names = Vec::new();
    for index in 0..count {
        let start = 12 + index * 16;
        names.push(String::from_utf8_lossy(&ttf[start..start + 4]).into_owned());
    }
    names.sort();
    names
}

fn ttf_has_outline(ttf: &[u8], gid: usize) -> bool {
    let count = u16::from_be_bytes([ttf[4], ttf[5]]) as usize;
    let mut tables = std::collections::BTreeMap::new();
    for index in 0..count {
        let start = 12 + index * 16;
        let tag = String::from_utf8_lossy(&ttf[start..start + 4]).into_owned();
        let offset = u32::from_be_bytes(ttf[start + 8..start + 12].try_into().unwrap()) as usize;
        let length = u32::from_be_bytes(ttf[start + 12..start + 16].try_into().unwrap()) as usize;
        tables.insert(tag, (offset, length));
    }
    let head = tables["head"].0;
    let format = i16::from_be_bytes([ttf[head + 50], ttf[head + 51]]);
    let loca = tables["loca"].0;
    let offsets = |index: usize| -> usize {
        if format == 0 {
            u16::from_be_bytes([ttf[loca + index * 2], ttf[loca + index * 2 + 1]]) as usize * 2
        } else {
            u32::from_be_bytes(
                ttf[loca + index * 4..loca + index * 4 + 4]
                    .try_into()
                    .unwrap(),
            ) as usize
        }
    };
    offsets(gid + 1) > offsets(gid)
}

#[test]
fn browser_plex_keeps_requested_pages_and_removes_removed_words() {
    let source_texts = pdfium_page_texts(BROWSER_PLEX);
    assert_eq!(source_texts.len(), 3, "browser fixture has three pages");
    assert!(source_texts[0].contains("Invoice"), "source page 1 text");
    assert!(source_texts[1].contains("Quillon"), "source page 2 text");
    assert!(source_texts[2].contains("Warranty"), "source page 3 text");

    let mut exclusive: Vec<char> = source_texts[1]
        .chars()
        .filter(|ch| ch.is_ascii_alphabetic())
        .filter(|ch| !source_texts[0].contains(*ch) && !source_texts[2].contains(*ch))
        .collect();
    exclusive.sort();
    exclusive.dedup();
    assert!(
        !exclusive.is_empty(),
        "page 2 has letters used only there: {exclusive:?}"
    );

    for keep in [vec![0usize, 2], vec![0], vec![1]] {
        let output = clean_pdf(BROWSER_PLEX, &keep).expect("browser fixture cleans");
        let texts = pdfium_page_texts(&output);
        assert_eq!(texts.len(), keep.len());
        let combined = texts.join("\n");
        let page1_kept = keep.contains(&0);
        let page2_kept = keep.contains(&1);
        let page3_kept = keep.contains(&2);
        if page1_kept {
            assert!(combined.contains("Invoice"));
            assert!(combined.contains("Kestrel"));
        } else {
            for word in ["Invoice", "Kestrel", "Flour", "sugar", "4,310.75"] {
                assert!(!combined.contains(word), "removed page 1 word {word}");
            }
        }
        if page2_kept {
            assert!(combined.contains("Quillon"));
            assert!(combined.contains("Vexbury"));
            assert!(combined.contains("7730"));
        } else {
            for word in ["Quillon", "Vexbury", "7730", "1185", "identity"] {
                let places = marker_places(&output, word);
                assert!(
                    places.is_empty(),
                    "removed page 2 word {word} found in {places:?}"
                );
            }
        }
        if page3_kept {
            assert!(combined.contains("Warranty"));
            assert!(combined.contains("Good for 24 months"));
        } else {
            for word in ["Warranty", "months", "kettle"] {
                assert!(!combined.contains(word), "removed page 3 word {word}");
            }
        }
        if !page2_kept {
            for &letter in &exclusive {
                assert!(
                    !combined.contains(letter),
                    "page-2-only letter {letter:?} appears after removal"
                );
            }
        }
        let source_kept_texts: Vec<String> = keep
            .iter()
            .map(|&index| source_texts[index].clone())
            .collect();
        assert_eq!(texts, source_kept_texts, "kept selectable text for {keep:?}");
        assert_kept_pages_render_same(BROWSER_PLEX, &keep, &output, "browser plex");
        assert_eq!(strict_doc(&output).get_pages().len(), keep.len());
    }
}

#[test]
fn shared_truetype_font_subsets_used_glyphs_and_removed_tables() {
    let fixture = build_shared_truetype_fixture();
    let output = assert_clean_fixture_behavior(&fixture, "shared truetype");

    let doc = strict_doc(&output);
    let font = page_font(&doc, 0, b"FS");
    let ttf = font_stream(&doc, &font, b"FontFile2");
    assert!(
        marker_places(&output, "REMOVED-TTF-TABLE-MARK").is_empty(),
        "removed-only table marker survives"
    );
    assert!(
        marker_places(&output, "COMPOSITE-INSTRUCTIONS").is_empty(),
        "composite instructions survive"
    );
    let tables = ttf_table_names(&ttf);
    for allowed in ["head", "hhea", "hmtx", "maxp", "loca", "glyf", "cmap", "post"] {
        assert!(tables.contains(&allowed.to_string()), "missing table {allowed}");
    }
    for dropped in ["JUNK", "name", "cvt ", "fpgm", "prep"] {
        assert!(!tables.contains(&dropped.to_string()), "table {dropped} stayed");
    }
    assert!(ttf_has_outline(&ttf, 1), "used A outline stays");
    assert!(ttf_has_outline(&ttf, 3), "used composite C outline stays");
    assert!(ttf_has_outline(&ttf, 4), "composite component outline stays");
    assert!(!ttf_has_outline(&ttf, 2), "removed B outline is empty");
    assert!(!ttf_has_outline(&ttf, 5), "removed D outline is empty");
    let cmap = String::from_utf8_lossy(&font_stream(&doc, &font, b"ToUnicode")).into_owned();
    assert!(cmap.contains("<01>"), "used code 1 stays in ToUnicode");
    assert!(cmap.contains("<03>"), "used code 3 stays in ToUnicode");
    assert!(!cmap.contains("<02>"), "unused code 2 left ToUnicode");
    assert!(!cmap.contains("<04>"), "unused code 4 left ToUnicode");
    let dict = match &font {
        Object::Reference(id) => doc.get_object(*id).unwrap().as_dict().unwrap(),
        other => other.as_dict().unwrap(),
    };
    let encoding = match dict.get(b"Encoding").unwrap() {
        Object::Reference(id) => doc.get_object(*id).unwrap().as_dict().unwrap(),
        Object::Dictionary(inner) => inner,
        _ => panic!("encoding dictionary"),
    };
    let differences = encoding.get(b"Differences").unwrap().as_array().unwrap();
    let names: Vec<Vec<u8>> = differences
        .iter()
        .filter_map(|item| item.as_name().ok().map(|name| name.to_vec()))
        .collect();
    assert_eq!(names, vec![b"A".to_vec(), b"C".to_vec()]);
    let widths = dict.get(b"Widths").unwrap().as_array().unwrap();
    assert_eq!(widths.len(), 3, "width range covers codes 1..=3");
    assert!(
        widths[1] == Object::Integer(0) || matches!(widths[1], Object::Real(value) if value == 0.0)
    );
}

#[test]
fn shared_type3_font_keeps_only_used_glyph_procedures() {
    let fixture = build_shared_type3_fixture();
    let output = assert_clean_fixture_behavior(&fixture, "shared type3");
    let doc = strict_doc(&output);
    let font = page_font(&doc, 0, b"T3");
    let dict = match &font {
        Object::Reference(id) => doc.get_object(*id).unwrap().as_dict().unwrap(),
        other => other.as_dict().unwrap(),
    };
    let procs = match dict.get(b"CharProcs").unwrap() {
        Object::Reference(id) => doc.get_dictionary(*id).unwrap(),
        Object::Dictionary(inner) => inner,
        _ => panic!("CharProcs dictionary"),
    };
    let names: Vec<String> = procs
        .iter()
        .map(|(name, _)| String::from_utf8_lossy(name).into_owned())
        .collect();
    assert_eq!(names, vec!["ga".to_string(), "gc".to_string()]);
    let cmap = String::from_utf8_lossy(&font_stream(&doc, &font, b"ToUnicode")).into_owned();
    assert!(cmap.contains("<01>") && cmap.contains("<03>"));
    assert!(!cmap.contains("<02>"));
    let widths = dict.get(b"Widths").unwrap().as_array().unwrap();
    assert_eq!(widths.len(), 3);
    assert!(
        widths[1] == Object::Integer(0) || matches!(widths[1], Object::Real(value) if value == 0.0)
    );
    let encoding = match dict.get(b"Encoding").unwrap() {
        Object::Reference(id) => doc.get_object(*id).unwrap().as_dict().unwrap(),
        Object::Dictionary(inner) => inner,
        _ => panic!("encoding"),
    };
    let differences = encoding.get(b"Differences").unwrap().as_array().unwrap();
    let names: Vec<Vec<u8>> = differences
        .iter()
        .filter_map(|item| item.as_name().ok().map(|name| name.to_vec()))
        .collect();
    assert_eq!(names, vec![b"ga".to_vec(), b"gc".to_vec()]);
}

#[test]
fn shared_nonembedded_font_rewrites_differences_widths_and_tounicode() {
    let fixture = build_shared_nonembedded_font_fixture();
    let output = assert_clean_fixture_behavior(&fixture, "shared non-embedded");
    let doc = strict_doc(&output);
    let font = page_font(&doc, 0, b"FS");
    let dict = match &font {
        Object::Reference(id) => doc.get_object(*id).unwrap().as_dict().unwrap(),
        other => other.as_dict().unwrap(),
    };
    let cmap = String::from_utf8_lossy(&font_stream(&doc, &font, b"ToUnicode")).into_owned();
    assert!(cmap.contains("<41>") && cmap.contains("<42>"));
    assert!(!cmap.contains("<43>") && !cmap.contains("<44>"));
    let widths = dict.get(b"Widths").unwrap().as_array().unwrap();
    assert_eq!(widths.len(), 2, "widths only cover kept codes 65..=66");
    assert_eq!(widths[0], Object::Integer(500));
    assert_eq!(widths[1], Object::Integer(510));
    let encoding = match dict.get(b"Encoding").unwrap() {
        Object::Reference(id) => doc.get_object(*id).unwrap().as_dict().unwrap(),
        Object::Dictionary(inner) => inner,
        _ => panic!("encoding dictionary"),
    };
    let differences = encoding.get(b"Differences").unwrap().as_array().unwrap();
    let names: Vec<Vec<u8>> = differences
        .iter()
        .filter_map(|item| item.as_name().ok().map(|name| name.to_vec()))
        .collect();
    assert_eq!(names, vec![b"A".to_vec(), b"B".to_vec()]);
}

#[test]
fn cff_and_type1_embedded_fonts_are_refused_with_their_own_codes() {
    let cff = build_cff_font_fixture();
    let refusal = clean_pdf(&cff, &[0]).expect_err("CFF font is refused");
    assert_eq!(refusal.code.as_str(), "cffFont");
    let type1 = build_type1_font_fixture();
    let refusal = clean_pdf(&type1, &[0]).expect_err("Type1 font is refused");
    assert_eq!(refusal.code.as_str(), "type1Font");
    assert_ne!(CleanRefusalCode::SharedEmbeddedFont.as_str(), "cffFont");
}

#[test]
fn shared_type0_font_with_embedded_cmap_and_cid_map_subsets_removed_glyphs() {
    let fixture = build_shared_type0_stream_fixture();
    let output = assert_clean_fixture_behavior(&fixture, "shared type0 stream cmap");
    let doc = strict_doc(&output);
    let font = page_font(&doc, 0, b"FS");
    let dict = match &font {
        Object::Reference(id) => doc.get_object(*id).unwrap().as_dict().unwrap(),
        other => other.as_dict().unwrap(),
    };
    let cmap = String::from_utf8_lossy(&font_stream(&doc, &font, b"ToUnicode")).into_owned();
    assert!(cmap.contains("<01>") && cmap.contains("<03>"));
    assert!(!cmap.contains("<02>") && !cmap.contains("<04>"));
    let descendants = dict.get(b"DescendantFonts").unwrap().as_array().unwrap();
    let descendant = match &descendants[0] {
        Object::Reference(id) => doc.get_object(*id).unwrap().as_dict().unwrap(),
        Object::Dictionary(inner) => inner,
        _ => panic!("descendant dictionary"),
    };
    let w = descendant.get(b"W").unwrap().as_array().unwrap();
    let text = format!("{w:?}");
    assert!(!text.contains("610"), "removed width stayed in W: {text}");
    assert!(!text.contains("640"), "removed width stayed in W: {text}");
    let zero_default = descendant
        .get(b"DW")
        .map_or(true, |value| {
            *value == Object::Integer(0) || matches!(value, Object::Real(x) if *x == 0.0)
        });
    assert!(zero_default);
}

#[test]
fn debug_dump() {
    let out = clean_pdf(BROWSER_PLEX, &[0, 2]).expect("clean");
    std::fs::write("/tmp/browser_out.pdf", out).unwrap();
}

#[test]
fn debug_variant() {
    use common::pdf_clean_support::render_page_rgba;
    let out = clean_pdf(BROWSER_PLEX, &[0, 2]).expect("clean");
    let mut out_doc = strict_doc(&out);
    let src_doc = strict_doc(BROWSER_PLEX);
    let src_font_file = if std::path::Path::new("/tmp/variant_ttf.bin").exists() {
        std::fs::read("/tmp/variant_ttf.bin").unwrap()
    } else {
        match src_doc.get_object((49, 0)).unwrap() {
            Object::Stream(stream) => stream.decompressed_content().unwrap(),
            _ => panic!("stream"),
        }
    };
    let pages = out_doc.get_pages();
    let page_id = *pages.get(&1).unwrap();
    let page = out_doc.get_dictionary(page_id).unwrap().clone();
    let fonts = resolve_dict(&out_doc, page.get(b"Resources").unwrap())
        .get(b"Font").unwrap().clone();
    let font = fonts.as_dict().unwrap().get(b"F5").unwrap().clone();
    let font_ref = font.as_reference().unwrap();
    let font_dict = out_doc.get_dictionary(font_ref).unwrap().clone();
    let desc_fonts = font_dict.get(b"DescendantFonts").unwrap().as_array().unwrap()[0].clone();
    let desc_font = desc_fonts.as_reference().unwrap();
    let desc_dict = out_doc.get_dictionary(desc_font).unwrap().clone();
    let descriptor = desc_dict.get(b"FontDescriptor").unwrap().as_reference().unwrap();
    let descriptor_dict = out_doc.get_dictionary(descriptor).unwrap().clone();
    let file_ref = descriptor_dict.get(b"FontFile2").unwrap().as_reference().unwrap();
    if let Object::Stream(stream) = out_doc.get_object_mut(file_ref).unwrap() {
        stream.set_content(src_font_file);
    }
    let mut variant = Vec::new();
    out_doc.save_to(&mut variant).unwrap();
    let before = render_page_rgba(BROWSER_PLEX, 0);
    let after = render_page_rgba(&variant, 0);
    let differing = before.2.iter().zip(after.2.iter()).filter(|(a,b)| a != b).count();
    eprintln!("DEBUG variant with source TTF differing={differing}");
    use common::pdf_clean_support::render_page_rgba_width;
    for width in [180, 360, 612, 900, 1224] {
        let b = render_page_rgba_width(BROWSER_PLEX, 0, width);
        let a = render_page_rgba_width(&out, 0, width);
        let d = b.2.iter().zip(a.2.iter()).filter(|(x,y)| x != y).count();
        eprintln!("DEBUG width {width} differing={d} size={}x{}", b.0, b.1);
    }
}
