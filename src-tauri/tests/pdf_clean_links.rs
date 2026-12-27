//! Web links on kept pages stay; internal and non-web links go.

mod common;

use common::pdf_clean_fixtures::{
    add_helvetica, compressed_stream, escape_text, page_object, save, stream_text,
};
use common::pdf_clean_support::{
    assert_kept_pages_render_same, marker_places_many, pdfium_page_texts,
};
use ligpit_lib::pdf::clean::clean_pdf;
use lopdf::{dictionary, Document, LoadOptions, Object};

const KEEP_HTTPS: &str = "https://example.invalid/keep-https-LINK-KEEP-HTTPS-MARK";
const KEEP_HTTP: &str = "http://example.invalid/keep-http-LINK-KEEP-HTTP-MARK";
const KEEP_PAGE_TWO: &str = "https://example.invalid/keep-page-two-LINK-KEEP-PAGE-TWO-MARK";

fn strict_doc(bytes: &[u8]) -> Document {
    Document::load_mem_with_options(
        bytes,
        LoadOptions {
            strict: true,
            ..LoadOptions::default()
        },
    )
    .expect("strict load of finished PDF")
}

fn uri_action(uri: Object) -> Object {
    dictionary! {
        "Type" => "Action",
        "S" => "URI",
        "URI" => uri,
    }
    .into()
}

/// Three pages; page 0 and page 2 are kept and page 1 is removed.
fn build_links_fixture() -> (Vec<u8>, Vec<usize>) {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let helvetica = add_helvetica(&mut doc);
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => helvetica },
    });
    let page_zero_id = doc.new_object_id();
    let page_one_id = doc.new_object_id();
    let page_two_id = doc.new_object_id();

    let page_zero_text = doc.add_object(compressed_stream(
        format!(
            "BT /F1 20 Tf 48 735 Td ({}) Tj ET",
            escape_text("KEEP-LINK-PAGE-ZERO")
        )
        .as_bytes(),
    ));
    let page_one_text = doc.add_object(stream_text(&format!(
        "BT /F1 20 Tf 48 735 Td ({}) Tj ET",
        escape_text("REMOVE-LINK-PAGE-ONE")
    )));
    let page_two_text = doc.add_object(stream_text(&format!(
        "BT /F1 20 Tf 48 735 Td ({}) Tj ET",
        escape_text("KEEP-LINK-PAGE-TWO")
    )));

    let popup = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Popup",
        "Rect" => vec![50.into(), 50.into(), 100.into(), 100.into()],
        "T" => Object::string_literal("POPUP-LINK-REMOVED-MARK"),
    });

    // A kept https link with hidden link fields that must not survive.
    let keep_https = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 700.into(), 200.into(), 715.into()],
        "Border" => vec![0.into(), 0.into(), 0.into()],
        "F" => 4,
        "P" => Object::Reference(page_zero_id),
        "Popup" => popup,
        "StructParent" => 7,
        "Contents" => Object::string_literal("LINK-HIDDEN-NOTE-MARK"),
        "NM" => Object::string_literal("LINK-HIDDEN-NAME-MARK"),
        "A" => uri_action(Object::string_literal(KEEP_HTTPS)),
    });
    // A kept http link whose action dictionary is indirect.
    let keep_http_action = doc.add_object(dictionary! {
        "S" => "URI",
        "URI" => Object::string_literal(KEEP_HTTP),
    });
    let keep_http = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 680.into(), 200.into(), 695.into()],
        "A" => Object::Reference(keep_http_action),
    });
    // Links to other pages go, whether by destination or GoTo action.
    let dest_removed_page = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 660.into(), 200.into(), 675.into()],
        "Contents" => Object::string_literal("LINK-DEST-REMOVED-MARK"),
        "Dest" => vec![
            Object::Reference(page_one_id),
            Object::Name(b"Fit".to_vec()),
        ],
    });
    let dest_kept_page = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 640.into(), 200.into(), 655.into()],
        "Dest" => vec![
            Object::Reference(page_two_id),
            Object::Name(b"Fit".to_vec()),
        ],
    });
    let goto_kept_page = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 620.into(), 200.into(), 635.into()],
        "A" => dictionary! {
            "S" => "GoTo",
            "D" => vec![
                Object::Reference(page_two_id),
                Object::Name(b"Fit".to_vec()),
            ],
        },
    });
    let internal_action = dictionary! {
        "S" => "GoTo",
        "D" => vec![
            Object::Reference(page_zero_id),
            Object::Name(b"Fit".to_vec()),
        ],
    };
    let goto_removed_page = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 600.into(), 200.into(), 615.into()],
        "Contents" => Object::string_literal("LINK-GOTO-REMOVED-MARK"),
        "A" => internal_action,
    });
    // Non-web schemes and non-printable URIs go too.
    let non_web = [
        "mailto:LINK-DROP-MAILTO-MARK@example.invalid",
        "javascript:LINK-DROP-JS-MARK",
        "file:///madeup/LINK-DROP-FILE-MARK",
        "ftp://example.invalid/LINK-DROP-FTP-MARK",
        "data:text/plain,LINK-DROP-DATA-MARK",
    ];
    let mut kept_annots = vec![
        Object::Reference(keep_https),
        Object::Reference(keep_http),
        Object::Reference(dest_removed_page),
        Object::Reference(dest_kept_page),
        Object::Reference(goto_kept_page),
        Object::Reference(goto_removed_page),
    ];
    for uri in non_web {
        let id = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Link",
            "Rect" => vec![50.into(), 580.into(), 200.into(), 595.into()],
            "A" => uri_action(Object::string_literal(uri)),
        });
        kept_annots.push(Object::Reference(id));
    }
    let bad_uri = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 560.into(), 200.into(), 575.into()],
        "A" => uri_action(Object::String(
            b"https://example.invalid/bad\nLINK-DROP-CONTROL-MARK".to_vec(),
            lopdf::StringFormat::Literal,
        )),
    });
    kept_annots.push(Object::Reference(bad_uri));

    doc.objects.insert(
        page_zero_id,
        page_object(
            pages_id,
            Some(Object::Reference(resources)),
            Object::Reference(page_zero_text),
            Some(kept_annots),
        )
        .into(),
    );

    let removed_link = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 700.into(), 200.into(), 715.into()],
        "A" => uri_action(Object::string_literal(
            "https://example.invalid/removed-page-LINK-REMOVED-WEB-MARK",
        )),
    });
    doc.objects.insert(
        page_one_id,
        page_object(
            pages_id,
            Some(Object::Reference(resources)),
            Object::Reference(page_one_text),
            Some(vec![Object::Reference(removed_link)]),
        )
        .into(),
    );

    let keep_page_two_link = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 700.into(), 200.into(), 715.into()],
        "A" => uri_action(Object::string_literal(KEEP_PAGE_TWO)),
    });
    let page_two_dest = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 680.into(), 200.into(), 695.into()],
        "Dest" => vec![
            Object::Reference(page_zero_id),
            Object::Name(b"Fit".to_vec()),
        ],
    });
    doc.objects.insert(
        page_two_id,
        page_object(
            pages_id,
            Some(Object::Reference(resources)),
            Object::Reference(page_two_text),
            Some(vec![
                Object::Reference(keep_page_two_link),
                Object::Reference(page_two_dest),
            ]),
        )
        .into(),
    );

    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![
                Object::Reference(page_zero_id),
                Object::Reference(page_one_id),
                Object::Reference(page_two_id),
            ],
            "Count" => 3,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    (save(&mut doc), vec![0, 2])
}

fn object_keys(dict: &lopdf::Dictionary) -> Vec<String> {
    let mut keys: Vec<String> = dict
        .iter()
        .map(|(key, _)| String::from_utf8_lossy(key).into_owned())
        .collect();
    keys.sort();
    keys
}

fn page_annots(doc: &Document, page_index: usize) -> Vec<&lopdf::Dictionary> {
    let pages = doc.get_pages();
    let id = pages[&(page_index as u32 + 1)];
    let page = doc.get_dictionary(id).expect("page dictionary");
    page.get(b"Annots")
        .expect("page annotations")
        .as_array()
        .expect("annotations array")
        .iter()
        .map(|item| match item {
            Object::Reference(id) => doc.get_dictionary(*id).expect("annotation dictionary"),
            Object::Dictionary(dict) => dict,
            other => panic!("unexpected annotation object {other:?}"),
        })
        .collect()
}

#[test]
fn web_links_stay_on_kept_pages_and_other_links_and_hidden_fields_go() {
    let (source, keep) = build_links_fixture();
    let removed_markers = [
        "REMOVE-LINK-PAGE-ONE",
        "LINK-REMOVED-WEB-MARK",
        "LINK-HIDDEN-NOTE-MARK",
        "LINK-HIDDEN-NAME-MARK",
        "POPUP-LINK-REMOVED-MARK",
        "LINK-DEST-REMOVED-MARK",
        "LINK-GOTO-REMOVED-MARK",
        "LINK-DROP-MAILTO-MARK",
        "LINK-DROP-JS-MARK",
        "LINK-DROP-FILE-MARK",
        "LINK-DROP-FTP-MARK",
        "LINK-DROP-DATA-MARK",
        "LINK-DROP-CONTROL-MARK",
    ];
    for (marker, found) in removed_markers
        .iter()
        .zip(marker_places_many(&source, &removed_markers))
    {
        assert!(!found.is_empty(), "source must contain {marker}");
    }

    let output = clean_pdf(&source, &keep).expect("links fixture cleans");
    for (marker, found) in removed_markers
        .iter()
        .zip(marker_places_many(&output, &removed_markers))
    {
        assert!(
            found.is_empty(),
            "output must not contain {marker}, found in {found:?}"
        );
    }
    let kept_markers = [
        KEEP_HTTPS,
        KEEP_HTTP,
        KEEP_PAGE_TWO,
        "KEEP-LINK-PAGE-ZERO",
        "KEEP-LINK-PAGE-TWO",
    ];
    for (marker, found) in kept_markers
        .iter()
        .zip(marker_places_many(&output, &kept_markers))
    {
        assert!(!found.is_empty(), "output must contain kept {marker}");
    }

    let doc = strict_doc(&output);
    let first = page_annots(&doc, 0);
    assert_eq!(first.len(), 2, "only the two web links stay on page 1");
    for (annot, expected_uri) in first.iter().zip([KEEP_HTTPS, KEEP_HTTP]) {
        assert_eq!(object_keys(annot), ["A", "Rect", "Subtype", "Type"]);
        assert_eq!(annot.get(b"Type").unwrap().as_name().unwrap(), b"Annot");
        assert_eq!(annot.get(b"Subtype").unwrap().as_name().unwrap(), b"Link");
        assert_eq!(annot.get(b"Rect").unwrap().as_array().unwrap().len(), 4);
        let action = annot.get(b"A").unwrap().as_dict().unwrap();
        assert_eq!(object_keys(action), ["S", "URI"]);
        assert_eq!(action.get(b"S").unwrap().as_name().unwrap(), b"URI");
        let Object::String(uri, _) = action.get(b"URI").unwrap() else {
            panic!("URI is not a string");
        };
        assert_eq!(uri, expected_uri.as_bytes());
    }
    let second = page_annots(&doc, 1);
    assert_eq!(second.len(), 1, "only the web link stays on page 2");
    let action = second[0].get(b"A").unwrap().as_dict().unwrap();
    let Object::String(uri, _) = action.get(b"URI").unwrap() else {
        panic!("URI is not a string");
    };
    assert_eq!(uri, KEEP_PAGE_TWO.as_bytes());

    let texts = pdfium_page_texts(&output);
    assert_eq!(texts.len(), 2);
    assert!(texts[0].contains("KEEP-LINK-PAGE-ZERO"));
    assert!(texts[1].contains("KEEP-LINK-PAGE-TWO"));
    assert!(!texts
        .iter()
        .any(|text| text.contains("REMOVE-LINK-PAGE-ONE")));
    assert_kept_pages_render_same(&source, &keep, &output, "links");
}

#[test]
fn a_uri_shared_with_a_removed_page_keeps_only_the_kept_link() {
    const SHARED_URI: &str = "https://example.invalid/shared-LINK-SHARED-URI-MARK";
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
    let kept_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 40 720 Td (KEEP-SHARED-URI-PAGE) Tj ET",
    ));
    let removed_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 40 720 Td (REMOVED-SHARED-URI-PAGE) Tj ET",
    ));
    let kept_link = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 680.into(), 200.into(), 700.into()],
        "A" => uri_action(Object::string_literal(SHARED_URI)),
        "Contents" => Object::string_literal("KEPT-SHARED-LINK-NOTE-MARK"),
    });
    let removed_link = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 680.into(), 200.into(), 700.into()],
        "A" => {
            let mut action = dictionary! {
                "Type" => "Action",
                "S" => "URI",
                "URI" => Object::string_literal(SHARED_URI),
            };
            action.set("Next", Object::string_literal("REMOVED-SHARED-LINK-NEXT-MARK"));
            Object::Dictionary(action)
        },
        "Contents" => Object::string_literal("REMOVED-SHARED-LINK-NOTE-MARK"),
    });
    let removed_other = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![50.into(), 640.into(), 200.into(), 660.into()],
        "A" => uri_action(Object::string_literal(
            "https://example.invalid/removed-LINK-REMOVED-ONLY-URI-MARK",
        )),
    });
    let kept_page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(kept_content),
        Some(vec![Object::Reference(kept_link)]),
    ));
    let removed_page = doc.add_object(page_object(
        pages_id,
        Some(resources.into()),
        Object::Reference(removed_content),
        Some(vec![
            Object::Reference(removed_link),
            Object::Reference(removed_other),
        ]),
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(kept_page), Object::Reference(removed_page)],
            "Count" => 2,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let source = save(&mut doc);
    let output = clean_pdf(&source, &[0]).expect("shared URI fixture cleans");
    let doc = strict_doc(&output);
    let annots = page_annots(&doc, 0);
    assert_eq!(annots.len(), 1, "only the kept link remains");
    let action = annots[0].get(b"A").unwrap().as_dict().unwrap();
    let Object::String(uri, _) = action.get(b"URI").unwrap() else {
        panic!("URI string");
    };
    assert_eq!(uri, SHARED_URI.as_bytes());
    assert_eq!(object_keys(annots[0]), ["A", "Rect", "Subtype", "Type"]);
    let places = common::pdf_clean_break_search::places_many(
        &output,
        &[
            "KEPT-SHARED-LINK-NOTE-MARK",
            "REMOVED-SHARED-LINK-NEXT-MARK",
            "REMOVED-SHARED-LINK-NOTE-MARK",
            "LINK-REMOVED-ONLY-URI-MARK",
            "REMOVED-SHARED-URI-PAGE",
        ],
    );
    for found in places {
        assert!(found.is_empty(), "removed marker found in {found:?}");
    }
    assert!(
        !common::pdf_clean_break_search::places(&output, "LINK-SHARED-URI-MARK").is_empty(),
        "shared URI stays on the kept link"
    );
    assert_kept_pages_render_same(&source, &[0], &output, "shared URI");
}
