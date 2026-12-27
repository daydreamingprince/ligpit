//! Measurement support for the PDF engine proof (v8 plan, section 9 step 0).
//!
//! Everything here uses made-up documents generated in memory. No real files,
//! names or network access are involved.

#![allow(dead_code)]

use ligpit_lib::pdf;
use lopdf::{
    dictionary, Dictionary, Document, EncryptionState, EncryptionVersion, LoadOptions, Object,
    ObjectId, Permissions, Stream,
};
use pdfium_render::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// One serialized PDFium instance and process helpers
// ---------------------------------------------------------------------------

static SERIAL: Mutex<()> = Mutex::new(());

pub fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

static PDFIUM: OnceLock<Result<Pdfium, String>> = OnceLock::new();

/// Loads the bundled PDFium once for this test process. The production
/// `render_page` and `extract_pages` entry points spawn a separate helper
/// process, so this static instance can coexist with them.
pub fn pdfium() -> &'static Pdfium {
    let loaded = PDFIUM.get_or_init(|| {
        let path = pdf::library_path().map_err(|error| error.to_string())?;
        let bindings = Pdfium::bind_to_library(&path).map_err(|error| error.to_string())?;
        Ok(Pdfium::new(bindings))
    });
    match loaded {
        Ok(pdfium) => pdfium,
        Err(error) => panic!("bundled PDFium could not be loaded: {error}"),
    }
}

pub fn pdfium_error_label(error: &PdfiumError) -> String {
    match error {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
            "password".to_string()
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::SecurityError) => {
            "security".to_string()
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FileError) => {
            "file".to_string()
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FormatError) => {
            "format".to_string()
        }
        other => format!("{other:?}"),
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn find_last_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .rposition(|window| window == needle)
}

// ---------------------------------------------------------------------------
// Small lopdf document builders
// ---------------------------------------------------------------------------

pub fn escape_pdf_text(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

pub fn save_doc(doc: &mut Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("synthetic PDF should save");
    bytes
}

pub fn save_doc_classic(doc: &mut Document) -> Vec<u8> {
    doc.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceTable;
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)
        .expect("synthetic PDF should save with a classic xref table");
    bytes
}

pub fn add_helvetica(doc: &mut Document) -> ObjectId {
    doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    })
}

pub fn content_stream(content: &str, compress: bool) -> Stream {
    let mut stream = Stream::new(dictionary! {}, content.as_bytes().to_vec());
    if compress {
        stream.compress().expect("content stream compresses");
    }
    stream
}

pub fn add_text_page(
    doc: &mut Document,
    pages_id: ObjectId,
    font_id: ObjectId,
    token: &str,
    media: [f32; 4],
) -> ObjectId {
    let content = format!("BT /F1 24 Tf 72 700 Td ({}) Tj ET", escape_pdf_text(token));
    let content_id = doc.add_object(content_stream(&content, false));
    doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![
            Object::from(media[0]),
            Object::from(media[1]),
            Object::from(media[2]),
            Object::from(media[3]),
        ],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => content_id,
    })
}

fn build_text_document_object(pages: &[&str]) -> Document {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = add_helvetica(&mut doc);
    let mut kids = Vec::new();
    for token in pages {
        let page_id = add_text_page(&mut doc, pages_id, font_id, token, [0.0, 0.0, 612.0, 792.0]);
        kids.push(Object::Reference(page_id));
    }
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => pages.len() as i32,
        }
        .into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc
}

pub fn build_text_document(pages: &[&str]) -> Vec<u8> {
    let mut doc = build_text_document_object(pages);
    save_doc(&mut doc)
}

/// A tiny RGB image stream whose decompressed pixels contain `marker` repeated.
pub fn marker_image_stream(marker: &str, width: i32, height: i32) -> Stream {
    let needed = (width * height * 3) as usize;
    let pattern = marker.as_bytes();
    let mut pixels = Vec::with_capacity(needed);
    while pixels.len() < needed {
        let remaining = needed - pixels.len();
        let take = remaining.min(pattern.len());
        pixels.extend_from_slice(&pattern[..take]);
    }
    let mut stream = Stream::new(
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
    stream.compress().expect("image stream compresses");
    stream
}

// ---------------------------------------------------------------------------
// Q1 fixture: three and two unique text pages
// ---------------------------------------------------------------------------

pub const Q1_SOURCE_A_TOKENS: &[&str] = &["ALPHA-ONE", "ALPHA-TWO", "ALPHA-THREE"];
pub const Q1_SOURCE_B_TOKENS: &[&str] = &["BRAVO-ONE", "BRAVO-TWO"];
pub const Q1_EXPECTED_TOKENS: &[&str] = &[
    "ALPHA-THREE",
    "ALPHA-ONE",
    "ALPHA-THREE",
    "ALPHA-TWO",
    "BRAVO-TWO",
    "BRAVO-ONE",
];

// ---------------------------------------------------------------------------
// Q2 fixture: 4 pages, page 2 carries unique text and a unique picture
// ---------------------------------------------------------------------------

pub const Q2_MARKERS: &[&str] = &[
    "ZEBRA-REMOVED-9271",
    "PICMARK9",
    "TITLE-MARK-5501",
    "XMP-MARK-5502",
    "OUTLINE-MARK-5503",
    "ATTACH-NAME-5504",
    "ATTACH-BODY-5505",
    "GHOST-MARK-5506",
];

pub const Q2_REMOVED_PAGE_NUMBER: u32 = 2;

pub fn build_removed_content_fixture() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = add_helvetica(&mut doc);

    let image_id = doc.add_object(marker_image_stream("PICMARK9", 8, 8));
    // All four pages share one resources dictionary that mentions the secret
    // picture. Only page 2 draws it. This is the shared-resource case the plan
    // warns about.
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
        "XObject" => dictionary! { "ImSecretPic" => image_id },
    });

    let tokens = [
        "RETAINED-PAGE-ONE",
        "ZEBRA-REMOVED-9271",
        "RETAINED-PAGE-THREE",
        "RETAINED-PAGE-FOUR",
    ];
    let mut page_ids = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let mut content = format!("BT /F1 24 Tf 72 700 Td ({}) Tj ET", escape_pdf_text(token));
        if index == 1 {
            content.push_str(" q 40 0 0 40 100 560 cm /ImSecretPic Do Q");
        }
        let content_id = doc.add_object(content_stream(&content, true));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => resources_id,
            "Contents" => content_id,
        });
        page_ids.push(page_id);
    }
    let kids: Vec<Object> = page_ids.iter().map(|id| Object::Reference(*id)).collect();
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => 4,
        }
        .into(),
    );

    let mut xmp = Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        b"<x:xmpmeta>XMP-MARK-5502</x:xmpmeta>".to_vec(),
    );
    xmp.compress().expect("xmp compresses");
    let metadata_id = doc.add_object(xmp);

    let outlines_id = doc.new_object_id();
    let outline_item_id = doc.add_object(dictionary! {
        "Title" => Object::string_literal("OUTLINE-MARK-5503"),
        "Parent" => outlines_id,
        "Dest" => vec![
            Object::Reference(page_ids[0]),
            Object::Name(b"Fit".to_vec()),
        ],
    });
    doc.objects.insert(
        outlines_id,
        dictionary! {
            "Type" => "Outlines",
            "First" => outline_item_id,
            "Last" => outline_item_id,
            "Count" => 1,
        }
        .into(),
    );

    let mut attachment = Stream::new(
        dictionary! {
            "Type" => "EmbeddedFile",
            "Subtype" => "text#2Fplain",
        },
        b"ATTACH-BODY-5505".to_vec(),
    );
    attachment.compress().expect("attachment compresses");
    let attachment_stream_id = doc.add_object(attachment);
    let filespec_id = doc.add_object(dictionary! {
        "Type" => "Filespec",
        "F" => Object::string_literal("ATTACH-NAME-5504.txt"),
        "UF" => Object::string_literal("ATTACH-NAME-5504.txt"),
        "EF" => dictionary! { "F" => attachment_stream_id },
    });

    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "Metadata" => metadata_id,
        "Outlines" => outlines_id,
        "Names" => dictionary! {
            "EmbeddedFiles" => dictionary! {
                "Names" => vec![
                    Object::string_literal("ATTACH-NAME-5504.txt"),
                    Object::Reference(filespec_id),
                ],
            },
        },
    });

    let info_id = doc.add_object(dictionary! {
        "Title" => Object::string_literal("TITLE-MARK-5501"),
    });

    // An object that nothing refers to. lopdf writes it into the file unless
    // pruning happens; PDFium never sees it as part of the document graph.
    let _ghost = doc.add_object(dictionary! {
        "Type" => "MadeUpGhost",
        "Marker" => Object::string_literal("GHOST-MARK-5506"),
    });

    doc.trailer.set("Root", catalog_id);
    doc.trailer.set("Info", info_id);
    save_doc(&mut doc)
}

// ---------------------------------------------------------------------------
// Q4 fixture: rotation, inherited rotation, nonzero crop box, odd page sizes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct PagePicture {
    /// Expected width / height of the rendered page, in points.
    pub width_pts: f32,
    pub height_pts: f32,
    /// Expected corner of the red square and the blue square on the rendered page.
    pub red_corner: &'static str,
    pub blue_corner: &'static str,
    /// True if a green square outside the crop box must not appear.
    pub clipped_green: bool,
}

pub const Q4_RED_CONTENT: &str = "1 0 0 rg ";
pub const Q4_BLUE_CONTENT: &str = "0 0 1 rg ";
pub const Q4_GREEN_CONTENT: &str = "0 0.8 0 rg ";

fn rect_fill(color: &str, x: f32, y: f32, w: f32, h: f32) -> String {
    format!("{color}{x} {y} {w} {h} re f ")
}

pub fn q4_pages() -> [PagePicture; 5] {
    [
        PagePicture {
            width_pts: 200.0,
            height_pts: 300.0,
            red_corner: "top-right",
            blue_corner: "bottom-left",
            clipped_green: false,
        },
        PagePicture {
            width_pts: 300.0,
            height_pts: 200.0,
            red_corner: "bottom-right",
            blue_corner: "top-left",
            clipped_green: false,
        },
        PagePicture {
            width_pts: 200.0,
            height_pts: 120.0,
            red_corner: "top-left",
            blue_corner: "bottom-right",
            clipped_green: true,
        },
        PagePicture {
            width_pts: 171.0,
            height_pts: 300.0,
            red_corner: "bottom-left",
            blue_corner: "top-right",
            clipped_green: true,
        },
        PagePicture {
            width_pts: 333.0,
            height_pts: 211.0,
            red_corner: "top-left",
            blue_corner: "bottom-right",
            clipped_green: false,
        },
    ]
}

pub fn build_rotation_crop_fixture() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let root_pages_id = doc.new_object_id();
    let font_id = add_helvetica(&mut doc);
    let mut root_kids: Vec<Object> = Vec::new();

    // Page 1: direct /Rotate 90, media box 300 x 200.
    let p1_content = format!(
        "{}{}",
        rect_fill(Q4_RED_CONTENT, 10.0, 170.0, 30.0, 20.0),
        rect_fill(Q4_BLUE_CONTENT, 260.0, 10.0, 30.0, 20.0)
    );
    let p1_content_id = doc.add_object(content_stream(&p1_content, false));
    let p1_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => root_pages_id,
        "MediaBox" => vec![Object::from(0.0), Object::from(0.0), Object::from(300.0), Object::from(200.0)],
        "Rotate" => 90,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => p1_content_id,
    });
    root_kids.push(Object::Reference(p1_id));

    // Page 2: /Rotate 180 inherited from an intermediate /Pages node.
    let nested_pages_id = doc.new_object_id();
    let p2_id = doc.new_object_id();
    let p2_content = format!(
        "{}{}",
        rect_fill(Q4_RED_CONTENT, 10.0, 170.0, 30.0, 20.0),
        rect_fill(Q4_BLUE_CONTENT, 260.0, 10.0, 30.0, 20.0)
    );
    let p2_content_id = doc.add_object(content_stream(&p2_content, false));
    doc.objects.insert(
        p2_id,
        dictionary! {
            "Type" => "Page",
            "Parent" => nested_pages_id,
            "MediaBox" => vec![Object::from(0.0), Object::from(0.0), Object::from(300.0), Object::from(200.0)],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
            "Contents" => p2_content_id,
        }
        .into(),
    );
    doc.objects.insert(
        nested_pages_id,
        dictionary! {
            "Type" => "Pages",
            "Parent" => root_pages_id,
            "Kids" => vec![Object::Reference(p2_id)],
            "Count" => 1,
            "Rotate" => 180,
        }
        .into(),
    );
    root_kids.push(Object::Reference(nested_pages_id));

    // Page 3: nonzero CropBox with a green square outside the crop box.
    let p3_content = format!(
        "{}{}{}",
        rect_fill(Q4_GREEN_CONTENT, 10.0, 80.0, 20.0, 20.0),
        rect_fill(Q4_RED_CONTENT, 55.0, 135.0, 30.0, 15.0),
        rect_fill(Q4_BLUE_CONTENT, 215.0, 45.0, 30.0, 20.0)
    );
    let p3_content_id = doc.add_object(content_stream(&p3_content, false));
    let p3_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => root_pages_id,
        "MediaBox" => vec![Object::from(0.0), Object::from(0.0), Object::from(300.0), Object::from(200.0)],
        "CropBox" => vec![Object::from(50.0), Object::from(40.0), Object::from(250.0), Object::from(160.0)],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => p3_content_id,
    });
    root_kids.push(Object::Reference(p3_id));

    // Page 4: odd page size, CropBox not at zero, /Rotate 270.
    let p4_content = format!(
        "{}{}{}",
        rect_fill(Q4_GREEN_CONTENT, 2.0, 2.0, 6.0, 6.0),
        rect_fill(Q4_RED_CONTENT, 25.0, 165.0, 35.0, 15.0),
        rect_fill(Q4_BLUE_CONTENT, 260.0, 30.0, 35.0, 15.0)
    );
    let p4_content_id = doc.add_object(content_stream(&p4_content, false));
    let p4_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => root_pages_id,
        "MediaBox" => vec![Object::from(0.0), Object::from(0.0), Object::from(333.0), Object::from(211.0)],
        "CropBox" => vec![Object::from(10.0), Object::from(20.0), Object::from(310.0), Object::from(191.0)],
        "Rotate" => 270,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => p4_content_id,
    });
    root_kids.push(Object::Reference(p4_id));

    // Page 5: odd page size, no rotation. Used for the turning test.
    let p5_content = format!(
        "{}{}",
        rect_fill(Q4_RED_CONTENT, 15.0, 180.0, 35.0, 18.0),
        rect_fill(Q4_BLUE_CONTENT, 285.0, 15.0, 35.0, 18.0)
    );
    let p5_content_id = doc.add_object(content_stream(&p5_content, false));
    let p5_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => root_pages_id,
        "MediaBox" => vec![Object::from(0.0), Object::from(0.0), Object::from(333.0), Object::from(211.0)],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => p5_content_id,
    });
    root_kids.push(Object::Reference(p5_id));

    doc.objects.insert(
        root_pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => root_kids,
            "Count" => 5,
        }
        .into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => root_pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_doc(&mut doc)
}

// ---------------------------------------------------------------------------
// Q5 fixture: filled form field, ticked box, sticky note, link
// ---------------------------------------------------------------------------

pub const Q5_FIELD_A_VALUE: &str = "WILMA-KEEPSAKE-71";
pub const Q5_FIELD_B_VALUE: &str = "NO-AP-VALUE-88";
pub const Q5_CHECKBOX_NAME: &str = "TickedBox";
pub const Q5_NOTE_CONTENTS: &str = "PAGE-NOTE-42";
pub const Q5_LINK_URI: &str = "https://example.invalid/note-link";

pub const Q5_FIELD_A_RECT: [f32; 4] = [60.0, 600.0, 300.0, 636.0];
pub const Q5_FIELD_B_RECT: [f32; 4] = [60.0, 540.0, 300.0, 576.0];
pub const Q5_CHECKBOX_RECT: [f32; 4] = [60.0, 480.0, 84.0, 504.0];
pub const Q5_NOTE_RECT: [f32; 4] = [430.0, 700.0, 454.0, 724.0];
pub const Q5_LINK_RECT: [f32; 4] = [60.0, 440.0, 300.0, 465.0];

pub fn build_form_fixture() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let page_id = doc.new_object_id();
    let helvetica_id = add_helvetica(&mut doc);
    let form_helvetica_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });

    // Text field A: /V and a red appearance stream with the value drawn in it.
    let ap_a_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![Object::from(0.0), Object::from(0.0), Object::from(240.0), Object::from(36.0)],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => form_helvetica_id } },
        },
        format!(
            "1 0 0 rg BT /F1 16 Tf 4 10 Td ({}) Tj ET",
            escape_pdf_text(Q5_FIELD_A_VALUE)
        )
        .into_bytes(),
    ));
    let field_a_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::string_literal("FilledField"),
        "V" => Object::string_literal(Q5_FIELD_A_VALUE),
        "DA" => Object::string_literal("/Helv 16 Tf 0 g"),
        "Rect" => vec![
            Object::from(Q5_FIELD_A_RECT[0]),
            Object::from(Q5_FIELD_A_RECT[1]),
            Object::from(Q5_FIELD_A_RECT[2]),
            Object::from(Q5_FIELD_A_RECT[3]),
        ],
        "F" => 4,
        "P" => page_id,
        "AP" => dictionary! { "N" => ap_a_id },
    });

    // Text field B: /V only, no /AP. Measures whether the form engine draws a
    // value that has no appearance stream.
    let field_b_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::string_literal("NoAppearanceField"),
        "V" => Object::string_literal(Q5_FIELD_B_VALUE),
        "DA" => Object::string_literal("/Helv 16 Tf 0 g"),
        "Rect" => vec![
            Object::from(Q5_FIELD_B_RECT[0]),
            Object::from(Q5_FIELD_B_RECT[1]),
            Object::from(Q5_FIELD_B_RECT[2]),
            Object::from(Q5_FIELD_B_RECT[3]),
        ],
        "F" => 4,
        "P" => page_id,
    });

    // Ticked checkbox: green filled square in the /Yes appearance.
    let ap_yes_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![Object::from(0.0), Object::from(0.0), Object::from(24.0), Object::from(24.0)],
        },
        b"0 0.7 0 rg 4 4 16 16 re f".to_vec(),
    ));
    let ap_off_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![Object::from(0.0), Object::from(0.0), Object::from(24.0), Object::from(24.0)],
        },
        b"0 0 0 rg 0 0 0 0 re f".to_vec(),
    ));
    let checkbox_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Btn",
        "T" => Object::string_literal(Q5_CHECKBOX_NAME),
        "V" => "Yes",
        "AS" => "Yes",
        "Rect" => vec![
            Object::from(Q5_CHECKBOX_RECT[0]),
            Object::from(Q5_CHECKBOX_RECT[1]),
            Object::from(Q5_CHECKBOX_RECT[2]),
            Object::from(Q5_CHECKBOX_RECT[3]),
        ],
        "F" => 4,
        "P" => page_id,
        "AP" => dictionary! { "N" => dictionary! { "Yes" => ap_yes_id, "Off" => ap_off_id } },
    });

    // Sticky note annotation: standard /Subtype /Text with no appearance stream.
    let note_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "T" => Object::string_literal("NoteWriterMadeUp"),
        "Contents" => Object::string_literal(Q5_NOTE_CONTENTS),
        "Name" => "Note",
        "C" => vec![Object::from(1.0), Object::from(0.9), Object::from(0.0)],
        "Rect" => vec![
            Object::from(Q5_NOTE_RECT[0]),
            Object::from(Q5_NOTE_RECT[1]),
            Object::from(Q5_NOTE_RECT[2]),
            Object::from(Q5_NOTE_RECT[3]),
        ],
        "F" => 4,
        "P" => page_id,
    });

    let link_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![
            Object::from(Q5_LINK_RECT[0]),
            Object::from(Q5_LINK_RECT[1]),
            Object::from(Q5_LINK_RECT[2]),
            Object::from(Q5_LINK_RECT[3]),
        ],
        "Border" => vec![0.into(), 0.into(), 1.into()],
        "A" => dictionary! {
            "S" => "URI",
            "URI" => Object::string_literal(Q5_LINK_URI),
        },
    });

    let page_content_id = doc.add_object(content_stream(
        "BT /F1 22 Tf 72 730 Td (FORM-PAGE-BASE) Tj ET",
        false,
    ));
    doc.objects.insert(
        page_id,
        dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => helvetica_id } },
            "Contents" => page_content_id,
            "Annots" => vec![
                Object::Reference(field_a_id),
                Object::Reference(field_b_id),
                Object::Reference(checkbox_id),
                Object::Reference(note_id),
                Object::Reference(link_id),
            ],
        }
        .into(),
    );
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page_id)],
            "Count" => 1,
        }
        .into(),
    );

    let acroform_id = doc.add_object(dictionary! {
        "Fields" => vec![Object::Reference(field_a_id), Object::Reference(field_b_id), Object::Reference(checkbox_id)],
        "DA" => Object::string_literal("/Helv 16 Tf 0 g"),
        "DR" => dictionary! {
            "Font" => dictionary! { "Helv" => form_helvetica_id },
        },
    });
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "AcroForm" => acroform_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_doc(&mut doc)
}

// ---------------------------------------------------------------------------
// Q6 fixture: links, bookmark, form field, attachment, tags, signature field
// ---------------------------------------------------------------------------

pub const Q6_LINK_URI: &str = "https://example.invalid/made-up-link";
pub const Q6_BOOKMARK_TITLE: &str = "MADE-UP-BOOKMARK";
pub const Q6_FIELD_NAME: &str = "MadeUpTextField";
pub const Q6_FIELD_VALUE: &str = "MadeUpFieldValue";
pub const Q6_SIGNATURE_FIELD: &str = "MadeUpSignatureField";
pub const Q6_ATTACHMENT_NAME: &str = "made-up-feature-attachment.txt";
pub const Q6_ATTACHMENT_BODY: &str = "FEATURE-ATTACHMENT-BODY-61";
pub const Q6_PAGE_ONE_TOKEN: &str = "FEATURE-PAGE-ONE";
pub const Q6_PAGE_TWO_TOKEN: &str = "FEATURE-PAGE-TWO";

pub fn build_feature_fixture() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let page1_id = doc.new_object_id();
    let page2_id = doc.new_object_id();
    let helvetica_id = add_helvetica(&mut doc);

    let p1_content_id = doc.add_object(content_stream(
        &format!("/P <</MCID 0>> BDC BT /F1 24 Tf 72 700 Td ({Q6_PAGE_ONE_TOKEN}) Tj ET EMC"),
        false,
    ));
    doc.objects.insert(
        page1_id,
        dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => helvetica_id } },
            "Contents" => p1_content_id,
            "StructParents" => 0,
        }
        .into(),
    );
    let p2_content_id = doc.add_object(content_stream(
        &format!("BT /F1 24 Tf 72 700 Td ({Q6_PAGE_TWO_TOKEN}) Tj ET"),
        false,
    ));
    doc.objects.insert(
        page2_id,
        dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => helvetica_id } },
            "Contents" => p2_content_id,
        }
        .into(),
    );

    // Two links: one URI action, one internal destination to page 2.
    let uri_link_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![72.into(), 650.into(), 250.into(), 675.into()],
        "Border" => vec![0.into(), 0.into(), 1.into()],
        "A" => dictionary! {
            "S" => "URI",
            "URI" => Object::string_literal(Q6_LINK_URI),
        },
    });
    let goto_link_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![72.into(), 610.into(), 250.into(), 635.into()],
        "Border" => vec![0.into(), 0.into(), 1.into()],
        "Dest" => vec![
            Object::Reference(page2_id),
            Object::Name(b"Fit".to_vec()),
        ],
    });

    // Form text field widget.
    let field_ap_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 228.into(), 30.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "Helv" => helvetica_id } },
        },
        format!(
            "0 0 0 rg BT /Helv 14 Tf 2 8 Td ({}) Tj ET",
            escape_pdf_text(Q6_FIELD_VALUE)
        )
        .into_bytes(),
    ));
    let text_field_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::string_literal(Q6_FIELD_NAME),
        "V" => Object::string_literal(Q6_FIELD_VALUE),
        "DA" => Object::string_literal("/Helv 14 Tf 0 g"),
        "Rect" => vec![72.into(), 540.into(), 300.into(), 570.into()],
        "F" => 4,
        "P" => page1_id,
        "AP" => dictionary! { "N" => field_ap_id },
    });

    // Unsigned, test-invented signature field. No cryptographic signature.
    let sig_field_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Sig",
        "T" => Object::string_literal(Q6_SIGNATURE_FIELD),
        "Rect" => vec![350.into(), 540.into(), 500.into(), 570.into()],
        "F" => 4,
        "P" => page1_id,
    });

    let _ = uri_link_id;
    let _ = goto_link_id;
    let annots = vec![
        Object::Reference(uri_link_id),
        Object::Reference(goto_link_id),
        Object::Reference(text_field_id),
        Object::Reference(sig_field_id),
    ];
    if let Some(Object::Dictionary(dict)) = doc.objects.get_mut(&page1_id) {
        dict.set("Annots", Object::Array(annots));
    }

    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page1_id), Object::Reference(page2_id)],
            "Count" => 2,
        }
        .into(),
    );

    // Bookmark / outline.
    let outlines_id = doc.new_object_id();
    let bookmark_id = doc.add_object(dictionary! {
        "Title" => Object::string_literal(Q6_BOOKMARK_TITLE),
        "Parent" => outlines_id,
        "Dest" => vec![
            Object::Reference(page1_id),
            Object::Name(b"Fit".to_vec()),
        ],
    });
    doc.objects.insert(
        outlines_id,
        dictionary! {
            "Type" => "Outlines",
            "First" => bookmark_id,
            "Last" => bookmark_id,
            "Count" => 1,
        }
        .into(),
    );

    // AcroForm.
    let acroform_id = doc.add_object(dictionary! {
        "Fields" => vec![Object::Reference(text_field_id), Object::Reference(sig_field_id)],
        "DA" => Object::string_literal("/Helv 14 Tf 0 g"),
        "DR" => dictionary! {
            "Font" => dictionary! { "Helv" => helvetica_id },
        },
    });

    // Attachment.
    let attachment_stream_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "EmbeddedFile",
            "Subtype" => "text#2Fplain",
        },
        Q6_ATTACHMENT_BODY.as_bytes().to_vec(),
    ));
    let filespec_id = doc.add_object(dictionary! {
        "Type" => "Filespec",
        "F" => Object::string_literal(Q6_ATTACHMENT_NAME),
        "UF" => Object::string_literal(Q6_ATTACHMENT_NAME),
        "EF" => dictionary! { "F" => attachment_stream_id },
    });

    // Screen-reader tags.
    let struct_root_id = doc.new_object_id();
    let doc_elem_id = doc.add_object(dictionary! {
        "Type" => "StructElem",
        "S" => "Document",
        "P" => struct_root_id,
    });
    let child_p_id = doc.add_object(dictionary! {
        "Type" => "StructElem",
        "S" => "P",
        "P" => doc_elem_id,
        "Pg" => page1_id,
        "K" => 0,
    });
    if let Some(Object::Dictionary(dict)) = doc.objects.get_mut(&doc_elem_id) {
        dict.set("K", Object::Array(vec![Object::Reference(child_p_id)]));
    }
    doc.objects.insert(
        struct_root_id,
        dictionary! {
            "Type" => "StructTreeRoot",
            "K" => vec![Object::Reference(doc_elem_id)],
        }
        .into(),
    );

    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "Outlines" => outlines_id,
        "AcroForm" => acroform_id,
        "MarkInfo" => dictionary! { "Marked" => true },
        "StructTreeRoot" => struct_root_id,
        "Names" => dictionary! {
            "EmbeddedFiles" => dictionary! {
                "Names" => vec![
                    Object::string_literal(Q6_ATTACHMENT_NAME),
                    Object::Reference(filespec_id),
                ],
            },
        },
    });
    doc.trailer.set("Root", catalog_id);
    save_doc(&mut doc)
}

// ---------------------------------------------------------------------------
// Q7 / Q8 fixtures
// ---------------------------------------------------------------------------

/// 200 pages sharing one large RGB picture and one font. Each page has unique
/// text.
pub fn build_shared_image_font_document(pages: usize, token_prefix: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = add_helvetica(&mut doc);

    // 320 x 320 RGB pseudo-random pixels, large enough that a duplicated picture
    // is easy to see in the file size. The marker is not needed for rendering.
    let width = 320u32;
    let height = 320u32;
    let pixel_bytes = (width * height * 3) as usize;
    let mut pixels = Vec::with_capacity(pixel_bytes);
    let mut state = 0x1234_5678u32;
    for _ in 0..pixel_bytes {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        pixels.push((state >> 24) as u8);
    }
    let mut image = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => width as i32,
            "Height" => height as i32,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
        },
        pixels,
    );
    image.compress().expect("large shared image compresses");
    let image_id = doc.add_object(image);
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
        "XObject" => dictionary! { "ImShared" => image_id },
    });

    let mut kids = Vec::with_capacity(pages);
    for index in 0..pages {
        let token = format!("{token_prefix}{:04}", index + 1);
        let content =
            format!("BT /F1 18 Tf 72 720 Td ({token}) Tj ET q 40 0 0 40 72 620 cm /ImShared Do Q");
        let content_id = doc.add_object(content_stream(&content, true));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => resources_id,
            "Contents" => content_id,
        });
        kids.push(Object::Reference(page_id));
    }
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => pages as i32,
        }
        .into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_doc(&mut doc)
}

/// Many text pages with one shared font and unique text per page.
pub fn build_large_text_document(pages: usize, token_prefix: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = add_helvetica(&mut doc);
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let mut kids = Vec::with_capacity(pages);
    for index in 0..pages {
        let token = format!("{token_prefix}{:05}", index + 1);
        let content = format!("BT /F1 18 Tf 72 720 Td ({token}) Tj ET");
        let content_id = doc.add_object(content_stream(&content, true));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => resources_id,
            "Contents" => content_id,
        });
        kids.push(Object::Reference(page_id));
    }
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => pages as i32,
        }
        .into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_doc(&mut doc)
}

/// Many text pages, each with its own small 16 x 16 RGB picture.
pub fn build_large_picture_document(pages: usize, token_prefix: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = add_helvetica(&mut doc);
    let mut kids = Vec::with_capacity(pages);
    for index in 0..pages {
        let token = format!("{token_prefix}{:05}", index + 1);
        let mut pixels = Vec::with_capacity(16 * 16 * 3);
        for pixel in 0..(16 * 16) {
            pixels.push((index * 7 + pixel) as u8);
            pixels.push((index * 13 + pixel * 3) as u8);
            pixels.push((index * 29 + pixel * 5) as u8);
        }
        let mut image = Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => 16,
                "Height" => 16,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
            },
            pixels,
        );
        image.compress().expect("small page picture compresses");
        let image_id = doc.add_object(image);
        let content =
            format!("BT /F1 18 Tf 72 720 Td ({token}) Tj ET q 32 0 0 32 72 650 cm /ImP Do Q");
        let content_id = doc.add_object(content_stream(&content, true));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_id },
                "XObject" => dictionary! { "ImP" => image_id },
            },
            "Contents" => content_id,
        });
        kids.push(Object::Reference(page_id));
    }
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => pages as i32,
        }
        .into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_doc(&mut doc)
}

// ---------------------------------------------------------------------------
// Q9 fixtures: bad files
// ---------------------------------------------------------------------------

pub const LOCKED_PASSWORD: &str = "made-up-pass-77";
pub const LOCKED_OWNER_PASSWORD: &str = "made-up-owner-33";

pub fn build_locked_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = add_helvetica(&mut doc);
    let page_id = add_text_page(
        &mut doc,
        pages_id,
        font_id,
        "LOCKED-PAGE-ONE",
        [0.0, 0.0, 612.0, 792.0],
    );
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(page_id)],
            "Count" => 1,
        }
        .into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.trailer.set(
        "ID",
        vec![
            Object::string_literal("made-up-file-id-0001"),
            Object::string_literal("made-up-file-id-0001"),
        ],
    );

    let state = EncryptionState::try_from(EncryptionVersion::V2 {
        document: &doc,
        owner_password: LOCKED_OWNER_PASSWORD,
        user_password: LOCKED_PASSWORD,
        key_length: 128,
        permissions: Permissions::default(),
    })
    .expect("V2 encryption state builds");
    doc.encrypt(&state).expect("document encrypts");
    save_doc(&mut doc)
}

pub fn build_zero_page_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => Object::Array(Vec::new()),
            "Count" => 0,
        }
        .into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_doc(&mut doc)
}

pub fn build_self_referential_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(pages_id)],
            "Count" => 1,
        }
        .into(),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    save_doc(&mut doc)
}

/// Two-page text PDF whose xref offsets point past the end of the file while
/// the objects and trailer are intact.
pub fn build_damaged_xref_pdf() -> Vec<u8> {
    let mut doc = build_text_document_object(&["XREF-PAGE-ONE", "XREF-PAGE-TWO"]);
    let bytes = save_doc_classic(&mut doc);
    let startxref_pos = find_last_bytes(&bytes, b"startxref").expect("startxref present");
    let tail = &bytes[startxref_pos + b"startxref".len()..];
    let offset_text = std::str::from_utf8(tail)
        .expect("startxref tail is text")
        .trim_start();
    let digits: String = offset_text
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect();
    let offset: usize = digits.parse().expect("startxref offset parses");
    assert!(
        bytes[offset..].starts_with(b"xref"),
        "startxref should point at the xref table"
    );

    let mut out = bytes.clone();
    let mut cursor = offset;
    // Skip "xref\n"
    cursor += b"xref\n".len();
    let mut changed = 0usize;
    while cursor < out.len() {
        let line_end = out[cursor..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|relative| cursor + relative)
            .unwrap_or(out.len());
        let line = &out[cursor..line_end];
        let trimmed: Vec<u8> = line
            .iter()
            .copied()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect();
        let is_entry = trimmed.len() >= 16
            && (trimmed.last() == Some(&b'n') || trimmed.last() == Some(&b'f'))
            && line.len() >= 10
            && line[..10].iter().all(|byte| byte.is_ascii_digit());
        if is_entry {
            if trimmed.last() == Some(&b'n') {
                out[cursor..cursor + 10].copy_from_slice(b"9999999999");
                changed += 1;
            }
        } else if trimmed.starts_with(b"trailer") || line.starts_with(b"xref") {
            if !trimmed.starts_with(b"trailer") && cursor > offset + b"xref\n".len() {
                // still inside the xref subsection list
            } else {
                break;
            }
        }
        cursor = line_end + 1;
        if cursor >= out.len() {
            break;
        }
    }
    assert!(changed >= 2, "damaged xref should rewrite in-use entries");
    out
}

// ---------------------------------------------------------------------------
// In-process build operations and the helper child protocol
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildJob {
    pub sources: Vec<String>,
    pub ops: Vec<BuildOp>,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BuildOp {
    Import { source: usize, pages: String },
    Flatten { source: usize, page: usize },
    SetRotation { page: usize, degrees: u16 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BadJob {
    pub source: String,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ChildResult {
    pub outcome: String,
    pub error: Option<String>,
    pub elapsed_ms: u64,
    pub peak_rss_bytes: Option<u64>,
    pub pages: usize,
    pub output_written: bool,
    pub output_bytes: Option<u64>,
    pub first_text: Option<String>,
    pub last_text: Option<String>,
    pub pdfium_load: Option<String>,
    pub pdfium_pages: Option<usize>,
    pub lopdf_strict: Option<bool>,
    pub lopdf_lenient: Option<bool>,
    pub lopdf_force: Option<bool>,
    pub lopdf_pages: Option<usize>,
    pub lopdf_xref_recovered: Option<bool>,
    pub lopdf_strict_error: Option<String>,
    pub lopdf_lenient_error: Option<String>,
}

fn clean_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn rotation_from_degrees(degrees: u16) -> Result<PdfPageRenderRotation, String> {
    match degrees {
        0 => Ok(PdfPageRenderRotation::None),
        90 => Ok(PdfPageRenderRotation::Degrees90),
        180 => Ok(PdfPageRenderRotation::Degrees180),
        270 => Ok(PdfPageRenderRotation::Degrees270),
        other => Err(format!("unsupported rotation {other}")),
    }
}

fn execute_build(
    pdfium: &Pdfium,
    job: &BuildJob,
) -> Result<(usize, Option<String>, Option<String>), String> {
    let mut sources = Vec::with_capacity(job.sources.len());
    for (index, path) in job.sources.iter().enumerate() {
        let document = pdfium
            .load_pdf_from_file(path, None)
            .map_err(|error| format!("source {index}: {}", pdfium_error_label(&error)))?;
        sources.push(document);
    }

    let mut destination = pdfium
        .create_new_pdf()
        .map_err(|error| format!("new document: {}", pdfium_error_label(&error)))?;

    for (index, op) in job.ops.iter().enumerate() {
        match op {
            BuildOp::Import { source, pages } => {
                let source_doc = sources
                    .get(*source)
                    .ok_or_else(|| format!("op {index}: source {source} missing"))?;
                let destination_index = destination.pages().len();
                destination
                    .pages_mut()
                    .copy_pages_from_document(source_doc, pages, destination_index)
                    .map_err(|error| {
                        format!("op {index} import: {}", pdfium_error_label(&error))
                    })?;
            }
            BuildOp::Flatten { source, page } => {
                let source_doc = sources
                    .get(*source)
                    .ok_or_else(|| format!("op {index}: source {source} missing"))?;
                if *page >= source_doc.pages().len() as usize {
                    return Err(format!("op {index}: flatten page out of range"));
                }
                let mut source_page = source_doc.pages().get(*page as i32).map_err(|error| {
                    format!("op {index} flatten: {}", pdfium_error_label(&error))
                })?;
                source_page.flatten().map_err(|error| {
                    format!("op {index} flatten: {}", pdfium_error_label(&error))
                })?;
            }
            BuildOp::SetRotation { page, degrees } => {
                let rotation = rotation_from_degrees(*degrees)?;
                let mut destination_page =
                    destination.pages().get(*page as i32).map_err(|error| {
                        format!("op {index} rotate: {}", pdfium_error_label(&error))
                    })?;
                destination_page.set_rotation(rotation);
            }
        }
    }

    let pages = destination.pages().len() as usize;
    if pages == 0 {
        return Err("zero pages".to_string());
    }
    let first_text = destination
        .pages()
        .first()
        .ok()
        .and_then(|page| page.text().ok().map(|text| clean_text(&text.all())));
    let last_text = destination
        .pages()
        .last()
        .ok()
        .and_then(|page| page.text().ok().map(|text| clean_text(&text.all())));

    if let Some(parent) = Path::new(&job.output).parent() {
        let _ = fs::create_dir_all(parent);
    }
    destination
        .save_to_file(&job.output)
        .map_err(|error| format!("save: {}", pdfium_error_label(&error)))?;

    Ok((pages, first_text, last_text))
}

/// Runs a build job in this process against the shared PDFium instance.
pub fn run_build_in_process(
    job: &BuildJob,
) -> Result<(usize, Option<String>, Option<String>), String> {
    execute_build(pdfium(), job)
}

fn pdfium_probe(job: &BadJob) -> ChildResult {
    let mut result = ChildResult::default();
    match pdfium().load_pdf_from_file(&job.source, None) {
        Ok(document) => {
            result.pdfium_load = Some("ok".to_string());
            let page_count = document.pages().len();
            result.pdfium_pages = Some(page_count.max(0) as usize);
            if page_count <= 0 {
                result.outcome = "error".to_string();
                result.error = Some("zero pages".to_string());
            } else {
                let imported = pdfium()
                    .create_new_pdf()
                    .map_err(|error| format!("new document: {}", pdfium_error_label(&error)))
                    .and_then(|mut destination| {
                        let range = format!("1-{page_count}");
                        destination
                            .pages_mut()
                            .copy_pages_from_document(&document, &range, 0)
                            .map_err(|error| format!("import: {}", pdfium_error_label(&error)))?;
                        if let Some(parent) = Path::new(&job.output).parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        destination
                            .save_to_file(&job.output)
                            .map_err(|error| format!("save: {}", pdfium_error_label(&error)))?;
                        Ok(destination.pages().len() as usize)
                    });
                match imported {
                    Ok(pages) => {
                        result.outcome = "ok".to_string();
                        result.pages = pages;
                        result.output_written = Path::new(&job.output).exists();
                        result.output_bytes = fs::metadata(&job.output)
                            .ok()
                            .map(|metadata| metadata.len());
                    }
                    Err(error) => {
                        result.outcome = "error".to_string();
                        result.error = Some(error);
                    }
                }
            }
        }
        Err(error) => {
            result.pdfium_load = Some(pdfium_error_label(&error));
            result.outcome = "error".to_string();
            result.error = Some(format!("load: {}", pdfium_error_label(&error)));
        }
    }

    let probe_lopdf = |strict: bool, force_reconstruct: bool| {
        let options = LoadOptions {
            strict,
            force_reconstruct,
            max_decompressed_size: None,
            ..LoadOptions::default()
        };
        Document::load_with_options(&job.source, options)
    };
    match probe_lopdf(true, false) {
        Ok(document) => {
            result.lopdf_strict = Some(true);
            result.lopdf_pages = Some(document.get_pages().len());
        }
        Err(error) => {
            result.lopdf_strict = Some(false);
            result.lopdf_strict_error = Some(error.to_string());
        }
    }
    match probe_lopdf(false, false) {
        Ok(document) => {
            result.lopdf_lenient = Some(true);
            result.lopdf_xref_recovered = Some(document.xref_recovery.is_some());
            if result.lopdf_pages.is_none() {
                result.lopdf_pages = Some(document.get_pages().len());
            }
        }
        Err(error) => {
            result.lopdf_lenient = Some(false);
            result.lopdf_lenient_error = Some(error.to_string());
        }
    }
    match probe_lopdf(false, true) {
        Ok(document) => {
            result.lopdf_force = Some(true);
            if result.lopdf_pages.is_none() {
                result.lopdf_pages = Some(document.get_pages().len());
            }
            if result.lopdf_xref_recovered.is_none() {
                result.lopdf_xref_recovered = Some(document.xref_recovery.is_some());
            }
        }
        Err(_) => {
            result.lopdf_force = Some(false);
        }
    }
    result
}

/// The ignored test entry point spawned by the parent tests.
pub fn run_child_entry() {
    let mode = match std::env::var("LIGPIT_PDF_PROOF_CHILD_MODE") {
        Ok(mode) => mode,
        Err(_) => return,
    };
    let job_path = std::env::var("LIGPIT_PDF_PROOF_JOB").expect("child job path");
    let result_path = std::env::var("LIGPIT_PDF_PROOF_RESULT").expect("child result path");
    let started = Instant::now();

    let result = match mode.as_str() {
        "build" => {
            let job: BuildJob = serde_json::from_slice(
                &fs::read(&job_path).expect("child build job should be readable"),
            )
            .expect("child build job JSON");
            let mut result = ChildResult::default();
            match execute_build(pdfium(), &job) {
                Ok((pages, first_text, last_text)) => {
                    result.outcome = "ok".to_string();
                    result.pages = pages;
                    result.output_written = Path::new(&job.output).exists();
                    result.output_bytes = fs::metadata(&job.output)
                        .ok()
                        .map(|metadata| metadata.len());
                    result.first_text = first_text;
                    result.last_text = last_text;
                }
                Err(error) => {
                    result.outcome = "error".to_string();
                    result.error = Some(error);
                }
            }
            result
        }
        "bad" => {
            let job: BadJob =
                serde_json::from_slice(&fs::read(&job_path).expect("bad job should be readable"))
                    .expect("bad job JSON");
            pdfium_probe(&job)
        }
        "endless_import" => {
            let job: BuildJob = serde_json::from_slice(
                &fs::read(&job_path).expect("endless job should be readable"),
            )
            .expect("endless job JSON");
            let status_path = std::env::var("LIGPIT_PDF_PROOF_STATUS").expect("status path");
            let source = pdfium()
                .load_pdf_from_file(&job.sources[0], None)
                .expect("endless source loads");
            let mut destination = pdfium().create_new_pdf().expect("endless new doc");
            let first_pages = match &job.ops[0] {
                BuildOp::Import { pages, .. } => pages.clone(),
                _ => "1".to_string(),
            };
            destination
                .pages_mut()
                .copy_pages_from_document(&source, &first_pages, 0)
                .expect("endless first import");
            fs::write(&status_path, b"STARTED").expect("status file writes");
            // Keep an unfinished build alive while the parent kills this process.
            loop {
                std::thread::sleep(Duration::from_millis(50));
                std::hint::black_box(&destination);
                std::hint::black_box(&source);
            }
        }
        other => panic!("unknown child mode {other}"),
    };

    let mut result = result;
    result.elapsed_ms = started.elapsed().as_millis() as u64;
    result.peak_rss_bytes = peak_rss_bytes();
    let encoded = serde_json::to_vec(&result).expect("child result encodes");
    fs::write(&result_path, encoded).expect("child result writes");
}

struct KillOnDrop<'a> {
    child: &'a mut Child,
    armed: bool,
}

impl Drop for KillOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub struct ChildRun {
    pub result: Option<ChildResult>,
    pub exit_ok: bool,
    pub timed_out: bool,
    pub log: String,
    pub raw_result: String,
}

pub fn run_child_mode(
    mode: &str,
    job_json: &[u8],
    extra_env: &[(&str, &str)],
    timeout: Duration,
) -> ChildRun {
    let temp = crate::common::temp_dir("pdf-proof-child");
    let job_path = temp.path().join("job.json");
    let result_path = temp.path().join("result.json");
    let log_path = temp.path().join("child.log");
    fs::write(&job_path, job_json).expect("child job writes");
    let log_file = fs::File::create(&log_path).expect("child log creates");
    let log_err = log_file.try_clone().expect("child log clones");

    let exe = std::env::current_exe().expect("test executable path");
    let mut command = Command::new(exe);
    command
        .args([
            "--exact",
            "pdf_proof_child_entry",
            "--ignored",
            "--nocapture",
        ])
        .env("LIGPIT_PDF_PROOF_CHILD_MODE", mode)
        .env("LIGPIT_PDF_PROOF_JOB", &job_path)
        .env("LIGPIT_PDF_PROOF_RESULT", &result_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err));
    for (key, value) in extra_env {
        command.env(key, value);
    }

    let mut child = command.spawn().expect("child process starts");
    let mut guard = KillOnDrop {
        child: &mut child,
        armed: true,
    };
    let started = Instant::now();
    let mut timed_out = false;
    let mut exit_ok = false;
    loop {
        match guard.child.try_wait() {
            Ok(Some(status)) => {
                exit_ok = status.success();
                guard.armed = false;
                break;
            }
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    let _ = guard.child.kill();
                    let _ = guard.child.wait();
                    guard.armed = false;
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = guard.child.kill();
                let _ = guard.child.wait();
                guard.armed = false;
                break;
            }
        }
    }
    drop(guard);

    let log = fs::read_to_string(&log_path).unwrap_or_default();
    let raw_result = fs::read_to_string(&result_path).unwrap_or_default();
    let result = if raw_result.trim().is_empty() {
        None
    } else {
        serde_json::from_str::<ChildResult>(&raw_result).ok()
    };
    ChildRun {
        result,
        exit_ok,
        timed_out,
        log,
        raw_result,
    }
}

pub fn run_build_child(job: &BuildJob, timeout: Duration) -> ChildRun {
    let encoded = serde_json::to_vec(job).expect("build job encodes");
    run_child_mode("build", &encoded, &[], timeout)
}

pub fn run_bad_child(job: &BadJob, timeout: Duration) -> ChildRun {
    let encoded = serde_json::to_vec(job).expect("bad job encodes");
    run_child_mode("bad", &encoded, &[], timeout)
}

pub fn expect_build_ok(job: &BuildJob, timeout: Duration) -> ChildResult {
    let run = run_build_child(job, timeout);
    assert!(
        !run.timed_out,
        "build helper timed out after {:?}. Log:\n{}",
        timeout, run.log
    );
    let Some(result) = run.result else {
        panic!(
            "build helper produced no result (exit_ok={}, raw={:?}). Log:\n{}",
            run.exit_ok, run.raw_result, run.log
        );
    };
    assert_eq!(
        result.outcome, "ok",
        "build helper failed: {:?}. Log:\n{}",
        result.error, run.log
    );
    assert!(
        run.exit_ok,
        "build helper exit was not clean. Log:\n{}",
        run.log
    );
    result
}

/// Spawns the endless-import child, waits for the status file, then kills it
/// halfway and checks the result. Returns the parent-observed details.
pub fn run_endless_child_kill(
    source_path: &Path,
    output_path: &Path,
    status_path: &Path,
    timeout: Duration,
) -> (bool, String) {
    let job = BuildJob {
        sources: vec![source_path.to_string_lossy().into_owned()],
        ops: vec![BuildOp::Import {
            source: 0,
            pages: "1-3".to_string(),
        }],
        output: output_path.to_string_lossy().into_owned(),
    };
    let encoded = serde_json::to_vec(&job).expect("endless job encodes");
    let temp = crate::common::temp_dir("pdf-proof-endless");
    let job_path = temp.path().join("job.json");
    let log_path = temp.path().join("child.log");
    fs::write(&job_path, encoded).expect("endless job writes");
    let log_file = fs::File::create(&log_path).expect("endless log creates");
    let log_err = log_file.try_clone().expect("endless log clones");

    let exe = std::env::current_exe().expect("test executable path");
    let mut command = Command::new(exe);
    command
        .args([
            "--exact",
            "pdf_proof_child_entry",
            "--ignored",
            "--nocapture",
        ])
        .env("LIGPIT_PDF_PROOF_CHILD_MODE", "endless_import")
        .env("LIGPIT_PDF_PROOF_JOB", &job_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err));
    // The child needs a result path env var to exist only for uniformity; it
    // never writes it because it is killed before completion.
    command.env(
        "LIGPIT_PDF_PROOF_RESULT",
        temp.path().join("unused-result.json"),
    );
    command.env("LIGPIT_PDF_PROOF_STATUS", status_path);

    let mut child = command.spawn().expect("endless child starts");
    let mut guard = KillOnDrop {
        child: &mut child,
        armed: true,
    };
    let started = Instant::now();
    let mut saw_status = false;
    while started.elapsed() < timeout {
        if status_path.exists() {
            saw_status = true;
            break;
        }
        match guard.child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(_) => break,
        }
    }
    let killed = guard.child.kill().is_ok();
    let _ = guard.child.wait();
    guard.armed = false;
    drop(guard);
    let log = fs::read_to_string(&log_path).unwrap_or_default();
    (saw_status && killed, log)
}

// ---------------------------------------------------------------------------
// Peak memory of this process (the helper child)
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod rss {
    #[repr(C)]
    struct Timeval {
        tv_sec: i64,
        tv_usec: i32,
    }

    #[repr(C)]
    struct Rusage {
        ru_utime: Timeval,
        ru_stime: Timeval,
        ru_maxrss: i64,
        ru_ixrss: i64,
        ru_idrss: i64,
        ru_isrss: i64,
        ru_minflt: i64,
        ru_majflt: i64,
        ru_nswap: i64,
        ru_inblock: i64,
        ru_oublock: i64,
        ru_msgsnd: i64,
        ru_msgrcv: i64,
        ru_nsignals: i64,
        ru_nvcsw: i64,
        ru_nivcsw: i64,
    }

    extern "C" {
        fn getrusage(who: i32, usage: *mut Rusage) -> i32;
    }

    pub fn peak_rss_bytes() -> Option<u64> {
        let mut usage: Rusage = unsafe { std::mem::zeroed() };
        let rc = unsafe { getrusage(0, &mut usage) };
        if rc == 0 && usage.ru_maxrss > 0 {
            Some(usage.ru_maxrss as u64)
        } else {
            None
        }
    }
}

#[cfg(target_os = "macos")]
pub use rss::peak_rss_bytes;

#[cfg(target_os = "linux")]
pub fn peak_rss_bytes() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb * 1024);
        }
    }
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn peak_rss_bytes() -> Option<u64> {
    None
}

// ---------------------------------------------------------------------------
// Rendering, colors and production page pictures
// ---------------------------------------------------------------------------

pub fn pdfium_page_text_at(
    pdfium: &Pdfium,
    bytes: &[u8],
    page_index: usize,
) -> Result<String, String> {
    let document = pdfium
        .load_pdf_from_byte_slice(bytes, None)
        .map_err(|error| pdfium_error_label(&error))?;
    let page = document
        .pages()
        .get(page_index as i32)
        .map_err(|error| pdfium_error_label(&error))?;
    let text = page.text().map_err(|error| pdfium_error_label(&error))?;
    Ok(clean_text(&text.all()))
}

pub fn pdfium_page_texts(pdfium: &Pdfium, bytes: &[u8]) -> Result<Vec<String>, String> {
    let document = pdfium
        .load_pdf_from_byte_slice(bytes, None)
        .map_err(|error| pdfium_error_label(&error))?;
    let count = document.pages().len();
    let mut texts = Vec::with_capacity(count.max(0) as usize);
    for index in 0..count {
        let page = document
            .pages()
            .get(index)
            .map_err(|error| pdfium_error_label(&error))?;
        let text = page.text().map_err(|error| pdfium_error_label(&error))?;
        texts.push(clean_text(&text.all()));
    }
    Ok(texts)
}

pub fn pdfium_text_samples(
    pdfium: &Pdfium,
    bytes: &[u8],
    indices: &[usize],
) -> Result<Vec<String>, String> {
    let document = pdfium
        .load_pdf_from_byte_slice(bytes, None)
        .map_err(|error| pdfium_error_label(&error))?;
    let mut texts = Vec::with_capacity(indices.len());
    for index in indices {
        let page = document
            .pages()
            .get(*index as i32)
            .map_err(|error| pdfium_error_label(&error))?;
        let text = page.text().map_err(|error| pdfium_error_label(&error))?;
        texts.push(clean_text(&text.all()));
    }
    Ok(texts)
}

/// Loads a document and returns (Ok(page count), or the error label).
pub fn pdfium_load_outcome(pdfium: &Pdfium, bytes: &[u8]) -> (Option<usize>, Option<String>) {
    match pdfium.load_pdf_from_byte_slice(bytes, None) {
        Ok(document) => (Some(document.pages().len().max(0) as usize), None),
        Err(error) => (None, Some(pdfium_error_label(&error))),
    }
}

pub fn render_pdfium_rgba(
    pdfium: &Pdfium,
    bytes: &[u8],
    page_index: usize,
    target_width: i32,
) -> Result<(u32, u32, Vec<u8>), String> {
    let document = pdfium
        .load_pdf_from_byte_slice(bytes, None)
        .map_err(|error| pdfium_error_label(&error))?;
    let page = document
        .pages()
        .get(page_index as i32)
        .map_err(|error| pdfium_error_label(&error))?;
    let config = PdfRenderConfig::new().set_target_width(target_width);
    let bitmap = page
        .render_with_config(&config)
        .map_err(|error| pdfium_error_label(&error))?;
    Ok((
        bitmap.width() as u32,
        bitmap.height() as u32,
        bitmap.as_rgba_bytes(),
    ))
}

pub fn production_render_rgba(
    bytes: &[u8],
    page_index: usize,
    dpi: u32,
) -> Result<(u32, u32, Vec<u8>), String> {
    let image = pdf::render_page(bytes, page_index, dpi).map_err(|error| error.to_string())?;
    let rgba = image.to_rgba8();
    Ok((rgba.width(), rgba.height(), rgba.into_raw()))
}

pub fn color_matches(kind: &str, red: u8, green: u8, blue: u8) -> bool {
    match kind {
        "red" => red >= 170 && green <= 90 && blue <= 90,
        "blue" => blue >= 170 && red <= 90 && green <= 90,
        "green" => green >= 140 && red <= 100 && blue <= 100,
        "yellow" => red >= 170 && green >= 150 && blue <= 110,
        "dark" => red <= 80 && green <= 80 && blue <= 80,
        _ => false,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ColorStats {
    pub count: usize,
    pub centroid: Option<(f32, f32)>,
}

pub fn color_stats(width: u32, height: u32, rgba: &[u8], kind: &str) -> ColorStats {
    let mut count = 0usize;
    let mut sum_x = 0.0f64;
    let mut sum_y = 0.0f64;
    for y in 0..height {
        for x in 0..width {
            let offset = ((y * width + x) * 4) as usize;
            if offset + 3 >= rgba.len() {
                continue;
            }
            if color_matches(kind, rgba[offset], rgba[offset + 1], rgba[offset + 2]) {
                count += 1;
                sum_x += f64::from(x) + 0.5;
                sum_y += f64::from(y) + 0.5;
            }
        }
    }
    let centroid = if count > 0 {
        Some((
            (sum_x / count as f64 / f64::from(width)) as f32,
            (sum_y / count as f64 / f64::from(height)) as f32,
        ))
    } else {
        None
    };
    ColorStats { count, centroid }
}

pub fn rect_color_count(
    width: u32,
    height: u32,
    rgba: &[u8],
    rect_pt: [f32; 4],
    page_pt: [f32; 2],
    kind: &str,
) -> usize {
    let scale_x = width as f32 / page_pt[0];
    let scale_y = height as f32 / page_pt[1];
    let x1 = (rect_pt[0] * scale_x).floor().max(0.0) as u32;
    let x2 = (rect_pt[2] * scale_x).ceil().min(width as f32) as u32;
    let y1 = ((page_pt[1] - rect_pt[3]) * scale_y).floor().max(0.0) as u32;
    let y2 = ((page_pt[1] - rect_pt[1]) * scale_y)
        .ceil()
        .min(height as f32) as u32;
    let mut count = 0usize;
    for y in y1..y2 {
        for x in x1..x2 {
            let offset = ((y * width + x) * 4) as usize;
            if offset + 3 >= rgba.len() {
                continue;
            }
            if color_matches(kind, rgba[offset], rgba[offset + 1], rgba[offset + 2]) {
                count += 1;
            }
        }
    }
    count
}

pub fn corner_of(stats: &ColorStats) -> &'static str {
    match stats.centroid {
        Some((x, y)) => match (x < 0.5, y < 0.5) {
            (true, true) => "top-left",
            (false, true) => "top-right",
            (true, false) => "bottom-left",
            (false, false) => "bottom-right",
        },
        None => "none",
    }
}

pub fn assert_corner(stats: &ColorStats, expected: &str, label: &str) {
    let actual = corner_of(stats);
    assert_eq!(
        actual, expected,
        "{label}: expected {expected}, got {actual} (count={}, centroid={:?})",
        stats.count, stats.centroid
    );
    assert!(
        stats.count >= 20,
        "{label}: too few colored pixels ({}) to prove the drawn picture",
        stats.count
    );
}

// ---------------------------------------------------------------------------
// Q2 audit: search raw bytes, decompressed streams, info, XMP, outlines,
// attachments and unreachable objects
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct MarkerAudit {
    pub raw_hits: Vec<&'static str>,
    pub object_dict_hits: BTreeMap<ObjectId, Vec<&'static str>>,
    pub decompressed_stream_hits: BTreeMap<ObjectId, Vec<&'static str>>,
    pub stream_count: usize,
    pub stream_errors: usize,
    pub info_hits: Vec<&'static str>,
    pub has_info: bool,
    pub xmp_hits: Vec<&'static str>,
    pub has_xmp: bool,
    pub outline_titles: Vec<String>,
    pub outline_hits: Vec<&'static str>,
    pub has_outlines: bool,
    pub pdfium_bookmark_titles: Vec<String>,
    pub pdfium_attachment_names: Vec<String>,
    pub pdfium_attachment_body_hits: Vec<&'static str>,
    pub unreachable_objects: Vec<ObjectId>,
    pub unreachable_hits: BTreeMap<ObjectId, Vec<&'static str>>,
    pub reachable_count: usize,
    pub object_count: usize,
    pub page_count: usize,
    pub lopdf_error: Option<String>,
}

fn find_markers(bytes: &[u8], markers: &[&'static str]) -> Vec<&'static str> {
    markers
        .iter()
        .copied()
        .filter(|marker| contains_bytes(bytes, marker.as_bytes()))
        .collect()
}

fn push_unique<T: PartialEq>(target: &mut Vec<T>, value: T) {
    if !target.contains(&value) {
        target.push(value);
    }
}

fn dictionary_marker_hits(
    dict: &Dictionary,
    markers: &[&'static str],
    out: &mut Vec<&'static str>,
) {
    for (key, value) in dict.iter() {
        for marker in find_markers(key, markers) {
            push_unique(out, marker);
        }
        object_marker_hits(value, markers, out);
    }
}

fn object_marker_hits(obj: &Object, markers: &[&'static str], out: &mut Vec<&'static str>) {
    match obj {
        Object::String(bytes, _) => {
            for marker in find_markers(bytes, markers) {
                push_unique(out, marker);
            }
        }
        Object::Name(name) => {
            for marker in find_markers(name, markers) {
                push_unique(out, marker);
            }
        }
        Object::Array(items) => {
            for item in items {
                object_marker_hits(item, markers, out);
            }
        }
        Object::Dictionary(dict) => dictionary_marker_hits(dict, markers, out),
        Object::Stream(stream) => dictionary_marker_hits(&stream.dict, markers, out),
        _ => {}
    }
}

fn collect_refs(obj: &Object, stack: &mut Vec<ObjectId>) {
    match obj {
        Object::Reference(id) => stack.push(*id),
        Object::Array(items) => {
            for item in items {
                collect_refs(item, stack);
            }
        }
        Object::Dictionary(dict) => {
            for (_, value) in dict.iter() {
                collect_refs(value, stack);
            }
        }
        Object::Stream(stream) => {
            for (_, value) in stream.dict.iter() {
                collect_refs(value, stack);
            }
        }
        _ => {}
    }
}

fn resolve_object<'a>(doc: &'a Document, obj: Option<&'a Object>) -> Option<&'a Object> {
    match obj {
        Some(Object::Reference(id)) => doc.objects.get(id),
        Some(other) => Some(other),
        None => None,
    }
}

fn marker_bytes_present(obj: &mut Option<&Object>, kind: &[u8]) -> bool {
    match obj.as_deref() {
        Some(Object::Dictionary(dict)) => {
            dict.get(b"Type")
                .ok()
                .and_then(|value| value.as_name().ok())
                == Some(kind)
        }
        _ => false,
    }
}

pub fn audit_pdf(pdfium: &Pdfium, bytes: &[u8], markers: &[&'static str]) -> MarkerAudit {
    let mut audit = MarkerAudit {
        raw_hits: find_markers(bytes, markers),
        ..MarkerAudit::default()
    };

    match pdfium.load_pdf_from_byte_slice(bytes, None) {
        Ok(document) => {
            audit.page_count = document.pages().len().max(0) as usize;
            audit.pdfium_bookmark_titles = document
                .bookmarks()
                .iter()
                .filter_map(|bookmark| bookmark.title())
                .collect();
            for attachment in document.attachments().iter() {
                audit.pdfium_attachment_names.push(attachment.name());
                if let Ok(body) = attachment.save_to_bytes() {
                    for marker in find_markers(&body, markers) {
                        push_unique(&mut audit.pdfium_attachment_body_hits, marker);
                    }
                }
            }
        }
        Err(error) => {
            audit.lopdf_error = Some(format!(
                "pdfium load for audit: {}",
                pdfium_error_label(&error)
            ));
        }
    }

    let options = LoadOptions {
        strict: false,
        max_decompressed_size: None,
        ..LoadOptions::default()
    };
    let doc = match Document::load_mem_with_options(bytes, options) {
        Ok(doc) => doc,
        Err(error) => {
            audit.lopdf_error = Some(format!("{error}"));
            return audit;
        }
    };
    audit.object_count = doc.objects.len();

    for (id, obj) in doc.objects.iter() {
        let mut dict_hits = Vec::new();
        object_marker_hits(obj, markers, &mut dict_hits);
        if !dict_hits.is_empty() {
            audit.object_dict_hits.insert(*id, dict_hits);
        }
        if let Object::Stream(stream) = obj {
            audit.stream_count += 1;
            match stream.decompressed_content_with_limit(64 * 1024 * 1024) {
                Ok(content) => {
                    let hits = find_markers(&content, markers);
                    if !hits.is_empty() {
                        audit.decompressed_stream_hits.insert(*id, hits);
                    }
                }
                Err(_) => {
                    audit.stream_errors += 1;
                    let hits = find_markers(&stream.content, markers);
                    if !hits.is_empty() {
                        audit.decompressed_stream_hits.insert(*id, hits);
                    }
                }
            }
        }
    }

    // Info dictionary.
    let info_obj = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|obj| resolve_object(&doc, Some(obj)));
    if let Some(info) = info_obj {
        audit.has_info = true;
        object_marker_hits(info, markers, &mut audit.info_hits);
        if let Object::Stream(stream) = info {
            if let Ok(content) = stream.decompressed_content_with_limit(64 * 1024 * 1024) {
                for marker in find_markers(&content, markers) {
                    push_unique(&mut audit.info_hits, marker);
                }
            }
        }
    }

    // XMP metadata stream(s).
    for (_, obj) in doc.objects.iter() {
        if let Object::Stream(stream) = obj {
            let type_is_metadata = stream
                .dict
                .get(b"Type")
                .ok()
                .and_then(|value| value.as_name().ok())
                == Some(b"Metadata".as_slice());
            if type_is_metadata {
                audit.has_xmp = true;
                object_marker_hits(obj, markers, &mut audit.xmp_hits);
                if let Ok(content) = stream.decompressed_content_with_limit(64 * 1024 * 1024) {
                    for marker in find_markers(&content, markers) {
                        push_unique(&mut audit.xmp_hits, marker);
                    }
                }
            }
        }
    }

    // Outline titles.
    let root = doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|obj| resolve_object(&doc, Some(obj)));
    if let Some(Object::Dictionary(catalog)) = root {
        if let Ok(outlines_ref) = catalog.get(b"Outlines") {
            if let Some(Object::Dictionary(outlines)) = resolve_object(&doc, Some(outlines_ref)) {
                audit.has_outlines = true;
                let mut current = outlines.get(b"First").ok().cloned();
                let mut visited = BTreeSet::new();
                while let Some(Object::Reference(item_id)) = current {
                    if !visited.insert(item_id) {
                        break;
                    }
                    let Some(Object::Dictionary(item)) = doc.objects.get(&item_id) else {
                        break;
                    };
                    if let Ok(Object::String(title, _)) = item.get(b"Title") {
                        let title_text = String::from_utf8_lossy(title).into_owned();
                        for marker in find_markers(title, markers) {
                            push_unique(&mut audit.outline_hits, marker);
                        }
                        audit.outline_titles.push(title_text);
                    }
                    current = item.get(b"Next").ok().cloned();
                }
            }
        }
    }

    // Reachability from the trailer.
    let mut reachable = BTreeSet::new();
    let mut stack = Vec::new();
    for key in [
        b"Root".as_slice(),
        b"Info".as_slice(),
        b"Encrypt".as_slice(),
    ] {
        if let Ok(Object::Reference(id)) = doc.trailer.get(key) {
            stack.push(*id);
        }
    }
    while let Some(id) = stack.pop() {
        if !reachable.insert(id) {
            continue;
        }
        if let Some(obj) = doc.objects.get(&id) {
            collect_refs(obj, &mut stack);
        }
    }
    audit.reachable_count = reachable.len();
    for (id, obj) in doc.objects.iter() {
        if reachable.contains(id) {
            continue;
        }
        audit.unreachable_objects.push(*id);
        let mut hits = Vec::new();
        object_marker_hits(obj, markers, &mut hits);
        if let Object::Stream(stream) = obj {
            if let Ok(content) = stream.decompressed_content_with_limit(64 * 1024 * 1024) {
                for marker in find_markers(&content, markers) {
                    push_unique(&mut hits, marker);
                }
            }
        }
        if !hits.is_empty() {
            audit.unreachable_hits.insert(*id, hits);
        }
    }

    audit
}

impl MarkerAudit {
    pub fn anywhere(&self, marker: &str) -> bool {
        self.raw_hits.contains(&marker)
            || self
                .object_dict_hits
                .values()
                .any(|hits| hits.contains(&marker))
            || self
                .decompressed_stream_hits
                .values()
                .any(|hits| hits.contains(&marker))
            || self.info_hits.contains(&marker)
            || self.xmp_hits.contains(&marker)
            || self.outline_hits.contains(&marker)
            || self.pdfium_attachment_body_hits.contains(&marker)
            || self
                .pdfium_attachment_names
                .iter()
                .any(|name| name.contains(marker))
            || self
                .unreachable_hits
                .values()
                .any(|hits| hits.contains(&marker))
    }

    pub fn found_markers(&self, markers: &[&'static str]) -> Vec<&'static str> {
        markers
            .iter()
            .copied()
            .filter(|marker| self.anywhere(marker))
            .collect()
    }

    pub fn leftover_markers(&self, markers: &[&'static str]) -> Vec<&'static str> {
        self.found_markers(markers)
    }

    pub fn describe(&self, label: &str, markers: &[&'static str]) -> String {
        let found = self.found_markers(markers);
        let missing: Vec<&str> = markers
            .iter()
            .copied()
            .filter(|marker| !found.contains(marker))
            .collect();
        let mut locations: Vec<String> = Vec::new();
        for marker in &found {
            let mut where_found = Vec::new();
            if self.raw_hits.contains(marker) {
                where_found.push("raw-bytes".to_string());
            }
            if self.info_hits.contains(marker) {
                where_found.push("info".to_string());
            }
            if self.xmp_hits.contains(marker) {
                where_found.push("xmp".to_string());
            }
            if self.outline_hits.contains(marker) {
                where_found.push("outline".to_string());
            }
            if self
                .pdfium_attachment_names
                .iter()
                .any(|name| name.contains(*marker))
                || self.pdfium_attachment_body_hits.contains(marker)
            {
                where_found.push("attachment".to_string());
            }
            if self
                .object_dict_hits
                .values()
                .any(|hits| hits.contains(marker))
            {
                where_found.push("dict".to_string());
            }
            if self
                .decompressed_stream_hits
                .values()
                .any(|hits| hits.contains(marker))
            {
                where_found.push("decompressed-stream".to_string());
            }
            if self
                .unreachable_hits
                .values()
                .any(|hits| hits.contains(marker))
            {
                where_found.push("unreachable-object".to_string());
            }
            locations.push(format!("{marker}=[{}]", where_found.join(",")));
        }
        format!(
            "{label}: pages={} objects={} reachable={} unreachable={} streams={} stream_errors={} \
             has_info={} has_xmp={} has_outlines={} info={:?} xmp={:?} outlines={:?} \
             pdfium_bookmarks={:?} pdfium_attachments={:?} attachment_body_hits={:?}\n  \
             markers present: {:?}\n  markers absent: {:?}\n  locations: {}",
            self.page_count,
            self.object_count,
            self.reachable_count,
            self.unreachable_objects.len(),
            self.stream_count,
            self.stream_errors,
            self.has_info,
            self.has_xmp,
            self.has_outlines,
            self.info_hits,
            self.xmp_hits,
            self.outline_titles,
            self.pdfium_bookmark_titles,
            self.pdfium_attachment_names,
            self.pdfium_attachment_body_hits,
            found,
            missing,
            locations.join("; ")
        )
    }
}

// ---------------------------------------------------------------------------
// Feature report (Q5, Q6)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct FeatureReport {
    pub pages: usize,
    pub links: Vec<String>,
    pub bookmarks: Vec<String>,
    pub annotations: Vec<String>,
    pub form_fields: Vec<String>,
    pub attachment_names: Vec<String>,
    pub attachment_bytes: usize,
    pub attachment_body: Vec<u8>,
    pub tagged: bool,
    pub signatures: usize,
    pub has_form: bool,
}

fn describe_link(link: &PdfLink) -> String {
    match link.action() {
        Some(PdfAction::Uri(action)) => format!(
            "uri:{}",
            action.uri().unwrap_or_else(|_| "unreadable".to_string())
        ),
        Some(PdfAction::LocalDestination(action)) => format!(
            "goto:{}",
            action
                .destination()
                .ok()
                .and_then(|destination| destination.page_index().ok())
                .map(|index| index.to_string())
                .unwrap_or_else(|| "?".to_string())
        ),
        Some(PdfAction::RemoteDestination(_)) => "remote".to_string(),
        Some(PdfAction::Launch(_)) => "launch".to_string(),
        Some(PdfAction::EmbeddedDestination(_)) => "embedded".to_string(),
        Some(PdfAction::Unsupported(_)) => "unsupported".to_string(),
        None => match link.destination() {
            Some(destination) => format!(
                "dest:{}",
                destination
                    .page_index()
                    .map(|index| index.to_string())
                    .unwrap_or_else(|_| "?".to_string())
            ),
            None => "none".to_string(),
        },
    }
}

pub fn inspect_features(pdfium: &Pdfium, bytes: &[u8]) -> Result<FeatureReport, String> {
    let document = pdfium
        .load_pdf_from_byte_slice(bytes, None)
        .map_err(|error| pdfium_error_label(&error))?;
    let mut report = FeatureReport {
        pages: document.pages().len().max(0) as usize,
        tagged: document.catalog().is_tagged(),
        signatures: document.signatures().len() as usize,
        has_form: document.form().is_some(),
        bookmarks: document
            .bookmarks()
            .iter()
            .filter_map(|bookmark| bookmark.title())
            .collect(),
        ..FeatureReport::default()
    };
    for attachment in document.attachments().iter() {
        report.attachment_names.push(attachment.name());
        if let Ok(body) = attachment.save_to_bytes() {
            report.attachment_bytes += body.len();
            report.attachment_body.extend_from_slice(&body);
        }
    }
    for page_index in 0..document.pages().len() {
        let page = document
            .pages()
            .get(page_index)
            .map_err(|error| pdfium_error_label(&error))?;
        for link in page.links().iter() {
            report.links.push(describe_link(&link));
        }
        for annotation in page.annotations().iter() {
            let annotation_type = annotation.annotation_type();
            let mut description = format!("{annotation_type:?}");
            if let Some(field) = annotation.as_form_field() {
                let field_type = field.field_type();
                let name = field.name().unwrap_or_default();
                let mut value_description = String::new();
                match field_type {
                    PdfFormFieldType::Text => {
                        let value = field
                            .as_text_field()
                            .and_then(|text_field| text_field.value())
                            .unwrap_or_default();
                        value_description = format!(" value={value:?}");
                    }
                    PdfFormFieldType::Checkbox => {
                        let checked = field
                            .as_checkbox_field()
                            .and_then(|checkbox| checkbox.is_checked().ok())
                            .unwrap_or(false);
                        value_description = format!(" checked={checked}");
                    }
                    _ => {}
                }
                description.push_str(&format!(
                    " field={name:?} type={field_type:?}{value_description}"
                ));
                report
                    .form_fields
                    .push(format!("{field_type:?}:{name}{value_description}"));
            }
            report.annotations.push(description);
        }
    }
    Ok(report)
}

#[derive(Debug, Clone, Default)]
pub struct RawFeatures {
    pub pages: usize,
    pub outlines: bool,
    pub acroform: bool,
    pub embedded_files: bool,
    pub mark_info: bool,
    pub struct_tree: bool,
    pub link_uri: bool,
    pub link_goto: bool,
    pub sig_field: bool,
    pub text_field: bool,
    pub acroform_fields: usize,
    pub annots_page1: usize,
}

fn object_any_dict<F: Fn(&Dictionary) -> bool + Copy>(obj: &Object, predicate: F) -> bool {
    match obj {
        Object::Dictionary(dict) => {
            predicate(dict) || dict.iter().any(|(_, v)| object_any_dict(v, predicate))
        }
        Object::Array(items) => items.iter().any(|item| object_any_dict(item, predicate)),
        Object::Stream(stream) => {
            predicate(&stream.dict)
                || stream
                    .dict
                    .iter()
                    .any(|(_, v)| object_any_dict(v, predicate))
        }
        _ => false,
    }
}

fn doc_has_key(doc: &Document, key: &[u8]) -> bool {
    doc.objects
        .values()
        .any(|obj| object_any_dict(obj, |dict| dict.has(key)))
}

fn value_is_name(value: Option<&Object>, name: &[u8]) -> bool {
    value
        .and_then(|obj| obj.as_name().ok())
        .map(|bytes| bytes == name)
        .unwrap_or(false)
}

pub fn inspect_raw_features(bytes: &[u8]) -> RawFeatures {
    let mut features = RawFeatures::default();
    let options = LoadOptions {
        strict: false,
        max_decompressed_size: None,
        ..LoadOptions::default()
    };
    let Ok(doc) = Document::load_mem_with_options(bytes, options) else {
        return features;
    };
    features.pages = doc.get_pages().len();
    features.outlines = doc_has_key(&doc, b"Outlines");
    features.acroform = doc_has_key(&doc, b"AcroForm");
    features.embedded_files = doc_has_key(&doc, b"EmbeddedFiles");
    features.mark_info = doc_has_key(&doc, b"MarkInfo");
    features.struct_tree = doc_has_key(&doc, b"StructTreeRoot");

    for obj in doc.objects.values() {
        let Object::Dictionary(dict) = obj else {
            continue;
        };
        let subtype = dict.get(b"Subtype").ok();
        if value_is_name(subtype, b"Link") {
            if let Ok(Object::Dictionary(action_dict)) = dict.get(b"A") {
                if value_is_name(action_dict.get(b"S").ok(), b"URI") {
                    features.link_uri = true;
                }
            }
            if dict.has(b"Dest") {
                features.link_goto = true;
            }
        }
        let field_type = dict.get(b"FT").ok();
        if value_is_name(field_type, b"Sig") {
            features.sig_field = true;
        }
        if value_is_name(field_type, b"Tx") {
            features.text_field = true;
        }
        if value_is_name(dict.get(b"Type").ok(), b"Catalog") {
            if let Ok(acroform_ref) = dict.get(b"AcroForm") {
                if let Some(Object::Dictionary(acroform)) = resolve_object(&doc, Some(acroform_ref))
                {
                    if let Ok(Object::Array(fields)) = acroform.get(b"Fields") {
                        features.acroform_fields = fields.len();
                    }
                }
            }
        }
    }
    if let Ok(pages) =
        doc.get_page_annotations(doc.get_pages().values().next().copied().unwrap_or((0, 0)))
    {
        features.annots_page1 = pages.len();
    }
    features
}

// ---------------------------------------------------------------------------
// Resource counts (Q7)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct ResourceCounts {
    pub pages: usize,
    pub reachable_images: usize,
    pub reachable_fonts: usize,
    pub all_images: usize,
    pub all_fonts: usize,
    pub reachable_image_stream_bytes: u64,
    pub reachable_objects: usize,
    pub all_objects: usize,
}

fn object_is_image(dict: &Dictionary) -> bool {
    dict.get(b"Subtype")
        .ok()
        .and_then(|value| value.as_name().ok())
        == Some(b"Image".as_slice())
}

fn object_is_font(dict: &Dictionary) -> bool {
    let subtype = dict
        .get(b"Subtype")
        .ok()
        .and_then(|value| value.as_name().ok());
    dict.get(b"Type")
        .ok()
        .and_then(|value| value.as_name().ok())
        == Some(b"Font".as_slice())
        || subtype == Some(b"Type1".as_slice())
        || subtype == Some(b"TrueType".as_slice())
        || subtype == Some(b"Type0".as_slice())
        || subtype == Some(b"Type3".as_slice())
}

pub fn inspect_resources(bytes: &[u8]) -> ResourceCounts {
    let mut counts = ResourceCounts::default();
    let options = LoadOptions {
        strict: false,
        max_decompressed_size: None,
        ..LoadOptions::default()
    };
    let Ok(doc) = Document::load_mem_with_options(bytes, options) else {
        return counts;
    };
    counts.pages = doc.get_pages().len();
    counts.all_objects = doc.objects.len();

    let mut reachable = BTreeSet::new();
    let mut stack = Vec::new();
    for key in [
        b"Root".as_slice(),
        b"Info".as_slice(),
        b"Encrypt".as_slice(),
    ] {
        if let Ok(Object::Reference(id)) = doc.trailer.get(key) {
            stack.push(*id);
        }
    }
    while let Some(id) = stack.pop() {
        if !reachable.insert(id) {
            continue;
        }
        if let Some(obj) = doc.objects.get(&id) {
            collect_refs(obj, &mut stack);
        }
    }
    counts.reachable_objects = reachable.len();
    for (id, obj) in doc.objects.iter() {
        let dict = match obj {
            Object::Dictionary(dict) => Some(dict),
            Object::Stream(stream) => Some(&stream.dict),
            _ => None,
        };
        let Some(dict) = dict else {
            continue;
        };
        let is_reachable = reachable.contains(id);
        if object_is_image(dict) {
            counts.all_images += 1;
            if is_reachable {
                counts.reachable_images += 1;
                if let Object::Stream(stream) = obj {
                    counts.reachable_image_stream_bytes += stream.content.len() as u64;
                }
            }
        }
        if object_is_font(dict) {
            counts.all_fonts += 1;
            if is_reachable {
                counts.reachable_fonts += 1;
            }
        }
    }
    counts
}

// ---------------------------------------------------------------------------
// Minimal lopdf cleanup helper used by the Q2 removal proof
// ---------------------------------------------------------------------------

/// Whitespace token scan for `/Name Do` invocations in a decompressed page
/// content stream. This is deliberately small: it recognises plain names used
/// by the test fixture, not PDF names with `#xx` escapes.
fn scan_do_names(content: &[u8]) -> BTreeSet<Vec<u8>> {
    let mut names = BTreeSet::new();
    let mut previous: Option<&[u8]> = None;
    for token in content.split(|byte| byte.is_ascii_whitespace()) {
        if token == b"Do" {
            if let Some(name) = previous {
                if name.len() > 1 && name[0] == b'/' {
                    names.insert(name[1..].to_vec());
                }
            }
        }
        if !token.is_empty() {
            previous = Some(token);
        }
    }
    names
}

fn remove_unused_xobject_entries(
    xobjects: &mut Dictionary,
    used_names: &BTreeSet<Vec<u8>>,
) -> usize {
    let unused: Vec<Vec<u8>> = xobjects
        .iter()
        .filter(|(key, _)| !used_names.contains(*key))
        .map(|(key, _)| key.clone())
        .collect();
    let removed = unused.len();
    for key in unused {
        xobjects.remove(&key);
    }
    removed
}

fn strip_xobject_entries(resources: &mut Dictionary, used_names: &BTreeSet<Vec<u8>>) -> usize {
    match resources.get_mut(b"XObject") {
        Ok(Object::Dictionary(xobjects)) => remove_unused_xobject_entries(xobjects, used_names),
        _ => 0,
    }
}

/// Removes XObject entries that no remaining page content stream invokes with
/// `/Name Do`, then the caller can run `prune_objects()` to drop the now
/// unreachable image streams. Returns the number of removed XObject entries.
pub fn strip_unused_xobjects(doc: &mut Document) -> usize {
    let page_ids: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    let mut used_names: BTreeSet<Vec<u8>> = BTreeSet::new();
    for page_id in &page_ids {
        used_names.extend(scan_do_names(&doc.get_page_content(*page_id)));
    }

    let mut referenced_resources: BTreeSet<ObjectId> = BTreeSet::new();
    let mut inline_resource_pages: BTreeSet<ObjectId> = BTreeSet::new();
    let mut referenced_xobject_dicts: BTreeSet<ObjectId> = BTreeSet::new();
    for page_id in &page_ids {
        let Ok(page) = doc.get_dictionary(*page_id) else {
            continue;
        };
        let resources_dict = match page.get(b"Resources") {
            Ok(Object::Reference(id)) => {
                referenced_resources.insert(*id);
                doc.get_dictionary(*id).ok()
            }
            Ok(Object::Dictionary(dict)) => {
                inline_resource_pages.insert(*page_id);
                Some(dict)
            }
            _ => None,
        };
        if let Some(dict) = resources_dict {
            if let Ok(Object::Reference(id)) = dict.get(b"XObject") {
                referenced_xobject_dicts.insert(*id);
            }
        }
    }

    let mut removed = 0usize;
    for res_id in referenced_resources {
        if let Ok(resources) = doc.get_dictionary_mut(res_id) {
            removed += strip_xobject_entries(resources, &used_names);
        }
    }
    for page_id in inline_resource_pages {
        let Ok(page) = doc.get_dictionary_mut(page_id) else {
            continue;
        };
        if let Ok(Object::Dictionary(resources)) = page.get_mut(b"Resources") {
            removed += strip_xobject_entries(resources, &used_names);
        }
    }
    for xobj_id in referenced_xobject_dicts {
        if let Ok(xobjects) = doc.get_dictionary_mut(xobj_id) {
            removed += remove_unused_xobject_entries(xobjects, &used_names);
        }
    }
    removed
}
