//! Checks that lists shared by the engine and the window stay in step.

use chrono::NaiveDate;
use ligpit_lib::intake::{is_accepted_extension, is_image_extension, ACCEPTED_EXTENSIONS};
use ligpit_lib::ocr::group::{clean_amount_junk, TRAILING_CURRENCY_SIGNS};
use ligpit_lib::paths::ShelfKind;
use ligpit_lib::rules::{suggest, DateOrder, SuggestInput};

fn d(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).expect("test date should be valid")
}

fn input<'a>(filename: &'a str, text: &'a str) -> SuggestInput<'a> {
    SuggestInput {
        filename,
        text,
        today: d(2026, 12, 22),
        date_order: DateOrder::Dmy,
        exif_date: None,
        modified_date: None,
    }
}

#[test]
fn accepted_name_endings_are_kept_in_suggested_names_and_the_file_picker() {
    let text = "ACME HARDWARE\nOFFICIAL RECEIPT\nDate: 2026-03-14\nItem: Hammer\n";
    for ext in ACCEPTED_EXTENSIONS {
        let filename = format!("SCAN.{}", ext.to_ascii_uppercase());
        let got = suggest(input(&filename, text));
        assert_eq!(
            got.shelf,
            Some(ShelfKind::Receipts),
            "receipt with ending {ext}"
        );
        assert!(
            got.filename.ends_with(&format!(".{ext}")),
            "ending {ext} should be kept in {}",
            got.filename
        );
        assert!(
            is_accepted_extension(ext),
            "ending {ext} should be accepted"
        );
        assert_eq!(
            is_image_extension(ext),
            *ext != "pdf",
            "image check for ending {ext}"
        );
    }
    let unsupported = suggest(input("SCAN.txt", text));
    assert!(
        !unsupported.filename.ends_with(".txt"),
        "unsupported ending should not be kept in {}",
        unsupported.filename
    );

    let picker = include_str!("../../src/lib/ipc.ts");
    let expected = format!(
        "extensions: [{}]",
        ACCEPTED_EXTENSIONS
            .iter()
            .map(|ext| format!("'{ext}'"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert!(
        picker.contains(&expected),
        "the file picker should list the same endings: {expected}"
    );
}

#[test]
fn trailing_currency_signs_stay_on_amounts_and_match_receipts() {
    for sign in TRAILING_CURRENCY_SIGNS {
        let amount = format!("12,99{sign}");
        assert_eq!(clean_amount_junk(&amount), amount, "amount with {sign}");
        let plain = suggest(input(
            "scan.pdf",
            "Greenleaf Grocery\nBread 10.00\nSUB-TOTAL 10.00\nTOTAL 10.00\n",
        ));
        let signed_text =
            format!("Greenleaf Grocery\nBread 10.00\nSUB-TOTAL 10.00{sign}\nTOTAL 10.00{sign}\n");
        let signed = suggest(input("scan.pdf", &signed_text));
        assert_eq!(
            signed.shelf, plain.shelf,
            "receipt with trailing sign {sign}"
        );
    }
}
