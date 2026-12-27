//! Deterministic made-up PDF generator for the 300-document page-removal search.
#![allow(dead_code)]

use crate::common::pdf_clean_fixtures::{
    add_helvetica, compressed_stream, form_xobject, marker_image, page_object, real, save_classic,
    stream_text, type3_font,
};
use crate::common::pdf_clean_fixtures_more::{
    build_cycle_fixture, build_missing_resource_fixture, build_text_pages, damage_startxref,
};
use crate::common::pdf_clean_fixtures_ui::{build_shared_embedded_font_fixture, build_xfa_fixture};
use ligpit_lib::pdf::clean::CleanRefusalCode;
use lopdf::{dictionary, Dictionary, Document, Object};

pub struct RandomCase {
    pub source: Vec<u8>,
    pub keep: Vec<usize>,
    pub absent_markers: Vec<String>,
    pub kept_markers: Vec<String>,
    pub expected_refusal: Option<CleanRefusalCode>,
}

pub struct XorShift {
    state: u64,
}

impl XorShift {
    pub fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    fn next(&mut self) -> u64 {
        let mut value = self.state;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.state = value;
        value
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }
}

fn next_marker(rng: &mut XorShift, case: usize, page: usize, tag: &str) -> String {
    format!("Q{case:03}P{page:02}{tag}{:08X}", rng.next() as u32)
}

pub fn generate_case(rng: &mut XorShift, case: usize, keep_duplicates: bool) -> RandomCase {
    if case > 0 && case.is_multiple_of(37) {
        let type3 = case.is_multiple_of(2);
        return RandomCase {
            source: build_shared_embedded_font_fixture(type3),
            keep: vec![0],
            absent_markers: if type3 {
                Vec::new()
            } else {
                vec!["SHARED-PAGE-1".to_string()]
            },
            kept_markers: if type3 {
                Vec::new()
            } else {
                vec!["SHARED-PAGE-0".to_string()]
            },
            expected_refusal: type3.then_some(CleanRefusalCode::SharedEmbeddedFont),
        };
    }
    if case > 0 && case.is_multiple_of(41) {
        return RandomCase {
            source: build_xfa_fixture(),
            keep: vec![0],
            absent_markers: Vec::new(),
            kept_markers: Vec::new(),
            expected_refusal: Some(CleanRefusalCode::UnsupportedStructure),
        };
    }
    if case > 0 && case.is_multiple_of(43) {
        let source = build_text_pages(&["R-DAMAGED-ONE", "R-DAMAGED-TWO"]);
        return RandomCase {
            source: damage_startxref(&source),
            keep: vec![0],
            absent_markers: Vec::new(),
            kept_markers: Vec::new(),
            expected_refusal: Some(CleanRefusalCode::DamagedSource),
        };
    }
    if case > 0 && case.is_multiple_of(67) {
        return RandomCase {
            source: build_cycle_fixture(),
            keep: vec![0],
            absent_markers: Vec::new(),
            kept_markers: Vec::new(),
            expected_refusal: Some(CleanRefusalCode::TooDeepOrCyclic),
        };
    }
    if case > 0 && case.is_multiple_of(71) {
        return RandomCase {
            source: build_missing_resource_fixture(),
            keep: vec![0],
            absent_markers: Vec::new(),
            kept_markers: Vec::new(),
            expected_refusal: Some(CleanRefusalCode::MissingResource),
        };
    }

    let page_count = 2 + rng.below(5);
    let mut keep_flag = vec![false; page_count];
    for flag in keep_flag.iter_mut() {
        *flag = rng.below(3) != 0;
    }
    if !keep_flag.iter().any(|flag| *flag) {
        keep_flag[rng.below(page_count)] = true;
    }
    if keep_flag.iter().all(|flag| *flag) {
        keep_flag[rng.below(page_count)] = false;
    }
    let mut keep: Vec<usize> = keep_flag
        .iter()
        .enumerate()
        .filter_map(|(index, flag)| flag.then_some(index))
        .collect();
    for index in (1..keep.len()).rev() {
        let swap = rng.below(index + 1);
        keep.swap(index, swap);
    }
    if keep_duplicates && keep.len() > 1 && rng.below(3) == 0 {
        let duplicate = keep[rng.below(keep.len())];
        keep.push(duplicate);
    }

    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let helvetica = add_helvetica(&mut doc);
    let mut fonts = Dictionary::new();
    fonts.set("F1", helvetica);
    let mut xobjects = Dictionary::new();
    let mut patterns = Dictionary::new();
    let mut color_spaces = Dictionary::new();
    let mut states = Dictionary::new();
    let mut properties = Dictionary::new();
    let mut kids = Vec::new();
    let mut page_render_markers: Vec<Vec<String>> = Vec::new();
    let mut page_hidden_markers: Vec<Vec<String>> = Vec::new();

    for page_index in 0..page_count {
        let mut render_markers = Vec::new();
        let mut hidden_markers = Vec::new();
        let text_marker = next_marker(rng, case, page_index, "T");
        render_markers.push(text_marker.clone());
        let image_marker = next_marker(rng, case, page_index, "I");
        render_markers.push(image_marker.clone());
        let form_marker = next_marker(rng, case, page_index, "M");
        render_markers.push(form_marker.clone());
        let pattern_marker = next_marker(rng, case, page_index, "A");
        render_markers.push(pattern_marker.clone());
        let prop_marker = next_marker(rng, case, page_index, "C");
        render_markers.push(prop_marker.clone());
        let gs_marker = next_marker(rng, case, page_index, "G");
        render_markers.push(gs_marker.clone());
        let spot_marker = next_marker(rng, case, page_index, "S");
        render_markers.push(spot_marker.clone());

        let image_id = doc.add_object(marker_image(&image_marker, 12, 12));
        xobjects.set(format!("Im{page_index}"), image_id);

        let form_image_id = doc.add_object(marker_image(&form_marker, 12, 12));
        let form_id = form_xobject(
            &mut doc,
            &format!("q 16 0 0 16 0 0 cm /ImF{page_index} Do Q"),
            Some(dictionary! {
                "XObject" => dictionary! { format!("ImF{page_index}") => form_image_id },
            }),
            [0.0, 0.0, 16.0, 16.0],
        );
        xobjects.set(format!("Fm{page_index}"), form_id);

        let pattern_image_id = doc.add_object(marker_image(&pattern_marker, 12, 12));
        let pattern_id = doc.add_object(lopdf::Stream::new(
            dictionary! {
                "Type" => "Pattern",
                "PatternType" => 1,
                "PaintType" => 1,
                "TilingType" => 1,
                "BBox" => vec![real(0.0), real(0.0), real(20.0), real(20.0)],
                "XStep" => 20,
                "YStep" => 20,
                "Resources" => dictionary! {
                    "XObject" => dictionary! { format!("ImP{page_index}") => pattern_image_id },
                },
            },
            format!("q 20 0 0 20 0 0 cm /ImP{page_index} Do Q").into_bytes(),
        ));
        patterns.set(format!("Pt{page_index}"), pattern_id);

        let type3_marker = if rng.below(2) == 0 {
            let marker = next_marker(rng, case, page_index, "3");
            let font = type3_font(
                &mut doc,
                &format!("% {marker}\n700 0 0 0 700 700 d1 0 0.4 1 rg 80 80 540 540 re f"),
                None,
            );
            fonts.set(format!("T3{page_index}"), font);
            render_markers.push(marker.clone());
            Some(marker)
        } else {
            None
        };

        let tint = doc.add_object(dictionary! {
            "FunctionType" => 2,
            "Domain" => vec![0.into(), 1.into()],
            "C0" => vec![real(0.2), real(0.2), real(0.2)],
            "C1" => vec![real(0.0), real(0.6), real(0.4)],
            "N" => 1,
        });
        color_spaces.set(
            format!("CS{page_index}"),
            Object::Array(vec![
                Object::Name(b"Separation".to_vec()),
                Object::Name(spot_marker.clone().into_bytes()),
                Object::Name(b"DeviceRGB".to_vec()),
                Object::Reference(tint),
            ]),
        );

        let mask_form = form_xobject(
            &mut doc,
            &format!("% {gs_marker}\n0.6 g 0 0 20 20 re f"),
            Some(dictionary! {}),
            [0.0, 0.0, 20.0, 20.0],
        );
        let state_id = doc.add_object(dictionary! {
            "Type" => "ExtGState",
            "ca" => real(0.8),
            "CA" => real(0.8),
            "SMask" => dictionary! { "S" => "Form", "G" => mask_form },
        });
        states.set(format!("GS{page_index}"), state_id);

        properties.set(
            format!("Pr{page_index}"),
            dictionary! {
                "MCID" => page_index as i32,
                "ActualText" => Object::string_literal(prop_marker.clone()),
            },
        );

        let page_id = doc.new_object_id();
        let mut annots = Vec::new();
        if rng.below(2) == 0 {
            let ap_marker = next_marker(rng, case, page_index, "P");
            let ap_id = form_xobject(
                &mut doc,
                &format!("% {ap_marker}\n0.1 0.7 0.2 rg 10 10 60 60 re f"),
                Some(dictionary! {}),
                [0.0, 0.0, 80.0, 80.0],
            );
            let note_marker = next_marker(rng, case, page_index, "N");
            let action_marker = next_marker(rng, case, page_index, "X");
            hidden_markers.push(note_marker.clone());
            hidden_markers.push(action_marker.clone());
            render_markers.push(ap_marker);
            let annot = doc.add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Square",
                "Rect" => vec![
                    Object::from(300.0f32),
                    Object::from(300.0f32 + page_index as f32 * 10.0),
                    Object::from(380.0f32),
                    Object::from(380.0f32 + page_index as f32 * 10.0),
                ],
                "F" => 4,
                "AP" => dictionary! { "N" => ap_id },
                "P" => page_id,
                "Contents" => Object::string_literal(note_marker),
                "A" => dictionary! {
                    "S" => "URI",
                    "URI" => Object::string_literal(action_marker),
                },
            });
            annots.push(Object::Reference(annot));
        }

        let mut text_content = format!("BT /F1 16 Tf 32 430 Td ({text_marker}) Tj ET",);
        if type3_marker.is_some() {
            text_content.push_str(&format!("\nBT /T3{page_index} 26 Tf 32 380 Td <01> Tj ET"));
        }
        let drawing_content = format!(
            "q 16 0 0 16 32 300 cm /Fm{page_index} Do Q\n\
             q 16 0 0 16 70 300 cm /Im{page_index} Do Q\n\
             q /Pattern cs /Pt{page_index} scn 100 300 55 40 re f Q\n\
             q /GS{page_index} gs /CS{page_index} cs 1 scn 20 240 80 40 re f Q\n\
             /Span /Pr{page_index} BDC 0.1 0.1 0.1 rg 140 240 60 30 re f EMC"
        );
        let content_one = doc.add_object(compressed_stream(text_content.as_bytes()));
        let content_two = doc.add_object(stream_text(&drawing_content));

        let mut page = page_object(
            pages_id,
            None,
            Object::Array(vec![
                Object::Reference(content_one),
                Object::Reference(content_two),
            ]),
            None,
        );
        let width = 420 + (page_index as i32) * 15;
        let height = 520 + (page_index as i32) * 10;
        page.set(
            "MediaBox",
            Object::Array(vec![
                Object::from(0),
                Object::from(0),
                Object::from(width),
                Object::from(height),
            ]),
        );
        if page_index % 3 == 1 {
            page.set("Rotate", (page_index as i32 % 4) * 90);
        }
        if let Some(crop_top) = (page_index % 2 == 1).then_some(height - 20) {
            page.set(
                "CropBox",
                Object::Array(vec![
                    Object::from(0),
                    Object::from(0),
                    Object::from(width),
                    Object::from(crop_top),
                ]),
            );
        }
        if !annots.is_empty() {
            page.set("Annots", Object::Array(annots));
        }
        doc.objects.insert(page_id, page.into());
        kids.push(Object::Reference(page_id));
        page_render_markers.push(render_markers);
        page_hidden_markers.push(hidden_markers);
    }

    let resources = doc.add_object(dictionary! {
        "Font" => fonts,
        "XObject" => xobjects,
        "Pattern" => patterns,
        "ColorSpace" => color_spaces,
        "ExtGState" => states,
        "Properties" => properties,
    });
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => page_count as i32,
            "Resources" => resources,
        }
        .into(),
    );

    let catalog_metadata = doc.add_object(compressed_stream(
        format!(
            "<x:xmpmeta>{}CAT</x:xmpmeta>",
            next_marker(rng, case, 0, "Z")
        )
        .as_bytes(),
    ));
    let outline_item = doc.add_object(dictionary! {
        "Title" => Object::string_literal(next_marker(rng, case, 0, "O")),
    });
    let outlines = doc.add_object(dictionary! {
        "Type" => "Outlines",
        "First" => outline_item,
        "Last" => outline_item,
        "Count" => 1,
    });
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "Metadata" => catalog_metadata,
        "Outlines" => outlines,
    });
    let info_marker = next_marker(rng, case, 0, "F");
    let info = doc.add_object(dictionary! {
        "Producer" => Object::string_literal(info_marker.clone()),
        "CreationDate" => Object::string_literal("D:20240101000000Z"),
    });
    let ghost_marker = next_marker(rng, case, 0, "H");
    let _ghost = doc.add_object(dictionary! {
        "Type" => "MadeUpGhost",
        "Marker" => Object::string_literal(ghost_marker.clone()),
    });
    doc.trailer.set("Root", catalog);
    doc.trailer.set("Info", info);

    let source = save_classic(&mut doc);
    let mut absent_markers = Vec::new();
    let mut kept_markers = Vec::new();
    for index in 0..page_count {
        if keep_flag[index] {
            kept_markers.extend(page_render_markers[index].iter().cloned());
        } else {
            absent_markers.extend(page_render_markers[index].iter().cloned());
            absent_markers.extend(page_hidden_markers[index].iter().cloned());
        }
        // Even hidden annotation strings on kept pages must be gone.
        absent_markers.extend(page_hidden_markers[index].iter().cloned());
    }
    absent_markers.push(info_marker);
    absent_markers.push(ghost_marker);
    // Remove duplicates while keeping a deterministic order.
    absent_markers.sort();
    absent_markers.dedup();
    kept_markers.sort();
    kept_markers.dedup();

    RandomCase {
        source,
        keep,
        absent_markers,
        kept_markers,
        expected_refusal: None,
    }
}
