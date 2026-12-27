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

fn form_break_fixture(customize: impl FnOnce(&mut Document, &mut lopdf::Dictionary)) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let kept_content = doc.add_object(stream_text(
        "q 1 0 0 1 40 600 cm /Fm Do Q BT /F1 12 Tf 40 700 Td (KEEP-FORM-PAGE) Tj ET",
    ));
    let form_id = form_xobject(&mut doc, "0 0 1 rg 0 0 20 20 re f", None, [0.0, 0.0, 20.0, 20.0]);
    let mut form_stream = match doc.objects.remove(&form_id).expect("form") {
        Object::Stream(stream) => stream,
        _ => panic!("form is not a stream"),
    };
    customize(&mut doc, &mut form_stream.dict);
    doc.objects.insert(form_id, Object::Stream(form_stream));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "Fm" => form_id },
    });
    let removed_content =
        doc.add_object(stream_text("BT /F1 12 Tf 40 700 Td (REMOVED-FORM-PAGE) Tj ET"));
    let removed_resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(kept_content),
        None,
    ));
    let removed_page = doc.add_object(page_object(
        pages_id,
        Some(removed_resources.into()),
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

fn pattern_break_fixture(customize: impl FnOnce(&mut Document, &mut lopdf::Dictionary)) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let kept_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 40 700 Td (KEEP-PATTERN-PAGE) Tj ET q /Pattern cs /Pat scn 40 40 80 80 re f Q",
    ));
    let mut pattern_dict = dictionary! {
        "Type" => "Pattern",
        "PatternType" => 1,
        "PaintType" => 1,
        "TilingType" => 1,
        "BBox" => vec![0.into(), 0.into(), 20.into(), 20.into()],
        "XStep" => 20,
        "YStep" => 20,
    };
    customize(&mut doc, &mut pattern_dict);
    let pattern_id = doc.add_object(lopdf::Stream::new(
        pattern_dict,
        b"0 0 1 rg 0 0 20 20 re f".to_vec(),
    ));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "Pattern" => dictionary! { "Pat" => pattern_id },
    });
    let removed_content =
        doc.add_object(stream_text("BT /F1 12 Tf 40 700 Td (REMOVED-PATTERN-PAGE) Tj ET"));
    let removed_resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(kept_content),
        None,
    ));
    let removed_page = doc.add_object(page_object(
        pages_id,
        Some(removed_resources.into()),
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

fn find_form_dict<'a>(doc: &'a Document) -> &'a lopdf::Dictionary {
    for object in doc.objects.values() {
        if let Object::Stream(stream) = object {
            if stream.dict.get(b"Subtype").ok().and_then(|v| v.as_name().ok()) == Some(b"Form") {
                return &stream.dict;
            }
        }
    }
    panic!("form missing");
}

#[test]
fn break_form_and_pattern_extras_are_sanitized() {
    let source = form_break_fixture(|doc, form| {
        let metadata = doc.add_object(lopdf::Stream::new(
            dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
            b"<x>FORM-METADATA-MARK</x>".to_vec(),
        ));
        form.set("FormType", 1);
        form.set("Matrix", vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), 0.into()]);
        form.set("Metadata", Object::Reference(metadata));
        form.set("Extra", Object::string_literal("FORM-EXTRA-MARK"));
        form.set(
            "Group",
            Object::Dictionary(dictionary! {
                "Type" => "Group",
                "S" => "Transparency",
                "CS" => "DeviceGray",
                "I" => true,
                "K" => false,
                "Extra" => Object::string_literal("FORM-GROUP-EXTRA-MARK"),
            }),
        );
    });
    let output = clean_pdf(&source, &[0]).expect("form extras clean");
    strict_load(&output);
    assert_kept_pages_render_same(&source, &[0], &output, "form extras");
    for marker in [
        "REMOVED-FORM-PAGE",
        "FORM-METADATA-MARK",
        "FORM-EXTRA-MARK",
        "FORM-GROUP-EXTRA-MARK",
    ] {
        assert!(places(&output, marker).is_empty(), "form marker {marker} survived");
    }
    let doc = strict_load(&output);
    let form = find_form_dict(&doc);
    let group = form
        .get(b"Group")
        .ok()
        .and_then(|value| value.as_dict().ok())
        .expect("form group survives");
    let keys: Vec<&[u8]> = group.iter().map(|(key, _)| key.as_slice()).collect();
    assert!(!keys.contains(&b"Extra".as_slice()));
    assert!(keys.contains(&b"S".as_slice()));
    assert!(keys.contains(&b"CS".as_slice()));
    assert_eq!(form.get(b"Matrix").ok().and_then(|v| v.as_array().ok()).map(|a| a.len()), Some(6));

    let pattern_source = pattern_break_fixture(|_doc, pattern| {
        pattern.set("Matrix", vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), 0.into()]);
        pattern.set("Metadata", Object::string_literal("PATTERN-METADATA-MARK"));
        pattern.set("Extra", Object::string_literal("PATTERN-EXTRA-MARK"));
        pattern.set(
            "Group",
            Object::Dictionary(dictionary! {
                "S" => "Transparency",
                "Extra" => Object::string_literal("PATTERN-GROUP-EXTRA-MARK"),
            }),
        );
    });
    let output = clean_pdf(&pattern_source, &[0]).expect("pattern extras clean");
    strict_load(&output);
    assert_kept_pages_render_same(&pattern_source, &[0], &output, "pattern extras");
    for marker in [
        "REMOVED-PATTERN-PAGE",
        "PATTERN-METADATA-MARK",
        "PATTERN-EXTRA-MARK",
    ] {
        assert!(places(&output, marker).is_empty(), "pattern marker {marker} survived");
    }
}

#[test]
fn break_malformed_form_and_pattern_fields_are_refused() {
    let form_cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "form BBox short",
            form_break_fixture(|_doc, form| {
                form.set("BBox", vec![0.into(), 0.into(), 20.into()]);
            }),
        ),
        (
            "form BBox string entry",
            form_break_fixture(|_doc, form| {
                form.set(
                    "BBox",
                    vec![
                        0.into(),
                        0.into(),
                        20.into(),
                        Object::string_literal("FORM-BBOX-STRING-MARK"),
                    ],
                );
            }),
        ),
        (
            "form Matrix string entry",
            form_break_fixture(|_doc, form| {
                form.set(
                    "Matrix",
                    vec![
                        1.into(),
                        0.into(),
                        0.into(),
                        1.into(),
                        Object::string_literal("FORM-MATRIX-STRING-MARK"),
                        0.into(),
                    ],
                );
            }),
        ),
        (
            "form FormType wrong",
            form_break_fixture(|_doc, form| {
                form.set("FormType", 2);
            }),
        ),
        (
            "form Group bad S",
            form_break_fixture(|_doc, form| {
                form.set(
                    "Group",
                    Object::Dictionary(dictionary! {
                        "S" => "Isolated",
                        "Extra" => Object::string_literal("FORM-GROUP-BAD-S-MARK"),
                    }),
                );
            }),
        ),
    ];
    for (label, source) in form_cases {
        let error = clean_pdf(&source, &[0]).expect_err(label);
        assert_eq!(error.code, CleanRefusalCode::UnsupportedStructure, "{label}");
    }

    let pattern_cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "pattern BBox string",
            pattern_break_fixture(|_doc, pattern| {
                pattern.set(
                    "BBox",
                    vec![
                        0.into(),
                        0.into(),
                        20.into(),
                        Object::string_literal("PATTERN-BBOX-MARK"),
                    ],
                );
            }),
        ),
        (
            "pattern XStep string",
            pattern_break_fixture(|_doc, pattern| {
                pattern.set("XStep", Object::string_literal("PATTERN-XSTEP-MARK"));
            }),
        ),
        (
            "pattern YStep zero",
            pattern_break_fixture(|_doc, pattern| {
                pattern.set("YStep", 0);
            }),
        ),
        (
            "pattern PaintType string",
            pattern_break_fixture(|_doc, pattern| {
                pattern.set("PaintType", Object::string_literal("PATTERN-PAINTTYPE-MARK"));
            }),
        ),
        (
            "pattern TilingType wrong",
            pattern_break_fixture(|_doc, pattern| {
                pattern.set("TilingType", 9);
            }),
        ),
        (
            "pattern PatternType wrong",
            pattern_break_fixture(|_doc, pattern| {
                pattern.set("PatternType", 2);
            }),
        ),
        (
            "pattern Matrix short",
            pattern_break_fixture(|_doc, pattern| {
                pattern.set("Matrix", vec![1.into(), 0.into(), 0.into()]);
            }),
        ),
    ];
    for (label, source) in pattern_cases {
        let error = clean_pdf(&source, &[0]).expect_err(label);
        assert_eq!(error.code, CleanRefusalCode::UnsupportedStructure, "{label}");
    }
}

fn tint_function(marker: &str) -> Object {
    Object::Dictionary(dictionary! {
        "FunctionType" => 2,
        "Domain" => vec![0.into(), 1.into()],
        "C0" => vec![0.into(), 0.5.into(), 0.into()],
        "C1" => vec![0.5.into(), 0.into(), 0.5.into()],
        "N" => 1,
        "Extra" => Object::string_literal(marker),
    })
}

fn shading_break_fixture(customize: impl FnOnce(&mut Document, &mut lopdf::Dictionary)) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let kept_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 40 700 Td (KEEP-SHADING-PAGE) Tj ET q 0 0 80 40 re W n /Sh sh Q",
    ));
    let mut shading = dictionary! {
        "ShadingType" => 2,
        "ColorSpace" => Object::Array(vec![
            Object::Name(b"Separation".to_vec()),
            Object::Name(b"SPOT-KEEP-MARK".to_vec()),
            Object::Name(b"DeviceRGB".to_vec()),
            tint_function("COLORSPACE-TINT-EXTRA-MARK"),
        ]),
        "Coords" => vec![0.into(), 0.into(), 80.into(), 0.into()],
        "Function" => tint_function("SHADING-FUNCTION-EXTRA-MARK"),
        "Extend" => vec![Object::Boolean(true), Object::Boolean(true)],
    };
    customize(&mut doc, &mut shading);
    let shading_id = doc.add_object(shading);
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "Shading" => dictionary! { "Sh" => shading_id },
    });
    let removed_content =
        doc.add_object(stream_text("BT /F1 12 Tf 40 700 Td (REMOVED-SHADING-PAGE) Tj ET"));
    let removed_resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(kept_content),
        None,
    ));
    let removed_page = doc.add_object(page_object(
        pages_id,
        Some(removed_resources.into()),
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

fn icc_profile_with_trailing(marker: &str) -> Vec<u8> {
    let mut profile = vec![0u8; 132];
    profile[0..4].copy_from_slice(&132u32.to_be_bytes());
    profile[36..40].copy_from_slice(b"acsp");
    profile[12..16].copy_from_slice(b"mntr");
    profile[16..20].copy_from_slice(b"RGB ");
    profile[20..24].copy_from_slice(b"XYZ ");
    profile.extend_from_slice(marker.as_bytes());
    profile
}

fn colorspace_break_fixture(customize: impl FnOnce(&mut Document, &mut lopdf::Dictionary)) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let kept_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 40 730 Td (KEEP-COLORSPACE-PAGE) Tj ET\n\
         q /Sep cs 1 scn 40 600 80 40 re f Q\n\
         q /ICC cs 0 0 0 scn 160 600 80 40 re f Q",
    ));
    let mut icc_stream = lopdf::Stream::new(
        dictionary! {
            "N" => 3,
            "Alternate" => "DeviceRGB",
        },
        icc_profile_with_trailing("ICC-TRAILING-MARK"),
    );
    icc_stream.dict.set("Metadata", Object::string_literal("ICC-METADATA-MARK"));
    icc_stream.dict.set("Extra", Object::string_literal("ICC-EXTRA-MARK"));
    let mut resources_dict = dictionary! {
        "Font" => dictionary! { "F1" => font },
        "ColorSpace" => dictionary! {
            "Sep" => Object::Array(vec![
                Object::Name(b"Separation".to_vec()),
                Object::Name(b"SPOT-NAME-MARK".to_vec()),
                Object::Name(b"DeviceRGB".to_vec()),
                tint_function("CS-TINT-EXTRA-MARK"),
            ]),
            "ICC" => Object::Array(vec![
                Object::Name(b"ICCBased".to_vec()),
                Object::Reference(doc.add_object(icc_stream)),
            ]),
        },
    };
    customize(&mut doc, &mut resources_dict);
    let resources = doc.add_object(resources_dict);
    let removed_content =
        doc.add_object(stream_text("BT /F1 12 Tf 40 700 Td (REMOVED-COLORSPACE-PAGE) Tj ET"));
    let removed_resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(kept_content),
        None,
    ));
    let removed_page = doc.add_object(page_object(
        pages_id,
        Some(removed_resources.into()),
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
fn break_shading_colorspace_and_function_extras_are_sanitized() {
    let source = shading_break_fixture(|_doc, shading| {
        shading.set("Type", "Shading");
        shading.set("Background", vec![0.into(), 1.into(), 0.into()]);
        shading.set("BBox", vec![0.into(), 0.into(), 80.into(), 40.into()]);
        shading.set("AntiAlias", true);
        shading.set("Metadata", Object::string_literal("SHADING-METADATA-MARK"));
        shading.set("Extra", Object::string_literal("SHADING-EXTRA-MARK"));
    });
    let output = clean_pdf(&source, &[0]).expect("shading extras clean");
    strict_load(&output);
    assert_kept_pages_render_same(&source, &[0], &output, "shading extras");
    for marker in [
        "REMOVED-SHADING-PAGE",
        "COLORSPACE-TINT-EXTRA-MARK",
        "SHADING-FUNCTION-EXTRA-MARK",
        "SHADING-METADATA-MARK",
        "SHADING-EXTRA-MARK",
    ] {
        assert!(
            places(&output, marker).is_empty(),
            "shading marker {marker} survived"
        );
    }

    let color_source = colorspace_break_fixture(|_doc, _resources| {});
    let color_output = clean_pdf(&color_source, &[0]).expect("colorspace extras clean");
    strict_load(&color_output);
    assert_kept_pages_render_same(&color_source, &[0], &color_output, "colorspace extras");
    for marker in [
        "REMOVED-COLORSPACE-PAGE",
        "CS-TINT-EXTRA-MARK",
        "ICC-METADATA-MARK",
        "ICC-EXTRA-MARK",
        "ICC-TRAILING-MARK",
    ] {
        assert!(
            places(&color_output, marker).is_empty(),
            "colorspace marker {marker} survived"
        );
    }
    assert!(
        !places(&color_output, "SPOT-NAME-MARK").is_empty(),
        "kept separation colour name stays"
    );
}

#[test]
fn break_malformed_shading_colorspace_and_function_are_refused() {
    let shading_cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "shading missing type",
            shading_break_fixture(|_doc, shading| {
                shading.remove(b"ShadingType");
            }),
        ),
        (
            "shading bad type",
            shading_break_fixture(|_doc, shading| {
                shading.set("ShadingType", 9);
            }),
        ),
        (
            "shading Coords string",
            shading_break_fixture(|_doc, shading| {
                shading.set(
                    "Coords",
                    vec![
                        0.into(),
                        0.into(),
                        80.into(),
                        Object::string_literal("SHADING-COORDS-MARK"),
                    ],
                );
            }),
        ),
        (
            "shading Extend string",
            shading_break_fixture(|_doc, shading| {
                shading.set(
                    "Extend",
                    vec![Object::Boolean(true), Object::string_literal("SHADING-EXTEND-MARK")],
                );
            }),
        ),
        (
            "shading Background string",
            shading_break_fixture(|_doc, shading| {
                shading.set("Background", Object::string_literal("SHADING-BACKGROUND-MARK"));
            }),
        ),
        (
            "shading function Domain string",
            shading_break_fixture(|_doc, shading| {
                shading.set(
                    "Function",
                    Object::Dictionary(dictionary! {
                        "FunctionType" => 2,
                        "Domain" => Object::string_literal("FUNCTION-DOMAIN-MARK"),
                        "C0" => vec![0.into(), 0.into(), 0.into()],
                        "C1" => vec![1.into(), 0.into(), 0.into()],
                        "N" => 1,
                    }),
                );
            }),
        ),
        (
            "shading function type wrong",
            shading_break_fixture(|_doc, shading| {
                shading.set(
                    "Function",
                    Object::Dictionary(dictionary! {
                        "FunctionType" => 7,
                        "Domain" => vec![0.into(), 1.into()],
                    }),
                );
            }),
        ),
        (
            "shading function missing type",
            shading_break_fixture(|_doc, shading| {
                shading.set(
                    "Function",
                    Object::Dictionary(dictionary! {
                        "Domain" => vec![0.into(), 1.into()],
                        "C0" => vec![0.into(), 0.into(), 0.into()],
                        "C1" => vec![1.into(), 0.into(), 0.into()],
                        "N" => 1,
                    }),
                );
            }),
        ),
    ];
    for (label, source) in shading_cases {
        let error = clean_pdf(&source, &[0]).expect_err(label);
        assert_eq!(error.code, CleanRefusalCode::UnsupportedStructure, "{label}");
    }

    let mut bad_icc = colorspace_break_fixture(|_doc, _resources| {});
    {
        let mut doc = Document::load_mem(&bad_icc).expect("fixture load");
        for object in doc.objects.values_mut() {
            if let Object::Stream(stream) = object {
                if stream.dict.get(b"N").is_ok() {
                    stream.dict.set("N", 9);
                }
            }
        }
        bad_icc = save(&mut doc);
    }
    let error = clean_pdf(&bad_icc, &[0]).expect_err("ICC N wrong");
    assert_eq!(error.code, CleanRefusalCode::UnsupportedStructure);

    let mut bad_header = colorspace_break_fixture(|_doc, _resources| {});
    {
        let mut doc = Document::load_mem(&bad_header).expect("fixture load");
        for object in doc.objects.values_mut() {
            if let Object::Stream(stream) = object {
                if stream.dict.get(b"N").is_ok() {
                    stream.content[36..40].copy_from_slice(b"nope");
                }
            }
        }
        bad_header = save(&mut doc);
    }
    let error = clean_pdf(&bad_header, &[0]).expect_err("ICC signature wrong");
    assert_eq!(error.code, CleanRefusalCode::UnsupportedStructure);
}


fn extgstate_break_fixture(customize: impl FnOnce(&mut Document, &mut lopdf::Dictionary)) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let mask_form = form_xobject(
        &mut doc,
        "% EXTGS-MASK-FORM-MARK\n0.5 g 0 0 20 20 re f",
        Some(dictionary! {}),
        [0.0, 0.0, 20.0, 20.0],
    );
    let mut gs = dictionary! {
        "Type" => "ExtGState",
        "ca" => Object::Real(0.6),
        "CA" => Object::Real(0.6),
        "LW" => 1,
        "BM" => Object::Name(b"Normal".to_vec()),
        "SMask" => Object::Dictionary(dictionary! {
            "S" => "Form",
            "G" => mask_form,
            "BC" => vec![0.into(), 0.into(), 0.into()],
            "TR" => Object::Dictionary(dictionary! {
                "FunctionType" => 2,
                "Domain" => vec![0.into(), 1.into()],
                "C0" => vec![0.into()],
                "C1" => vec![1.into()],
                "N" => 1,
                "Extra" => Object::string_literal("EXTGS-TR-EXTRA-MARK"),
            }),
            "Extra" => Object::string_literal("EXTGS-SMASK-EXTRA-MARK"),
        }),
        "Extra" => Object::string_literal("EXTGS-EXTRA-MARK"),
    };
    customize(&mut doc, &mut gs);
    let gs_id = doc.add_object(gs);
    let kept_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 40 730 Td (KEEP-EXTGSTATE-PAGE) Tj ET\n\
         q /GSK gs 0 0 1 rg 40 600 80 40 re f Q",
    ));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "ExtGState" => dictionary! { "GSK" => gs_id },
    });
    let removed_content =
        doc.add_object(stream_text("BT /F1 12 Tf 40 700 Td (REMOVED-EXTGSTATE-PAGE) Tj ET"));
    let removed_resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(kept_content),
        None,
    ));
    let removed_page = doc.add_object(page_object(
        pages_id,
        Some(removed_resources.into()),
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
fn break_extgstate_extras_are_sanitized() {
    let source = extgstate_break_fixture(|_doc, _gs| {});
    let output = clean_pdf(&source, &[0]).expect("extgstate extras clean");
    strict_load(&output);
    assert_kept_pages_render_same(&source, &[0], &output, "extgstate extras");
    for marker in [
        "REMOVED-EXTGSTATE-PAGE",
        "EXTGS-EXTRA-MARK",
        "EXTGS-SMASK-EXTRA-MARK",
        "EXTGS-TR-EXTRA-MARK",
    ] {
        assert!(
            places(&output, marker).is_empty(),
            "extgstate marker {marker} survived"
        );
    }
}

#[test]
fn break_malformed_extgstate_fields_are_refused() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "extgstate ca string",
            extgstate_break_fixture(|_doc, gs| {
                gs.set("ca", Object::string_literal("EXTGS-CA-MARK"));
            }),
        ),
        (
            "extgstate bool string",
            extgstate_break_fixture(|_doc, gs| {
                gs.set("SA", Object::string_literal("EXTGS-SA-MARK"));
            }),
        ),
        (
            "extgstate BM wrong",
            extgstate_break_fixture(|_doc, gs| {
                gs.set("BM", 3);
            }),
        ),
        (
            "extgstate dash wrong",
            extgstate_break_fixture(|_doc, gs| {
                gs.set("D", Object::string_literal("EXTGS-D-MARK"));
            }),
        ),
        (
            "extgstate SMask S string",
            extgstate_break_fixture(|_doc, gs| {
                let mask = gs
                    .get_mut(b"SMask")
                    .ok()
                    .and_then(|value| match value {
                        Object::Dictionary(dict) => Some(dict),
                        _ => None,
                    })
                    .expect("mask dictionary");
                mask.set("S", Object::string_literal("EXTGS-S-MARK"));
            }),
        ),
        (
            "extgstate SMask BC string",
            extgstate_break_fixture(|_doc, gs| {
                let mask = gs
                    .get_mut(b"SMask")
                    .ok()
                    .and_then(|value| match value {
                        Object::Dictionary(dict) => Some(dict),
                        _ => None,
                    })
                    .expect("mask dictionary");
                mask.set("BC", Object::string_literal("EXTGS-BC-MARK"));
            }),
        ),
        (
            "extgstate SMask TR wrong",
            extgstate_break_fixture(|_doc, gs| {
                let mask = gs
                    .get_mut(b"SMask")
                    .ok()
                    .and_then(|value| match value {
                        Object::Dictionary(dict) => Some(dict),
                        _ => None,
                    })
                    .expect("mask dictionary");
                mask.set("TR", Object::string_literal("EXTGS-TR-MARK"));
            }),
        ),
        (
            "extgstate halftone unsupported",
            extgstate_break_fixture(|_doc, gs| {
                gs.set("HT", Object::string_literal("EXTGS-HT-MARK"));
            }),
        ),
    ];
    for (label, source) in cases {
        let error = clean_pdf(&source, &[0]).expect_err(label);
        assert_eq!(error.code, CleanRefusalCode::UnsupportedStructure, "{label}");
    }
}

fn stream_dict_mut(doc: &mut Document, id: lopdf::ObjectId) -> &mut lopdf::Dictionary {
    match doc.get_object_mut(id).expect("stream object") {
        Object::Stream(stream) => &mut stream.dict,
        _ => panic!("object is not a stream"),
    }
}

fn image_break_fixture(customize: impl FnOnce(&mut Document, lopdf::ObjectId)) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let mut icc_stream = lopdf::Stream::new(
        dictionary! { "N" => 3, "Alternate" => "DeviceRGB" },
        icc_profile_with_trailing("IMG-ICC-TRAILING-MARK"),
    );
    icc_stream
        .dict
        .set("Metadata", Object::string_literal("IMG-ICC-METADATA-MARK"));
    icc_stream
        .dict
        .set("Extra", Object::string_literal("IMG-ICC-EXTRA-MARK"));
    let icc_id = doc.add_object(icc_stream);

    let mut main_pixels = Vec::new();
    while main_pixels.len() < 16 * 16 * 3 {
        main_pixels.extend_from_slice(b"KEEPPIXELDATA");
    }
    main_pixels.truncate(16 * 16 * 3);
    let mut main_stream = lopdf::Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 16,
            "Height" => 16,
            "BitsPerComponent" => 8,
            "ColorSpace" => Object::Array(vec![
                Object::Name(b"ICCBased".to_vec()),
                Object::Reference(icc_id),
            ]),
            "DecodeParms" => Object::Dictionary(dictionary! {
                "Predictor" => 1,
                "Colors" => 3,
                "BitsPerComponent" => 8,
                "Columns" => 16,
                "Extra" => Object::string_literal("IMG-DECODEPARMS-EXTRA-MARK"),
            }),
            "Metadata" => Object::string_literal("IMG-METADATA-MARK"),
            "Extra" => Object::string_literal("IMG-EXTRA-MARK"),
        },
        main_pixels,
    );
    main_stream.compress().expect("main image compresses");
    let main_id = doc.add_object(main_stream);

    let mut mask_stream = lopdf::Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 16,
            "Height" => 16,
            "BitsPerComponent" => 8,
            "ColorSpace" => "DeviceGray",
            "Extra" => Object::string_literal("IMG-SMASK-EXTRA-MARK"),
        },
        (0..16 * 16).map(|value| value as u8).collect::<Vec<u8>>(),
    );
    mask_stream.compress().expect("mask compresses");
    let mask_id = doc.add_object(mask_stream);

    let mut thumb_bytes = b"IMG-THUMB-MARK".to_vec();
    thumb_bytes.resize(64, b'.');
    let thumb = doc.add_object(lopdf::Stream::new(
        dictionary! {
            "Width" => 8,
            "Height" => 8,
            "BitsPerComponent" => 8,
            "ColorSpace" => "DeviceGray",
        },
        thumb_bytes,
    ));

    let mut alt_pixels = Vec::new();
    while alt_pixels.len() < 8 * 8 * 3 {
        alt_pixels.extend_from_slice(b"ALTPIXELS");
    }
    alt_pixels.truncate(8 * 8 * 3);
    let mut alt_stream = lopdf::Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 8,
            "Height" => 8,
            "BitsPerComponent" => 8,
            "ColorSpace" => "DeviceRGB",
            "Extra" => Object::string_literal("IMG-ALT-EXTRA-MARK"),
            "Thumb" => thumb,
        },
        alt_pixels,
    );
    alt_stream.compress().expect("alt compresses");
    let alt_id = doc.add_object(alt_stream);

    let alternates = Object::Array(vec![Object::Dictionary(dictionary! {
        "Image" => Object::Reference(alt_id),
        "DefaultForPrinting" => false,
        "Extra" => Object::string_literal("IMG-ALTERNATES-EXTRA-MARK"),
    })]);
    let main_dict = stream_dict_mut(&mut doc, main_id);
    main_dict.set("SMask", Object::Reference(mask_id));
    main_dict.set("Alternates", alternates);
    main_dict.set("Thumb", thumb);
    customize(&mut doc, main_id);

    let kept_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 40 730 Td (KEEP-IMAGE-PAGE) Tj ET\n\
         q 16 0 0 16 40 600 cm /ImK Do Q",
    ));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "ImK" => main_id },
    });
    let removed_content =
        doc.add_object(stream_text("BT /F1 12 Tf 40 700 Td (REMOVED-IMAGE-PAGE) Tj ET"));
    let removed_resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(kept_content),
        None,
    ));
    let removed_page = doc.add_object(page_object(
        pages_id,
        Some(removed_resources.into()),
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
fn break_image_extras_and_nested_masks_are_sanitized() {
    let source = image_break_fixture(|_doc, _id| {});
    let output = clean_pdf(&source, &[0]).expect("image extras clean");
    let doc = strict_load(&output);
    assert_kept_pages_render_same(&source, &[0], &output, "image extras");
    for marker in [
        "REMOVED-IMAGE-PAGE",
        "IMG-METADATA-MARK",
        "IMG-EXTRA-MARK",
        "IMG-SMASK-EXTRA-MARK",
        "IMG-THUMB-MARK",
        "IMG-ALT-EXTRA-MARK",
        "IMG-ALTERNATES-EXTRA-MARK",
        "IMG-DECODEPARMS-EXTRA-MARK",
        "IMG-ICC-METADATA-MARK",
        "IMG-ICC-EXTRA-MARK",
        "IMG-ICC-TRAILING-MARK",
    ] {
        assert!(
            places(&output, marker).is_empty(),
            "image marker {marker} survived"
        );
    }
    let mut found_main = false;
    for object in doc.objects.values() {
        if let Object::Stream(stream) = object {
            if stream.dict.get(b"Subtype").and_then(Object::as_name).ok()
                != Some(b"Image".as_slice())
            {
                continue;
            }
            let keys: Vec<&[u8]> = stream.dict.iter().map(|(k, _)| k.as_slice()).collect();
            assert!(!keys.contains(&b"Extra".as_slice()), "image Extra kept");
            assert!(!keys.contains(&b"Metadata".as_slice()), "image Metadata kept");
            assert!(!keys.contains(&b"Thumb".as_slice()), "image Thumb kept");
            if let Ok(Object::Array(entries)) = stream.dict.get(b"Alternates") {
                found_main = true;
                for entry in entries {
                    let Object::Dictionary(entry) = entry else {
                        panic!("alternate entry is not a dictionary");
                    };
                    let entry_keys: Vec<&[u8]> =
                        entry.iter().map(|(k, _)| k.as_slice()).collect();
                    assert!(
                        !entry_keys.contains(&b"Extra".as_slice()),
                        "alternate Extra kept"
                    );
                    assert!(entry_keys.contains(&b"Image".as_slice()));
                }
            }
        }
    }
    assert!(found_main, "kept image with sanitized alternates exists");
}

#[test]
fn break_malformed_image_fields_are_refused() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "image width string",
            image_break_fixture(|doc, id| {
                stream_dict_mut(doc, id).set("Width", Object::string_literal("IMG-WIDTH-MARK"));
            }),
        ),
        (
            "image bits wrong",
            image_break_fixture(|doc, id| {
                stream_dict_mut(doc, id).set("BitsPerComponent", 7);
            }),
        ),
        (
            "image SMask string",
            image_break_fixture(|doc, id| {
                stream_dict_mut(doc, id)
                    .set("SMask", Object::string_literal("IMG-SMASK-MARK"));
            }),
        ),
        (
            "image mask string",
            image_break_fixture(|doc, id| {
                stream_dict_mut(doc, id).set("Mask", Object::string_literal("IMG-MASK-MARK"));
            }),
        ),
        (
            "image DecodeParms string",
            image_break_fixture(|doc, id| {
                stream_dict_mut(doc, id)
                    .set("DecodeParms", Object::string_literal("IMG-DECODEPARMS-MARK"));
            }),
        ),
        (
            "image Filter integer",
            image_break_fixture(|doc, id| {
                stream_dict_mut(doc, id).set("Filter", 7);
            }),
        ),
        (
            "image ImageMask string",
            image_break_fixture(|doc, id| {
                stream_dict_mut(doc, id)
                    .set("ImageMask", Object::string_literal("IMG-IMAGEMASK-MARK"));
            }),
        ),
        (
            "image OPI unsupported",
            image_break_fixture(|doc, id| {
                stream_dict_mut(doc, id).set(
                    "OPI",
                    Object::Dictionary(dictionary! {
                        "F" => Object::string_literal("IMG-OPI-MARK"),
                    }),
                );
            }),
        ),
        (
            "image alternate missing image",
            image_break_fixture(|doc, id| {
                stream_dict_mut(doc, id).set(
                    "Alternates",
                    Object::Array(vec![Object::Dictionary(dictionary! {
                        "DefaultForPrinting" => false,
                        "Extra" => Object::string_literal("IMG-ALT-MISSING-MARK"),
                    })]),
                );
            }),
        ),
        (
            "image alternate OC",
            image_break_fixture(|doc, id| {
                let existing = stream_dict_mut(doc, id)
                    .get(b"Alternates")
                    .ok()
                    .cloned()
                    .expect("alternates");
                let Object::Array(mut entries) = existing else {
                    panic!("alternates array");
                };
                if let Object::Dictionary(entry) = &mut entries[0] {
                    entry.set(
                        "OC",
                        Object::Dictionary(dictionary! {
                            "Type" => "OCG",
                            "Name" => Object::string_literal("IMG-OC-MARK"),
                        }),
                    );
                }
                stream_dict_mut(doc, id).set("Alternates", Object::Array(entries));
            }),
        ),
    ];
    for (label, source) in cases {
        let error = clean_pdf(&source, &[0]).expect_err(label);
        assert_eq!(error.code, CleanRefusalCode::UnsupportedStructure, "{label}");
    }
}
