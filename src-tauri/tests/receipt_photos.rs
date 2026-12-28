//! Invented Philippine receipt photos: picture -> import -> code check ->
//! saved words -> suggestion -> filing -> Money page.
//!
//! All photos are drawn by `scripts/draw_receipt_photos.swift`. They are
//! 2400x1800 stored rasters with EXIF Orientation 6 so every viewer turns them
//! upright to 1800x2400. Their EXIF capture dates are in December 2026; every
//! expected date below is printed on the receipt in November 2026.
//! They are read with the Mac's own text reader, so this runs on a Mac only.

#![cfg(target_os = "macos")]

mod common;

use common::temp_dir;
use ligpit_lib::commands::{AppState, FileEdits};
use ligpit_lib::intake::ImportStatus;
use ligpit_lib::money::{self, DocKind as MoneyDocKind, MoneyDirection, MoneySource};
use ligpit_lib::qr_detect::{self, CodeCheck};
use ligpit_lib::{decode, metadata};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/receipt-photos")
}

struct ExpectedPhoto {
    file: &'static str,
    date: &'static str,
    shelf: &'static str,
    store: &'static str,
    total_minor: &'static str,
    /// Saved currency. None is the no-currency slip that waits on the Money page.
    currency: Option<&'static str>,
    direction: MoneyDirection,
    kind: MoneyDocKind,
    /// Real finder-only marks on the paper make the code check answer CouldNotCheck.
    marked_qr: bool,
    /// A trailing bare figure leaves the suggested amount for the person to check.
    needs_check: bool,
    /// Words that must survive code-check cleaning and reach the saved record.
    keep_words: &'static [&'static str],
}

const PHOTOS: &[ExpectedPhoto] = &[
    ExpectedPhoto {
        file: "01-hardware-sales-invoice.jpg",
        date: "2026-11-03",
        shelf: "Receipts",
        store: "Datu Hardware and Building Supplies",
        total_minor: "57120",
        currency: Some("PHP"),
        direction: MoneyDirection::Out,
        kind: MoneyDocKind::Receipt,
        marked_qr: false,
        needs_check: false,
        keep_words: &[
            "TOTAL PHP 571.20",
            "CASH PHP 600.00",
            "CHANGE PHP 28.80",
            "SC/PWD ID No.:",
            "SC/PWD Name:",
            "SC/PWD Signature:",
            "SC/PWD Discount:",
        ],
    },
    ExpectedPhoto {
        file: "02-supermarket-thermal-vat.jpg",
        date: "2026-11-04",
        shelf: "Receipts",
        store: "Casa Bueno Supermarket",
        total_minor: "55000",
        currency: Some("PHP"),
        direction: MoneyDirection::Out,
        kind: MoneyDocKind::Receipt,
        marked_qr: false,
        needs_check: true,
        keep_words: &[
            "VATable Sales 491.07",
            "VAT (12%) 58.93",
            "TOTAL PHP 550.00",
            "CASH PHP 600.00",
            "CHANGE PHP 50.00",
            "20261104",
        ],
    },
    ExpectedPhoto {
        file: "03-restaurant-senior-service.jpg",
        date: "2026-11-07",
        shelf: "Receipts",
        store: "Sampaguita Kitchen and Grill",
        total_minor: "102960",
        currency: Some("PHP"),
        direction: MoneyDirection::Out,
        kind: MoneyDocKind::Receipt,
        marked_qr: false,
        needs_check: false,
        keep_words: &[
            "SENIOR CITIZEN DISCOUNT (20%) -234.00",
            "SERVICE CHARGE (10%) 93.60",
            "TOTAL DUE PHP 1,029.60",
            "CASH PHP 1,100.00",
            "CHANGE PHP 70.40",
        ],
    },
    ExpectedPhoto {
        file: "04-pharmacy-qr-marks.jpg",
        date: "2026-11-09",
        shelf: "Receipts",
        store: "Stella Maris Pharmacy",
        total_minor: "31920",
        currency: Some("PHP"),
        direction: MoneyDirection::Out,
        kind: MoneyDocKind::Receipt,
        marked_qr: true,
        needs_check: false,
        keep_words: &["TOTAL P319.20", "CASH P500.00", "CHANGE"],
    },
    ExpectedPhoto {
        file: "05-fuel-qr-marks.jpg",
        date: "2026-11-11",
        shelf: "Receipts",
        store: "Alon Polaris Fuel Station",
        total_minor: "72500",
        currency: Some("PHP"),
        direction: MoneyDirection::Out,
        kind: MoneyDocKind::Receipt,
        marked_qr: true,
        needs_check: false,
        keep_words: &["TOTAL PHP 725.00", "CASH PHP 1,000.00", "CHANGE PHP 275.00"],
    },
    ExpectedPhoto {
        file: "06-official-receipt-handwritten.jpg",
        date: "2026-11-13",
        shelf: "Receipts",
        store: "Bayanihan Printing and Signs",
        total_minor: "235000",
        currency: Some("PHP"),
        direction: MoneyDirection::Out,
        kind: MoneyDocKind::Receipt,
        marked_qr: false,
        needs_check: false,
        keep_words: &[
            "TOTAL AMOUNT",
            "P2,350.00",
            "Amount in words: Two thousand three hundred fifty pesos only",
            "Payment method: Cash",
            "004512",
        ],
    },
    ExpectedPhoto {
        file: "07-electric-bill-qr-marks.jpg",
        date: "2026-11-05",
        shelf: "Bills",
        store: "Bayanihan Electric Cooperative",
        total_minor: "284500",
        currency: Some("PHP"),
        direction: MoneyDirection::Out,
        kind: MoneyDocKind::Bill,
        marked_qr: true,
        needs_check: false,
        keep_words: &[
            "Previous Balance PHP 500.00",
            "Current Charges",
            "TOTAL AMOUNT DUE PHP 2,845.00",
        ],
    },
    ExpectedPhoto {
        file: "08-water-bill-qr-marks.jpg",
        date: "2026-11-06",
        shelf: "Bills",
        store: "Tagumpay Water District",
        total_minor: "68550",
        currency: Some("PHP"),
        direction: MoneyDirection::Out,
        kind: MoneyDocKind::Bill,
        marked_qr: true,
        needs_check: false,
        keep_words: &[
            "Previous Balance PHP 120.00",
            "Current Charges PHP 565.50",
            "TOTAL AMOUNT DUE PHP 685.50",
        ],
    },
    ExpectedPhoto {
        file: "09-ewallet-payment-sent.jpg",
        date: "2026-11-15",
        shelf: "Receipts",
        store: "BayanWallet",
        total_minor: "125000",
        currency: Some("PHP"),
        direction: MoneyDirection::Out,
        kind: MoneyDocKind::Receipt,
        marked_qr: false,
        needs_check: false,
        keep_words: &[
            "PAYMENT RECEIPT",
            "Payment Sent",
            "PHP 1,250.00",
            "To: Marisol Hardware",
            "Reference No. 778899123",
        ],
    },
    ExpectedPhoto {
        file: "10-cafe-wifi-password.jpg",
        date: "2026-11-17",
        shelf: "Receipts",
        store: "Kapehan ni Maria",
        total_minor: "24000",
        currency: Some("PHP"),
        direction: MoneyDirection::Out,
        kind: MoneyDocKind::Receipt,
        marked_qr: false,
        needs_check: false,
        keep_words: &[
            "TOTAL P240.00",
            "Free Wi-Fi",
            "Wi-Fi Network: KapehanGuest",
            "Wi-Fi Password: Kapehan2026",
        ],
    },
    ExpectedPhoto {
        file: "11-carinderia-p-slip.jpg",
        date: "2026-11-19",
        shelf: "Receipts",
        store: "Mang Bino's Carinderia",
        total_minor: "20000",
        currency: Some("PHP"),
        direction: MoneyDirection::Out,
        kind: MoneyDocKind::Receipt,
        marked_qr: false,
        needs_check: false,
        keep_words: &["TOTAL P 200.00", "CASH P 200.00"],
    },
    ExpectedPhoto {
        file: "12-laundry-no-currency.jpg",
        date: "2026-11-22",
        shelf: "Receipts",
        store: "Aling Nena's Laundry Shop",
        total_minor: "19500",
        currency: None,
        direction: MoneyDirection::Out,
        kind: MoneyDocKind::Receipt,
        marked_qr: false,
        needs_check: false,
        keep_words: &["TOTAL 195.00", "CASH 200.00", "CHANGE 5.00"],
    },
];

fn page_doc_kind(kind: MoneyDocKind) -> &'static str {
    match kind {
        MoneyDocKind::Receipt => "receipt",
        MoneyDocKind::Bill => "bill",
        other => panic!("unexpected page kind {other:?}"),
    }
}

#[test]
fn receipt_photos_through_real_vision_and_money_page() {
    use ligpit_lib::ocr::vision::VisionEngine;
    if !VisionEngine::is_supported() {
        eprintln!("skipping: Apple Vision is not available on this machine");
        return;
    }
    let started = Instant::now();
    let temp = temp_dir("ligpit-receipt-photos");
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let vision: Arc<dyn ligpit_lib::ocr::OcrEngine + Send + Sync> =
        Arc::new(VisionEngine::with_test_helper(
            env!("CARGO_BIN_EXE_ligpit"),
            None,
            Duration::from_secs(300),
            Duration::from_secs(45),
        ));
    let state = AppState::new(&app_data, vision);
    state.vault_choose(&root).expect("choose vault");

    let mut on_disk: Vec<String> = std::fs::read_dir(fixture_dir())
        .expect("fixture folder")
        .map(|entry| {
            entry
                .expect("fixture entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    on_disk.sort();
    let expected_files: Vec<String> = PHOTOS.iter().map(|photo| photo.file.to_string()).collect();
    assert_eq!(
        on_disk, expected_files,
        "fixture photos should match the table"
    );
    let fixture_bytes: u64 = expected_files
        .iter()
        .map(|file| {
            std::fs::metadata(fixture_dir().join(file))
                .expect("fixture size")
                .len()
        })
        .sum();
    assert!(
        fixture_bytes <= 1_500_000,
        "twelve receipt fixtures should be at most 1.5 MB together, got {fixture_bytes} bytes"
    );

    let sources: Vec<String> = PHOTOS
        .iter()
        .map(|photo| {
            fixture_dir()
                .join(photo.file)
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let imported = state.import_paths(sources).expect("import photos");
    assert_eq!(imported.len(), PHOTOS.len());
    for (photo, result) in PHOTOS.iter().zip(&imported) {
        assert_eq!(
            result.status,
            ImportStatus::Imported,
            "{}: {result:?}",
            photo.file
        );
        assert!(!result.in_qr_codes, "{} went to QR Codes", photo.file);
    }
    assert!(
        state.wait_until_ocr_idle(Duration::from_secs(150)),
        "real Vision reading should finish"
    );

    let mut ids = Vec::new();
    let mut could_not_check = 0usize;
    for (photo, result) in PHOTOS.iter().zip(&imported) {
        let id = result.id.expect("id");
        let sha = result.sha256.clone().expect("sha");
        let rel = result.path.clone().expect("path");
        ids.push(id);

        let image = decode::decode_image(&root.join(&rel)).expect("decode");
        assert_eq!(
            (image.width(), image.height()),
            (1800, 2400),
            "{} should be turned upright by EXIF orientation",
            photo.file
        );
        let code_check = qr_detect::check_codes(&image);
        match (&code_check, photo.marked_qr) {
            (CodeCheck::Codes(codes), _) => {
                panic!("{} found {} readable code(s)", photo.file, codes.len())
            }
            (CodeCheck::CouldNotCheck(_), _) => could_not_check += 1,
            (CodeCheck::NoCodes, true) => {
                panic!("{} has finder-only marks but was not checked", photo.file)
            }
            (CodeCheck::NoCodes, false) => {}
        }

        let (saved, rotation, saved_check) = metadata::read_ocr_record_full(&root, &sha)
            .expect("read ocr")
            .expect("saved ocr");
        assert_eq!(saved.state, "done", "{}", photo.file);
        assert_eq!(rotation, None, "{}", photo.file);
        assert_eq!(
            saved_check,
            Some(metadata::OCR_CODE_CHECK_VERSION),
            "{}",
            photo.file
        );
        assert_eq!(
            metadata::read_ocr_has_code(&root, &sha).expect("has code header"),
            Some(false),
            "{}",
            photo.file
        );
        assert!(
            !saved.text.trim().is_empty(),
            "{} lost all words",
            photo.file
        );
        assert!(
            !saved.text.to_lowercase().contains("otpauth"),
            "{}",
            photo.file
        );
        for word in photo.keep_words {
            assert!(
                saved.text.contains(word),
                "{} lost saved words {word:?}:\n{}",
                photo.file,
                saved.text
            );
        }

        let view = state.suggest_file(id).expect("suggest");
        assert_eq!(view.date, photo.date, "{} date", photo.file);
        assert!(!view.date_needs_check, "{} date check", photo.file);
        assert_eq!(
            view.store.as_deref(),
            Some(photo.store),
            "{} store",
            photo.file
        );
        assert_eq!(
            view.shelf.as_deref(),
            Some(photo.shelf),
            "{} shelf",
            photo.file
        );
        assert_eq!(
            view.doc_kind,
            page_doc_kind(photo.kind),
            "{} doc kind",
            photo.file
        );
        if photo.file == "05-fuel-qr-marks.jpg" {
            assert_eq!(
                view.item, None,
                "{} column header is not an item",
                photo.file
            );
        }
        assert!(!view.has_qr_code, "{} suggested as a code", photo.file);
        assert!(
            view.doubtful_fields.is_empty(),
            "{} doubtful fields: {:?}",
            photo.file,
            view.doubtful_fields
        );
        let money = view.money.as_ref().expect("suggestion money");
        assert_eq!(
            money.total_minor.as_deref(),
            Some(photo.total_minor),
            "{} suggested total",
            photo.file
        );
        assert_eq!(
            money.money_direction,
            Some(photo.direction),
            "{} suggested direction",
            photo.file
        );
        assert_eq!(
            money.amount_needs_check, photo.needs_check,
            "{} suggested needs check",
            photo.file
        );
        assert_eq!(
            money.currency_is_guess,
            photo.currency.is_none(),
            "{} suggested currency guess",
            photo.file
        );
        if let Some(currency) = photo.currency {
            assert_eq!(
                money.currency.as_deref(),
                Some(currency),
                "{} suggested currency",
                photo.file
            );
        }

        let filed = state
            .file_file(
                id,
                FileEdits {
                    shelf: view.shelf.clone(),
                    ..FileEdits::default()
                },
            )
            .expect("file with suggestion");
        let expected_path = format!("{}/2026/{}", photo.shelf, view.filename);
        assert_eq!(filed.file.path, expected_path, "{} filed path", photo.file);
        assert_eq!(filed.file.id, id, "{} filed id", photo.file);
        assert_eq!(filed.file.sha256, sha, "{} filed hash", photo.file);
        assert_eq!(
            filed.file.shelf.as_deref(),
            Some(photo.shelf),
            "{} filed shelf",
            photo.file
        );
        assert_eq!(filed.file.year, Some(2026), "{} filed year", photo.file);
        assert_eq!(
            filed.file.date.as_deref(),
            Some(photo.date),
            "{} filed date",
            photo.file
        );
        assert_eq!(
            filed.file.store.as_deref(),
            Some(photo.store),
            "{} filed store",
            photo.file
        );

        let record = money::read(&root, &sha)
            .expect("read money")
            .expect("money record");
        assert_eq!(record.doc_kind, photo.kind, "{} money kind", photo.file);
        assert_eq!(
            record.total_minor.as_deref(),
            Some(photo.total_minor),
            "{} money total",
            photo.file
        );
        assert_eq!(
            record.currency.as_deref(),
            photo.currency,
            "{} money currency",
            photo.file
        );
        assert_eq!(record.places, 2, "{} money places", photo.file);
        assert_eq!(
            record.money_direction,
            Some(photo.direction),
            "{} money direction",
            photo.file
        );
        assert_eq!(
            record.amount_needs_check, photo.needs_check,
            "{} money needs check",
            photo.file
        );
        assert_eq!(
            record.source,
            MoneySource::Read,
            "{} money source",
            photo.file
        );
        assert_eq!(
            record.last_known_rel_path, filed.file.path,
            "{} record path",
            photo.file
        );

        println!(
            "{}: shelf={} date={} shop={:?} total={} {} dir={:?} codes={}",
            photo.file,
            photo.shelf,
            photo.date,
            photo.store,
            photo.total_minor,
            photo.currency.unwrap_or("none"),
            photo.direction,
            code_check_name(&code_check)
        );
    }
    assert!(
        could_not_check >= 3,
        "at least three photos must make the code check answer CouldNotCheck, got {could_not_check}"
    );

    let book = state.money_book().expect("money book");
    assert_eq!(book.papers.len(), PHOTOS.len(), "book papers");
    assert!(
        book.doubles.is_empty(),
        "unexpected doubles: {:?}",
        book.doubles
    );
    assert!(
        book.problems.is_empty(),
        "book problems: {:?}",
        book.problems
    );
    for (photo, id) in PHOTOS.iter().zip(&ids) {
        let paper = book
            .papers
            .iter()
            .find(|paper| paper.id == *id)
            .unwrap_or_else(|| panic!("{} missing from book", photo.file));
        assert_eq!(
            paper.date.as_deref(),
            Some(photo.date),
            "{} book date",
            photo.file
        );
        assert_eq!(
            paper.store.as_deref(),
            Some(photo.store),
            "{} book store",
            photo.file
        );
        assert_eq!(
            paper.doc_kind,
            page_doc_kind(photo.kind),
            "{} book kind",
            photo.file
        );
        assert_eq!(
            paper.total_minor.as_deref(),
            Some(photo.total_minor),
            "{} book total",
            photo.file
        );
        assert_eq!(
            paper.currency.as_deref(),
            photo.currency,
            "{} book currency",
            photo.file
        );
        assert_eq!(paper.places, 2, "{} book places", photo.file);
        assert_eq!(
            paper.money_direction,
            Some(photo.direction),
            "{} book direction",
            photo.file
        );
        assert_eq!(
            paper.amount_needs_check, photo.needs_check,
            "{} book needs check",
            photo.file
        );
        assert_eq!(
            paper.drawer.as_deref(),
            Some(photo.shelf),
            "{} book drawer",
            photo.file
        );
        if photo.file == "05-fuel-qr-marks.jpg" {
            assert_eq!(
                paper.item, None,
                "{} column header is not an item",
                photo.file
            );
        }
    }

    let checking: Vec<_> = book
        .papers
        .iter()
        .filter(|paper| paper.amount_needs_check)
        .collect();
    assert_eq!(checking.len(), 1, "one paper needs its amount checked");
    assert_eq!(
        checking[0].store.as_deref(),
        Some("Casa Bueno Supermarket"),
        "the supermarket receipt with the trailing barcode number needs check"
    );

    let counted: Vec<_> = book
        .papers
        .iter()
        .filter(|paper| {
            paper.currency.is_some()
                && !paper.amount_needs_check
                && paper
                    .date
                    .as_deref()
                    .is_some_and(|date| date.starts_with("2026-11"))
        })
        .collect();
    assert_eq!(counted.len(), 10, "ten month counted papers");
    let php_minor: i64 = counted
        .iter()
        .map(|paper| {
            assert_eq!(paper.currency.as_deref(), Some("PHP"));
            assert_eq!(paper.money_direction, Some(MoneyDirection::Out));
            assert!(!paper.amount_needs_check);
            paper
                .total_minor
                .as_deref()
                .unwrap()
                .parse::<i64>()
                .unwrap()
        })
        .sum();
    assert_eq!(php_minor, 1_021_550, "November PHP total is 10,215.50");
    let waiting: Vec<_> = book
        .papers
        .iter()
        .filter(|paper| paper.currency.is_none())
        .collect();
    assert_eq!(waiting.len(), 1, "one paper waits for a currency");
    let waiting = waiting[0];
    assert_eq!(waiting.store.as_deref(), Some("Aling Nena's Laundry Shop"));
    assert_eq!(waiting.date.as_deref(), Some("2026-11-22"));
    assert_eq!(waiting.total_minor.as_deref(), Some("19500"));
    assert_eq!(waiting.money_direction, Some(MoneyDirection::Out));
    assert!(!waiting.amount_needs_check);

    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(180),
        "photo tests should finish under 3 minutes, took {elapsed:?}"
    );
    println!(
        "November PHP total=1021550 minor (10,215.50) counted=10 checking=1 waiting=1 (195.00, noCurrency) elapsed={elapsed:?}"
    );
}

fn code_check_name(check: &CodeCheck) -> String {
    match check {
        CodeCheck::NoCodes => "NoCodes".to_string(),
        CodeCheck::Codes(codes) => format!("Codes({})", codes.len()),
        CodeCheck::CouldNotCheck(error) => format!("CouldNotCheck({error:?})"),
    }
}
