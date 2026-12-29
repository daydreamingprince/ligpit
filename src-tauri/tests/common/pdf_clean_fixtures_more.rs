//! More made-up PDFs for page-removal tests: catalog extras, revisions,
//! object streams, JPEG bytes and damaged files.
#![allow(dead_code)]

use crate::common::pdf_clean_fixtures::{
    add_helvetica, compressed_stream, escape_text, marker_image, page_object, real, save,
    save_classic, stream_text,
};
use crate::common::pdf_clean_fixtures_ui::CleanFixture;
use lopdf::{
    dictionary, Document, EncryptionState, EncryptionVersion, IncrementalDocument, LoadOptions,
    Object, Permissions, SaveOptions, Stream,
};

/// All catalog and page extras that must be dropped, with a unique marker in
/// each one. Page 0 is kept and page 1 is removed.
pub fn build_extras_fixture() -> CleanFixture {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_content = doc.add_object(compressed_stream(
        "BT /F1 20 Tf 48 735 Td (KEEP-EXTRAS-TEXT) Tj ET".as_bytes(),
    ));
    let removed_content = doc.add_object(compressed_stream(
        "BT /F1 20 Tf 48 735 Td (REMOVED-EXTRAS-TEXT) Tj ET".as_bytes(),
    ));

    let page_metadata = |doc: &mut Document, marker: &str| {
        doc.add_object(Stream::new(
            dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
            format!("<x:xmpmeta>{marker}</x:xmpmeta>").into_bytes(),
        ))
    };
    let kept_metadata = page_metadata(&mut doc, "PAGE-KEPT-METADATA-MARK");
    let removed_metadata = page_metadata(&mut doc, "PAGE-REMOVED-METADATA-MARK");
    let kept_thumb = doc.add_object(marker_image("THUMB-KEPT-MARK", 8, 8));
    let removed_thumb = doc.add_object(marker_image("THUMB-REMOVED-MARK", 8, 8));
    let catalog_metadata = doc.add_object(compressed_stream(
        b"<x:xmpmeta>CATALOG-XMP-MARK</x:xmpmeta>",
    ));

    let mut kept_page = page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(kept_content),
        None,
    );
    kept_page.set("Metadata", Object::Reference(kept_metadata));
    kept_page.set("Thumb", Object::Reference(kept_thumb));
    kept_page.set(
        "PieceInfo",
        dictionary! {
            "MadeUpApp" => dictionary! {
                "LastModified" => Object::string_literal("D:20240202000000Z"),
                "Private" => Object::string_literal("PAGE-KEPT-PIECE-MARK"),
            },
        },
    );
    kept_page.set(
        "AA",
        dictionary! {
            "O" => dictionary! {
                "S" => "JavaScript",
                "JS" => Object::string_literal("PAGE-KEPT-AA-JS-MARK"),
            },
        },
    );
    kept_page.set(
        "LastModified",
        Object::string_literal("PAGE-KEPT-LAST-MOD-MARK"),
    );
    kept_page.set("Tabs", "S");
    kept_page.set("StructParents", 0);
    kept_page.set(
        "B",
        vec![Object::Reference(doc.add_object(dictionary! {
            "T" => Object::string_literal("BEAD-KEPT-MARK"),
        }))],
    );
    let kept_page_id = doc.add_object(kept_page);

    let mut removed_page = page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(removed_content),
        None,
    );
    removed_page.set("Metadata", Object::Reference(removed_metadata));
    removed_page.set("Thumb", Object::Reference(removed_thumb));
    removed_page.set(
        "PieceInfo",
        dictionary! {
            "MadeUpApp" => dictionary! {
                "Private" => Object::string_literal("PAGE-REMOVED-PIECE-MARK"),
            },
        },
    );
    let removed_page_id = doc.add_object(removed_page);
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![
                Object::Reference(kept_page_id),
                Object::Reference(removed_page_id),
            ],
            "Count" => 2,
        }
        .into(),
    );

    let attachment = doc.add_object(Stream::new(
        dictionary! { "Type" => "EmbeddedFile", "Subtype" => "text/plain" },
        b"ATTACHMENT-BODY-MARK".to_vec(),
    ));
    let filespec = doc.add_object(dictionary! {
        "Type" => "Filespec",
        "F" => Object::string_literal("ATTACHMENT-NAME-MARK.txt"),
        "UF" => Object::string_literal("ATTACHMENT-NAME-MARK.txt"),
        "EF" => dictionary! { "F" => attachment },
    });
    let outline_item = doc.add_object(dictionary! {
        "Title" => Object::string_literal("OUTLINE-EXTRAS-MARK"),
        "Dest" => vec![
            Object::Reference(removed_page_id),
            Object::Name(b"Fit".to_vec()),
        ],
    });
    let outlines = doc.add_object(dictionary! {
        "Type" => "Outlines",
        "First" => outline_item,
        "Last" => outline_item,
        "Count" => 1,
    });
    let ocg = doc.add_object(dictionary! {
        "Type" => "OCG",
        "Name" => Object::string_literal("OPTIONAL-CONTENT-NAME-MARK"),
    });
    let struct_elem = doc.add_object(dictionary! {
        "Type" => "StructElem",
        "S" => "P",
        "Alt" => Object::string_literal("ALT-TEXT-STRUCT-MARK"),
        "ActualText" => Object::string_literal("ACTUAL-TEXT-STRUCT-MARK"),
    });
    let struct_root = doc.add_object(dictionary! {
        "Type" => "StructTreeRoot",
        "K" => vec![Object::Reference(struct_elem)],
        "ParentTree" => dictionary! {
            "Nums" => vec![0.into(), Object::string_literal("PARENT-TREE-MARK")],
        },
    });
    let action = doc.add_object(dictionary! {
        "S" => "JavaScript",
        "JS" => Object::string_literal("NAMED-ACTION-BODY-MARK"),
    });
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "Metadata" => catalog_metadata,
        "Outlines" => outlines,
        "StructTreeRoot" => struct_root,
        "MarkInfo" => dictionary! { "Marked" => true },
        "Lang" => Object::string_literal("LANG-MARK"),
        "PageMode" => "UseOutlines",
        "PageLayout" => "SinglePage",
        "PageLabels" => dictionary! {
            "Nums" => vec![0.into(), dictionary! { "S" => "D", "P" => Object::string_literal("LABEL-PREFIX-MARK") }.into()],
        },
        "ViewerPreferences" => dictionary! { "DisplayDocTitle" => true },
        "OpenAction" => action,
        "AA" => dictionary! {
            "WC" => action,
        },
        "AF" => vec![Object::Reference(filespec)],
        "Names" => dictionary! {
            "EmbeddedFiles" => dictionary! {
                "Names" => vec![
                    Object::string_literal("ATTACHMENT-NAME-MARK.txt"),
                    Object::Reference(filespec),
                ],
            },
            "JavaScript" => dictionary! {
                "Names" => vec![
                    Object::string_literal("NAMED-ACTION-NAME-MARK"),
                    Object::Reference(action),
                ],
            },
        },
        "OCProperties" => dictionary! {
            "OCGs" => vec![Object::Reference(ocg)],
            "D" => dictionary! {
                "Name" => Object::string_literal("OC-CONFIG-MARK"),
                "Order" => vec![Object::Reference(ocg)],
            },
        },
    });
    let info = doc.add_object(dictionary! {
        "Title" => Object::string_literal("INFO-TITLE-MARK"),
        "Author" => Object::string_literal("INFO-AUTHOR-MARK"),
        "Subject" => Object::string_literal("INFO-SUBJECT-MARK"),
        "Producer" => Object::string_literal("PRODUCER-MARK"),
        "Creator" => Object::string_literal("CREATOR-MARK"),
        "CreationDate" => Object::string_literal("D:20200101000000Z-CREATION-MARK"),
        "ModDate" => Object::string_literal("D:20200202000000Z-MOD-MARK"),
    });
    let _ghost = doc.add_object(dictionary! {
        "Type" => "MadeUpGhost",
        "Marker" => Object::string_literal("GHOST-EXTRAS-MARK"),
    });
    doc.trailer.set("Root", catalog_id);
    doc.trailer.set("Info", info);
    doc.trailer.set(
        "ID",
        Object::Array(vec![
            Object::string_literal("TRAILER-ID-ONE-MARK"),
            Object::string_literal("TRAILER-ID-TWO-MARK"),
        ]),
    );
    let source = save(&mut doc);

    CleanFixture {
        source,
        keep: vec![0],
        removed_markers: vec![
            "REMOVED-EXTRAS-TEXT",
            "PAGE-KEPT-METADATA-MARK",
            "PAGE-REMOVED-METADATA-MARK",
            "THUMB-KEPT-MARK",
            "THUMB-REMOVED-MARK",
            "CATALOG-XMP-MARK",
            "PAGE-KEPT-PIECE-MARK",
            "PAGE-KEPT-AA-JS-MARK",
            "PAGE-KEPT-LAST-MOD-MARK",
            "BEAD-KEPT-MARK",
            "PAGE-REMOVED-PIECE-MARK",
            "ATTACHMENT-BODY-MARK",
            "ATTACHMENT-NAME-MARK.txt",
            "OUTLINE-EXTRAS-MARK",
            "OPTIONAL-CONTENT-NAME-MARK",
            "ALT-TEXT-STRUCT-MARK",
            "ACTUAL-TEXT-STRUCT-MARK",
            "PARENT-TREE-MARK",
            "NAMED-ACTION-BODY-MARK",
            "NAMED-ACTION-NAME-MARK",
            "LANG-MARK",
            "LABEL-PREFIX-MARK",
            "OC-CONFIG-MARK",
            "INFO-TITLE-MARK",
            "INFO-AUTHOR-MARK",
            "INFO-SUBJECT-MARK",
            "PRODUCER-MARK",
            "CREATOR-MARK",
            "CREATION-MARK",
            "MOD-MARK",
            "TRAILER-ID-ONE-MARK",
            "TRAILER-ID-TWO-MARK",
            "GHOST-EXTRAS-MARK",
        ],
        kept_markers: vec!["KEEP-EXTRAS-TEXT"],
    }
}

pub fn build_revision_and_ghost_fixture() -> CleanFixture {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_old_content = doc.add_object(compressed_stream(
        b"% BASE-REVISION-STALE-MARK\nBT /F1 18 Tf 48 735 Td (BASE-REVISION-STALE-MARK) Tj ET",
    ));
    let removed_content = doc.add_object(stream_text(
        "BT /F1 18 Tf 48 735 Td (REMOVED-REVISION-TEXT-MARK) Tj ET",
    ));
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(kept_old_content),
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
            "Kids" => vec![
                Object::Reference(kept_page),
                Object::Reference(removed_page),
            ],
            "Count" => 2,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    let _ghost = doc.add_object(dictionary! {
        "Type" => "MadeUpGhost",
        "Marker" => Object::string_literal("GHOST-BASE-OBJECT-MARK"),
    });
    let base = save_classic(&mut doc);
    let loaded_base = Document::load_mem_with_options(
        &base,
        LoadOptions {
            strict: true,
            ..LoadOptions::default()
        },
    )
    .expect("base revision loads strictly");

    let mut inc = IncrementalDocument::create_from(base, loaded_base);
    inc.opt_clone_object_to_new_document(kept_old_content)
        .expect("clone kept content into update");
    let updated = Stream::new(
        dictionary! {},
        b"BT /F1 18 Tf 48 735 Td (UPDATED-KEEP-TEXT) Tj ET".to_vec(),
    );
    inc.new_document.set_object(kept_old_content, updated);
    let mut source = Vec::new();
    inc.save_to(&mut source).expect("incremental save");
    source.extend_from_slice(b"\n% COMMENT-AFTER-EOF-MARK\nTRAILING-AFTER-EOF-MARK\n");
    CleanFixture {
        source,
        keep: vec![0],
        removed_markers: vec![
            "BASE-REVISION-STALE-MARK",
            "REMOVED-REVISION-TEXT-MARK",
            "GHOST-BASE-OBJECT-MARK",
            "COMMENT-AFTER-EOF-MARK",
            "TRAILING-AFTER-EOF-MARK",
        ],
        kept_markers: vec!["UPDATED-KEEP-TEXT"],
    }
}

pub fn build_object_stream_fixture() -> CleanFixture {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_content = doc.add_object(compressed_stream(
        b"BT /F1 18 Tf 48 735 Td (KEEP-OBJSTREAM-TEXT) Tj ET",
    ));
    let removed_content = doc.add_object(compressed_stream(
        b"BT /F1 18 Tf 48 735 Td (REMOVED-OBJSTREAM-TEXT) Tj ET",
    ));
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
            "Kids" => vec![
                Object::Reference(kept_page),
                Object::Reference(removed_page),
            ],
            "Count" => 2,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    let _ghost = doc.add_object(dictionary! {
        "Type" => "MadeUpGhost",
        "Marker" => Object::string_literal("OBJSTM-GHOST-MARK"),
    });
    let info = doc.add_object(dictionary! {
        "Producer" => Object::string_literal("OBJSTM-INFO-MARK"),
    });
    doc.trailer.set("Info", info);
    let mut source = Vec::new();
    doc.save_with_options(
        &mut source,
        SaveOptions {
            use_object_streams: true,
            use_xref_streams: true,
            ..SaveOptions::default()
        },
    )
    .expect("object stream save");
    CleanFixture {
        source,
        keep: vec![0],
        removed_markers: vec![
            "REMOVED-OBJSTREAM-TEXT",
            "OBJSTM-GHOST-MARK",
            "OBJSTM-INFO-MARK",
        ],
        kept_markers: vec!["KEEP-OBJSTREAM-TEXT"],
    }
}

pub fn make_jpeg_with_metadata(seed: u8, markers: &[&str]) -> Vec<u8> {
    let width = 24u32;
    let height = 24u32;
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            pixels.push(seed.wrapping_add((x * 9) as u8));
            pixels.push(seed.wrapping_add((y * 7) as u8));
            pixels.push(seed.wrapping_add(((x + y) * 5) as u8));
        }
    }
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85)
        .encode(&pixels, width, height, image::ExtendedColorType::Rgb8)
        .expect("made-up JPEG encodes");
    for marker in markers {
        let payload = if marker.starts_with("EXIF") {
            format!("Exif\0\0{marker}").into_bytes()
        } else {
            format!("http://ns.adobe.com/xap/1.0/\0{marker}").into_bytes()
        };
        let length = (payload.len() + 2) as u16;
        let mut segment = vec![0xff, 0xe1, (length >> 8) as u8, length as u8];
        segment.extend_from_slice(&payload);
        jpeg.splice(2..2, segment);
    }
    jpeg
}

pub fn build_jpeg_metadata_fixture() -> CleanFixture {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let kept_jpeg = make_jpeg_with_metadata(40, &["JPEG-EXIF-MARK", "JPEG-XMP-MARK"]);
    let removed_jpeg = make_jpeg_with_metadata(90, &["REMOVED-JPEG-METADATA-MARK"]);
    let image_dict = |width: i32, height: i32| {
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => width,
            "Height" => height,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
            "Filter" => "DCTDecode",
        }
    };
    let kept_image = doc.add_object(Stream::new(image_dict(24, 24), kept_jpeg));
    let removed_image = doc.add_object(Stream::new(image_dict(24, 24), removed_jpeg));
    let kept_resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "ImJpeg" => kept_image },
    });
    let removed_resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "ImJpeg" => removed_image },
    });
    let kept_content = doc.add_object(stream_text(
        "BT /F1 18 Tf 48 735 Td (KEEP-JPEG-PAGE-TEXT) Tj ET\n\
         q 120 0 0 120 100 500 cm /ImJpeg Do Q",
    ));
    let removed_content = doc.add_object(stream_text(
        "BT /F1 18 Tf 48 735 Td (REMOVED-JPEG-PAGE-TEXT) Tj ET\n\
         q 120 0 0 120 100 500 cm /ImJpeg Do Q",
    ));
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(kept_resources)),
        Object::Reference(kept_content),
        None,
    ));
    let removed_page = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(removed_resources)),
        Object::Reference(removed_content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![
                Object::Reference(kept_page),
                Object::Reference(removed_page),
            ],
            "Count" => 2,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    let source = save(&mut doc);
    CleanFixture {
        source,
        keep: vec![0],
        removed_markers: vec!["REMOVED-JPEG-PAGE-TEXT", "REMOVED-JPEG-METADATA-MARK"],
        kept_markers: vec!["KEEP-JPEG-PAGE-TEXT", "JPEG-EXIF-MARK", "JPEG-XMP-MARK"],
    }
}

pub fn build_text_pages(tokens: &[&str]) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
    });
    let mut kids = Vec::new();
    for token in tokens {
        let content = doc.add_object(stream_text(&format!(
            "BT /F1 20 Tf 48 735 Td ({}) Tj ET",
            escape_text(token)
        )));
        let page = doc.add_object(page_object(
            pages_id,
            Some(Object::Reference(resources)),
            Object::Reference(content),
            None,
        ));
        kids.push(Object::Reference(page));
    }
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => tokens.len() as i32,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

/// One small page with many separate text lines, in reading order. The peso
/// sign is written as byte 0x81 and mapped back by the font's ToUnicode table,
/// because WinAnsi has no glyph for it.
pub fn build_text_lines_page(lines: &[&str]) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let to_unicode = doc.add_object(stream_text(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /MadeUpPesoText def\n/CMapType 2 def\n\
         1 begincodespacerange\n<00> <FF>\nendcodespacerange\n\
         1 beginbfchar\n<81> <20B1>\nendbfchar\n\
         endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n",
    ));
    let font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
        "ToUnicode" => to_unicode,
    });
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
    });
    let escape_with_peso = |line: &str| {
        let mut out = String::new();
        for ch in line.chars() {
            if ch == '\u{20b1}' {
                out.push_str("\\201");
            } else {
                out.push_str(&escape_text(&ch.to_string()));
            }
        }
        out
    };
    let mut content = String::new();
    for (index, line) in lines.iter().enumerate() {
        let y = 760 - index as i32 * 18;
        content.push_str(&format!(
            "BT /F1 11 Tf 36 {} Td ({}) Tj ET\n",
            y,
            escape_with_peso(line)
        ));
    }
    let contents = doc.add_object(compressed_stream(content.as_bytes()));
    let page = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(contents),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page)],
            "Count" => 1,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

pub fn build_missing_resource_fixture() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let content = doc.add_object(stream_text("q 1 0 0 1 0 0 cm /AbsentForm Do Q"));
    let page = doc.add_object(page_object(
        pages_id,
        Some(dictionary! {}.into()),
        Object::Reference(content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page)],
            "Count" => 1,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

pub fn build_cycle_fixture() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let form_a_id = doc.new_object_id();
    let form_b_id = doc.new_object_id();
    doc.objects.insert(
        form_b_id,
        Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Form",
                "BBox" => vec![real(0.0), real(0.0), real(20.0), real(20.0)],
                "Resources" => dictionary! {
                    "XObject" => dictionary! { "LoopA" => form_a_id },
                },
            },
            b"/LoopA Do".to_vec(),
        )
        .into(),
    );
    doc.objects.insert(
        form_a_id,
        Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Form",
                "BBox" => vec![real(0.0), real(0.0), real(20.0), real(20.0)],
                "Resources" => dictionary! {
                    "XObject" => dictionary! { "LoopB" => form_b_id },
                },
            },
            b"/LoopB Do".to_vec(),
        )
        .into(),
    );
    let content = doc.add_object(stream_text("q /LoopA Do Q"));
    let page = doc.add_object(page_object(
        pages_id,
        Some(
            dictionary! {
                "XObject" => dictionary! { "LoopA" => form_a_id },
            }
            .into(),
        ),
        Object::Reference(content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page)],
            "Count" => 1,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

pub fn build_malformed_content_fixture() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let content = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf (unterminated string\\".to_vec(),
    ));
    let page = doc.add_object(page_object(
        pages_id,
        Some(dictionary! { "Font" => dictionary! { "F1" => font } }.into()),
        Object::Reference(content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page)],
            "Count" => 1,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

pub fn build_encrypted_fixture() -> Vec<u8> {
    let mut doc = Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let content = doc.add_object(stream_text(
        "BT /F1 16 Tf 48 735 Td (ENCRYPTED-SOURCE-TEXT) Tj ET",
    ));
    let page = doc.add_object(page_object(
        pages_id,
        Some(dictionary! { "Font" => dictionary! { "F1" => font } }.into()),
        Object::Reference(content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page)],
            "Count" => 1,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    doc.trailer.set(
        "ID",
        Object::Array(vec![
            Object::string_literal("0123456789abcdef"),
            Object::string_literal("0123456789abcdef"),
        ]),
    );
    let state = {
        let version = EncryptionVersion::V2 {
            document: &doc,
            owner_password: "made-up-owner",
            user_password: "made-up-user",
            key_length: 128,
            permissions: Permissions::all(),
        };
        EncryptionState::try_from(version).expect("encryption state")
    };
    doc.encrypt(&state).expect("encrypt made-up document");
    save_classic(&mut doc)
}

pub fn damage_startxref(source: &[u8]) -> Vec<u8> {
    let offset = source
        .windows(b"startxref".len())
        .rposition(|window| window == b"startxref")
        .expect("source has startxref");
    let mut damaged = source.to_vec();
    let line_start = offset + b"startxref".len();
    let digit_start = source[line_start..]
        .iter()
        .position(|byte| byte.is_ascii_digit())
        .map(|position| line_start + position)
        .expect("startxref has digits");
    for byte in &mut damaged[digit_start..digit_start + 10.min(source.len() - digit_start)] {
        if byte.is_ascii_digit() {
            *byte = b'9';
        }
    }
    damaged
}

pub fn is_damaged_refused(source: &[u8]) -> bool {
    let strict = Document::load_mem_with_options(
        source,
        LoadOptions {
            strict: true,
            ..LoadOptions::default()
        },
    );
    strict.is_err()
}
