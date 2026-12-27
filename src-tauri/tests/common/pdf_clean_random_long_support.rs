//! A second, independent made-up PDF generator for the longer random search.
//!
//! It deliberately uses a different generator structure and random-number
//! stream from the older 300-document search: shared resources across pages,
//! inline images, text encodings, links, annotations, catalog extras,
//! embedded files, form values, object streams, nested page trees and
//! multi-source joins.
#![allow(dead_code)]

use crate::common::pdf_clean_fixtures::{
    add_helvetica, compressed_stream, form_xobject, marker_image, page_object, real, save_classic,
    type3_font,
};
use lopdf::{dictionary, Dictionary, Document, Object, SaveOptions, Stream};

pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_add(0x9E37_79B9_7F4A_7C15),
        }
    }

    pub fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }
}

pub struct GeneratedSource {
    pub bytes: Vec<u8>,
    pub pages_visible: Vec<Vec<String>>,
    pub pages_links: Vec<Vec<String>>,
    pub hidden: Vec<String>,
    pub global: Vec<String>,
}

fn marker(rng: &mut SplitMix64, case: u32, doc_tag: u8, page: usize, kind: u8) -> String {
    format!(
        "R2-{case:04X}-{doc_tag:X}-P{page:02X}-{kind:02X}-{:08X}",
        rng.next() as u32
    )
}

fn hex_of(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02X}");
    }
    out
}

fn octal_of(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 4);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "\\{byte:03o}");
    }
    out
}

fn utf16be_hex(text: &str) -> String {
    let mut bytes = vec![0xfe, 0xff];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    hex_of(&bytes)
}

fn merge_resources(target: &mut Dictionary, source: &Dictionary) {
    for (category, value) in source.iter() {
        let Object::Dictionary(src) = value else {
            continue;
        };
        if target.get(category).is_err() {
            target.set(category.clone(), Dictionary::new());
        }
        if let Ok(Object::Dictionary(dest)) = target.get_mut(category) {
            for (key, value) in src.iter() {
                dest.set(key.clone(), value.clone());
            }
        }
    }
}

fn text_block(marker: &str, rng: &mut SplitMix64) -> String {
    match rng.below(5) {
        0 => format!("BT /F1 14 Tf 32 465 Td ({marker}) Tj ET\n"),
        1 => format!("BT /F1 14 Tf 32 465 Td <{}> Tj ET\n", hex_of(marker.as_bytes())),
        2 => {
            let split = marker.len() / 2;
            format!(
                "BT /F1 14 Tf 32 465 Td [({}) ({})] TJ ET\n",
                &marker[..split],
                &marker[split..]
            )
        }
        3 => format!(
            "BT /F1 14 Tf 32 465 Td ({}) Tj ET\n",
            octal_of(marker.as_bytes())
        ),
        _ => format!(
            "BT /F1 14 Tf 32 465 Td <{}> Tj ET\n",
            utf16be_hex(marker)
        ),
    }
}

pub fn generate_source(rng: &mut SplitMix64, case: u32, doc_tag: u8) -> GeneratedSource {
    let page_count = 2 + rng.below(5);
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let helvetica = add_helvetica(&mut doc);

    let shared_image_marker = marker(rng, case, doc_tag, 0xff, 0x01);
    let shared_image = doc.add_object(marker_image(&shared_image_marker, 12, 12));
    let shared_form_marker = marker(rng, case, doc_tag, 0xfe, 0x02);
    let shared_form = form_xobject(
        &mut doc,
        &format!("% {shared_form_marker}\n0.3 0.5 0.7 rg 4 4 172 20 re f"),
        Some(dictionary! {}),
        [0.0, 0.0, 180.0, 28.0],
    );
    let shared_uri = (rng.below(3) == 0).then(|| marker(rng, case, doc_tag, 0xfd, 0x03));
    let inherit_resources = rng.below(2) == 0;
    let nested_pages = rng.below(4) == 0 && page_count >= 4;
    let use_object_streams = rng.below(5) == 0;

    let mut page_ids = Vec::new();
    let mut page_visible: Vec<Vec<String>> = Vec::new();
    let mut page_links: Vec<Vec<String>> = Vec::new();
    let mut hidden = Vec::new();
    let mut global = Vec::new();
    let mut global_resources = Dictionary::new();

    for page in 0..page_count {
        let page_id = doc.new_object_id();
        let mut visible = vec![
            shared_image_marker.clone(),
            shared_form_marker.clone(),
        ];
        let mut links = Vec::new();
        let mut annots = Vec::new();
        let mut content = String::new();

        let text_marker = marker(rng, case, doc_tag, page, 0x10);
        visible.push(text_marker.clone());
        content.push_str(&text_block(&text_marker, rng));

        let mut fonts = dictionary! { "F1" => helvetica };
        if rng.below(3) == 0 {
            let type3_marker = marker(rng, case, doc_tag, page, 0x11);
            let font = type3_font(
                &mut doc,
                &format!(
                    "% {type3_marker}\n700 0 0 0 700 700 d1 0 0.4 1 rg 80 80 540 540 re f"
                ),
                None,
            );
            let name = format!("T3{page}");
            fonts.set(name.clone(), font);
            content.push_str(&format!("BT /{name} 26 Tf 32 200 Td <01> Tj ET\n"));
            visible.push(type3_marker);
        }

        let mut xobjects = dictionary! {
            "ShIm" => shared_image,
            "ShFm" => shared_form,
        };
        content.push_str("q 14 0 0 14 24 350 cm /ShIm Do Q\n");
        content.push_str("q 1 0 0 1 150 350 cm /ShFm Do Q\n");

        let form_marker = marker(rng, case, doc_tag, page, 0x12);
        let form_id = form_xobject(
            &mut doc,
            &format!("% {form_marker}\n0.2 0.3 0.8 rg 2 2 20 20 re f"),
            Some(dictionary! {}),
            [0.0, 0.0, 24.0, 24.0],
        );
        xobjects.set(format!("Fm{page}"), form_id);
        content.push_str(&format!("q 1 0 0 1 60 350 cm /Fm{page} Do Q\n"));
        visible.push(form_marker);

        let image_marker = marker(rng, case, doc_tag, page, 0x13);
        let image_id = doc.add_object(marker_image(&image_marker, 10, 10));
        xobjects.set(format!("Im{page}"), image_id);
        content.push_str(&format!("q 12 0 0 12 90 350 cm /Im{page} Do Q\n"));
        visible.push(image_marker);

        let mut patterns = Dictionary::new();
        if rng.below(2) == 0 {
            let pattern_marker = marker(rng, case, doc_tag, page, 0x14);
            let pattern = doc.add_object(Stream::new(
                dictionary! {
                    "Type" => "Pattern",
                    "PatternType" => 1,
                    "PaintType" => 1,
                    "TilingType" => 1,
                    "BBox" => vec![real(0.0), real(0.0), real(12.0), real(12.0)],
                    "XStep" => 12,
                    "YStep" => 12,
                    "Resources" => dictionary! {},
                },
                format!("% {pattern_marker}\n0.5 0.5 0.1 rg 0 0 12 12 re f").into_bytes(),
            ));
            patterns.set(format!("Pt{page}"), pattern);
            content.push_str(&format!(
                "q /Pattern cs /Pt{page} scn 280 350 40 30 re f Q\n"
            ));
            visible.push(pattern_marker);
        }

        let mut color_spaces = Dictionary::new();
        if rng.below(3) != 0 {
            let spot_marker = marker(rng, case, doc_tag, page, 0x15);
            let tint = doc.add_object(dictionary! {
                "FunctionType" => 2,
                "Domain" => vec![0.into(), 1.into()],
                "C0" => vec![real(0.2), real(0.2), real(0.2)],
                "C1" => vec![real(0.0), real(0.6), real(0.4)],
                "N" => 1,
            });
            color_spaces.set(
                format!("CS{page}"),
                Object::Array(vec![
                    Object::Name(b"Separation".to_vec()),
                    Object::Name(spot_marker.clone().into_bytes()),
                    Object::Name(b"DeviceRGB".to_vec()),
                    Object::Reference(tint),
                ]),
            );
            content.push_str(&format!(
                "q /CS{page} cs 1 scn 20 200 60 30 re f Q\n"
            ));
            visible.push(spot_marker);
        }

        let mut states = Dictionary::new();
        if rng.below(2) == 0 {
            let gs_marker = marker(rng, case, doc_tag, page, 0x16);
            let mask_form = form_xobject(
                &mut doc,
                &format!("% {gs_marker}\n0.6 g 0 0 16 16 re f"),
                Some(dictionary! {}),
                [0.0, 0.0, 16.0, 16.0],
            );
            let state_id = doc.add_object(dictionary! {
                "Type" => "ExtGState",
                "ca" => real(0.8),
                "CA" => real(0.8),
                "SMask" => dictionary! { "S" => "Form", "G" => mask_form },
            });
            states.set(format!("GS{page}"), state_id);
            content.push_str(&format!(
                "q /GS{page} gs 0.2 0.4 0.6 rg 100 200 50 30 re f Q\n"
            ));
            visible.push(gs_marker);
        }

        let mut properties = Dictionary::new();
        if rng.below(2) == 0 {
            let prop_marker = marker(rng, case, doc_tag, page, 0x17);
            properties.set(
                format!("Pr{page}"),
                dictionary! {
                    "MCID" => page as i32,
                    "ActualText" => Object::string_literal(prop_marker.clone()),
                },
            );
            content.push_str(&format!(
                "/Span /Pr{page} BDC 0.1 0.1 0.1 rg 180 350 50 25 re f EMC\n"
            ));
            visible.push(prop_marker);
        }

        let mut content_bytes = content.into_bytes();
        if rng.below(3) != 0 {
            let inline_marker = marker(rng, case, doc_tag, page, 0x18);
            let pattern = inline_marker.as_bytes();
            let mut samples = Vec::with_capacity(192);
            while samples.len() < 192 {
                let take = (192 - samples.len()).min(pattern.len());
                samples.extend_from_slice(&pattern[..take]);
            }
            content_bytes
                .extend_from_slice(b"q 8 0 0 8 24 430 cm\nBI /W 8 /H 8 /BPC 8 /CS /RGB ID ");
            content_bytes.extend_from_slice(&samples);
            content_bytes.extend_from_slice(b" EI Q\n");
            visible.push(inline_marker);
        }

        let content_id = if rng.below(2) == 0 {
            doc.add_object(compressed_stream(&content_bytes))
        } else {
            doc.add_object(Stream::new(dictionary! {}, content_bytes))
        };

        if let Some(shared) = &shared_uri {
            links.push(shared.clone());
            let link = doc.add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Link",
                "Rect" => vec![300.into(), 460.into(), 520.into(), 485.into()],
                "F" => 4,
                "A" => dictionary! {
                    "S" => "URI",
                    "URI" => Object::string_literal(format!("https://example.invalid/{shared}")),
                },
            });
            annots.push(Object::Reference(link));
        } else if rng.below(2) == 0 {
            let link_marker = marker(rng, case, doc_tag, page, 0x19);
            links.push(link_marker.clone());
            let link = doc.add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Link",
                "Rect" => vec![300.into(), 460.into(), 520.into(), 485.into()],
                "F" => 4,
                "A" => dictionary! {
                    "S" => "URI",
                    "URI" => Object::string_literal(format!("https://example.invalid/{link_marker}")),
                },
            });
            annots.push(Object::Reference(link));
        }

        if rng.below(2) == 0 {
            let ap_marker = marker(rng, case, doc_tag, page, 0x1a);
            let note_marker = marker(rng, case, doc_tag, page, 0x1b);
            let action_marker = marker(rng, case, doc_tag, page, 0x1c);
            let appearance = form_xobject(
                &mut doc,
                &format!("% {ap_marker}\n0.1 0.7 0.2 rg 4 4 56 56 re f"),
                Some(dictionary! {}),
                [0.0, 0.0, 64.0, 64.0],
            );
            let annot = doc.add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Square",
                "Rect" => vec![270.into(), 360.into(), 334.into(), 424.into()],
                "F" => 4,
                "AP" => dictionary! { "N" => appearance },
                "P" => page_id,
                "Contents" => Object::string_literal(note_marker.clone()),
                "A" => dictionary! {
                    "S" => "URI",
                    "URI" => Object::string_literal(action_marker.clone()),
                },
            });
            annots.push(Object::Reference(annot));
            visible.push(ap_marker);
            hidden.push(note_marker);
            hidden.push(action_marker);
        }

        let mut page_resources = dictionary! {
            "Font" => fonts,
            "XObject" => xobjects,
        };
        if !patterns.is_empty() {
            page_resources.set("Pattern", patterns);
        }
        if !color_spaces.is_empty() {
            page_resources.set("ColorSpace", color_spaces);
        }
        if !states.is_empty() {
            page_resources.set("ExtGState", states);
        }
        if !properties.is_empty() {
            page_resources.set("Properties", properties);
        }

        if inherit_resources {
            merge_resources(&mut global_resources, &page_resources);
        }
        let resources = if inherit_resources {
            None
        } else {
            Some(Object::Reference(doc.add_object(page_resources)))
        };

        let width = 420 + (page as i32) * 30;
        let height = 520 + (page as i32) * 20;
        let mut page_dict = page_object(
            pages_id,
            resources,
            Object::Reference(content_id),
            if annots.is_empty() {
                None
            } else {
                Some(annots)
            },
        );
        page_dict.set(
            "MediaBox",
            Object::Array(vec![
                Object::from(0),
                Object::from(0),
                Object::from(width),
                Object::from(height),
            ]),
        );
        if rng.below(4) == 0 {
            let turn = (1 + rng.below(3)) as i32 * 90;
            page_dict.set("Rotate", turn);
        }
        if rng.below(3) == 0 {
            page_dict.set(
                "CropBox",
                Object::Array(vec![
                    Object::from(0),
                    Object::from(0),
                    Object::from(width),
                    Object::from(height - 15),
                ]),
            );
        }
        doc.objects.insert(page_id, page_dict.into());
        page_ids.push(page_id);
        page_visible.push(visible);
        page_links.push(links);
    }

    let root_kids = if nested_pages {
        let split = page_count / 2;
        let first: Vec<Object> = page_ids[..split]
            .iter()
            .map(|id| Object::Reference(*id))
            .collect();
        let second: Vec<Object> = page_ids[split..]
            .iter()
            .map(|id| Object::Reference(*id))
            .collect();
        let group_a = doc.new_object_id();
        let group_b = doc.new_object_id();
        for &page_id in &page_ids[..split] {
            if let Some(Object::Dictionary(page)) = doc.objects.get_mut(&page_id) {
                page.set("Parent", group_a);
            }
        }
        for &page_id in &page_ids[split..] {
            if let Some(Object::Dictionary(page)) = doc.objects.get_mut(&page_id) {
                page.set("Parent", group_b);
            }
        }
        doc.objects.insert(
            group_a,
            dictionary! {
                "Type" => "Pages",
                "Parent" => pages_id,
                "Kids" => first,
                "Count" => split as i32,
            }
            .into(),
        );
        doc.objects.insert(
            group_b,
            dictionary! {
                "Type" => "Pages",
                "Parent" => pages_id,
                "Kids" => second,
                "Count" => (page_count - split) as i32,
            }
            .into(),
        );
        vec![Object::Reference(group_a), Object::Reference(group_b)]
    } else {
        page_ids
            .iter()
            .map(|id| Object::Reference(*id))
            .collect()
    };
    let mut pages_dict = dictionary! {
        "Type" => "Pages",
        "Kids" => root_kids,
        "Count" => page_count as i32,
    };
    if inherit_resources {
        pages_dict.set("Resources", global_resources);
    }
    doc.objects.insert(pages_id, pages_dict.into());

    let catalog_meta_marker = marker(rng, case, doc_tag, 0, 0x20);
    let mut metadata = compressed_stream(
        format!("<x:xmpmeta>{catalog_meta_marker}</x:xmpmeta>").as_bytes(),
    );
    metadata.dict.set("Type", "Metadata");
    metadata.dict.set("Subtype", "XML");
    let metadata = doc.add_object(metadata);
    global.push(catalog_meta_marker);

    let outline_marker = marker(rng, case, doc_tag, 0, 0x21);
    let outline_item = doc.add_object(dictionary! {
        "Title" => Object::string_literal(outline_marker.clone()),
    });
    let outlines = doc.add_object(dictionary! {
        "Type" => "Outlines",
        "First" => outline_item,
        "Last" => outline_item,
        "Count" => 1,
    });
    global.push(outline_marker);

    let mut catalog = dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "Metadata" => metadata,
        "Outlines" => outlines,
    };
    if rng.below(2) == 0 {
        let label_marker = marker(rng, case, doc_tag, 0, 0x22);
        catalog.set(
            "PageLabels",
            dictionary! {
                "Nums" => vec![
                    0.into(),
                    dictionary! {
                        "S" => "D",
                        "P" => Object::string_literal(label_marker.clone()),
                    }
                    .into(),
                ],
            },
        );
        global.push(label_marker);
    }
    if rng.below(2) == 0 {
        let field_name = marker(rng, case, doc_tag, 0, 0x23);
        let field_value = marker(rng, case, doc_tag, 0, 0x24);
        let field = doc.add_object(dictionary! {
            "FT" => "Tx",
            "T" => Object::string_literal(field_name.clone()),
            "V" => Object::string_literal(field_value.clone()),
        });
        catalog.set(
            "AcroForm",
            dictionary! { "Fields" => vec![Object::Reference(field)] },
        );
        global.push(field_name);
        global.push(field_value);
    }
    if rng.below(2) == 0 {
        let file_name = marker(rng, case, doc_tag, 0, 0x25);
        let file_marker = marker(rng, case, doc_tag, 0, 0x26);
        let embedded = doc.add_object(compressed_stream(file_marker.as_bytes()));
        let file_spec = doc.add_object(dictionary! {
            "Type" => "Filespec",
            "F" => Object::string_literal(format!("{file_name}.txt")),
            "UF" => Object::string_literal(format!("{file_name}.txt")),
            "EF" => dictionary! { "F" => embedded },
        });
        catalog.set(
            "Names",
            dictionary! {
                "EmbeddedFiles" => dictionary! {
                    "Names" => vec![
                        Object::string_literal(format!("{file_name}.txt")),
                        Object::Reference(file_spec),
                    ],
                },
            },
        );
        global.push(file_name);
        global.push(file_marker);
    }
    if rng.below(3) == 0 {
        let action_marker = marker(rng, case, doc_tag, 0, 0x27);
        let action = doc.add_object(dictionary! {
            "S" => "JavaScript",
            "JS" => Object::string_literal(action_marker.clone()),
        });
        catalog.set("OpenAction", Object::Reference(action));
        global.push(action_marker);
    }

    let catalog = doc.add_object(catalog);
    let title_marker = marker(rng, case, doc_tag, 0, 0x28);
    let author_marker = marker(rng, case, doc_tag, 0, 0x29);
    let producer_marker = marker(rng, case, doc_tag, 0, 0x2a);
    let info = doc.add_object(dictionary! {
        "Title" => Object::string_literal(title_marker.clone()),
        "Author" => Object::string_literal(author_marker.clone()),
        "Producer" => Object::string_literal(producer_marker.clone()),
    });
    global.push(title_marker);
    global.push(author_marker);
    global.push(producer_marker);

    let ghost_marker = marker(rng, case, doc_tag, 0, 0x2b);
    let _ghost = doc.add_object(dictionary! {
        "Type" => "MadeUpGhost",
        "Marker" => Object::string_literal(ghost_marker.clone()),
    });
    global.push(ghost_marker);

    doc.trailer.set("Root", catalog);
    doc.trailer.set("Info", info);
    let bytes = if use_object_streams {
        let mut bytes = Vec::new();
        doc.save_with_options(
            &mut bytes,
            SaveOptions {
                use_object_streams: true,
                use_xref_streams: true,
                ..SaveOptions::default()
            },
        )
        .expect("made-up object-stream PDF saves");
        bytes
    } else {
        save_classic(&mut doc)
    };

    GeneratedSource {
        bytes,
        pages_visible: page_visible,
        pages_links: page_links,
        hidden,
        global,
    }
}

/// Returns sorted `(absent, kept)` marker lists for one source and a set of
/// selected page indices. A marker shared by a kept and a removed page stays.
pub fn expected_markers(
    source: &GeneratedSource,
    selected_pages: &std::collections::BTreeSet<usize>,
) -> (Vec<String>, Vec<String>) {
    let mut kept = std::collections::BTreeSet::new();
    let mut absent = std::collections::BTreeSet::new();
    for (page, markers) in source.pages_visible.iter().enumerate() {
        for marker in markers {
            if selected_pages.contains(&page) {
                kept.insert(marker.clone());
            } else {
                absent.insert(marker.clone());
            }
        }
    }
    for (page, markers) in source.pages_links.iter().enumerate() {
        for marker in markers {
            if selected_pages.contains(&page) {
                kept.insert(marker.clone());
            } else {
                absent.insert(marker.clone());
            }
        }
    }
    absent.retain(|marker| !kept.contains(marker));
    for marker in source.hidden.iter().chain(source.global.iter()) {
        if !kept.contains(marker) {
            absent.insert(marker.clone());
        }
    }
    (
        absent.into_iter().collect(),
        kept.into_iter().collect(),
    )
}
