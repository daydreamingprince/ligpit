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

const OLDER_MACOS_MAX_MARKED: usize = 3;
const MACOS_STRICT_FROM_MAJOR: u32 = 27;

fn macos_major_version() -> Option<u32> {
    let output = std::process::Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let version = String::from_utf8(output.stdout).ok()?;
    version.trim().split('.').next()?.parse().ok()
}

fn strict_macos_expectations(major: Option<u32>) -> bool {
    major.is_none_or(|major| major >= MACOS_STRICT_FROM_MAJOR)
}

#[derive(Debug, PartialEq, Eq)]
struct MonthExpectation {
    checking: Vec<&'static str>,
    counted: Vec<&'static str>,
    waiting: Vec<&'static str>,
    php_minor: i64,
}

fn month_expectation(marks: &[bool], strict: bool) -> Result<MonthExpectation, Vec<String>> {
    if marks.len() != PHOTOS.len() {
        return Err(vec![format!(
            "expected {} marks, got {}",
            PHOTOS.len(),
            marks.len()
        )]);
    }
    let mut problems = Vec::new();
    let marked_count = marks.iter().filter(|&&marked| marked).count();
    if !strict && marked_count > OLDER_MACOS_MAX_MARKED {
        problems.push(format!(
            "{marked_count} papers marked needs check; older macOS allows at most {OLDER_MACOS_MAX_MARKED} of {}",
            PHOTOS.len()
        ));
    }
    for (photo, &marked) in PHOTOS.iter().zip(marks) {
        if photo.needs_check && !marked {
            problems.push(format!(
                "{}: table says needs check but the paper is not marked",
                photo.file
            ));
        }
        if strict && !photo.needs_check && marked {
            problems.push(format!(
                "{}: marked needs check on macOS 27 or later",
                photo.file
            ));
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let mut checking = Vec::new();
    let mut counted = Vec::new();
    let mut waiting = Vec::new();
    let mut php_minor = 0i64;
    for (photo, &marked) in PHOTOS.iter().zip(marks) {
        if marked {
            checking.push(photo.file);
        }
        if photo.currency.is_none() {
            waiting.push(photo.file);
        } else if !marked && photo.date.starts_with("2026-11") {
            counted.push(photo.file);
            php_minor += photo
                .total_minor
                .parse::<i64>()
                .expect("table amounts are whole minor units");
        }
    }
    Ok(MonthExpectation {
        checking,
        counted,
        waiting,
        php_minor,
    })
}

fn expect_eq<T: PartialEq + std::fmt::Debug>(
    differences: &mut Vec<String>,
    file: &str,
    what: &str,
    expected: T,
    actual: T,
) {
    if expected != actual {
        differences.push(format!(
            "{file}: {what}: expected {expected:?}, got {actual:?}"
        ));
    }
}

fn photo_for_id(ids: &[Option<i64>], id: i64) -> String {
    PHOTOS
        .iter()
        .zip(ids)
        .find(|(_, photo_id)| **photo_id == Some(id))
        .map(|(photo, _)| photo.file.to_string())
        .unwrap_or_else(|| format!("unknown id {id}"))
}

#[test]
fn receipt_photos_through_real_vision_and_money_page() {
    use ligpit_lib::ocr::vision::VisionEngine;
    if !VisionEngine::is_supported() {
        eprintln!("skipping: Apple Vision is not available on this machine");
        return;
    }
    let major = macos_major_version();
    let strict = strict_macos_expectations(major);
    println!("macOS major={major:?} strict={strict}");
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

    let mut differences: Vec<String> = Vec::new();
    let mut saved_words: Vec<Option<String>> = vec![None; PHOTOS.len()];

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
    expect_eq(
        &mut differences,
        "import",
        "photo count",
        PHOTOS.len(),
        imported.len(),
    );
    for (index, photo) in PHOTOS.iter().enumerate() {
        let Some(result) = imported.get(index) else {
            differences.push(format!("{}: no import result", photo.file));
            continue;
        };
        expect_eq(
            &mut differences,
            photo.file,
            "import status",
            ImportStatus::Imported,
            result.status,
        );
        if result.in_qr_codes {
            differences.push(format!("{}: went to QR Codes", photo.file));
        }
    }
    if !state.wait_until_ocr_idle(Duration::from_secs(150)) {
        differences.push("real Vision reading did not finish".to_string());
    }

    let mut ids: Vec<Option<i64>> = Vec::with_capacity(PHOTOS.len());
    let mut suggested_marks: Vec<Option<bool>> = vec![None; PHOTOS.len()];
    let mut record_marks: Vec<Option<bool>> = vec![None; PHOTOS.len()];
    let mut book_marks: Vec<Option<bool>> = vec![None; PHOTOS.len()];
    let mut could_not_check = 0usize;
    for (index, photo) in PHOTOS.iter().enumerate() {
        let Some(result) = imported.get(index) else {
            ids.push(None);
            continue;
        };
        let Some(id) = result.id else {
            differences.push(format!("{}: import result has no id", photo.file));
            ids.push(None);
            continue;
        };
        ids.push(Some(id));
        let Some(sha) = result.sha256.clone() else {
            differences.push(format!("{}: import result has no hash", photo.file));
            continue;
        };
        let Some(rel) = result.path.clone() else {
            differences.push(format!("{}: import result has no path", photo.file));
            continue;
        };

        let mut code_check_label = "not decoded".to_string();
        match decode::decode_image(&root.join(&rel)) {
            Ok(image) => {
                expect_eq(
                    &mut differences,
                    photo.file,
                    "upright size",
                    (1800, 2400),
                    (image.width(), image.height()),
                );
                let code_check = qr_detect::check_codes(&image);
                code_check_label = code_check_name(&code_check);
                match (&code_check, photo.marked_qr) {
                    (CodeCheck::Codes(codes), _) => differences.push(format!(
                        "{}: found {} readable code(s)",
                        photo.file,
                        codes.len()
                    )),
                    (CodeCheck::CouldNotCheck(_), _) => could_not_check += 1,
                    (CodeCheck::NoCodes, true) => differences.push(format!(
                        "{}: has finder-only marks but was not checked",
                        photo.file
                    )),
                    (CodeCheck::NoCodes, false) => {}
                }
            }
            Err(error) => differences.push(format!("{}: decode failed: {error:?}", photo.file)),
        }

        match metadata::read_ocr_record_full(&root, &sha) {
            Ok(Some((saved, rotation, saved_check))) => {
                saved_words[index] = Some(saved.text.clone());
                expect_eq(
                    &mut differences,
                    photo.file,
                    "saved ocr state",
                    "done",
                    saved.state.as_str(),
                );
                expect_eq(
                    &mut differences,
                    photo.file,
                    "saved ocr rotation",
                    None,
                    rotation,
                );
                expect_eq(
                    &mut differences,
                    photo.file,
                    "saved ocr code check version",
                    Some(metadata::OCR_CODE_CHECK_VERSION),
                    saved_check,
                );
                match metadata::read_ocr_has_code(&root, &sha) {
                    Ok(has_code) => expect_eq(
                        &mut differences,
                        photo.file,
                        "saved ocr has code",
                        Some(false),
                        has_code,
                    ),
                    Err(error) => differences.push(format!(
                        "{}: read ocr has code failed: {error:?}",
                        photo.file
                    )),
                }
                if saved.text.trim().is_empty() {
                    differences.push(format!("{}: lost all words", photo.file));
                }
                if saved.text.to_lowercase().contains("otpauth") {
                    differences.push(format!("{}: saved words contain otpauth", photo.file));
                }
                for word in photo.keep_words {
                    if !saved.text.contains(word) {
                        differences.push(format!("{}: lost saved words {word:?}", photo.file));
                    }
                }
            }
            Ok(None) => differences.push(format!("{}: no saved ocr record", photo.file)),
            Err(error) => differences.push(format!("{}: read ocr failed: {error:?}", photo.file)),
        }

        let view = match state.suggest_file(id) {
            Ok(view) => Some(view),
            Err(error) => {
                differences.push(format!("{}: suggest failed: {error:?}", photo.file));
                None
            }
        };
        if let Some(view) = &view {
            expect_eq(
                &mut differences,
                photo.file,
                "suggestion date",
                photo.date,
                view.date.as_str(),
            );
            expect_eq(
                &mut differences,
                photo.file,
                "suggestion date needs check",
                false,
                view.date_needs_check,
            );
            expect_eq(
                &mut differences,
                photo.file,
                "suggestion store",
                Some(photo.store),
                view.store.as_deref(),
            );
            expect_eq(
                &mut differences,
                photo.file,
                "suggestion shelf",
                Some(photo.shelf),
                view.shelf.as_deref(),
            );
            expect_eq(
                &mut differences,
                photo.file,
                "suggestion doc kind",
                page_doc_kind(photo.kind),
                view.doc_kind.as_str(),
            );
            if photo.file == "05-fuel-qr-marks.jpg" {
                expect_eq(
                    &mut differences,
                    photo.file,
                    "suggestion item",
                    None,
                    view.item.as_deref(),
                );
            }
            expect_eq(
                &mut differences,
                photo.file,
                "suggestion has QR code",
                false,
                view.has_qr_code,
            );
            if !view.doubtful_fields.is_empty() {
                differences.push(format!(
                    "{}: doubtful fields: {:?}",
                    photo.file, view.doubtful_fields
                ));
            }
            match view.money.as_ref() {
                Some(money) => {
                    expect_eq(
                        &mut differences,
                        photo.file,
                        "suggested total",
                        Some(photo.total_minor),
                        money.total_minor.as_deref(),
                    );
                    expect_eq(
                        &mut differences,
                        photo.file,
                        "suggested direction",
                        Some(photo.direction),
                        money.money_direction,
                    );
                    suggested_marks[index] = Some(money.amount_needs_check);
                    expect_eq(
                        &mut differences,
                        photo.file,
                        "suggested currency guess",
                        photo.currency.is_none(),
                        money.currency_is_guess,
                    );
                    if let Some(currency) = photo.currency {
                        expect_eq(
                            &mut differences,
                            photo.file,
                            "suggested currency",
                            Some(currency),
                            money.currency.as_deref(),
                        );
                    }
                }
                None => differences.push(format!("{}: suggestion has no money", photo.file)),
            }

            match state.file_file(
                id,
                FileEdits {
                    shelf: view.shelf.clone(),
                    ..FileEdits::default()
                },
            ) {
                Ok(filed) => {
                    let expected_path = format!("{}/2026/{}", photo.shelf, view.filename);
                    expect_eq(
                        &mut differences,
                        photo.file,
                        "filed path",
                        expected_path.as_str(),
                        filed.file.path.as_str(),
                    );
                    expect_eq(&mut differences, photo.file, "filed id", id, filed.file.id);
                    expect_eq(
                        &mut differences,
                        photo.file,
                        "filed hash",
                        sha.as_str(),
                        filed.file.sha256.as_str(),
                    );
                    expect_eq(
                        &mut differences,
                        photo.file,
                        "filed shelf",
                        Some(photo.shelf),
                        filed.file.shelf.as_deref(),
                    );
                    expect_eq(
                        &mut differences,
                        photo.file,
                        "filed year",
                        Some(2026),
                        filed.file.year,
                    );
                    expect_eq(
                        &mut differences,
                        photo.file,
                        "filed date",
                        Some(photo.date),
                        filed.file.date.as_deref(),
                    );
                    expect_eq(
                        &mut differences,
                        photo.file,
                        "filed store",
                        Some(photo.store),
                        filed.file.store.as_deref(),
                    );

                    match money::read(&root, &sha) {
                        Ok(Some(record)) => {
                            expect_eq(
                                &mut differences,
                                photo.file,
                                "money kind",
                                photo.kind,
                                record.doc_kind,
                            );
                            expect_eq(
                                &mut differences,
                                photo.file,
                                "money total",
                                Some(photo.total_minor),
                                record.total_minor.as_deref(),
                            );
                            expect_eq(
                                &mut differences,
                                photo.file,
                                "money currency",
                                photo.currency,
                                record.currency.as_deref(),
                            );
                            expect_eq(
                                &mut differences,
                                photo.file,
                                "money places",
                                2,
                                record.places,
                            );
                            expect_eq(
                                &mut differences,
                                photo.file,
                                "money direction",
                                Some(photo.direction),
                                record.money_direction,
                            );
                            record_marks[index] = Some(record.amount_needs_check);
                            expect_eq(
                                &mut differences,
                                photo.file,
                                "money source",
                                MoneySource::Read,
                                record.source,
                            );
                            expect_eq(
                                &mut differences,
                                photo.file,
                                "record path",
                                filed.file.path.as_str(),
                                record.last_known_rel_path.as_str(),
                            );
                        }
                        Ok(None) => differences.push(format!("{}: no money record", photo.file)),
                        Err(error) => differences
                            .push(format!("{}: read money failed: {error:?}", photo.file)),
                    }
                }
                Err(error) => differences.push(format!("{}: filing failed: {error:?}", photo.file)),
            }
        }

        println!(
            "{}: shelf={} date={} shop={:?} total={} {} dir={:?} codes={}",
            photo.file,
            photo.shelf,
            photo.date,
            photo.store,
            photo.total_minor,
            photo.currency.unwrap_or("none"),
            photo.direction,
            code_check_label
        );
    }
    if could_not_check < 3 {
        differences.push(format!(
            "code check: expected at least three CouldNotCheck photos, got {could_not_check}"
        ));
    }

    let book = match state.money_book() {
        Ok(book) => {
            expect_eq(
                &mut differences,
                "money book",
                "paper count",
                PHOTOS.len(),
                book.papers.len(),
            );
            if !book.doubles.is_empty() {
                differences.push(format!(
                    "money book: unexpected doubles: {:?}",
                    book.doubles
                ));
            }
            if !book.problems.is_empty() {
                differences.push(format!("money book: book problems: {:?}", book.problems));
            }
            for (index, photo) in PHOTOS.iter().enumerate() {
                let Some(id) = ids.get(index).copied().flatten() else {
                    differences.push(format!(
                        "{}: no filed paper id for the money book",
                        photo.file
                    ));
                    continue;
                };
                match book.papers.iter().find(|paper| paper.id == id) {
                    Some(paper) => {
                        expect_eq(
                            &mut differences,
                            photo.file,
                            "book date",
                            Some(photo.date),
                            paper.date.as_deref(),
                        );
                        expect_eq(
                            &mut differences,
                            photo.file,
                            "book store",
                            Some(photo.store),
                            paper.store.as_deref(),
                        );
                        expect_eq(
                            &mut differences,
                            photo.file,
                            "book kind",
                            page_doc_kind(photo.kind),
                            paper.doc_kind.as_str(),
                        );
                        expect_eq(
                            &mut differences,
                            photo.file,
                            "book total",
                            Some(photo.total_minor),
                            paper.total_minor.as_deref(),
                        );
                        expect_eq(
                            &mut differences,
                            photo.file,
                            "book currency",
                            photo.currency,
                            paper.currency.as_deref(),
                        );
                        expect_eq(&mut differences, photo.file, "book places", 2, paper.places);
                        expect_eq(
                            &mut differences,
                            photo.file,
                            "book direction",
                            Some(photo.direction),
                            paper.money_direction,
                        );
                        book_marks[index] = Some(paper.amount_needs_check);
                        expect_eq(
                            &mut differences,
                            photo.file,
                            "book drawer",
                            Some(photo.shelf),
                            paper.drawer.as_deref(),
                        );
                        if photo.file == "05-fuel-qr-marks.jpg" {
                            expect_eq(
                                &mut differences,
                                photo.file,
                                "book item",
                                None,
                                paper.item.as_deref(),
                            );
                        }
                    }
                    None => differences.push(format!("{}: missing from book", photo.file)),
                }
            }
            Some(book)
        }
        Err(error) => {
            differences.push(format!("money book failed: {error:?}"));
            None
        }
    };

    let mut marks = vec![false; PHOTOS.len()];
    for (index, photo) in PHOTOS.iter().enumerate() {
        let mut seen: Vec<(&str, bool)> = Vec::new();
        if let Some(value) = suggested_marks[index] {
            seen.push(("suggestion", value));
        }
        if let Some(value) = record_marks[index] {
            seen.push(("saved money record", value));
        }
        if let Some(value) = book_marks[index] {
            seen.push(("money book", value));
        }
        if let Some((first_label, first_value)) = seen.first().copied() {
            marks[index] = first_value;
            for (label, value) in &seen[1..] {
                if *value != first_value {
                    differences.push(format!(
                        "{}: {label} needs check is {value}, but {first_label} is {first_value}",
                        photo.file
                    ));
                }
            }
        } else {
            differences.push(format!(
                "{}: no needs check answer from suggestion, record or book",
                photo.file
            ));
        }
    }

    let month = month_expectation(&marks, strict);
    if let Err(problems) = &month {
        for problem in problems {
            differences.push(format!("month marks: {problem}"));
        }
    }
    if let (Some(book), Ok(expected)) = (&book, &month) {
        let mut actual_checking: Vec<String> = book
            .papers
            .iter()
            .filter(|paper| paper.amount_needs_check)
            .map(|paper| photo_for_id(&ids, paper.id))
            .collect();
        actual_checking.sort();
        let mut expected_checking: Vec<String> = expected
            .checking
            .iter()
            .map(|file| (*file).to_string())
            .collect();
        expected_checking.sort();
        expect_eq(
            &mut differences,
            "money book",
            "checking list",
            expected_checking,
            actual_checking,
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
        let mut actual_counted: Vec<String> = counted
            .iter()
            .map(|paper| photo_for_id(&ids, paper.id))
            .collect();
        actual_counted.sort();
        let mut expected_counted: Vec<String> = expected
            .counted
            .iter()
            .map(|file| (*file).to_string())
            .collect();
        expected_counted.sort();
        expect_eq(
            &mut differences,
            "money book",
            "counted list",
            expected_counted,
            actual_counted,
        );

        let mut php_minor = 0i64;
        for paper in &counted {
            let name = photo_for_id(&ids, paper.id);
            if paper.currency.as_deref() != Some("PHP") {
                differences.push(format!(
                    "{name}: counted currency expected PHP, got {:?}",
                    paper.currency
                ));
            }
            if paper.money_direction != Some(MoneyDirection::Out) {
                differences.push(format!(
                    "{name}: counted direction expected Out, got {:?}",
                    paper.money_direction
                ));
            }
            if paper.amount_needs_check {
                differences.push(format!("{name}: counted paper is marked needs check"));
            }
            match paper
                .total_minor
                .as_deref()
                .and_then(|total| total.parse::<i64>().ok())
            {
                Some(total) => php_minor += total,
                None => differences.push(format!(
                    "{name}: counted paper has unusable total {:?}",
                    paper.total_minor
                )),
            }
        }
        expect_eq(
            &mut differences,
            "money book",
            "November PHP total",
            expected.php_minor,
            php_minor,
        );

        let mut actual_waiting: Vec<String> = book
            .papers
            .iter()
            .filter(|paper| paper.currency.is_none())
            .map(|paper| photo_for_id(&ids, paper.id))
            .collect();
        actual_waiting.sort();
        let mut expected_waiting: Vec<String> = expected
            .waiting
            .iter()
            .map(|file| (*file).to_string())
            .collect();
        expected_waiting.sort();
        expect_eq(
            &mut differences,
            "money book",
            "waiting list",
            expected_waiting,
            actual_waiting,
        );

        for waiting_name in &expected.waiting {
            let Some(waiting_index) = PHOTOS.iter().position(|photo| photo.file == *waiting_name)
            else {
                continue;
            };
            let photo = &PHOTOS[waiting_index];
            let Some(waiting) = book
                .papers
                .iter()
                .find(|paper| photo_for_id(&ids, paper.id) == *waiting_name)
            else {
                differences.push(format!("{waiting_name}: waiting paper missing from book"));
                continue;
            };
            expect_eq(
                &mut differences,
                waiting_name,
                "waiting store",
                Some(photo.store),
                waiting.store.as_deref(),
            );
            expect_eq(
                &mut differences,
                waiting_name,
                "waiting date",
                Some(photo.date),
                waiting.date.as_deref(),
            );
            expect_eq(
                &mut differences,
                waiting_name,
                "waiting total",
                Some(photo.total_minor),
                waiting.total_minor.as_deref(),
            );
            expect_eq(
                &mut differences,
                waiting_name,
                "waiting direction",
                Some(photo.direction),
                waiting.money_direction,
            );
            expect_eq(
                &mut differences,
                waiting_name,
                "waiting needs check",
                marks[waiting_index],
                waiting.amount_needs_check,
            );
        }
    }

    let elapsed = started.elapsed();
    if elapsed >= Duration::from_secs(180) {
        differences.push(format!(
            "photo tests should finish under 3 minutes, took {elapsed:?}"
        ));
    }
    if !differences.is_empty() {
        let mut report = String::from("receipt photo expectations failed:\n");
        for difference in &differences {
            report.push_str(&format!("- {difference}\n"));
        }
        report.push_str("\nwords Ligpit saved for each picture:\n");
        for (photo, words) in PHOTOS.iter().zip(&saved_words) {
            report.push_str(&format!(
                "\n--- {} ---\n{}\n",
                photo.file,
                words.as_deref().unwrap_or("<no saved words>")
            ));
        }
        panic!("{report}");
    }

    let expected = month.expect("month expectations passed");
    println!(
        "November PHP total={} minor ({}.{:02}) counted={} checking={} waiting={} (195.00, noCurrency) elapsed={elapsed:?} strict={strict} macos_major={major:?}",
        expected.php_minor,
        expected.php_minor / 100,
        expected.php_minor % 100,
        expected.counted.len(),
        expected.checking.len(),
        expected.waiting.len()
    );
}

fn code_check_name(check: &CodeCheck) -> String {
    match check {
        CodeCheck::NoCodes => "NoCodes".to_string(),
        CodeCheck::Codes(codes) => format!("Codes({})", codes.len()),
        CodeCheck::CouldNotCheck(error) => format!("CouldNotCheck({error:?})"),
    }
}

#[cfg(test)]
mod quick_checks {
    use super::*;

    fn marks_for(files: &[&str]) -> Vec<bool> {
        PHOTOS
            .iter()
            .map(|photo| files.contains(&photo.file))
            .collect()
    }

    #[test]
    fn no_marks_fails() {
        let marks = marks_for(&[]);
        assert!(month_expectation(&marks, false).is_err());
        assert!(month_expectation(&marks, true).is_err());
    }

    #[test]
    fn only_the_table_mark_passes_on_every_macos() {
        let marks = marks_for(&["02-supermarket-thermal-vat.jpg"]);
        for strict in [false, true] {
            let expected = month_expectation(&marks, strict).expect("02 alone is valid");
            assert_eq!(expected.checking, vec!["02-supermarket-thermal-vat.jpg"]);
            assert_eq!(expected.counted.len(), 10);
            assert_eq!(expected.waiting, vec!["12-laundry-no-currency.jpg"]);
            assert_eq!(expected.php_minor, 1_021_550);
        }
    }

    #[test]
    fn older_macos_allows_three_marks_and_recomputes_the_total() {
        let marks = marks_for(&[
            "02-supermarket-thermal-vat.jpg",
            "03-restaurant-senior-service.jpg",
            "10-cafe-wifi-password.jpg",
        ]);
        let expected =
            month_expectation(&marks, false).expect("three marks are valid on older macOS");
        assert_eq!(expected.checking.len(), 3);
        assert_eq!(expected.counted.len(), 8);
        assert_eq!(expected.php_minor, 1_021_550 - 102_960 - 24_000);
        assert!(month_expectation(&marks, true).is_err());
    }

    #[test]
    fn older_macos_rejects_four_marks() {
        let marks = marks_for(&[
            "02-supermarket-thermal-vat.jpg",
            "01-hardware-sales-invoice.jpg",
            "03-restaurant-senior-service.jpg",
            "10-cafe-wifi-password.jpg",
        ]);
        assert!(month_expectation(&marks, false).is_err());
        assert!(month_expectation(&marks, true).is_err());
    }

    #[test]
    fn wrongly_unmarked_02_fails() {
        let marks = marks_for(&[
            "03-restaurant-senior-service.jpg",
            "10-cafe-wifi-password.jpg",
            "11-carinderia-p-slip.jpg",
        ]);
        let errors = month_expectation(&marks, false).expect_err("02 must stay marked");
        assert!(
            errors
                .iter()
                .any(|error| error.contains("02-supermarket-thermal-vat.jpg")),
            "errors: {errors:?}"
        );
    }

    #[test]
    fn unreadable_or_27_and_later_macos_is_strict() {
        assert!(!strict_macos_expectations(Some(26)));
        assert!(strict_macos_expectations(Some(27)));
        assert!(strict_macos_expectations(Some(28)));
        assert!(strict_macos_expectations(None));
    }
}
