//! Independent leak and page-change attacks against the clean PDF path.

mod common;

use common::pdf_clean_break_search::{
    assert_kept_pages_render_same, places, places_many, strict_load,
};
use common::pdf_clean_fixtures::{
    add_helvetica, compressed_stream, marker_image, page_object, save, stream_text,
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
