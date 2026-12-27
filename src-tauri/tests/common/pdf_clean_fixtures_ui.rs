//! More made-up PDFs for page-removal tests: notes, forms, shared parts, fonts,
//! metadata, revisions, JPEG bytes and damaged files.
#![allow(dead_code)]

use crate::common::pdf_clean_fixtures::{
    add_helvetica, compressed_stream, embedded_font, escape_text, form_xobject, marker_image,
    page_object, real, save, stream_text, type3_font,
};
use lopdf::{dictionary, Document, Object, Stream};

pub struct CleanFixture {
    pub source: Vec<u8>,
    pub keep: Vec<usize>,
    pub removed_markers: Vec<&'static str>,
    pub kept_markers: Vec<&'static str>,
}

/// Kept page 0 has a visible appearance annotation with hidden actions and
/// strings, a link, a popup and a widget whose field tree is shared with the
/// removed page. Page 1 and the document catalog hold link, bookmark, thread,
/// destination and form leftovers.
pub fn build_interactive_fixture() -> CleanFixture {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let helvetica = add_helvetica(&mut doc);

    let square_ap = form_xobject(
        &mut doc,
        "% KEEP-SQUARE-AP-MARK\n1 0 0 rg 10 10 80 80 re f",
        Some(dictionary! {}),
        [0.0, 0.0, 100.0, 100.0],
    );
    let widget_ap = form_xobject(
        &mut doc,
        "% KEEP-WIDGET-AP-MARK\n0 0.7 0 rg 20 20 60 60 re f",
        Some(dictionary! {}),
        [0.0, 0.0, 100.0, 100.0],
    );
    let removed_ap = form_xobject(
        &mut doc,
        "% REMOVED-ANNOT-AP-MARK\n0 0 1 rg 10 10 80 80 re f",
        Some(dictionary! {}),
        [0.0, 0.0, 100.0, 100.0],
    );

    let popup_kept = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Popup",
        "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
        "T" => Object::string_literal("POPUP-KEPT-REMOVED-MARK"),
        "Open" => false,
    });
    let popup_removed = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Popup",
        "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
        "T" => Object::string_literal("POPUP-REMOVED-MARK"),
    });

    let kept_widget_id = doc.new_object_id();
    let removed_widget_id = doc.new_object_id();
    let shared_parent = doc.add_object(dictionary! {
        "FT" => "Btn",
        "T" => Object::string_literal("PARENT-SHARED-FIELD-MARK"),
        "Kids" => vec![
            Object::Reference(kept_widget_id),
            Object::Reference(removed_widget_id),
        ],
        "V" => "On",
    });

    let kept_page_id = doc.new_object_id();
    let kept_square_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Square",
        "Rect" => vec![300.into(), 500.into(), 400.into(), 600.into()],
        "C" => vec![1.into(), 0.into(), 0.into()],
        "F" => 4,
        "AP" => dictionary! { "N" => square_ap },
        "P" => Object::Reference(kept_page_id),
        "Popup" => popup_kept,
        "Contents" => Object::string_literal("NOTE-KEPT-REMOVED-MARK"),
        "NM" => Object::string_literal("ANNOT-NAME-KEPT-REMOVED-MARK"),
        "M" => Object::string_literal("D:20240101000000Z"),
        "A" => dictionary! {
            "S" => "URI",
            "URI" => Object::string_literal("LINK-KEPT-REMOVED-MARK"),
        },
    });
    let kept_link_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 50.into(), 150.into(), 70.into()],
        "Border" => vec![0.into(), 0.into(), 0.into()],
        "A" => dictionary! {
            "S" => "URI",
            "URI" => Object::string_literal("LINK-INVISIBLE-REMOVED-MARK"),
        },
    });

    let kept_content = doc.add_object(compressed_stream(
        format!(
            "BT /F1 20 Tf 48 735 Td ({}) Tj ET",
            escape_text("KEEP-INTERACTIVE-TEXT")
        )
        .as_bytes(),
    ));
    let kept_annots = vec![
        Object::Reference(kept_square_id),
        Object::Reference(kept_link_id),
        Object::Reference(kept_widget_id),
    ];
    doc.objects.insert(
        kept_page_id,
        page_object(
            pages_id,
            Some(dictionary! { "Font" => dictionary! { "F1" => helvetica } }.into()),
            Object::Reference(kept_content),
            Some(kept_annots),
        )
        .into(),
    );
    doc.objects.insert(
        kept_widget_id,
        Object::Dictionary(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Widget",
            "Rect" => vec![300.into(), 350.into(), 400.into(), 450.into()],
            "F" => 2,
            "AP" => dictionary! { "N" => widget_ap },
            "AS" => "On",
            "P" => Object::Reference(kept_page_id),
            "Parent" => shared_parent,
            "FT" => "Btn",
            "T" => Object::string_literal("WIDGET-KEPT-REMOVED-MARK"),
            "V" => "On",
        }),
    );
    let removed_content = doc.add_object(stream_text(
        "BT /F1 20 Tf 48 735 Td (REMOVED-INTERACTIVE-TEXT) Tj ET",
    ));
    let removed_square = doc.new_object_id();
    let removed_page_id = doc.new_object_id();
    doc.objects.insert(
        removed_square,
        Object::Dictionary(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Square",
            "Rect" => vec![200.into(), 500.into(), 300.into(), 600.into()],
            "F" => 4,
            "AP" => dictionary! { "N" => removed_ap },
            "P" => Object::Reference(removed_page_id),
            "Popup" => popup_removed,
            "Contents" => Object::string_literal("REMOVED-NOTE-CONTENTS-MARK"),
            "A" => dictionary! {
                "S" => "URI",
                "URI" => Object::string_literal("REMOVED-ANNOT-ACTION-MARK"),
            },
        }),
    );
    doc.objects.insert(
        removed_widget_id,
        Object::Dictionary(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Widget",
            "Rect" => vec![300.into(), 350.into(), 400.into(), 450.into()],
            "AP" => dictionary! { "N" => removed_ap },
            "P" => Object::Reference(removed_page_id),
            "Parent" => shared_parent,
            "FT" => "Btn",
            "T" => Object::string_literal("WIDGET-REMOVED-MARK"),
        }),
    );
    doc.objects.insert(
        removed_page_id,
        page_object(
            pages_id,
            Some(dictionary! { "Font" => dictionary! { "F1" => helvetica } }.into()),
            Object::Reference(removed_content),
            Some(vec![
                Object::Reference(removed_square),
                Object::Reference(removed_widget_id),
            ]),
        )
        .into(),
    );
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

    let acroform = doc.add_object(dictionary! {
        "Fields" => vec![Object::Reference(shared_parent)],
        "NeedAppearances" => true,
        "DA" => Object::string_literal("ACROFORM-DA-MARK"),
        "DR" => dictionary! { "Font" => dictionary! { "Helv" => helvetica } },
    });
    let outlines_id = doc.new_object_id();
    let outline_item = doc.add_object(dictionary! {
        "Title" => Object::string_literal("OUTLINE-REMOVED-MARK"),
        "Parent" => outlines_id,
        "Dest" => vec![
            Object::Reference(removed_page_id),
            Object::Name(b"Fit".to_vec()),
        ],
    });
    doc.objects.insert(
        outlines_id,
        dictionary! {
            "Type" => "Outlines",
            "First" => outline_item,
            "Last" => outline_item,
            "Count" => 1,
        }
        .into(),
    );
    let js_action = doc.add_object(dictionary! {
        "S" => "JavaScript",
        "JS" => Object::string_literal("JS-CATALOG-LEFT-MARK"),
    });
    let bead = doc.add_object(dictionary! {
        "T" => Object::string_literal("THREAD-BEAD-REMOVED-MARK"),
    });
    let thread = doc.add_object(dictionary! {
        "T" => Object::string_literal("THREAD-REMOVED-MARK"),
        "F" => Object::string_literal("THREAD-FILE-REMOVED-MARK"),
        "B" => vec![Object::Reference(bead)],
    });
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "AcroForm" => acroform,
        "Outlines" => outlines_id,
        "Dests" => dictionary! {
            "DEST-KEY-REMOVED-MARK" => vec![
                Object::Reference(removed_page_id),
                Object::Name(b"Fit".to_vec()),
            ],
        },
        "Threads" => vec![Object::Reference(thread)],
        "OpenAction" => vec![
            Object::Reference(removed_page_id),
            Object::Name(b"Fit".to_vec()),
        ],
        "AA" => dictionary! {
            "WC" => js_action,
        },
        "Names" => dictionary! {
            "JavaScript" => dictionary! {
                "Names" => vec![
                    Object::string_literal("JS-NAME-REMOVED-MARK"),
                    Object::Reference(js_action),
                ],
            },
        },
    });
    doc.trailer.set("Root", catalog_id);
    let source = save(&mut doc);

    CleanFixture {
        source,
        keep: vec![0],
        removed_markers: vec![
            "REMOVED-INTERACTIVE-TEXT",
            "REMOVED-ANNOT-AP-MARK",
            "REMOVED-NOTE-CONTENTS-MARK",
            "REMOVED-ANNOT-ACTION-MARK",
            "POPUP-REMOVED-MARK",
            "POPUP-KEPT-REMOVED-MARK",
            "NOTE-KEPT-REMOVED-MARK",
            "ANNOT-NAME-KEPT-REMOVED-MARK",
            "LINK-KEPT-REMOVED-MARK",
            "LINK-INVISIBLE-REMOVED-MARK",
            "PARENT-SHARED-FIELD-MARK",
            "WIDGET-KEPT-REMOVED-MARK",
            "WIDGET-REMOVED-MARK",
            "ACROFORM-DA-MARK",
            "OUTLINE-REMOVED-MARK",
            "DEST-KEY-REMOVED-MARK",
            "THREAD-REMOVED-MARK",
            "THREAD-BEAD-REMOVED-MARK",
            "THREAD-FILE-REMOVED-MARK",
            "JS-CATALOG-LEFT-MARK",
            "JS-NAME-REMOVED-MARK",
        ],
        kept_markers: vec![
            "KEEP-INTERACTIVE-TEXT",
            "KEEP-SQUARE-AP-MARK",
            "KEEP-WIDGET-AP-MARK",
        ],
    }
}

pub fn build_xfa_fixture() -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let content = doc.add_object(stream_text(
        "BT /F1 18 Tf 48 735 Td (KEEP-XFA-PAGE-TEXT) Tj ET",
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
    let xfa = doc.add_object(Stream::new(
        dictionary! {},
        b"<xdp:xdp>XFA-DATA-REMOVED-MARK</xdp:xdp>".to_vec(),
    ));
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "AcroForm" => dictionary! {
            "Fields" => vec![],
            "XFA" => xfa,
        },
    });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

/// Pages 0 and 1 use one shared form and one shared image. The removed-only
/// part of the form sits outside kept page 0's crop box. Its marker must stay,
/// because removing it would change the shared picture used by the kept page.
pub fn build_shared_hidden_fixture() -> CleanFixture {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let visible = doc.add_object(marker_image("SHARED-VISIBLE-IMAGE-MARK", 20, 20));
    let hidden = doc.add_object(marker_image("SHARED-HIDDEN-IMAGE-MARK", 20, 20));
    let shared_image = doc.add_object(marker_image("SHARED-DIRECT-PART-MARK", 20, 20));
    let shared_form = form_xobject(
        &mut doc,
        "q 20 0 0 20 0 0 cm /ImVisible Do Q\n\
         q 20 0 0 20 0 200 cm /ImHidden Do Q",
        Some(dictionary! {
            "XObject" => dictionary! {
                "ImVisible" => visible,
                "ImHidden" => hidden,
            },
        }),
        [0.0, 0.0, 20.0, 220.0],
    );
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! {
            "SharedForm" => shared_form,
            "ImShared" => shared_image,
        },
    });
    let kept_content = doc.add_object(stream_text(
        "BT /F1 18 Tf 48 360 Td (KEEP-SHARED-PAGE-TEXT) Tj ET\n\
         q 1 0 0 1 100 80 cm /SharedForm Do Q\n\
         q 40 0 0 40 40 100 cm /ImShared Do Q",
    ));
    let removed_content = doc.add_object(stream_text(
        "BT /F1 18 Tf 48 735 Td (REMOVED-SHARED-PAGE-TEXT) Tj ET\n\
         q 1 0 0 1 100 500 cm /SharedForm Do Q\n\
         q 40 0 0 40 40 500 cm /ImShared Do Q",
    ));
    let mut kept_page = page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(kept_content),
        None,
    );
    kept_page.set(
        "CropBox",
        vec![real(0.0), real(0.0), real(612.0), real(400.0)],
    );
    let kept_page_id = doc.add_object(kept_page);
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
                Object::Reference(kept_page_id),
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
        removed_markers: vec!["REMOVED-SHARED-PAGE-TEXT"],
        kept_markers: vec![
            "KEEP-SHARED-PAGE-TEXT",
            "SHARED-VISIBLE-IMAGE-MARK",
            "SHARED-HIDDEN-IMAGE-MARK",
            "SHARED-DIRECT-PART-MARK",
        ],
    }
}

/// Kept page uses a unique Type 3 font; removed page uses a different Type 3
/// font and a unique embedded TrueType font file. All removed-only glyph and
/// font streams must disappear.
pub fn build_unique_font_fixture() -> CleanFixture {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let helvetica = add_helvetica(&mut doc);
    let type3_keep = type3_font(
        &mut doc,
        "% KEPT-TYPE3-GLYPH-STREAM\n700 0 0 0 700 700 d1 0 0.4 1 rg 80 80 540 540 re f",
        None,
    );
    let type3_removed = type3_font(
        &mut doc,
        "% REMOVED-TYPE3-GLYPH-STREAM\n700 0 0 0 700 700 d1 1 0 0 rg 80 80 540 540 re f",
        None,
    );
    let removed_embedded =
        embedded_font(&mut doc, "REMOVED-FONT-FILE-BYTES", "MadeUpRemovedSubset");
    let kept_content = doc.add_object(stream_text(
        "BT /F1 18 Tf 48 735 Td (KEEP-FONT-PAGE-TEXT) Tj ET\n\
         BT /T3Keep 32 Tf 48 680 Td <01> Tj ET",
    ));
    let removed_content = doc.add_object(stream_text(
        "BT /F1 18 Tf 48 735 Td (REMOVED-FONT-PAGE-TEXT) Tj ET\n\
         BT /T3Removed 32 Tf 48 680 Td <01> Tj ET\n\
         BT /FEmb 14 Tf 48 630 Td (A) Tj ET",
    ));
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(
            dictionary! {
                "Font" => dictionary! { "F1" => helvetica, "T3Keep" => type3_keep },
            }
            .into(),
        ),
        Object::Reference(kept_content),
        None,
    ));
    let removed_page = doc.add_object(page_object(
        pages_id,
        Some(
            dictionary! {
                "Font" => dictionary! {
                    "F1" => helvetica,
                    "T3Removed" => type3_removed,
                    "FEmb" => removed_embedded,
                },
            }
            .into(),
        ),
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
    CleanFixture {
        source: save(&mut doc),
        keep: vec![0],
        removed_markers: vec![
            "REMOVED-TYPE3-GLYPH-STREAM",
            "REMOVED-FONT-FILE-BYTES",
            "REMOVED-FONT-PAGE-TEXT",
        ],
        kept_markers: vec!["KEEP-FONT-PAGE-TEXT", "KEPT-TYPE3-GLYPH-STREAM"],
    }
}

pub fn build_shared_embedded_font_fixture(type3: bool) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let shared = if type3 {
        type3_font(
            &mut doc,
            "% SHARED-TYPE3-GLYPH-DATA\n700 0 0 0 700 700 d1 0 0.4 1 rg 80 80 540 540 re f",
            None,
        )
    } else {
        embedded_font(&mut doc, "SHARED-FONT-GLYPH-DATA", "MadeUpSharedFont")
    };
    let helvetica = add_helvetica(&mut doc);
    let mut kids = Vec::new();
    for index in 0..2 {
        let show = if type3 { "<01>" } else { "(A)" };
        let font_key = if type3 { "T3Shared" } else { "FShared" };
        let content = doc.add_object(stream_text(&format!(
            "BT /{font_key} 24 Tf 48 700 Td {show} Tj ET\n\
             BT /F1 12 Tf 48 760 Td (SHARED-PAGE-{index}) Tj ET"
        )));
        let page = doc.add_object(page_object(
            pages_id,
            Some(
                dictionary! {
                    "Font" => dictionary! {
                        "F1" => helvetica,
                        font_key => shared,
                    },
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
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => 2,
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
