//! Turning chosen pages by 0, 90, 180 or 270 degrees on top of their own Rotate.

mod common;

use common::pdf_clean_fixtures_more::build_text_pages;
use common::pdf_clean_support::{pdfium_page_texts, render_page_rgba};
use ligpit_lib::pdf::clean::{clean_pdf_join, CleanRefusalCode, JoinPage, PageTurn, PdfSource};
use lopdf::{Document, LoadOptions};

fn strict_doc(bytes: &[u8]) -> Document {
    Document::load_mem_with_options(
        bytes,
        LoadOptions {
            strict: true,
            ..LoadOptions::default()
        },
    )
    .expect("strict load")
}

fn set_page_rotate(source: &[u8], index: usize, rotate: Option<i64>) -> Vec<u8> {
    let mut doc = Document::load_mem(source).expect("source loads");
    let pages = doc.get_pages();
    let id = pages[&(index as u32 + 1)];
    let page = doc.get_dictionary_mut(id).expect("page dictionary");
    match rotate {
        Some(value) => page.set("Rotate", value),
        None => {
            page.remove(b"Rotate");
        }
    }
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).expect("reference PDF saves");
    bytes
}

fn output_rotate(bytes: &[u8], index: usize) -> Option<i64> {
    let doc = strict_doc(bytes);
    let id = doc.get_pages()[&(index as u32 + 1)];
    let page = doc.get_dictionary(id).expect("page dictionary");
    page.get(b"Rotate")
        .ok()
        .map(|value| value.as_i64().expect("Rotate integer"))
}

#[test]
fn turns_from_none_and_add_to_existing_rotate_with_same_pixels() {
    let base = build_text_pages(&["TURN-PAGE-ZERO", "TURN-PAGE-ONE", "TURN-PAGE-TWO"]);
    let four = build_text_pages(&[
        "TURN-BASE-ZERO",
        "TURN-BASE-ONE",
        "TURN-BASE-TWO",
        "TURN-BASE-THREE",
    ]);
    let mut existing = set_page_rotate(&four, 0, Some(90));
    existing = set_page_rotate(&existing, 1, Some(180));
    existing = set_page_rotate(&existing, 2, Some(270));
    existing = set_page_rotate(&existing, 3, Some(-90));

    let sources = [PdfSource::new(&base), PdfSource::new(&existing)];
    let pages = [
        JoinPage::turned(0, 0, PageTurn::None),
        JoinPage::turned(0, 1, PageTurn::Clockwise90),
        JoinPage::turned(0, 2, PageTurn::Clockwise180),
        JoinPage::turned(0, 1, PageTurn::Clockwise270),
        JoinPage::turned(1, 0, PageTurn::None),
        JoinPage::turned(1, 0, PageTurn::Clockwise180),
        JoinPage::turned(1, 0, PageTurn::Clockwise270),
        JoinPage::turned(1, 1, PageTurn::Clockwise270),
        JoinPage::turned(1, 1, PageTurn::Clockwise180),
        JoinPage::turned(1, 2, PageTurn::Clockwise90),
        JoinPage::turned(1, 2, PageTurn::Clockwise270),
        JoinPage::turned(1, 3, PageTurn::None),
        JoinPage::turned(1, 3, PageTurn::Clockwise90),
    ];
    let output = clean_pdf_join(&sources, &pages).expect("turned pages join");
    let expected_rotates = [
        None,
        Some(90),
        Some(180),
        Some(270),
        Some(90),
        Some(270),
        None,
        Some(90),
        None,
        None,
        Some(180),
        Some(-90),
        None,
    ];
    for (index, expected) in expected_rotates.iter().enumerate() {
        assert_eq!(
            output_rotate(&output.bytes, index),
            *expected,
            "page {index} Rotate"
        );
    }

    let texts = pdfium_page_texts(&output.bytes);
    assert_eq!(texts.len(), pages.len());
    let want_text = [
        (0usize, 0usize, "TURN-PAGE-ZERO", None),
        (0, 1, "TURN-PAGE-ONE", Some(90)),
        (0, 2, "TURN-PAGE-TWO", Some(180)),
        (0, 1, "TURN-PAGE-ONE", Some(270)),
        (1, 0, "TURN-BASE-ZERO", Some(90)),
        (1, 0, "TURN-BASE-ZERO", Some(270)),
        (1, 0, "TURN-BASE-ZERO", None),
        (1, 1, "TURN-BASE-ONE", Some(90)),
        (1, 1, "TURN-BASE-ONE", None),
        (1, 2, "TURN-BASE-TWO", None),
        (1, 2, "TURN-BASE-TWO", Some(180)),
        (1, 3, "TURN-BASE-THREE", Some(-90)),
        (1, 3, "TURN-BASE-THREE", None),
    ];
    for (index, (source_index, source_page, marker, target_rotate)) in want_text.iter().enumerate()
    {
        let (source_bytes, source_page) = if *source_index == 0 {
            (&base, *source_page)
        } else {
            (&existing, *source_page)
        };
        let unrotated = set_page_rotate(source_bytes, source_page, None);
        assert!(
            pdfium_page_texts(&unrotated)[source_page].contains(marker),
            "source page {source_page} text lacks {marker}"
        );
        // PDFium does not extract text from pages rotated 90 or 270, so compare
        // with the same source page carrying the requested rotation directly.
        let reference = set_page_rotate(source_bytes, source_page, *target_rotate);
        let reference_texts = pdfium_page_texts(&reference);
        assert_eq!(
            texts[index], reference_texts[source_page],
            "turned page {index} text differs from reference rotation {target_rotate:?}"
        );
        let before = render_page_rgba(&reference, source_page);
        let after = render_page_rgba(&output.bytes, index);
        assert_eq!(
            before, after,
            "turned page {index} differs from reference rotation {target_rotate:?}"
        );
    }
}

#[test]
fn a_non_right_angle_source_rotate_is_refused_when_turning() {
    let base = build_text_pages(&["TURN-ODD-SOURCE"]);
    let odd = set_page_rotate(&base, 0, Some(45));
    let sources = [PdfSource::new(&odd)];
    let refusal = clean_pdf_join(&sources, &[JoinPage::turned(0, 0, PageTurn::Clockwise90)])
        .expect_err("turning a 45 degree source is refused");
    assert_eq!(refusal.code, CleanRefusalCode::UnsupportedStructure);
    let plain = clean_pdf_join(&sources, &[JoinPage::new(0, 0)]).expect("no turn keeps it");
    assert_eq!(output_rotate(&plain.bytes, 0), Some(45));
}
