//! Shared embedded fonts, removed words in several spellings, and the flag.
//! Every PDF and word here is invented.

mod common;

use common::pdf_clean_fixtures_more::build_text_pages;
use common::pdf_clean_fixtures_ui::{
    build_shared_embedded_font_fixture, build_unique_font_fixture,
};
use common::pdf_clean_fonts::{
    build_font_listed_but_unused_on_removed_fixture,
    build_shared_truetype_removed_encodings_fixture,
};
use common::pdf_clean_support::{
    assert_kept_pages_render_same, marker_places, marker_places_many, naive_remove_pages,
    pdfium_page_texts,
};
use ligpit_lib::pdf::clean::{clean_pdf, clean_pdf_detailed, CleanRefusalCode};
use lopdf::{Document, LoadOptions};

fn strict_page_count(bytes: &[u8]) -> usize {
    Document::load_mem_with_options(
        bytes,
        LoadOptions {
            strict: true,
            ..LoadOptions::default()
        },
    )
    .expect("finished PDF loads strictly")
    .get_pages()
    .len()
}

#[test]
fn shared_truetype_font_stays_whole_and_removed_content_is_absent() {
    let fixture = build_shared_truetype_removed_encodings_fixture();
    assert_eq!(fixture.keep, vec![0, 2]);

    let source_places = marker_places_many(&fixture.source, &fixture.removed_markers);
    for (marker, places) in fixture.removed_markers.iter().zip(&source_places) {
        assert!(
            !places.is_empty(),
            "source fixture must contain removed marker {marker}"
        );
    }
    for expected_starts in [
        marker_places(&fixture.source, "REMOVED-UTF16BE-NOTE-MARK"),
        marker_places(&fixture.source, "REMOVED-UTF16LE-NOTE-MARK"),
    ] {
        assert!(
            expected_starts.contains(&"utf-16"),
            "source UTF-16 marker places were {expected_starts:?}"
        );
    }
    assert!(
        marker_places(&fixture.source, "REMOVED-UTF16LE-NOTE-MARK").contains(&"hex-string"),
        "source hex UTF-16 marker is found as a hex string"
    );
    assert!(
        marker_places(&fixture.source, "REMOVED-HEX-TEXT-MARK").contains(&"hex-string"),
        "source hex word is found as a hex string"
    );
    let naive = naive_remove_pages(&fixture.source, &fixture.keep);
    let naive_places = marker_places_many(&naive, &fixture.removed_markers);
    for (marker, places) in fixture.removed_markers.iter().zip(&naive_places) {
        assert!(
            !places.is_empty(),
            "naive page removal is expected to leave {marker}"
        );
    }

    let cleaned = clean_pdf_detailed(&fixture.source, &fixture.keep).expect("shared font cleans");
    assert!(cleaned.kept_shared_font, "shared font must be flagged");
    let places = marker_places_many(&cleaned.bytes, &fixture.removed_markers);
    for (marker, found) in fixture.removed_markers.iter().zip(&places) {
        assert!(
            found.is_empty(),
            "removed marker {marker} appears in {found:?}"
        );
    }
    let kept_places = marker_places_many(&cleaned.bytes, &fixture.kept_markers);
    for (marker, found) in fixture.kept_markers.iter().zip(&kept_places) {
        assert!(
            !found.is_empty(),
            "kept marker {marker} is missing from the finished file"
        );
    }
    assert!(
        marker_places(&cleaned.bytes, "SHARED-FONT-INTERNAL-MARK").contains(&"decompressed-stream"),
        "the whole glyph program and glyph names stay in the font"
    );
    let texts = pdfium_page_texts(&cleaned.bytes);
    assert_eq!(texts.len(), 2);
    for text in &texts {
        for marker in &fixture.removed_markers {
            assert!(
                !text.contains(marker),
                "PDFium text still has removed marker {marker}"
            );
        }
    }
    assert!(texts[0].contains("KEEP-FONT-PAGE-ZERO"));
    assert!(texts[1].contains("KEEP-FONT-PAGE-TWO"));
    assert_kept_pages_render_same(&fixture.source, &fixture.keep, &cleaned.bytes, "shared ttf");
    assert_eq!(strict_page_count(&cleaned.bytes), 2);
}

#[test]
fn shared_type3_font_is_still_refused() {
    let shared = build_shared_embedded_font_fixture(true);
    let refusal = clean_pdf_detailed(&shared, &[0]).expect_err("shared Type 3 stays refused");
    assert_eq!(refusal.code, CleanRefusalCode::SharedEmbeddedFont);
    let refusal = clean_pdf(&shared, &[0]).expect_err("legacy call also refuses");
    assert_eq!(refusal.code, CleanRefusalCode::SharedEmbeddedFont);
}

#[test]
fn kept_shared_font_flag_is_set_only_for_real_sharing_with_a_removed_page() {
    let shared = build_shared_truetype_removed_encodings_fixture();
    assert!(
        clean_pdf_detailed(&shared.source, &shared.keep)
            .expect("shared fixture cleans")
            .kept_shared_font
    );
    assert!(
        !clean_pdf_detailed(&shared.source, &[0, 1, 2])
            .expect("keeping all pages cleans")
            .kept_shared_font,
        "nothing was removed"
    );

    let shared_fake = build_shared_embedded_font_fixture(false);
    let cleaned = clean_pdf_detailed(&shared_fake, &[0]).expect("shared fake font cleans");
    assert!(cleaned.kept_shared_font);
    let places = marker_places_many(&cleaned.bytes, &["SHARED-PAGE-0", "SHARED-PAGE-1"]);
    assert!(!places[0].is_empty());
    assert!(places[1].is_empty());

    let unique = build_unique_font_fixture();
    assert!(
        !clean_pdf_detailed(&unique.source, &unique.keep)
            .expect("unique fonts clean")
            .kept_shared_font
    );
    let listed_only = build_font_listed_but_unused_on_removed_fixture();
    let cleaned = clean_pdf_detailed(&listed_only.source, &listed_only.keep)
        .expect("listed-only font cleans");
    assert!(
        !cleaned.kept_shared_font,
        "the removed page never used the font"
    );
    let places = marker_places_many(
        &cleaned.bytes,
        &["KEPT-LISTED-FONT-PAGE", "REMOVED-LISTED-FONT-PAGE"],
    );
    assert!(!places[0].is_empty());
    assert!(places[1].is_empty());

    let plain = build_text_pages(&["KEPT-HELVETICA-PAGE", "REMOVED-HELVETICA-PAGE"]);
    let cleaned = clean_pdf_detailed(&plain, &[0]).expect("plain shared Helvetica cleans");
    assert!(
        !cleaned.kept_shared_font,
        "an unembedded standard font is not a shared embedded font"
    );
    let places = marker_places_many(
        &cleaned.bytes,
        &["KEPT-HELVETICA-PAGE", "REMOVED-HELVETICA-PAGE"],
    );
    assert!(!places[0].is_empty());
    assert!(places[1].is_empty());
}
