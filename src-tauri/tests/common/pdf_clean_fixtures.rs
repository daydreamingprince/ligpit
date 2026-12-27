//! Made-up PDFs for page-removal tests. Every word and marker is invented.
#![allow(dead_code)]

use lopdf::{dictionary, Document, Object, ObjectId, Stream};

pub fn real(value: f32) -> Object {
    Object::from(value)
}

pub fn escape_text(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

pub fn stream(content: &[u8]) -> Stream {
    Stream::new(dictionary! {}, content.to_vec())
}

pub fn stream_text(content: &str) -> Stream {
    stream(content.as_bytes())
}

pub fn compressed_stream(content: &[u8]) -> Stream {
    let mut out = stream(content);
    out.compress().expect("stream compresses");
    out
}

pub fn save(doc: &mut Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("synthetic PDF saves");
    bytes
}

pub fn save_classic(doc: &mut Document) -> Vec<u8> {
    doc.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceTable;
    save(doc)
}

pub fn marker_image(marker: &str, width: i32, height: i32) -> Stream {
    let needed = (width * height * 3) as usize;
    let pattern = marker.as_bytes();
    assert!(!pattern.is_empty(), "marker must not be empty");
    let mut pixels = Vec::with_capacity(needed);
    while pixels.len() < needed {
        let take = (needed - pixels.len()).min(pattern.len());
        pixels.extend_from_slice(&pattern[..take]);
    }
    let mut image = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => width,
            "Height" => height,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
        },
        pixels,
    );
    image.compress().expect("image stream compresses");
    image
}

pub fn add_helvetica(doc: &mut Document) -> ObjectId {
    doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    })
}

pub fn type3_font(
    doc: &mut Document,
    glyph_content: &str,
    unused_image: Option<(&str, i32, i32)>,
) -> ObjectId {
    let glyph = doc.add_object(stream_text(glyph_content));
    let mut resources = dictionary! {};
    if let Some((marker, width, height)) = unused_image {
        let image = doc.add_object(marker_image(marker, width, height));
        resources.set("XObject", dictionary! { "UnusedGlyphImage" => image });
    }
    let cmap = doc.add_object(stream_text(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\nbegincmap\n/CMapName /MadeUpType3 def\n/CMapType 2 def\n\
         1 begincodespacerange\n<00> <FF>\nendcodespacerange\n\
         1 beginbfchar\n<01> <004B>\nendbfchar\n\
         endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n",
    ));
    doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type3",
        "FontBBox" => vec![real(0.0), real(0.0), real(700.0), real(700.0)],
        "FontMatrix" => vec![real(0.001), real(0.0), real(0.0), real(0.001), real(0.0), real(0.0)],
        "CharProcs" => dictionary! { "g1" => glyph },
        "Encoding" => dictionary! {
            "Type" => "Encoding",
            "Differences" => vec![Object::Integer(1), Object::Name(b"g1".to_vec())],
        },
        "FirstChar" => 1,
        "LastChar" => 1,
        "Widths" => vec![700.into()],
        "Resources" => resources,
        "ToUnicode" => cmap,
    })
}

pub fn embedded_font(doc: &mut Document, marker: &str, base_name: &str) -> ObjectId {
    let font_file = doc.add_object(compressed_stream(marker.as_bytes()));
    let descriptor = doc.add_object(dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => base_name,
        "Flags" => 32,
        "FontBBox" => vec![real(0.0), real(0.0), real(1000.0), real(1000.0)],
        "ItalicAngle" => 0,
        "Ascent" => 800,
        "Descent" => -200,
        "CapHeight" => 700,
        "StemV" => 80,
        "FontFile2" => font_file,
    });
    doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "TrueType",
        "BaseFont" => base_name,
        "FirstChar" => 32,
        "LastChar" => 126,
        "Widths" => vec![500.into(); 95],
        "FontDescriptor" => descriptor,
        "Encoding" => "WinAnsiEncoding",
    })
}

pub fn form_xobject(
    doc: &mut Document,
    content: &str,
    resources: Option<lopdf::Dictionary>,
    bbox: [f32; 4],
) -> ObjectId {
    let mut dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "FormType" => 1,
        "BBox" => vec![
            real(bbox[0]), real(bbox[1]), real(bbox[2]), real(bbox[3]),
        ],
    };
    if let Some(resources) = resources {
        dict.set("Resources", resources);
    }
    doc.add_object(Stream::new(dict, content.as_bytes().to_vec()))
}

pub fn page_object(
    pages_id: ObjectId,
    resources: Option<Object>,
    contents: Object,
    annots: Option<Vec<Object>>,
) -> lopdf::Dictionary {
    let mut page = dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Contents" => contents,
    };
    if let Some(resources) = resources {
        page.set("Resources", resources);
    }
    if let Some(annots) = annots {
        page.set("Annots", Object::Array(annots));
    }
    page
}

pub fn single_content(doc: &mut Document, content: &str) -> Object {
    doc.add_object(stream_text(content)).into()
}

pub struct ResourceFixture {
    pub source: Vec<u8>,
    pub keep: Vec<usize>,
    pub removed_markers: Vec<&'static str>,
    pub kept_markers: Vec<&'static str>,
}

/// Pages 0 and 1 share inherited resources. Page 1 is removed and draws only
/// resources that must disappear; kept page 0 uses nested forms, patterns,
/// shading, soft masks, colour spaces, marked content, Type 3 glyphs, escaped
/// names, multiple content streams and an inline image.
pub fn build_resource_fixture() -> ResourceFixture {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let nested_pages_id = doc.new_object_id();

    let helvetica = add_helvetica(&mut doc);
    let type3_keep = type3_font(
        &mut doc,
        "700 0 0 0 700 700 d1 0 0.4 1 rg 80 80 540 540 re f",
        Some(("IMAGE-T3-UNUSED-MARK", 8, 8)),
    );
    let type3_removed = type3_font(
        &mut doc,
        "% REMOVED-T3-MARK\n700 0 0 0 700 700 d1 1 0 0 rg 80 80 540 540 re f",
        None,
    );
    let font_removed = embedded_font(&mut doc, "REMOVED-EMBEDDED-FONT-BYTES", "MadeUpRemovedFont");

    let image_keep = doc.add_object(marker_image("IMAGE-KEEP-MARK", 12, 12));
    let image_inherit = doc.add_object(marker_image("IMAGE-INHERIT-KEEP-MARK", 12, 12));
    let image_nested = doc.add_object(marker_image("IMAGE-NESTED-KEEP-MARK", 12, 12));
    let image_form_unused = doc.add_object(marker_image("IMAGE-FORM-UNUSED-MARK", 8, 8));
    let image_pattern = doc.add_object(marker_image("IMAGE-PATTERN-KEEP-MARK", 12, 12));
    let image_pattern_unused = doc.add_object(marker_image("IMAGE-PATTERN-UNUSED-MARK", 8, 8));
    let image_removed = doc.add_object(marker_image("IMAGE-REMOVED-MARK", 8, 8));
    let image_gs_unused = doc.add_object(marker_image("IMAGE-GS-UNUSED-MARK", 8, 8));

    let form_nested = form_xobject(
        &mut doc,
        "q 20 0 0 20 0 0 cm /ImNested Do Q",
        Some(dictionary! {
            "XObject" => dictionary! {
                "ImNested" => image_nested,
                "ImUnused" => image_form_unused,
            },
        }),
        [0.0, 0.0, 20.0, 20.0],
    );
    let form_inherit = form_xobject(
        &mut doc,
        "q 20 0 0 20 0 0 cm /ImInherit Do Q",
        None,
        [0.0, 0.0, 20.0, 20.0],
    );
    let form_removed = form_xobject(
        &mut doc,
        "% REMOVED-FORM-MARK\n0 0 1 rg 0 0 20 20 re f",
        Some(dictionary! {}),
        [0.0, 0.0, 20.0, 20.0],
    );

    let pattern_keep = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "Pattern",
            "PatternType" => 1,
            "PaintType" => 1,
            "TilingType" => 1,
            "BBox" => vec![real(0.0), real(0.0), real(20.0), real(20.0)],
            "XStep" => 20,
            "YStep" => 20,
            "Resources" => dictionary! {
                "XObject" => dictionary! {
                    "ImPattern" => image_pattern,
                    "ImPatternUnused" => image_pattern_unused,
                },
            },
        },
        b"q 20 0 0 20 0 0 cm /ImPattern Do Q".to_vec(),
    ));
    let pattern_removed = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "Pattern",
            "PatternType" => 1,
            "PaintType" => 1,
            "TilingType" => 1,
            "BBox" => vec![real(0.0), real(0.0), real(20.0), real(20.0)],
            "XStep" => 20,
            "YStep" => 20,
            "Resources" => dictionary! {},
        },
        b"% REMOVED-PATTERN-MARK\n0 1 0 rg 0 0 20 20 re f".to_vec(),
    ));

    let tint_keep = doc.add_object(dictionary! {
        "FunctionType" => 2,
        "Domain" => vec![0.into(), 1.into()],
        "C0" => vec![1.into(), 1.into(), 1.into()],
        "C1" => vec![real(0.0), real(0.8), real(0.0)],
        "N" => 1,
    });
    let tint_removed = doc.add_object(dictionary! {
        "FunctionType" => 2,
        "Domain" => vec![0.into(), 1.into()],
        "C0" => vec![1.into(), 0.into(), 0.into()],
        "C1" => vec![0.into(), 0.into(), 0.into()],
        "N" => 1,
    });

    let shading_fn_keep = doc.add_object(dictionary! {
        "FunctionType" => 2,
        "Domain" => vec![0.into(), 1.into()],
        "C0" => vec![0.into(), 0.into(), 1.into()],
        "C1" => vec![0.into(), 1.into(), 0.into()],
        "N" => 1,
    });
    let shading_removed_fn = doc.add_object(Stream::new(
        dictionary! {
            "FunctionType" => 4,
            "Domain" => vec![0.into(), 1.into()],
            "Range" => vec![0.into(), 1.into(), 0.into(), 1.into(), 0.into(), 1.into()],
        },
        b"% REMOVED-SHADING-MARK\n{ dup dup dup }".to_vec(),
    ));
    let shading_keep = doc.add_object(dictionary! {
        "ShadingType" => 2,
        "ColorSpace" => "DeviceRGB",
        "Coords" => vec![real(0.0), real(0.0), real(500.0), real(0.0)],
        "Function" => shading_fn_keep,
        "Extend" => vec![Object::Boolean(true), Object::Boolean(true)],
    });
    let shading_removed = doc.add_object(dictionary! {
        "ShadingType" => 2,
        "ColorSpace" => "DeviceRGB",
        "Coords" => vec![real(0.0), real(0.0), real(100.0), real(0.0)],
        "Function" => shading_removed_fn,
        "Extend" => vec![Object::Boolean(true), Object::Boolean(true)],
    });

    let gs_mask_form = form_xobject(
        &mut doc,
        "0.5 g 0 0 20 20 re f",
        Some(dictionary! {
            "XObject" => dictionary! { "UnusedMaskImage" => image_gs_unused },
        }),
        [0.0, 0.0, 20.0, 20.0],
    );
    if let Object::Stream(mask_stream) = doc.get_object_mut(gs_mask_form).expect("mask form") {
        mask_stream.dict.set(
            "Group",
            dictionary! {
                "S" => "Transparency",
                "CS" => "DeviceGray",
            },
        );
    }
    let gs_keep = doc.add_object(dictionary! {
        "Type" => "ExtGState",
        "ca" => real(0.6),
        "CA" => real(0.6),
        "SMask" => dictionary! {
            "S" => "Form",
            "G" => gs_mask_form,
        },
    });
    let removed_mask_form = form_xobject(
        &mut doc,
        "% REMOVED-GS-MASK-MARK\n0.2 g 0 0 20 20 re f",
        Some(dictionary! {}),
        [0.0, 0.0, 20.0, 20.0],
    );
    let gs_removed = doc.add_object(dictionary! {
        "Type" => "ExtGState",
        "SMask" => dictionary! { "S" => "Form", "G" => removed_mask_form },
    });

    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! {
            "F1" => helvetica,
            "T3Keep" => type3_keep,
            "T3Removed" => type3_removed,
            "FRemoved" => font_removed,
        },
        "XObject" => dictionary! {
            "Im Keep" => image_keep,
            "ImInherit" => image_inherit,
            "FormNested" => form_nested,
            "FormInherit" => form_inherit,
            "FormRemoved" => form_removed,
            "ImRemoved" => image_removed,
        },
        "Pattern" => dictionary! {
            "PatKeep" => pattern_keep,
            "PatRemoved" => pattern_removed,
        },
        "Shading" => dictionary! {
            "ShKeep" => shading_keep,
            "ShRemoved" => shading_removed,
        },
        "ExtGState" => dictionary! {
            "GSKeep" => gs_keep,
            "GSRemoved" => gs_removed,
        },
        "ColorSpace" => dictionary! {
            "CSKeep" => vec![
                Object::Name(b"Separation".to_vec()),
                Object::Name(b"SpotKeep".to_vec()),
                Object::Name(b"DeviceRGB".to_vec()),
                Object::Reference(tint_keep),
            ],
            "CSRemoved" => vec![
                Object::Name(b"Separation".to_vec()),
                Object::Name(b"REMOVEDSPOTMARK".to_vec()),
                Object::Name(b"DeviceRGB".to_vec()),
                Object::Reference(tint_removed),
            ],
        },
        "Properties" => dictionary! {
            "PropKeep" => dictionary! {
                "MCID" => 0,
                "ActualText" => Object::string_literal("KEEP-MC-ACTUAL"),
            },
            "PropRemoved" => dictionary! {
                "MCID" => 1,
                "ActualText" => Object::string_literal("REMOVED-MC-ACTUAL"),
            },
        },
    });

    let kept_content_one = doc.add_object(compressed_stream(
        b"BT /F#31 20 Tf 48 735 Td (KEEP-PAGE-TEXT-MARK) Tj ET\n\
          BT /T3Keep 28 Tf 48 690 Td <01> Tj ET",
    ));
    let inline = |marker: &[u8]| -> Vec<u8> {
        let mut bytes = b"q 24 0 0 24 500 720 cm\nBI /W 8 /H 8 /BPC 8 /CS /RGB ID ".to_vec();
        for index in 0..(8 * 8 * 3) {
            bytes.push(marker[index % marker.len()]);
        }
        bytes.extend_from_slice(b" EI Q\n");
        bytes
    };
    let kept_content_two = doc.add_object(stream(&inline(b"KEEPINLINEPIXELDATA")));
    let kept_content_three = doc.add_object(stream_text(
        "q 1 0 0 1 460 650 cm /FormNested Do Q\n\
         q 1 0 0 1 500 650 cm /FormInherit Do Q\n\
         q 48 0 0 48 40 520 cm /Im#20Keep Do Q\n\
         q /Pattern cs /PatKeep scn 250 420 110 70 re f Q\n\
         q 360 420 100 60 re W n /ShKeep sh Q\n\
         q /GSKeep gs 0 0 1 rg 40 310 110 70 re f Q\n\
         q /CSKeep cs 1 scn 180 310 100 70 re f Q\n\
         /Span /PropKeep BDC 0.1 0.1 0.1 rg 300 310 60 40 re f EMC\n\
         q 1 0 0 1 40 230 cm /FormNested Do Q",
    ));

    let removed_inline = inline(b"REMOVEDINLINEIMAGEDATA");
    let removed_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 48 735 Td (REMOVED-PAGE-TEXT-MARK) Tj ET\n\
         BT /T3Removed 24 Tf 48 690 Td <01> Tj ET\n\
         BT /FRemoved 12 Tf 48 650 Td (REMOVED-FONT-TEXT-MARK) Tj ET\n\
         q 1 0 0 1 40 500 cm /FormRemoved Do Q\n\
         q 48 0 0 48 100 500 cm /ImRemoved Do Q\n\
         q /Pattern cs /PatRemoved scn 250 500 80 80 re f Q\n\
         q /ShRemoved sh Q\n\
         q /GSRemoved gs 0 0 1 rg 40 400 80 40 re f Q\n\
         q /CSRemoved cs 1 scn 180 400 80 40 re f Q\n\
         /Span /PropRemoved BDC 0 0 0 rg 300 400 40 40 re f EMC",
    ));
    let removed_content_two = doc.add_object(stream(&removed_inline));

    let kept_page = doc.add_object(page_object(
        pages_id,
        None,
        vec![
            Object::Reference(kept_content_one),
            Object::Reference(kept_content_two),
            Object::Reference(kept_content_three),
        ]
        .into(),
        None,
    ));
    let removed_page = doc.add_object(page_object(
        nested_pages_id,
        None,
        vec![
            Object::Reference(removed_content),
            Object::Reference(removed_content_two),
        ]
        .into(),
        None,
    ));
    doc.objects.insert(
        nested_pages_id,
        dictionary! {
            "Type" => "Pages",
            "Parent" => pages_id,
            "Kids" => vec![Object::Reference(removed_page)],
            "Count" => 1,
        }
        .into(),
    );
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(kept_page), Object::Reference(nested_pages_id)],
            "Count" => 2,
            "Resources" => resources_id,
        }
        .into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    let source = save_classic(&mut doc);

    ResourceFixture {
        source,
        keep: vec![0],
        removed_markers: vec![
            "IMAGE-REMOVED-MARK",
            "IMAGE-FORM-UNUSED-MARK",
            "IMAGE-PATTERN-UNUSED-MARK",
            "IMAGE-T3-UNUSED-MARK",
            "IMAGE-GS-UNUSED-MARK",
            "REMOVED-T3-MARK",
            "REMOVED-EMBEDDED-FONT-BYTES",
            "REMOVED-FORM-MARK",
            "REMOVED-PATTERN-MARK",
            "REMOVED-SHADING-MARK",
            "REMOVED-GS-MASK-MARK",
            "REMOVEDSPOTMARK",
            "REMOVED-MC-ACTUAL",
            "REMOVED-PAGE-TEXT-MARK",
            "REMOVED-FONT-TEXT-MARK",
            "REMOVEDINLINEIMAGEDATA",
        ],
        kept_markers: vec![
            "KEEP-PAGE-TEXT-MARK",
            "IMAGE-KEEP-MARK",
            "IMAGE-INHERIT-KEEP-MARK",
            "IMAGE-NESTED-KEEP-MARK",
            "IMAGE-PATTERN-KEEP-MARK",
        ],
    }
}
