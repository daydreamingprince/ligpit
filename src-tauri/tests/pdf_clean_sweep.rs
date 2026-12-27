//! Page-removal sweep over invented files from several local writers.
//! Every PDF and word under `tests/fixtures/pdf_clean` is invented.

mod common;

use common::pdf_clean_support::{assert_kept_pages_render_same, pdfium_page_texts};
use ligpit_lib::pdf::clean::{clean_pdf_detailed, CleanRefusalCode};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Copy)]
enum Expected {
    Accepted { kept_shared_font: bool },
    Refused(CleanRefusalCode),
}

struct Case {
    file: &'static str,
    pages: usize,
    removed: usize,
    expected: Expected,
}

const ACCEPT_SHARED: Expected = Expected::Accepted {
    kept_shared_font: true,
};
const ACCEPT_OWN: Expected = Expected::Accepted {
    kept_shared_font: false,
};

const CASES: &[Case] = &[
    // Chromium headless printed made-up local HTML.
    Case {
        file: "chromium_basic_text.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "chromium_columns.pdf",
        pages: 4,
        removed: 2,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "chromium_form.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "chromium_images.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "chromium_landscape.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "chromium_links.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "chromium_shapes.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "chromium_tables.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "chromium_transforms.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "chromium_unicode.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    // macOS cupsfilter printed made-up plain text.
    Case {
        file: "cups_formfeed.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "cups_receipt.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "cups_unicode.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "cups_warehouse.pdf",
        pages: 4,
        removed: 2,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "cups_wide_landscape.pdf",
        pages: 4,
        removed: 2,
        expected: ACCEPT_SHARED,
    },
    // textutil made HTML from made-up RTF, then Chromium printed it.
    Case {
        file: "textutil_report.pdf",
        pages: 4,
        removed: 2,
        expected: ACCEPT_SHARED,
    },
    // Made with the PDF writers in tests/common.
    Case {
        file: "synthetic_plain_text.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_OWN,
    },
    Case {
        file: "synthetic_shared_truetype.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "synthetic_shared_truetype_encodings.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_SHARED,
    },
    Case {
        file: "synthetic_unique_fonts.pdf",
        pages: 3,
        removed: 1,
        expected: ACCEPT_OWN,
    },
    Case {
        file: "synthetic_shared_type3.pdf",
        pages: 3,
        removed: 1,
        expected: Expected::Refused(CleanRefusalCode::SharedEmbeddedFont),
    },
    Case {
        file: "synthetic_xfa.pdf",
        pages: 3,
        removed: 1,
        expected: Expected::Refused(CleanRefusalCode::UnsupportedStructure),
    },
    Case {
        file: "synthetic_encrypted.pdf",
        pages: 3,
        removed: 1,
        expected: Expected::Refused(CleanRefusalCode::EncryptedSource),
    },
    Case {
        file: "synthetic_malformed_content.pdf",
        pages: 3,
        removed: 1,
        expected: Expected::Refused(CleanRefusalCode::ContentParse),
    },
    Case {
        file: "synthetic_missing_resource.pdf",
        pages: 3,
        removed: 1,
        expected: Expected::Refused(CleanRefusalCode::MissingResource),
    },
    Case {
        file: "synthetic_cyclic_forms.pdf",
        pages: 3,
        removed: 1,
        expected: Expected::Refused(CleanRefusalCode::TooDeepOrCyclic),
    },
    Case {
        file: "synthetic_damaged_xref.pdf",
        pages: 3,
        removed: 1,
        expected: Expected::Refused(CleanRefusalCode::DamagedSource),
    },
];

#[test]
fn listed_invented_files_remove_a_middle_page_with_measured_outcomes() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pdf_clean");
    let mut on_disk: Vec<String> = fs::read_dir(&dir)
        .expect("fixture directory")
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".pdf"))
        .collect();
    on_disk.sort();
    let mut listed: Vec<String> = CASES.iter().map(|case| case.file.to_string()).collect();
    listed.sort();
    assert_eq!(on_disk, listed, "every fixture file has one table row");

    let mut accepted = 0usize;
    let mut refused = 0usize;
    for case in CASES {
        let path = dir.join(case.file);
        let bytes = fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", case.file));
        let keep: Vec<usize> = (0..case.pages)
            .filter(|index| *index != case.removed)
            .collect();
        match (case.expected, clean_pdf_detailed(&bytes, &keep)) {
            (Expected::Accepted { kept_shared_font }, Ok(output)) => {
                assert_eq!(
                    output.kept_shared_font, kept_shared_font,
                    "{}: kept_shared_font",
                    case.file
                );
                assert_kept_pages_render_same(&bytes, &keep, &output.bytes, case.file);
                let texts = pdfium_page_texts(&output.bytes);
                assert_eq!(texts.len(), keep.len(), "{}: output pages", case.file);
                accepted += 1;
                println!(
                    "sweep {} pages={} removed={} accepted kept_shared_font={}",
                    case.file, case.pages, case.removed, output.kept_shared_font
                );
            }
            (Expected::Accepted { .. }, Err(refusal)) => panic!(
                "{}: expected accepted, refused {} ({})",
                case.file,
                refusal.code.as_str(),
                refusal.detail
            ),
            (Expected::Refused(code), Ok(_)) => {
                panic!(
                    "{}: expected refusal {}, accepted",
                    case.file,
                    code.as_str()
                )
            }
            (Expected::Refused(code), Err(refusal)) => {
                assert_eq!(
                    refusal.code, code,
                    "{}: refusal detail {}",
                    case.file, refusal.detail
                );
                refused += 1;
                println!(
                    "sweep {} pages={} removed={} refused {}",
                    case.file,
                    case.pages,
                    case.removed,
                    refusal.code.as_str()
                );
            }
        }
    }
    println!(
        "sweep summary: {} files, accepted={}, refused={}",
        CASES.len(),
        accepted,
        refused
    );
    assert_eq!(accepted, 20);
    assert_eq!(refused, 7);
}
