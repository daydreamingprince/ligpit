//! Longer random search over a second, independent made-up PDF generator.
//!
//! The generator, random-number stream, corpus features, and searcher are
//! separate from `pdf_clean_random.rs`. Run a one-minute part manually with:
//! `LIGPIT_RANDOM_PART=<n> LIGPIT_RANDOM_SECONDS=60 cargo test ... -- --ignored`.

mod common;

use common::pdf_clean_break_search::{
    assert_kept_pages_render_same, places_many, render_page_rgba, strict_load,
};
use common::pdf_clean_random_long_support::{
    expected_markers, generate_source, GeneratedSource, SplitMix64,
};
use ligpit_lib::pdf::clean::{clean_pdf, clean_pdf_join, JoinPage, PdfSource};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Stats {
    cases: usize,
    cleaned: usize,
    refused: usize,
    refusals: BTreeMap<&'static str, usize>,
    absent_markers: usize,
    kept_markers: usize,
    pages_compared: usize,
    single_cases: usize,
    join_cases: usize,
}

fn check_shape(output: &[u8], expected_pages: usize, context: &str) {
    let doc = strict_load(output);
    assert_eq!(
        doc.get_pages().len(),
        expected_pages,
        "{context}: output page count"
    );
    assert_eq!(doc.revision_count(), 1, "{context}: one revision");
    assert_eq!(
        doc.xref_section_count,
        1,
        "{context}: one xref section"
    );
}

fn check_markers(output: &[u8], absent: &[String], kept: &[String], context: &str, stats: &mut Stats) {
    let mut all: Vec<&str> = absent.iter().map(String::as_str).collect();
    let absent_count = all.len();
    all.extend(kept.iter().map(String::as_str));
    let places = places_many(output, &all);
    for (index, marker) in absent.iter().enumerate() {
        assert!(
            places[index].is_empty(),
            "{context}: removed marker {marker} found by independent search in {:?}",
            places[index]
        );
    }
    for (offset, marker) in kept.iter().enumerate() {
        let index = absent_count + offset;
        assert!(
            !places[index].is_empty(),
            "{context}: kept marker {marker} missing from independent search"
        );
    }
    stats.absent_markers += absent.len();
    stats.kept_markers += kept.len();
}

fn compare_pixels(
    before: (u32, u32, Vec<u8>),
    after: (u32, u32, Vec<u8>),
    context: &str,
) {
    assert_eq!(before.0, after.0, "{context}: width changed");
    assert_eq!(before.1, after.1, "{context}: height changed");
    let differing = before
        .2
        .iter()
        .zip(after.2.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(differing, 0, "{context}: {differing} differing pixel bytes");
}

fn sorted_dedup(mut items: Vec<String>) -> Vec<String> {
    items.sort();
    items.dedup();
    items
}

fn record_refusal(stats: &mut Stats, refusal: ligpit_lib::pdf::clean::CleanRefusal) {
    stats.refused += 1;
    *stats.refusals.entry(refusal.code.as_str()).or_insert(0) += 1;
}

fn run_single(rng: &mut SplitMix64, case: u32, stats: &mut Stats) {
    let source = generate_source(rng, case, 0);
    let page_count = source.pages_visible.len();
    let mut flags = vec![false; page_count];
    for flag in &mut flags {
        *flag = rng.below(3) != 0;
    }
    if !flags.iter().any(|flag| *flag) {
        flags[rng.below(page_count)] = true;
    }
    if flags.iter().all(|flag| *flag) {
        flags[rng.below(page_count)] = false;
    }
    let mut keep: Vec<usize> = flags
        .iter()
        .enumerate()
        .filter_map(|(index, flag)| flag.then_some(index))
        .collect();
    if keep.len() > 1 && rng.below(3) == 0 {
        let duplicate = keep[rng.below(keep.len())];
        keep.push(duplicate);
    }
    for index in (1..keep.len()).rev() {
        let swap = rng.below(index + 1);
        keep.swap(index, swap);
    }

    stats.cases += 1;
    stats.single_cases += 1;
    let context = format!("long-single case {case}");
    match clean_pdf(&source.bytes, &keep) {
        Ok(output) => {
            check_shape(&output, keep.len(), &context);
            let selected: BTreeSet<usize> = keep.iter().copied().collect();
            let (absent, kept) = expected_markers(&source, &selected);
            check_markers(&output, &absent, &kept, &context, stats);
            assert_kept_pages_render_same(
                &source.bytes,
                &keep,
                &output,
                &context,
            );
            stats.pages_compared += keep.len();
            stats.cleaned += 1;
        }
        Err(refusal) => record_refusal(stats, refusal),
    }
}

fn run_join(rng: &mut SplitMix64, case: u32, stats: &mut Stats) {
    let same_source = rng.below(4) == 0;
    let built: Vec<GeneratedSource> = if same_source {
        vec![generate_source(rng, case, 0)]
    } else {
        vec![generate_source(rng, case, 0), generate_source(rng, case, 1)]
    };
    let built_for_slot: Vec<usize> = if same_source { vec![0, 0] } else { vec![0, 1] };
    let skip_slot_one = !same_source && rng.below(5) == 0;
    let mut chosen: Vec<(usize, usize)> = Vec::new();
    for slot in 0..built_for_slot.len() {
        if slot == 1 && skip_slot_one {
            continue;
        }
        let page_count = built[built_for_slot[slot]].pages_visible.len();
        for page in 0..page_count {
            let pick = if slot == 0 && page == 0 {
                true
            } else {
                rng.below(2) == 0
            };
            if pick {
                chosen.push((slot, page));
            }
        }
    }
    if chosen.is_empty() {
        chosen.push((0, 0));
    }
    if rng.below(4) == 0 {
        let duplicate = chosen[rng.below(chosen.len())];
        chosen.push(duplicate);
    }
    for index in (1..chosen.len()).rev() {
        let swap = rng.below(index + 1);
        chosen.swap(index, swap);
    }

    stats.cases += 1;
    stats.join_cases += 1;
    let context = format!("long-join case {case}");
    let join_pages: Vec<JoinPage> = chosen
        .iter()
        .map(|&(slot, page)| JoinPage::new(slot, page))
        .collect();
    let sources: Vec<PdfSource<'_>> = built_for_slot
        .iter()
        .map(|&index| PdfSource::new(&built[index].bytes))
        .collect();
    match clean_pdf_join(&sources, &join_pages) {
        Ok(output) => {
            check_shape(&output.bytes, join_pages.len(), &context);
            let mut selected: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); built.len()];
            for &(slot, page) in &chosen {
                selected[built_for_slot[slot]].insert(page);
            }
            let mut absent = Vec::new();
            let mut kept = Vec::new();
            for (index, source) in built.iter().enumerate() {
                let (source_absent, source_kept) = expected_markers(source, &selected[index]);
                absent.extend(source_absent);
                kept.extend(source_kept);
            }
            let absent = sorted_dedup(absent);
            let kept = sorted_dedup(kept);
            check_markers(&output.bytes, &absent, &kept, &context, stats);
            for (out_index, &(slot, page)) in chosen.iter().enumerate() {
                let source_index = built_for_slot[slot];
                let before = render_page_rgba(&built[source_index].bytes, page);
                let after = render_page_rgba(&output.bytes, out_index);
                compare_pixels(
                    before,
                    after,
                    &format!("{context}: output page {out_index} from source {source_index} page {page}"),
                );
                stats.pages_compared += 1;
            }
            stats.cleaned += 1;
        }
        Err(refusal) => record_refusal(stats, refusal),
    }
}

fn run_one_case(rng: &mut SplitMix64, case: u32, stats: &mut Stats) {
    if rng.below(4) == 0 {
        run_join(rng, case, stats);
    } else {
        run_single(rng, case, stats);
    }
}

fn report(label: &str, stats: &Stats, elapsed: Duration) {
    eprintln!(
        "RANDOM-LONG {label} cases={} cleaned={} refused={} refusals={:?} absent_markers_checked={} kept_markers_checked={} pages_compared={} single={} join={} elapsed={:?}",
        stats.cases,
        stats.cleaned,
        stats.refused,
        stats.refusals,
        stats.absent_markers,
        stats.kept_markers,
        stats.pages_compared,
        stats.single_cases,
        stats.join_cases,
        elapsed
    );
}

#[test]
fn clean_random_long_generator_smoke_has_no_leaks() {
    let mut rng = SplitMix64::new(0x51A7_2026_0103_0002);
    let mut stats = Stats::default();
    let started = Instant::now();
    for case in 0..12 {
        run_one_case(&mut rng, case, &mut stats);
    }
    report("smoke", &stats, started.elapsed());
    assert_eq!(stats.cases, 12);
    assert!(
        stats.cleaned * 10 >= stats.cases * 5,
        "expected most smoke PDFs to clean, got {} of {}",
        stats.cleaned,
        stats.cases
    );
}

#[test]
#[ignore = "manual one-minute part of the longer random search"]
fn clean_random_long_search_part() {
    let part = std::env::var("LIGPIT_RANDOM_PART")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let seconds = std::env::var("LIGPIT_RANDOM_SECONDS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(60);
    let seed = 0xD1B5_4A32_D192_ED03u64 ^ part.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut rng = SplitMix64::new(seed);
    let started = Instant::now();
    let mut stats = Stats::default();
    let case_base = (part as u32).wrapping_mul(100_000);
    let mut index = 0u32;
    while started.elapsed() < Duration::from_secs(seconds) {
        run_one_case(&mut rng, case_base + index, &mut stats);
        index += 1;
    }
    report(&format!("part={part}"), &stats, started.elapsed());
    assert!(
        stats.cleaned * 10 >= stats.cases * 5,
        "expected most long-search PDFs to clean, got {} of {}",
        stats.cleaned,
        stats.cases
    );
}

