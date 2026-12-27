//! Things a removed page shares with a kept page. Every word is invented.

mod common;

use common::pdf_clean_fixtures::{add_helvetica, marker_image, page_object, save, stream_text};
use common::pdf_clean_support::{marker_places_many, pdfium_page_texts};
use ligpit_lib::pdf::clean::{clean_pdf, CleanRefusalCode};
use lopdf::{dictionary, Document, Object};

/// Two pages that share a font and a picture. Each page is given by its
/// content streams and its crop box. Streams with the same text are one object.
fn two_pages(pages: [(&[&str], [i64; 4]); 2]) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let picture = doc.add_object(marker_image("SHARED-PICTURE-BYTES", 20, 20));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "Im0" => picture },
    });
    let mut made = std::collections::BTreeMap::new();
    let mut kids = Vec::new();
    for (contents, crop) in pages {
        let ids: Vec<Object> = contents
            .iter()
            .map(|text| {
                let id = *made
                    .entry(text.to_string())
                    .or_insert_with(|| doc.add_object(stream_text(text)));
                Object::Reference(id)
            })
            .collect();
        let mut page = page_object(
            pages_id,
            Some(Object::Reference(resources)),
            Object::Array(ids),
            None,
        );
        page.set(
            "CropBox",
            crop.iter().map(|&v| Object::Integer(v)).collect::<Vec<_>>(),
        );
        kids.push(Object::Reference(doc.add_object(page)));
    }
    doc.objects.insert(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 }.into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

const FULL: [i64; 4] = [0, 0, 612, 792];
const LEFT: [i64; 4] = [0, 0, 306, 792];
const RIGHT: [i64; 4] = [306, 0, 612, 792];

fn assert_refused(source: &[u8], context: &str) {
    for keep in [0usize, 1] {
        let refusal = clean_pdf(source, &[keep]).expect_err(context);
        assert_eq!(
            refusal.code,
            CleanRefusalCode::SharedHiddenContent,
            "{context}"
        );
    }
}

#[test]
fn split_scan_with_one_picture_and_two_crops_is_refused() {
    let scan: &[&str] = &["q 612 0 0 792 0 0 cm /Im0 Do Q"];
    assert_refused(&two_pages([(scan, LEFT), (scan, RIGHT)]), "split scan");
}

#[test]
fn one_picture_shifted_differently_on_each_page_is_refused() {
    let left: &[&str] = &["q 1224 0 0 792 0 0 cm /Im0 Do Q"];
    let right: &[&str] = &["q 1224 0 0 792 -612 0 cm /Im0 Do Q"];
    assert_refused(&two_pages([(left, FULL), (right, FULL)]), "shifted picture");
}

#[test]
fn shared_text_stream_behind_different_offsets_is_refused() {
    let body = "BT /F1 12 Tf 48 700 Td (FIRSTHALF) Tj 612 0 Td (SECONDHALF) Tj ET";
    let left: &[&str] = &["1 0 0 1 0 0 cm", body];
    let right: &[&str] = &["1 0 0 1 -612 0 cm", body];
    assert_refused(&two_pages([(left, FULL), (right, FULL)]), "shared text");
}

#[test]
fn copied_text_shifted_differently_on_each_page_is_refused() {
    let left: &[&str] = &["BT /F1 12 Tf 48 700 Td (FIRSTHALF) Tj 612 0 Td (SECONDHALF) Tj ET"];
    let right: &[&str] = &["BT /F1 12 Tf -564 700 Td (FIRSTHALF) Tj 612 0 Td (SECONDHALF) Tj ET"];
    assert_refused(&two_pages([(left, FULL), (right, FULL)]), "copied text");
}

#[test]
fn a_shared_picture_shown_whole_on_the_kept_page_is_allowed() {
    let kept: &[&str] = &[
        "q",
        "q 0 0 612 792 re W n 40 0 0 40 20 20 cm /Im0 Do Q BT /F1 12 Tf 48 700 Td (KEPTWORDS) Tj ET",
        "Q",
    ];
    let removed: &[&str] = &[
        "q",
        "q 80 0 0 80 90 90 cm /Im0 Do Q BT /F1 12 Tf 48 700 Td (REMOVEDWORDS) Tj ET",
        "Q",
    ];
    let output = clean_pdf(&two_pages([(kept, FULL), (removed, FULL)]), &[0])
        .expect("a whole shared picture cleans");
    let places = marker_places_many(&output, &["REMOVEDWORDS", "KEPTWORDS"]);
    assert!(places[0].is_empty(), "removed words in {:?}", places[0]);
    assert!(!places[1].is_empty(), "kept words are missing");
    assert_eq!(pdfium_page_texts(&output).len(), 1);
}

#[test]
fn pages_that_are_exact_copies_can_be_removed() {
    let same: &[&str] =
        &["BT /F1 12 Tf 48 700 Td (SAMEWORDS) Tj ET q 612 0 0 900 0 -50 cm /Im0 Do Q"];
    clean_pdf(&two_pages([(same, FULL), (same, FULL)]), &[0]).expect("exact copy cleans");
}

#[test]
fn a_shared_see_through_picture_shown_whole_is_allowed() {
    let kept: &[&str] = &["q 40 0 0 40 20 20 cm /Im0 Do Q"];
    let removed: &[&str] = &["q 80 0 0 80 90 90 cm /Im0 Do Q"];
    let plain = two_pages([(kept, FULL), (removed, FULL)]);
    let mut doc = Document::load_mem(&plain).expect("made-up file loads");
    let mask = doc.add_object(marker_image("SEE-THROUGH-MASK", 20, 20));
    for object in doc.objects.values_mut() {
        if let Object::Stream(stream) = object {
            let kind = stream.dict.get(b"Subtype").and_then(Object::as_name).ok();
            if kind == Some(b"Image".as_slice()) {
                stream.dict.set("SMask", mask);
            }
        }
    }
    if let Ok(Object::Stream(stream)) = doc.get_object_mut(mask) {
        stream.dict.remove(b"SMask");
        stream.dict.set("ColorSpace", "DeviceGray");
    }
    clean_pdf(&save(&mut doc), &[0]).expect("a whole see-through picture cleans");
}

#[test]
fn a_file_pinned_to_a_kept_page_is_left_out() {
    let page: &[&str] = &["BT /F1 12 Tf 48 700 Td (KEPTWORDS) Tj ET"];
    let other: &[&str] = &["BT /F1 12 Tf 48 700 Td (REMOVEDWORDS) Tj ET"];
    let plain = two_pages([(page, FULL), (other, FULL)]);
    let mut doc = Document::load_mem(&plain).expect("made-up file loads");
    let file = doc.add_object(stream_text("ATTACHED-REMOVEDWORDS"));
    let spec = doc.add_object(dictionary! {
        "Type" => "Filespec",
        "F" => Object::string_literal("REMOVEDWORDS.txt"),
        "EF" => dictionary! { "F" => file },
    });
    let pin = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "FileAttachment",
        "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()],
        "FS" => spec,
    });
    let first = *doc.get_pages().get(&1).expect("first page");
    doc.get_object_mut(first)
        .and_then(Object::as_dict_mut)
        .expect("page dictionary")
        .set("Annots", vec![Object::Reference(pin)]);
    let output = clean_pdf(&save(&mut doc), &[0]).expect("attachment is dropped");
    let places = marker_places_many(&output, &["REMOVEDWORDS"]);
    assert!(places[0].is_empty(), "removed words in {:?}", places[0]);
}

#[test]
fn shared_text_hidden_on_kept_page_but_shown_on_removed_page_is_refused() {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let shared_content = doc.add_object(stream_text(
        "q /GS gs BT /F1 12 Tf 48 700 Td (SHAREDHIDDENTEXT) Tj ET Q",
    ));
    let kept_resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "ExtGState" => dictionary! {
            "GS" => dictionary! { "Type" => "ExtGState", "ca" => 0 },
        },
    });
    let removed_resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "ExtGState" => dictionary! {
            "GS" => dictionary! { "Type" => "ExtGState", "ca" => 1 },
        },
    });
    let kept = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(kept_resources)),
        Object::Reference(shared_content),
        None,
    ));
    let removed = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(removed_resources)),
        Object::Reference(shared_content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(kept), Object::Reference(removed)],
            "Count" => 2,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let source = save(&mut doc);
    let refusal = clean_pdf(&source, &[0]).expect_err("hidden shared text is refused");
    assert_eq!(refusal.code, CleanRefusalCode::SharedHiddenContent);
}

#[test]
fn shared_content_whose_kept_font_hides_the_removed_words_is_refused() {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let removed_font = add_helvetica(&mut doc);
    let mut differences = Vec::new();
    for code in (65..=90).chain(std::iter::once(45)) {
        differences.push(Object::Integer(code));
        differences.push(Object::Name(b"space".to_vec()));
    }
    let kept_font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => dictionary! {
            "Type" => "Encoding",
            "BaseEncoding" => "WinAnsiEncoding",
            "Differences" => differences,
        },
    });
    let shared_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 48 700 Td (SHARED-QUIET-MARK) Tj ET",
    ));
    let kept_resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => kept_font },
    });
    let removed_resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => removed_font },
    });
    let kept = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(kept_resources)),
        Object::Reference(shared_content),
        None,
    ));
    let removed = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(removed_resources)),
        Object::Reference(shared_content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(kept), Object::Reference(removed)],
            "Count" => 2,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let source = save(&mut doc);
    let refusal =
        clean_pdf(&source, &[0]).expect_err("the shared words are hidden on the kept page");
    assert_eq!(refusal.code, CleanRefusalCode::SharedHiddenContent);
}

#[test]
fn shared_form_text_rendered_with_different_fonts_is_refused() {
    use common::pdf_clean_fixtures::form_xobject;
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let removed_font = add_helvetica(&mut doc);
    let mut differences = Vec::new();
    for code in (65..=90).chain(std::iter::once(45)) {
        differences.push(Object::Integer(code));
        differences.push(Object::Name(b"space".to_vec()));
    }
    let kept_font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => dictionary! {
            "Type" => "Encoding",
            "BaseEncoding" => "WinAnsiEncoding",
            "Differences" => differences,
        },
    });
    let form = form_xobject(
        &mut doc,
        "BT /F1 12 Tf 48 700 Td (SHARED-FORM-QUIET-MARK) Tj ET",
        None,
        [0.0, 0.0, 612.0, 792.0],
    );
    let kept_content = doc.add_object(stream_text("q /Fm Do Q"));
    let removed_content = doc.add_object(stream_text("q /Fm Do Q"));
    let kept_resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => kept_font },
        "XObject" => dictionary! { "Fm" => form },
    });
    let removed_resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => removed_font },
        "XObject" => dictionary! { "Fm" => form },
    });
    let kept = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(kept_resources)),
        Object::Reference(kept_content),
        None,
    ));
    let removed = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(removed_resources)),
        Object::Reference(removed_content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(kept), Object::Reference(removed)],
            "Count" => 2,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let source = save(&mut doc);
    let refusal = clean_pdf(&source, &[0]).expect_err("shared form text is hidden on kept page");
    assert_eq!(refusal.code, CleanRefusalCode::SharedHiddenContent);
}

fn shared_form_with_caller_ops(kept_ops: &str, removed_ops: &str) -> Vec<u8> {
    use common::pdf_clean_fixtures::form_xobject;
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let form = form_xobject(
        &mut doc,
        "BT /F1 12 Tf 48 700 Td (SHARED-CALLER-STATE-QUIET-MARK) Tj ET",
        None,
        [0.0, 0.0, 612.0, 792.0],
    );
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "Fm" => form },
    });
    let kept_content = doc.add_object(stream_text(kept_ops));
    let removed_content = doc.add_object(stream_text(removed_ops));
    let kept = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(kept_content),
        None,
    ));
    let removed = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(removed_content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(kept), Object::Reference(removed)],
            "Count" => 2,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    save(&mut doc)
}

#[test]
fn shared_text_hidden_by_kept_text_render_mode_is_refused() {
    let source = shared_form_with_caller_ops("q 3 Tr /Fm Do Q", "q 0 Tr /Fm Do Q");
    let refusal = clean_pdf(&source, &[0]).expect_err("kept page renders shared text invisible");
    assert_eq!(refusal.code, CleanRefusalCode::SharedHiddenContent);
}

#[test]
fn shared_form_only_in_a_hidden_annotation_on_the_kept_page_is_refused() {
    use common::pdf_clean_fixtures::form_xobject;
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let form = form_xobject(
        &mut doc,
        "BT /F1 12 Tf 48 700 Td (SHARED-HIDDEN-ANNOT-QUIET-MARK) Tj ET",
        None,
        [0.0, 0.0, 612.0, 792.0],
    );
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "Fm" => form },
    });
    let kept_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 48 760 Td (KEEP-HIDDEN-ANNOT-PAGE) Tj ET",
    ));
    let removed_content = doc.add_object(stream_text(
        "BT /F1 12 Tf 48 760 Td (REMOVED-HIDDEN-ANNOT-PAGE) Tj ET\nq /Fm Do Q",
    ));
    let annot = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Square",
        "Rect" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "F" => 2,
        "AP" => dictionary! { "N" => form },
    });
    let kept = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(kept_content),
        Some(vec![Object::Reference(annot)]),
    ));
    let removed = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(removed_content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(kept), Object::Reference(removed)],
            "Count" => 2,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let source = save(&mut doc);
    let refusal =
        clean_pdf(&source, &[0]).expect_err("hidden annotation form is not shown on kept page");
    assert_eq!(refusal.code, CleanRefusalCode::SharedHiddenContent);
}

#[test]
fn shared_pattern_whose_text_is_cropped_away_on_the_kept_page_is_refused() {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let pattern_bytes = b"BT /F1 12 Tf 10 40 Td (SHARED-PATTERN-CROPPED-QUIET-MARK) Tj ET".to_vec();
    let pattern_id = doc.add_object(lopdf::Stream::new(
        dictionary! {
            "Type" => "Pattern",
            "PatternType" => 1,
            "PaintType" => 1,
            "TilingType" => 1,
            "BBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
            "XStep" => 200,
            "YStep" => 100,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        },
        pattern_bytes,
    ));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "Pattern" => dictionary! { "Pt" => pattern_id },
    });
    let content = doc.add_object(stream_text("/Pattern cs /Pt scn 0 0 200 100 re f"));
    let mut kept = page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(content),
        None,
    );
    kept.set(
        "CropBox",
        vec![0.into(), 400.into(), 612.into(), 792.into()],
    );
    let kept_id = doc.add_object(kept);
    let removed_id = doc.add_object(page_object(
        pages_id,
        Some(Object::Reference(resources)),
        Object::Reference(content),
        None,
    ));
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => vec![Object::Reference(kept_id), Object::Reference(removed_id)],
            "Count" => 2,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let source = save(&mut doc);
    let refusal =
        clean_pdf(&source, &[0]).expect_err("shared pattern text is cropped away on kept page");
    assert_eq!(refusal.code, CleanRefusalCode::SharedHiddenContent);
}
