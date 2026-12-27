//! Independent leak and page-change attacks against the clean PDF path.

mod common;

use common::pdf_clean_break_search::{
    assert_kept_pages_render_same, places, places_many, strict_load,
};
use common::pdf_clean_fixtures::{
    add_helvetica, compressed_stream, form_xobject, marker_image, page_object, save, stream_text,
};
use ligpit_lib::pdf::clean::{clean_pdf, CleanRefusalCode};
use lopdf::{dictionary, Document, Object};

#[test]
fn break_helper_finds_every_encoding_and_keeps_pixels() {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let image = doc.add_object(marker_image("PIXELMARK", 12, 12));
    let literal = doc.add_object(stream_text(
        "BT /F1 12 Tf 40 700 Td (PLAINMARK) Tj ET \
         BT /F1 12 Tf 40 680 Td (\\117\\143\\164\\141\\154MARK) Tj ET \
         BT /F1 12 Tf 40 660 Td <4142434d41524b> Tj ET \
         BT /F1 12 Tf 40 640 Td [(SPLIT) (MARK)] TJ ET \
         BT /F1 12 Tf 40 620 Td (AAA) Tj (BBB) Tj ET",
    ));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "Im" => image },
    });
    let page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Array(vec![Object::Reference(literal)]),
        None,
    ));
    let removed_content = doc.add_object(compressed_stream(
        b"BT /F1 12 Tf 40 700 Td <FEFF00520045004D004F005600450044004400> Tj ET \
          q 12 0 0 12 40 100 cm /Im Do Q",
    ));
    let removed_resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "Im" => image },
    });
    let removed = doc.add_object(page_object(
        pages_id,
        Some(removed_resources.into()),
        Object::Array(vec![Object::Reference(removed_content)]),
        None,
    ));
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => Object::Array(vec![Object::Reference(page), Object::Reference(removed)]),
            "Count" => 2,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let source = save(&mut doc);

    let has = |places: Vec<&'static str>, label: &str| {
        assert!(places.contains(&label), "{label} missing from {places:?}");
    };
    has(places(&source, "PLAINMARK"), "content-string");
    has(places(&source, "OctalMARK"), "content-string");
    has(places(&source, "ABCMARK"), "hex-string");
    has(places(&source, "SPLITMARK"), "split-tj");
    has(places(&source, "REMOVED"), "utf-16");
    has(places(&source, "PIXELMARK"), "image-stream");

    let output = clean_pdf(&source, &[0]).expect("clean keeps page one");
    strict_load(&output);
    has(places(&output, "PLAINMARK"), "content-string");
    has(places(&output, "OctalMARK"), "content-string");
    has(places(&output, "ABCMARK"), "hex-string");
    has(places(&output, "SPLITMARK"), "split-tj");
    assert!(places(&output, "REMOVED").is_empty());
    assert!(places(&output, "PIXELMARK").is_empty());
    assert_kept_pages_render_same(&source, &[0], &output, "helper self test");
    let _ = places_many(&source, &["PLAINMARK", "REMOVED"]);
}

fn page_fixture(kept_page: impl FnOnce(&mut Document, &mut lopdf::Dictionary), removed_marker: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_content = doc.add_object(stream_text("BT /F1 12 Tf 40 700 Td (KEEP-PAGE) Tj ET"));
    let mut kept = page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(kept_content),
        None,
    );
    kept_page(&mut doc, &mut kept);
    let removed_content = doc.add_object(stream_text(&format!(
        "BT /F1 12 Tf 40 700 Td ({removed_marker}) Tj ET"
    )));
    let removed = page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(removed_content),
        None,
    );
    let kept_id = doc.add_object(kept);
    let removed_id = doc.add_object(removed);
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => Object::Array(vec![Object::Reference(kept_id), Object::Reference(removed_id)]),
            "Count" => 2,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

#[test]
fn break_page_boxes_are_strict_and_user_unit_and_group_survive_sanitized() {
    let source = page_fixture(
        |_doc, page| {
            page.set("UserUnit", Object::Real(2.0));
            page.set(
                "Group",
                Object::Dictionary(dictionary! {
                    "Type" => "Group",
                    "S" => "Transparency",
                    "CS" => "DeviceRGB",
                    "I" => true,
                    "K" => false,
                    "Extra" => Object::string_literal("PAGE-GROUP-EXTRA-MARK"),
                }),
            );
        },
        "REMOVED-PAGE-MARK",
    );
    let output = clean_pdf(&source, &[0]).expect("valid page extras clean");
    strict_load(&output);
    assert_kept_pages_render_same(&source, &[0], &output, "page extras");
    assert!(places(&output, "REMOVED-PAGE-MARK").is_empty());
    assert!(
        places(&output, "PAGE-GROUP-EXTRA-MARK").is_empty(),
        "unknown Group entry survived"
    );
    let doc = strict_load(&output);
    let page_id = doc.get_pages()[&1];
    let page = doc.get_dictionary(page_id).expect("page");
    let user_unit = page
        .get(b"UserUnit")
        .ok()
        .and_then(|v| match v {
            Object::Real(value) => Some(*value as f64),
            Object::Integer(value) => Some(*value as f64),
            _ => None,
        });
    assert_eq!(user_unit, Some(2.0));
    let group = page
        .get(b"Group")
        .ok()
        .and_then(|v| v.as_dict().ok())
        .expect("page Group survives");
    let keys: Vec<&[u8]> = group.iter().map(|(k, _)| k.as_slice()).collect();
    assert!(keys.contains(&b"Type".as_slice()));
    assert!(keys.contains(&b"S".as_slice()));
    assert!(keys.contains(&b"CS".as_slice()));
    assert!(keys.contains(&b"I".as_slice()));
    assert!(keys.contains(&b"K".as_slice()));
    assert!(!keys.contains(&b"Extra".as_slice()));
}

#[test]
fn break_malformed_page_boxes_user_unit_and_group_are_refused() {
    let bad_cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "MediaBox string",
            page_fixture(
                |_doc, page| {
                    page.set(
                        "MediaBox",
                        vec![
                            0.into(),
                            0.into(),
                            612.into(),
                            Object::string_literal("MEDIABOX-STRING-MARK"),
                        ],
                    );
                },
                "REMOVED-PAGE-MARK",
            ),
        ),
        (
            "CropBox reference entry",
            page_fixture(
                |doc, page| {
                    let marker = doc.add_object(Object::string_literal("CROPBOX-REF-MARK"));
                    page.set(
                        "CropBox",
                        vec![
                            0.into(),
                            0.into(),
                            612.into(),
                            Object::Reference(marker),
                        ],
                    );
                },
                "REMOVED-PAGE-MARK",
            ),
        ),
        (
            "MediaBox short",
            page_fixture(
                |_doc, page| {
                    page.set("MediaBox", vec![0.into(), 0.into(), 612.into()]);
                },
                "REMOVED-PAGE-MARK",
            ),
        ),
        (
            "UserUnit zero",
            page_fixture(
                |_doc, page| {
                    page.set("UserUnit", 0);
                },
                "REMOVED-PAGE-MARK",
            ),
        ),
        (
            "UserUnit string",
            page_fixture(
                |_doc, page| {
                    page.set("UserUnit", Object::string_literal("USERUNIT-MARK"));
                },
                "REMOVED-PAGE-MARK",
            ),
        ),
        (
            "Group wrong S",
            page_fixture(
                |_doc, page| {
                    page.set(
                        "Group",
                        Object::Dictionary(dictionary! {
                            "S" => "Isolated",
                            "Extra" => Object::string_literal("GROUP-BAD-S-MARK"),
                        }),
                    );
                },
                "REMOVED-PAGE-MARK",
            ),
        ),
        (
            "Group CS array",
            page_fixture(
                |_doc, page| {
                    page.set(
                        "Group",
                        Object::Dictionary(dictionary! {
                            "S" => "Transparency",
                            "CS" => vec![Object::Name(b"DeviceRGB".to_vec())],
                        }),
                    );
                },
                "REMOVED-PAGE-MARK",
            ),
        ),
        (
            "Group non dictionary",
            page_fixture(
                |_doc, page| {
                    page.set("Group", Object::string_literal("GROUP-STRING-MARK"));
                },
                "REMOVED-PAGE-MARK",
            ),
        ),
    ];
    for (label, source) in bad_cases {
        let error = clean_pdf(&source, &[0]).expect_err(label);
        assert_eq!(error.code, CleanRefusalCode::UnsupportedStructure, "{label}");
    }
}

fn annotation_fixture(
    link: bool,
    customize: impl FnOnce(&mut Document, &mut lopdf::Dictionary),
) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_content = doc.add_object(stream_text("BT /F1 12 Tf 40 700 Td (KEEP-ANNOT-PAGE) Tj ET"));
    let removed_content =
        doc.add_object(stream_text("BT /F1 12 Tf 40 700 Td (REMOVED-ANNOT-TEXT) Tj ET"));
    let mut annot = if link {
        dictionary! {
            "Type" => "Annot",
            "Subtype" => "Link",
            "Rect" => vec![50.into(), 50.into(), 150.into(), 70.into()],
            "A" => dictionary! {
                "S" => "URI",
                "URI" => Object::string_literal("https://madeup.example/KEEP-LINK-URI"),
            },
        }
    } else {
        let form = form_xobject(
            &mut doc,
            "0 0 1 rg 10 10 80 80 re f",
            Some(dictionary! {}),
            [0.0, 0.0, 100.0, 100.0],
        );
        dictionary! {
            "Type" => "Annot",
            "Subtype" => "Square",
            "Rect" => vec![10.into(), 10.into(), 100.into(), 100.into()],
            "AP" => dictionary! { "N" => form },
            "AS" => "On",
            "C" => vec![1.into(), 0.into(), 0.into()],
            "F" => 4,
        }
    };
    customize(&mut doc, &mut annot);
    let annot_id = doc.add_object(annot);
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(kept_content),
        Some(vec![Object::Reference(annot_id)]),
    ));
    let removed_page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(removed_content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => Object::Array(vec![
                Object::Reference(kept_page),
                Object::Reference(removed_page),
            ]),
            "Count" => 2,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

#[test]
fn break_annotations_refuse_non_plain_fields() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "link Rect string entry",
            annotation_fixture(true, |_doc, annot| {
                annot.set(
                    "Rect",
                    vec![
                        0.into(),
                        0.into(),
                        50.into(),
                        Object::string_literal("LINK-RECT-STRING-MARK"),
                    ],
                );
            }),
        ),
        (
            "link Rect reference entry",
            annotation_fixture(true, |doc, annot| {
                let marker = doc.add_object(Object::string_literal("LINK-RECT-REF-MARK"));
                annot.set(
                    "Rect",
                    vec![
                        0.into(),
                        0.into(),
                        50.into(),
                        Object::Reference(marker),
                    ],
                );
            }),
        ),
        (
            "link Rect wrong length",
            annotation_fixture(true, |_doc, annot| {
                annot.set("Rect", vec![0.into(), 0.into(), 50.into()]);
            }),
        ),
        (
            "appearance Rect string entry",
            annotation_fixture(false, |_doc, annot| {
                annot.set(
                    "Rect",
                    vec![
                        10.into(),
                        10.into(),
                        100.into(),
                        Object::string_literal("AP-ANNOT-RECT-MARK"),
                    ],
                );
            }),
        ),
        (
            "annotation C string entry",
            annotation_fixture(false, |_doc, annot| {
                annot.set(
                    "C",
                    vec![1.into(), Object::string_literal("ANNOT-C-STRING-MARK")],
                );
            }),
        ),
        (
            "annotation C not an array",
            annotation_fixture(false, |_doc, annot| {
                annot.set("C", Object::string_literal("ANNOT-C-NAME-MARK"));
            }),
        ),
        (
            "annotation AS not a name",
            annotation_fixture(false, |_doc, annot| {
                annot.set("AS", Object::string_literal("ANNOT-AS-STRING-MARK"));
            }),
        ),
        (
            "annotation F not an integer",
            annotation_fixture(false, |_doc, annot| {
                annot.set("F", Object::string_literal("ANNOT-F-STRING-MARK"));
            }),
        ),
    ];
    for (label, source) in cases {
        let error = clean_pdf(&source, &[0]).expect_err(label);
        assert_eq!(error.code, CleanRefusalCode::UnsupportedStructure, "{label}");
    }
}

#[test]
fn break_annotation_extras_and_removed_notes_are_dropped() {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_content =
        doc.add_object(stream_text("BT /F1 12 Tf 40 700 Td (KEEP-ANNOT-EXTRAS) Tj ET"));
    let removed_content =
        doc.add_object(stream_text("BT /F1 12 Tf 40 700 Td (REMOVED-ANNOT-PAGE) Tj ET"));
    let form = form_xobject(
        &mut doc,
        "0 1 0 rg 10 10 80 80 re f",
        Some(dictionary! {}),
        [0.0, 0.0, 100.0, 100.0],
    );
    let popup = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Popup",
        "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
        "Contents" => Object::string_literal("ANNOT-POPUP-MARK"),
    });
    let reply = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
        "Contents" => Object::string_literal("ANNOT-REPLY-MARK"),
    });
    let parent = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
        "Contents" => Object::string_literal("ANNOT-PARENT-MARK"),
    });
    let square = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Square",
        "Rect" => vec![10.into(), 10.into(), 100.into(), 100.into()],
        "AP" => dictionary! { "N" => form },
        "AS" => "On",
        "C" => vec![0.into(), 1.into(), 0.into()],
        "F" => 4,
        "P" => Object::Reference(pages_id),
        "Popup" => Object::Reference(popup),
        "IRT" => Object::Reference(reply),
        "Parent" => Object::Reference(parent),
        "Contents" => Object::string_literal("ANNOT-CONTENTS-MARK"),
        "T" => Object::string_literal("ANNOT-TITLE-MARK"),
        "NM" => Object::string_literal("ANNOT-NAME-MARK"),
        "RC" => Object::string_literal("ANNOT-RICH-MARK"),
        "A" => dictionary! {
            "S" => "URI",
            "URI" => Object::string_literal("https://madeup.example/ANNOT-ACTION-MARK"),
        },
    });
    let kept_link = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 50.into(), 150.into(), 70.into()],
        "Border" => Object::string_literal("LINK-BORDER-MARK"),
        "Contents" => Object::string_literal("LINK-CONTENTS-MARK"),
        "A" => dictionary! {
            "S" => "URI",
            "URI" => Object::string_literal("https://madeup.example/KEPT-URI-MARK"),
            "Next" => Object::string_literal("LINK-NEXT-ACTION-MARK"),
        },
    });
    let dropped_link = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 50.into(), 150.into(), 70.into()],
        "A" => dictionary! {
            "S" => "URI",
            "URI" => Object::string_literal("javascript:DROPPED-JS-URI-MARK"),
        },
    });
    let dropped_note = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
        "F" => 2,
        "T" => Object::string_literal("DROPPED-NOTE-TITLE-MARK"),
        "Contents" => Object::string_literal("DROPPED-NOTE-CONTENTS-MARK"),
    });
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(kept_content),
        Some(vec![
            Object::Reference(square),
            Object::Reference(kept_link),
            Object::Reference(dropped_link),
            Object::Reference(dropped_note),
            Object::Reference(popup),
        ]),
    ));
    let removed_page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(removed_content),
        Some(vec![Object::Reference(reply), Object::Reference(parent)]),
    ));
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => Object::Array(vec![
                Object::Reference(kept_page),
                Object::Reference(removed_page),
            ]),
            "Count" => 2,
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let source = save(&mut doc);

    let output = clean_pdf(&source, &[0]).expect("annotation extras clean");
    strict_load(&output);
    assert_kept_pages_render_same(&source, &[0], &output, "annotation extras");
    assert!(places(&output, "REMOVED-ANNOT-PAGE").is_empty());
    assert!(places(&output, "DROPPED-JS-URI-MARK").is_empty());
    assert!(places(&output, "KEPT-URI-MARK").len() > 0);
    for marker in [
        "ANNOT-POPUP-MARK",
        "ANNOT-REPLY-MARK",
        "ANNOT-PARENT-MARK",
        "ANNOT-CONTENTS-MARK",
        "ANNOT-TITLE-MARK",
        "ANNOT-NAME-MARK",
        "ANNOT-RICH-MARK",
        "ANNOT-ACTION-MARK",
        "LINK-BORDER-MARK",
        "LINK-CONTENTS-MARK",
        "LINK-NEXT-ACTION-MARK",
        "DROPPED-NOTE-TITLE-MARK",
        "DROPPED-NOTE-CONTENTS-MARK",
    ] {
        assert!(places(&output, marker).is_empty(), "annotation marker {marker} survived");
    }
    let doc = strict_load(&output);
    let page_id = doc.get_pages()[&1];
    let page = doc.get_dictionary(page_id).expect("page");
    let annots = page
        .get(b"Annots")
        .ok()
        .and_then(|v| v.as_array().ok())
        .expect("annots");
    assert_eq!(annots.len(), 2, "square and kept web link stay");
}
