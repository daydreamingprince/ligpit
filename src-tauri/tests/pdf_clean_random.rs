//! Deterministic random search over made-up PDFs for page removal leaks.

mod common;

use common::pdf_clean_random_support::{generate_case, XorShift};
use common::pdf_clean_support::marker_places_many;
use ligpit_lib::pdf::clean::clean_pdf;
use lopdf::{Document, LoadOptions};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

fn run_random_search(count: usize, seed: u64, keep_duplicates: bool) -> Duration {
    let mut rng = XorShift::new(seed);
    let started = Instant::now();
    let mut cleaned = 0usize;
    let mut refusals: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut absent_markers_checked = 0usize;

    for case in 0..count {
        let generated = generate_case(&mut rng, case, keep_duplicates);
        let result = clean_pdf(&generated.source, &generated.keep);
        match result {
            Ok(output) => {
                if let Some(expected) = generated.expected_refusal {
                    panic!(
                        "case {case}: expected refusal {}, but cleaning returned bytes",
                        expected.as_str()
                    );
                }
                cleaned += 1;
                let mut all_markers: Vec<&str> = generated
                    .absent_markers
                    .iter()
                    .map(String::as_str)
                    .collect();
                let absent_count = all_markers.len();
                all_markers.extend(generated.kept_markers.iter().map(String::as_str));
                let places = marker_places_many(&output, &all_markers);
                for (index, marker) in generated.absent_markers.iter().enumerate() {
                    assert!(
                        places[index].is_empty(),
                        "case {case}: removed marker {marker} found in {:?}",
                        places[index]
                    );
                }
                absent_markers_checked += absent_count;
                for (offset, marker) in generated.kept_markers.iter().enumerate() {
                    let index = absent_count + offset;
                    assert!(
                        !places[index].is_empty(),
                        "case {case}: kept marker {marker} missing"
                    );
                }
                let doc = Document::load_mem_with_options(
                    &output,
                    LoadOptions {
                        strict: true,
                        ..LoadOptions::default()
                    },
                )
                .unwrap_or_else(|error| panic!("case {case}: finished PDF strict load: {error}"));
                assert_eq!(
                    doc.get_pages().len(),
                    generated.keep.len(),
                    "case {case}: output page count"
                );
                assert_eq!(doc.revision_count(), 1, "case {case}: one revision");
                assert_eq!(doc.xref_section_count, 1, "case {case}: one xref section");
            }
            Err(refusal) => {
                if let Some(expected) = generated.expected_refusal {
                    assert_eq!(
                        refusal.code, expected,
                        "case {case}: unexpected refusal code for {:?}",
                        refusal
                    );
                }
                *refusals.entry(refusal.code.as_str()).or_insert(0) += 1;
            }
        }
    }

    let elapsed = started.elapsed();
    eprintln!(
        "random page-removal search: {count} PDFs, cleaned={cleaned}, refusals={refusals:?}, removed markers checked={absent_markers_checked}, elapsed={elapsed:?}"
    );
    assert!(
        cleaned * 10 >= count * 7,
        "expected most generated PDFs to clean, got {cleaned} of {count}"
    );
    elapsed
}

#[test]
fn clean_random_search_300_pdfs_has_zero_leaks() {
    let elapsed = run_random_search(300, 0x51A7_2026_0103_D00D, false);
    assert!(
        elapsed < Duration::from_secs(30),
        "300-PDF random search took {elapsed:?}, over 30 seconds"
    );
}

#[test]
fn clean_random_search_300_duplicates_has_zero_leaks() {
    let elapsed = run_random_search(300, 0x1030_2026_ABCD_1234, true);
    assert!(
        elapsed < Duration::from_secs(30),
        "300-PDF duplicate random search took {elapsed:?}, over 30 seconds"
    );
}

#[test]
#[ignore = "longer random search for manual measurement"]
fn clean_random_search_3000_pdfs_has_zero_leaks() {
    let elapsed = run_random_search(3000, 0x3000_2026_7777_8888, true);
    assert!(
        elapsed < Duration::from_secs(300),
        "3000-PDF random search took {elapsed:?}"
    );
}
