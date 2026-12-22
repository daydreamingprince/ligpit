//! Golden cases for deterministic filing suggestions. All documents,
//! names, numbers and addresses below are invented for tests.

mod common;

use chrono::NaiveDate;
use common::best_duration;
use ligpit_lib::paths::{self, ShelfKind};
use ligpit_lib::rules::{
    date_order_for_region, parse_exif_date, suggest, DateOrder, DocKind, ReminderCandidate,
    ReminderKind, ReminderSource, SuggestInput, Suggestion, MAX_TEXT_BYTES,
};
use std::time::Instant;

fn d(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).expect("test date should be valid")
}

fn today() -> NaiveDate {
    d(2026, 12, 22)
}

fn input<'a>(filename: &'a str, text: &'a str) -> SuggestInput<'a> {
    SuggestInput {
        filename,
        text,
        today: today(),
        date_order: DateOrder::Dmy,
        exif_date: None,
        modified_date: None,
    }
}

fn checked_suggest(input: SuggestInput<'_>) -> Suggestion {
    let got = suggest(input);
    if got.shelf.is_none() {
        assert!(
            got.doubtful_fields.iter().any(|field| field == "shelf"),
            "shelf None must include doubtful field shelf: {:?} (filename {})",
            got.doubtful_fields,
            got.filename
        );
    }
    got
}

#[derive(Debug, Clone)]
struct Case {
    name: &'static str,
    filename: &'static str,
    text: &'static str,
    order: DateOrder,
    exif: Option<NaiveDate>,
    modified: Option<NaiveDate>,
    want_date: NaiveDate,
    want_check: bool,
    want_alt: Option<NaiveDate>,
    want_shelf: Option<ShelfKind>,
    want_kind: DocKind,
    want_store: Option<&'static str>,
    want_item: Option<&'static str>,
    want_filename: &'static str,
    want_reminder: Option<(NaiveDate, ReminderKind, ReminderSource, bool)>,
    want_doubtful: &'static [&'static str],
}

fn base_case(name: &'static str, filename: &'static str, text: &'static str) -> Case {
    Case {
        name,
        filename,
        text,
        order: DateOrder::Dmy,
        exif: None,
        modified: None,
        want_date: today(),
        want_check: false,
        want_alt: None,
        want_shelf: None,
        want_kind: DocKind::Unknown,
        want_store: None,
        want_item: None,
        want_filename: "",
        want_reminder: None,
        want_doubtful: &[],
    }
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            want_date: d(2026, 3, 14),
            want_shelf: Some(ShelfKind::Receipts),
            want_kind: DocKind::Receipt,
            want_store: Some("Acme Hardware"),
            want_item: Some("Claw Hammer"),
            want_filename: "2026-03-14_Acme-Hardware_claw-hammer-receipt.pdf",
            ..base_case(
                "receipt_iso",
                "scan.pdf",
                "ACME HARDWARE\n\
                 OFFICIAL RECEIPT\n\
                 Receipt No. 2026-00123\n\
                 Date: 2026-03-14\n\
                 Item: Claw Hammer\n\
                 Total: ₱1,250.00\n\
                 Cashier: Ana\n\
                 Salamat po!\n",
            )
        },
        Case {
            want_date: d(2026, 3, 14),
            want_shelf: Some(ShelfKind::Bills),
            want_kind: DocKind::Bill,
            want_store: Some("Bayanihan Electric Cooperative"),
            want_item: Some("electricity"),
            want_filename: "2026-03-14_Bayanihan-Electric-Cooperative_electricity-bill.pdf",
            want_reminder: Some((
                d(2026, 4, 3),
                ReminderKind::Bill,
                ReminderSource::ExplicitDate,
                true,
            )),
            ..base_case(
                "electricity_bill",
                "bayanihan-bill.pdf",
                "Bayanihan Electric Cooperative\n\
                 ELECTRICITY BILL\n\
                 Bill Date: 14 March 2026\n\
                 Due Date: 03 April 2026\n\
                 Account No: 1234-5678-9012\n\
                 Billing Period: February 2026\n\
                 Amount Due: PHP 2,845.50\n\
                 Kuryente para sa buwan ng Pebrero.\n",
            )
        },
        Case {
            want_date: d(2026, 2, 5),
            want_shelf: Some(ShelfKind::Bills),
            want_kind: DocKind::Bill,
            want_store: Some("Tagumpay Water District"),
            want_item: Some("water"),
            want_filename: "2026-02-05_Tagumpay-Water-District_water-bill.pdf",
            want_reminder: Some((
                d(2026, 2, 20),
                ReminderKind::Bill,
                ReminderSource::ExplicitDate,
                true,
            )),
            ..base_case(
                "water_bill_filipino",
                "tagumpay-water.pdf",
                "Tagumpay Water District\n\
                 STATEMENT OF ACCOUNT\n\
                 Petsa: 5 Pebrero 2026\n\
                 Bayaran hanggang: 20 Pebrero 2026\n\
                 Total Amount Due: ₱640.00\n",
            )
        },
        Case {
            want_date: d(2026, 2, 28),
            want_shelf: Some(ShelfKind::Bills),
            want_kind: DocKind::Bill,
            want_store: Some("Anahaw Fiber Internet"),
            want_item: Some("internet"),
            want_filename: "2026-02-28_Anahaw-Fiber-Internet_internet-bill.pdf",
            want_reminder: Some((
                d(2026, 3, 15),
                ReminderKind::Bill,
                ReminderSource::ExplicitDate,
                true,
            )),
            ..base_case(
                "internet_bill",
                "anahaw-fiber.pdf",
                "Anahaw Fiber Internet\n\
                 INTERNET BILL\n\
                 Invoice Date: 2026-02-28\n\
                 Due Date: 2026-03-15\n\
                 Plan: Fiber 100\n\
                 Amount: ₱1,499.00\n",
            )
        },
        Case {
            want_date: d(2024, 1, 31),
            want_shelf: Some(ShelfKind::Warranties),
            want_kind: DocKind::Warranty,
            want_store: Some("Northstar Appliances"),
            want_item: Some("Electric Kettle"),
            want_filename: "2024-01-31_Northstar-Appliances_electric-kettle-warranty.pdf",
            want_reminder: Some((
                d(2024, 2, 29),
                ReminderKind::Warranty,
                ReminderSource::Duration,
                true,
            )),
            ..base_case(
                "warranty_month_end_duration",
                "northstar-warranty.pdf",
                "Northstar Appliances\n\
                 WARRANTY CARD\n\
                 Product: Electric Kettle\n\
                 Purchase Date: 31 January 2024\n\
                 Warranty: 1 month\n",
            )
        },
        Case {
            want_date: d(2024, 2, 29),
            want_shelf: Some(ShelfKind::Warranties),
            want_kind: DocKind::Warranty,
            want_store: Some("Northstar Appliances"),
            want_item: Some("Electric Kettle"),
            want_filename: "2024-02-29_Northstar-Appliances_electric-kettle-warranty.pdf",
            want_reminder: Some((
                d(2026, 2, 28),
                ReminderKind::Warranty,
                ReminderSource::Duration,
                true,
            )),
            ..base_case(
                "warranty_leap_day_duration",
                "northstar-warranty.pdf",
                "Northstar Appliances\n\
                 WARRANTY CARD\n\
                 Product: Electric Kettle\n\
                 Purchased: 29 February 2024\n\
                 Coverage: 24 months\n",
            )
        },
        Case {
            want_date: d(2024, 2, 29),
            want_shelf: Some(ShelfKind::Warranties),
            want_kind: DocKind::Warranty,
            want_store: Some("Northstar Appliances"),
            want_item: Some("Electric Kettle"),
            want_filename: "2024-02-29_Northstar-Appliances_electric-kettle-warranty.pdf",
            want_reminder: Some((
                d(2028, 2, 29),
                ReminderKind::Warranty,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "warranty_explicit_date_beats_duration",
                "northstar-warranty.pdf",
                "Northstar Appliances\n\
                 WARRANTY CARD\n\
                 Product: Electric Kettle\n\
                 Purchased: 29 February 2024\n\
                 Warranty: 24 months\n\
                 Warranty Ends: 29 February 2028\n",
            )
        },
        Case {
            want_date: d(2021, 5, 12),
            want_shelf: Some(ShelfKind::Ids),
            want_kind: DocKind::Id,
            want_store: Some("Department of Foreign Affairs"),
            want_item: Some("passport"),
            want_filename: "2021-05-12_Department-of-Foreign-Affairs_passport.pdf",
            want_reminder: Some((
                d(2031, 5, 11),
                ReminderKind::Id,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "passport_expiry",
                "passport-scan.pdf",
                "REPUBLIC OF THE PHILIPPINES\n\
                 Department of Foreign Affairs\n\
                 PASSPORT\n\
                 Surname: DELA CRUZ\n\
                 Given Name: JUAN\n\
                 Passport No: P1234567A\n\
                 Date of Issue: 12 May 2021\n\
                 Date of Expiry: 11 May 2031\n\
                 Date of Birth: 04 July 1990\n",
            )
        },
        Case {
            want_date: d(2024, 6, 15),
            want_shelf: Some(ShelfKind::Ids),
            want_kind: DocKind::Id,
            want_store: Some("Land Transportation Office"),
            want_item: Some("driver's license"),
            want_filename: "2024-06-15_Land-Transportation-Office_driver's-license.pdf",
            want_reminder: Some((
                d(2029, 6, 15),
                ReminderKind::Id,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "drivers_license_expiry",
                "license.pdf",
                "Land Transportation Office\n\
                 DRIVER'S LICENSE\n\
                 License No: D01-23-456789\n\
                 Date of Issue: 2024-06-15\n\
                 Valid Until: 2029-06-15\n\
                 Date of Birth: 1995-01-30\n",
            )
        },
        Case {
            want_shelf: Some(ShelfKind::Ids),
            want_kind: DocKind::Id,
            want_store: Some("Social Security System"),
            want_item: Some("UMID"),
            want_filename: "2026-12-22_Social-Security-System_umid.pdf",
            want_reminder: Some((
                d(2030, 3, 14),
                ReminderKind::Id,
                ReminderSource::ExplicitDate,
                false,
            )),
            want_doubtful: &["date"],
            ..base_case(
                "umid_expiry_only_date_falls_back",
                "umid.pdf",
                "Social Security System\n\
                 UNIFIED MULTI-PURPOSE ID\n\
                 Date of Expiry: 14 March 2030\n",
            )
        },
        Case {
            want_date: d(2026, 1, 15),
            exif: Some(d(2026, 1, 15)),
            modified: Some(d(2026, 2, 1)),
            want_shelf: Some(ShelfKind::Ids),
            want_kind: DocKind::Id,
            want_store: Some("Department of Foreign Affairs"),
            want_item: Some("passport"),
            want_filename: "2026-01-15_Department-of-Foreign-Affairs_passport.jpg",
            want_doubtful: &["date"],
            ..base_case(
                "birth_date_never_used",
                "passport-scan.jpg",
                "Department of Foreign Affairs\n\
                 PASSPORT\n\
                 Date of Birth: 04 July 1990\n",
            )
        },
        Case {
            want_date: d(2026, 2, 1),
            modified: Some(d(2026, 2, 1)),
            want_shelf: Some(ShelfKind::Ids),
            want_kind: DocKind::Id,
            want_store: Some("Department of Foreign Affairs"),
            want_item: Some("passport"),
            want_filename: "2026-02-01_Department-of-Foreign-Affairs_passport.jpg",
            want_doubtful: &["date"],
            ..base_case(
                "birth_date_in_filename_never_used",
                "birth-1990-07-04_scan.jpg",
                "Department of Foreign Affairs\n\
                 PASSPORT\n\
                 Date of Birth: 04 July 1990\n",
            )
        },
        Case {
            want_date: d(2026, 3, 18),
            want_shelf: Some(ShelfKind::Medical),
            want_kind: DocKind::Medical,
            want_store: Some("Taguig Community Clinic"),
            want_item: Some("prescription"),
            want_filename: "2026-03-18_Taguig-Community-Clinic_prescription.pdf",
            ..base_case(
                "prescription",
                "rx.pdf",
                "Taguig Community Clinic\n\
                 PRESCRIPTION\n\
                 Date: 18 March 2026\n\
                 Patient: Maria Santos\n\
                 Rx: Amoxicillin 500mg\n\
                 Take one capsule twice daily for 7 days.\n",
            )
        },
        Case {
            want_date: d(2026, 3, 19),
            want_shelf: Some(ShelfKind::Medical),
            want_kind: DocKind::Medical,
            want_store: Some("San Isidro Diagnostic Laboratory"),
            want_item: Some("lab result"),
            want_filename: "2026-03-19_San-Isidro-Diagnostic-Laboratory_lab-result.pdf",
            ..base_case(
                "lab_result",
                "lab-result.pdf",
                "San Isidro Diagnostic Laboratory\n\
                 LABORATORY RESULT\n\
                 Date of Release: 19 March 2026\n\
                 Patient: Pedro Reyes\n\
                 Complete Blood Count\n\
                 Result: within normal range\n",
            )
        },
        Case {
            want_date: d(2026, 3, 10),
            want_shelf: Some(ShelfKind::Important),
            want_kind: DocKind::Letter,
            want_store: Some("Sunrise Properties"),
            want_item: Some("tenancy letter"),
            want_filename: "2026-03-10_Sunrise-Properties_tenancy-letter.pdf",
            want_reminder: Some((
                d(2026, 4, 5),
                ReminderKind::Other,
                ReminderSource::ExplicitDate,
                true,
            )),
            ..base_case(
                "tenancy_letter",
                "rent-letter.pdf",
                "Sunrise Properties\n\
                 LETTER OF RENT INCREASE\n\
                 Dear Ms. Rivera,\n\
                 Date: 10 March 2026\n\
                 This letter gives notice that rent for your unit will increase by 5% starting 1 May 2026.\n\
                 Please pay on or before 5 April 2026.\n\
                 Sincerely,\n\
                 Management\n",
            )
        },
        Case {
            want_date: d(2026, 3, 12),
            want_shelf: Some(ShelfKind::Important),
            want_kind: DocKind::Letter,
            want_store: Some("Saint Isidro Academy"),
            want_item: Some("school letter"),
            want_filename: "2026-03-12_Saint-Isidro-Academy_school-letter.pdf",
            want_reminder: Some((
                d(2026, 4, 30),
                ReminderKind::Other,
                ReminderSource::ExplicitDate,
                true,
            )),
            ..base_case(
                "school_letter",
                "school-letter.pdf",
                "Saint Isidro Academy\n\
                 ADMISSION LETTER\n\
                 Date: 12 March 2026\n\
                 Dear Parent,\n\
                 Your child is accepted for enrollment for school year 2026-2027.\n\
                 Please settle the tuition fee on or before 30 April 2026.\n\
                 Sincerely,\n\
                 Registrar\n",
            )
        },
        Case {
            want_date: d(2026, 3, 14),
            want_shelf: Some(ShelfKind::Receipts),
            want_kind: DocKind::Receipt,
            want_store: Some("Tindahan ni Aling Nena"),
            want_item: Some("Sako ng Bigas"),
            want_filename: "2026-03-14_Tindahan-ni-Aling-Nena_sako-ng-bigas-receipt.pdf",
            ..base_case(
                "filipino_receipt",
                "resibo.pdf",
                "Tindahan ni Aling Nena\n\
                 OPISYAL NA RESIBO\n\
                 Petsa: 14 Marso 2026\n\
                 Binili: Sako ng Bigas\n\
                 Halaga: ₱2,350.00\n",
            )
        },
        Case {
            want_filename: "2026-12-22_paper.pdf",
            want_doubtful: &["date", "shelf"],
            ..base_case(
                "unknown_document",
                "scan-0042.pdf",
                "Lorem ipsum quarterly notes. Nothing here identifies a paper.\n",
            )
        },
        Case {
            want_filename: "2026-12-22_mystery.pdf",
            want_doubtful: &["date", "shelf"],
            ..base_case(
                "weak_signals_leave_shelf_unset",
                "mystery.pdf",
                "Cashier: Ana\n",
            )
        },
        Case {
            want_date: d(2026, 3, 14),
            want_filename: "2026-03-14_mixed.pdf",
            want_doubtful: &["shelf"],
            ..base_case(
                "conflicting_signals_leave_shelf_unset",
                "mixed.pdf",
                "OFFICIAL RECEIPT\nPASSPORT\nDate: 2026-03-14\nHolder: Synthetic Person\n",
            )
        },
        Case {
            want_date: d(2026, 4, 3),
            want_check: true,
            want_alt: Some(d(2026, 3, 4)),
            want_shelf: Some(ShelfKind::Receipts),
            want_kind: DocKind::Receipt,
            want_store: Some("Acme Hardware"),
            want_filename: "2026-04-03_Acme-Hardware_receipt.pdf",
            want_doubtful: &["date"],
            ..base_case(
                "ambiguous_date_dmy",
                "scan.pdf",
                "ACME HARDWARE\nSALES INVOICE\nDate: 03/04/2026\n",
            )
        },
        Case {
            order: DateOrder::Mdy,
            want_date: d(2026, 3, 4),
            want_check: true,
            want_alt: Some(d(2026, 4, 3)),
            want_shelf: Some(ShelfKind::Receipts),
            want_kind: DocKind::Receipt,
            want_store: Some("Acme Hardware"),
            want_filename: "2026-03-04_Acme-Hardware_receipt.pdf",
            want_doubtful: &["date"],
            ..base_case(
                "ambiguous_date_mdy",
                "scan.pdf",
                "ACME HARDWARE\nSALES INVOICE\nDate: 03/04/2026\n",
            )
        },
        Case {
            order: DateOrder::Mdy,
            want_date: d(2026, 4, 25),
            want_shelf: Some(ShelfKind::Receipts),
            want_kind: DocKind::Receipt,
            want_store: Some("Acme Hardware"),
            want_filename: "2026-04-25_Acme-Hardware_receipt.pdf",
            ..base_case(
                "unambiguous_numeric_date",
                "scan.pdf",
                "ACME HARDWARE\nSALES INVOICE\nDate: 25/04/2026\n",
            )
        },
        Case {
            order: DateOrder::Mdy,
            want_date: d(2026, 3, 14),
            want_shelf: Some(ShelfKind::Receipts),
            want_kind: DocKind::Receipt,
            want_store: Some("Acme Hardware"),
            want_filename: "2026-03-14_Acme-Hardware_receipt.pdf",
            ..base_case(
                "two_digit_year",
                "scan.pdf",
                "ACME HARDWARE\nSALES INVOICE\nDate: 14/03/26\n",
            )
        },
        Case {
            want_date: d(2026, 3, 14),
            want_shelf: Some(ShelfKind::Receipts),
            want_kind: DocKind::Receipt,
            want_store: Some("Acme Hardware"),
            want_filename: "2026-03-14_Acme-Hardware_receipt.pdf",
            ..base_case(
                "ocr_noise_o_for_zero",
                "scan.pdf",
                "ACME HARDWARE\nRECEIPT\nDate: 2O26-O3-14\nTime: 1O:3O\n",
            )
        },
        Case {
            want_date: d(2026, 3, 14),
            want_shelf: Some(ShelfKind::Receipts),
            want_kind: DocKind::Receipt,
            want_store: Some("Acme Hardware"),
            want_filename: "2026-03-14_Acme-Hardware_receipt.pdf",
            ..base_case(
                "filename_date_priority_never_uses_amount_as_item",
                "2026-03-14_acme-hardware_42-10.pdf",
                "ACME HARDWARE\nSALES INVOICE\nInvoice Date: 20 March 2026\nTotal: 42.10\n",
            )
        },
        Case {
            want_date: d(2026, 3, 14),
            want_shelf: Some(ShelfKind::Receipts),
            want_kind: DocKind::Receipt,
            want_store: Some("Acme Hardware"),
            want_filename: "2026-03-14_Acme-Hardware_receipt.pdf",
            want_reminder: Some((
                d(2026, 4, 4),
                ReminderKind::Other,
                ReminderSource::ExplicitDate,
                true,
            )),
            ..base_case(
                "issue_beats_due_print_birth",
                "doc.pdf",
                "ACME HARDWARE\n\
                 SALES INVOICE\n\
                 Birth Date: 1990-07-04\n\
                 Print Date: 2026-03-20\n\
                 Due Date: 2026-04-04\n\
                 Invoice Date: 2026-03-14\n",
            )
        },
        Case {
            want_date: d(2026, 3, 14),
            want_shelf: Some(ShelfKind::Bills),
            want_kind: DocKind::Bill,
            want_store: Some("Metro Power Billing"),
            want_item: Some("electricity"),
            want_filename: "2026-03-14_Metro-Power-Billing_electricity-bill.pdf",
            ..base_case(
                "sensitive_numbers_not_in_name",
                "bill.pdf",
                "METRO POWER BILLING\n\
                 ELECTRICITY BILL\n\
                 Date: 2026-03-14\n\
                 Account No: 9876-5432-1098\n\
                 Meter No: 4455667788\n\
                 Customer ID: 123456789\n",
            )
        },
        Case {
            want_shelf: Some(ShelfKind::Bills),
            want_kind: DocKind::Bill,
            want_store: Some("Acme Hardware"),
            want_filename: "2026-12-22_Acme-Hardware_bill.pdf",
            want_reminder: Some((
                d(2025, 12, 31),
                ReminderKind::Bill,
                ReminderSource::ExplicitDate,
                true,
            )),
            want_doubtful: &["date"],
            ..base_case(
                "past_due_date_still_reported_but_never_document_date",
                "notice.pdf",
                "ACME HARDWARE\nBILL\nDue Date: 2025-12-31\n",
            )
        },
        // Reviewed documents.
        Case {
            want_filename: "2026-12-22_groceries.pdf",
            want_doubtful: &["date", "shelf"],
            ..base_case(
                "review_one_everyday_bill_word_is_not_evidence",
                "groceries.pdf",
                "eggs\nmilk\ncall 0917 000 0000\npay the bill\n",
            )
        },
        Case {
            want_date: d(2022, 1, 18),
            want_shelf: Some(ShelfKind::Ids),
            want_kind: DocKind::Id,
            want_store: Some("Valley of Nowhere"),
            want_item: Some("resident pass"),
            want_filename: "2022-01-18_Valley-of-Nowhere_resident-pass.jpg",
            want_reminder: Some((
                d(2027, 1, 17),
                ReminderKind::Id,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "review_resident_pass_labels_and_values_on_separate_lines",
                "resident-pass.jpg",
                "VALLEY OF NOWHERE\n\
                 RESIDENT PASS\n\
                 Name\n\
                 Robin Sample\n\
                 Pass no.\n\
                 VN-000-000-27\n\
                 Issued Valid until\n\
                 18 Jan 2022 17 Jan 2027\n\
                 P<NWHSAMPLE<<ROBIN<<<<<<<<<<<<<\n",
            )
        },
        Case {
            want_date: d(2026, 12, 3),
            want_shelf: Some(ShelfKind::Bills),
            want_kind: DocKind::Bill,
            want_store: Some("Meridian Water"),
            want_item: Some("water"),
            want_filename: "2026-12-03_Meridian-Water_water-bill.pdf",
            want_reminder: Some((
                d(2026, 12, 29),
                ReminderKind::Bill,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "review_water_bill_amount_due_and_please_pay_by_labels_and_values",
                "meridian-water.pdf",
                "MERIDIAN WATER\n\
                 Water bill\n\
                 Issued 03 Dec 2026\n\
                 Amount due Please pay by\n\
                 $48.20 29 Dec 2026\n",
            )
        },
        Case {
            want_date: d(2026, 9, 1),
            want_shelf: Some(ShelfKind::Important),
            want_kind: DocKind::Letter,
            want_item: Some("lease agreement"),
            want_filename: "2026-09-01_lease-agreement.pdf",
            want_reminder: Some((
                d(2027, 8, 31),
                ReminderKind::Other,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "review_contract_of_lease_sentence_is_not_a_store",
                "contract-lease.pdf",
                "CONTRACT OF LEASE\n\
                 This agreement is made on the 1st day of September 2026 between A. Example and B. Sample.\n\
                 The lease expires on August 31, 2027.\n",
            )
        },
        Case {
            want_date: d(2026, 12, 3),
            want_shelf: Some(ShelfKind::Bills),
            want_kind: DocKind::Bill,
            want_store: Some("Meridian Bank"),
            want_filename: "2026-12-03_Meridian-Bank_bill.pdf",
            want_reminder: Some((
                d(2026, 12, 29),
                ReminderKind::Bill,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "review_credit_card_statement",
                "statement.pdf",
                "MERIDIAN BANK\n\
                 Credit card statement\n\
                 Statement date\n\
                 03 Dec 2026\n\
                 Payment due date\n\
                 29 Dec 2026\n\
                 Minimum amount due\n\
                 $48.20\n",
            )
        },
        Case {
            want_date: d(2026, 12, 3),
            want_store: Some("Sample Hospital"),
            want_filename: "2026-12-03_hospital-statement.pdf",
            want_reminder: Some((
                d(2026, 12, 29),
                ReminderKind::Other,
                ReminderSource::ExplicitDate,
                false,
            )),
            want_doubtful: &["shelf"],
            ..base_case(
                "review_hospital_statement_of_account_conflicts_but_keeps_due_reminder",
                "hospital-statement.pdf",
                "SAMPLE HOSPITAL\n\
                 Statement of account\n\
                 Date\n\
                 03 Dec 2026\n\
                 Due date\n\
                 29 Dec 2026\n\
                 Total amount due\n\
                 $48.20\n",
            )
        },
        Case {
            want_date: d(2026, 12, 18),
            want_shelf: Some(ShelfKind::Receipts),
            want_kind: DocKind::Receipt,
            want_store: Some("Fennel & Rye"),
            want_filename: "2026-12-18_Fennel-and-Rye_receipt.jpg",
            ..base_case(
                "review_till_receipt_without_the_word_receipt",
                "receipt.jpg",
                "FENNEL & RYE\n\
                 MARKET · 8 ORCHARD ROW\n\
                 1 Sourdough loaf 6.50\n\
                 SUBTOTAL 60.31\n\
                 TAX 3.02\n\
                 TOTAL $63.33\n\
                 CARD ****0000 APPROVED\n\
                 18/12/2026   17:42   TILL 3\n\
                 thank you, see you soon\n",
            )
        },
        Case {
            want_date: d(2026, 3, 4),
            want_check: true,
            want_alt: Some(d(2026, 4, 3)),
            want_shelf: Some(ShelfKind::Warranties),
            want_kind: DocKind::Warranty,
            want_store: Some("Harbourside"),
            want_item: Some("hedge trimmer"),
            want_filename: "2026-03-04_Harbourside_hedge-trimmer-warranty.pdf",
            want_reminder: Some((
                d(2028, 3, 4),
                ReminderKind::Warranty,
                ReminderSource::ExplicitDate,
                false,
            )),
            want_doubtful: &["date"],
            ..base_case(
                "review_harbourside_warranty_product_line_and_title_case",
                "warranty.pdf",
                "HARBOURSIDE\n\
                 Home & Garden Supply · 14 Quay Lane, Port Ellery\n\
                 Warranty Card\n\
                 24 months, parts and labour\n\
                 Product Cordless hedge trimmer, 40 V\n\
                 Model HT-40C / 520 mm\n\
                 Serial no. HB26-004417-K\n\
                 Bought 04.03.2026\n\
                 Covered until 04.03.2028\n\
                 Paid $ 189.00\n",
            )
        },
        Case {
            want_date: d(2026, 12, 20),
            modified: Some(d(2026, 12, 20)),
            want_shelf: Some(ShelfKind::Important),
            want_kind: DocKind::Letter,
            want_item: Some("birth certificate"),
            want_filename: "2026-12-20_birth-certificate.pdf",
            want_doubtful: &["date"],
            ..base_case(
                "review_certificate_of_live_birth_birth_date_ignored",
                "birth-certificate.pdf",
                "REPUBLIC OF THE PHILIPPINES\n\
                 CERTIFICATE OF LIVE BIRTH\n\
                 Name: Baby Sample\n\
                 Date of Birth: 12 April 2026\n\
                 Place of Birth: Sample City\n",
            )
        },
        Case {
            want_date: d(2026, 5, 1),
            want_shelf: Some(ShelfKind::Important),
            want_kind: DocKind::Letter,
            want_store: Some("Registrar Office"),
            want_item: Some("diploma"),
            want_filename: "2026-05-01_Registrar-Office_diploma.pdf",
            ..base_case(
                "review_diploma_is_important",
                "diploma.pdf",
                "Registrar Office\n\
                 DIPLOMA\n\
                 Date: 01 May 2026\n\
                 This certifies completion of studies.\n",
            )
        },
        Case {
            want_date: d(2026, 6, 15),
            want_shelf: Some(ShelfKind::Important),
            want_kind: DocKind::Letter,
            want_item: Some("land title"),
            want_filename: "2026-06-15_land-title.pdf",
            ..base_case(
                "review_land_title_is_important",
                "title.pdf",
                "REPUBLIC OF THE PHILIPPINES\n\
                 LAND TITLE\n\
                 Transfer Certificate of Title\n\
                 Issued: 15 June 2026\n",
            )
        },
        Case {
            want_date: d(2026, 7, 8),
            want_shelf: Some(ShelfKind::Important),
            want_kind: DocKind::Letter,
            want_item: Some("marriage certificate"),
            want_filename: "2026-07-08_marriage-certificate.pdf",
            ..base_case(
                "review_marriage_certificate_is_important",
                "marriage.pdf",
                "REPUBLIC OF THE PHILIPPINES\n\
                 MARRIAGE CERTIFICATE\n\
                 Date Registered: 08 July 2026\n",
            )
        },
    ]
}

fn varied_cases() -> Vec<Case> {
    vec![
        Case {
            want_date: d(2026, 12, 5),
            want_shelf: Some(ShelfKind::Receipts),
            want_kind: DocKind::Receipt,
            want_store: Some("Meridian Drugstore"),
            want_item: Some("Vitamin C 500mg"),
            want_filename: "2026-12-05_Meridian-Drugstore_vitamin-c-500mg-receipt.jpg",
            ..base_case(
                "varied_pharmacy_receipt_filipino",
                "resibo.jpg",
                "MERIDIAN DRUGSTORE\n\
                 OPISYAL NA RESIBO\n\
                 Petsa: 05 Disyembre 2026\n\
                 Binili: Vitamin C 500mg\n\
                 Halaga: ₱320.00\n\
                 Salamat po!\n",
            )
        },
        Case {
            want_date: d(2026, 10, 31),
            want_shelf: Some(ShelfKind::Bills),
            want_kind: DocKind::Bill,
            want_store: Some("Northstar Bank"),
            want_filename: "2026-10-31_Northstar-Bank_bill.pdf",
            ..base_case(
                "varied_bank_statement",
                "statement-nov.pdf",
                "Northstar Bank\n\
                 Bank statement\n\
                 Statement date\n\
                 31 October 2026\n\
                 Closing balance\n\
                 $1,204.50\n",
            )
        },
        Case {
            want_date: d(2026, 11, 11),
            want_shelf: Some(ShelfKind::Important),
            want_kind: DocKind::Letter,
            want_store: Some("Barangay San Roque"),
            want_item: Some("notice"),
            want_filename: "2026-11-11_Barangay-San-Roque_notice.pdf",
            want_reminder: Some((
                d(2027, 5, 11),
                ReminderKind::Other,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "varied_barangay_clearance",
                "clearance.pdf",
                "BARANGAY SAN ROQUE\n\
                 BARANGAY CLEARANCE\n\
                 Date Issued: 11 November 2026\n\
                 Valid until: 11 May 2027\n",
            )
        },
        Case {
            want_date: d(2026, 12, 9),
            want_shelf: Some(ShelfKind::Medical),
            want_kind: DocKind::Medical,
            want_store: Some("Juniper Street Clinic"),
            want_item: Some("medical certificate"),
            want_filename: "2026-12-09_Juniper-Street-Clinic_medical-certificate.pdf",
            ..base_case(
                "varied_medical_certificate",
                "medcert.pdf",
                "Juniper Street Clinic\n\
                 MEDICAL CERTIFICATE\n\
                 Patient: R. Sample\n\
                 Date: 09 December 2026\n\
                 This certifies that the patient was seen today.\n",
            )
        },
        Case {
            want_date: d(2026, 12, 2),
            want_shelf: Some(ShelfKind::Receipts),
            want_kind: DocKind::Receipt,
            want_store: Some("Mabuhay Design Studio"),
            want_item: Some("Logo design"),
            want_filename: "2026-12-02_Mabuhay-Design-Studio_logo-design-receipt.pdf",
            ..base_case(
                "varied_sales_invoice",
                "invoice.pdf",
                "MABUHAY DESIGN STUDIO\n\
                 SALES INVOICE\n\
                 Invoice Date: 02 December 2026\n\
                 Description: Logo design\n\
                 Amount Due: ₱4,500.00\n",
            )
        },
        Case {
            want_date: d(2026, 12, 1),
            want_shelf: Some(ShelfKind::Important),
            want_kind: DocKind::Letter,
            want_store: Some("Sunrise Properties"),
            want_item: Some("tenancy letter"),
            want_filename: "2026-12-01_Sunrise-Properties_tenancy-letter.pdf",
            want_reminder: Some((
                d(2027, 12, 31),
                ReminderKind::Other,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "varied_kontrata_sa_upahan",
                "kontrata.pdf",
                "Sunrise Properties\n\
                 KONTRATA SA UPAHAN\n\
                 Petsa: 01 Disyembre 2026\n\
                 Ang upa ay mag-eexpire sa 31 Disyembre 2027.\n",
            )
        },
        Case {
            want_date: d(2026, 12, 30),
            want_shelf: Some(ShelfKind::Warranties),
            want_kind: DocKind::Warranty,
            want_store: Some("Harbourside"),
            want_item: Some("Cordless drill"),
            want_filename: "2026-12-30_Harbourside_cordless-drill-warranty.pdf",
            want_reminder: Some((
                d(2027, 3, 30),
                ReminderKind::Warranty,
                ReminderSource::Duration,
                false,
            )),
            ..base_case(
                "varied_short_warranty_days",
                "drill-warranty.pdf",
                "Harbourside\n\
                 Warranty Card\n\
                 Product: Cordless drill, 20 V\n\
                 Bought: 30 December 2026\n\
                 Coverage: 90 days\n",
            )
        },
        Case {
            want_date: d(2026, 11, 20),
            want_shelf: Some(ShelfKind::Ids),
            want_kind: DocKind::Id,
            want_store: Some("Department of Foreign Affairs"),
            want_item: Some("passport"),
            want_filename: "2026-11-20_Department-of-Foreign-Affairs_passport.jpg",
            want_reminder: Some((
                d(2036, 11, 19),
                ReminderKind::Id,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "varied_passport_filipino_dates",
                "pasaporte.jpg",
                "REPUBLIC OF THE PHILIPPINES\n\
                 Department of Foreign Affairs\n\
                 PASAPORTE\n\
                 Petsa ng paglabas: 20 Nobyembre 2026\n\
                 Mag-eexpire sa: 19 Nobyembre 2036\n",
            )
        },
        Case {
            want_date: d(2020, 3, 10),
            want_shelf: Some(ShelfKind::Important),
            want_kind: DocKind::Letter,
            want_item: Some("birth certificate"),
            want_filename: "2020-03-10_birth-certificate.pdf",
            ..base_case(
                "varied_birth_certificate_with_registration_date",
                "birth.pdf",
                "REPUBLIC OF THE PHILIPPINES\n\
                 CERTIFICATE OF LIVE BIRTH\n\
                 Name: Sample Child\n\
                 Date of Birth: 03 March 2020\n\
                 Date Registered: 10 March 2020\n",
            )
        },
        Case {
            want_date: d(2026, 12, 1),
            want_shelf: Some(ShelfKind::Important),
            want_kind: DocKind::Letter,
            want_store: Some("Meridian Insurance"),
            want_item: Some("insurance policy"),
            want_filename: "2026-12-01_Meridian-Insurance_insurance-policy.pdf",
            want_reminder: Some((
                d(2027, 12, 1),
                ReminderKind::Other,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "varied_insurance_policy",
                "policy.pdf",
                "MERIDIAN INSURANCE\n\
                 INSURANCE POLICY\n\
                 Policy No. MP-2026-0091\n\
                 Policy Schedule\n\
                 Issued: 01 December 2026\n\
                 Expires: 01 December 2027\n",
            )
        },
        Case {
            want_date: d(2026, 12, 14),
            want_shelf: Some(ShelfKind::Medical),
            want_kind: DocKind::Medical,
            want_store: Some("San Isidro Diagnostic Laboratory"),
            want_item: Some("lab result"),
            want_filename: "2026-12-14_San-Isidro-Diagnostic-Laboratory_lab-result.jpg",
            ..base_case(
                "varied_lab_result_filipino",
                "lab.jpg",
                "San Isidro Diagnostic Laboratory\n\
                 ULAT NG LABORATORYO\n\
                 Petsa: 14 Disyembre 2026\n\
                 Pasyente: Sample Patient\n\
                 Urinalysis: normal\n",
            )
        },
        Case {
            want_date: d(2026, 12, 15),
            want_shelf: Some(ShelfKind::Important),
            want_kind: DocKind::Letter,
            want_store: Some("BIR"),
            want_item: Some("notice"),
            want_filename: "2026-12-15_BIR_notice.pdf",
            want_reminder: Some((
                d(2027, 1, 15),
                ReminderKind::Other,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "varied_bir_notice_of_assessment",
                "letter.pdf",
                "BIR\n\
                 NOTICE OF ASSESSMENT\n\
                 Date: 15 December 2026\n\
                 Please pay on or before 15 January 2027.\n",
            )
        },
    ]
}

impl Case {
    fn run(&self) -> Suggestion {
        checked_suggest(SuggestInput {
            filename: self.filename,
            text: self.text,
            today: today(),
            date_order: self.order,
            exif_date: self.exif,
            modified_date: self.modified,
        })
    }
}

#[test]
fn every_test_document_matches_expected_suggestion() {
    for case in cases() {
        let got = case.run();
        assert_eq!(got.date, case.want_date, "{}: date", case.name);
        assert_eq!(
            got.date_needs_check, case.want_check,
            "{}: check",
            case.name
        );
        assert_eq!(got.alt_date, case.want_alt, "{}: alt date", case.name);
        assert_eq!(got.shelf, case.want_shelf, "{}: shelf", case.name);
        assert_eq!(got.doc_kind, case.want_kind, "{}: kind", case.name);
        assert_eq!(
            got.store.as_deref(),
            case.want_store,
            "{}: store",
            case.name
        );
        assert_eq!(got.item.as_deref(), case.want_item, "{}: item", case.name);
        assert_eq!(got.filename, case.want_filename, "{}: filename", case.name);
        let got_reminder = got
            .reminder
            .as_ref()
            .map(|r| (r.date, r.kind, r.source, r.is_past));
        assert_eq!(got_reminder, case.want_reminder, "{}: reminder", case.name);
        for field in case.want_doubtful {
            assert!(
                got.doubtful_fields.iter().any(|f| f == field),
                "{}: doubtful fields {:?} should include {field}",
                case.name,
                got.doubtful_fields
            );
        }
        for forbidden in ["document", "Document"] {
            assert!(
                !got.filename.contains(forbidden),
                "{}: filename must not contain {forbidden}",
                case.name
            );
        }
        assert_eq!(
            paths::sanitize_component(&got.filename),
            got.filename,
            "{}: filename must already be sanitized",
            case.name
        );
    }
}

#[test]
fn every_varied_document_matches_expected_suggestion() {
    let mut failures: Vec<String> = Vec::new();
    for case in varied_cases() {
        let got = case.run();
        if got.date != case.want_date {
            failures.push(format!(
                "{}: date {:?} != {:?}",
                case.name, got.date, case.want_date
            ));
        }
        if got.date_needs_check != case.want_check {
            failures.push(format!(
                "{}: check {} != {}",
                case.name, got.date_needs_check, case.want_check
            ));
        }
        if got.alt_date != case.want_alt {
            failures.push(format!(
                "{}: alt {:?} != {:?}",
                case.name, got.alt_date, case.want_alt
            ));
        }
        if got.shelf != case.want_shelf {
            failures.push(format!(
                "{}: shelf {:?} != {:?}",
                case.name, got.shelf, case.want_shelf
            ));
        }
        if got.doc_kind != case.want_kind {
            failures.push(format!(
                "{}: kind {:?} != {:?}",
                case.name, got.doc_kind, case.want_kind
            ));
        }
        if got.store.as_deref() != case.want_store {
            failures.push(format!(
                "{}: store {:?} != {:?}",
                case.name, got.store, case.want_store
            ));
        }
        if got.item.as_deref() != case.want_item {
            failures.push(format!(
                "{}: item {:?} != {:?}",
                case.name, got.item, case.want_item
            ));
        }
        if got.filename != case.want_filename {
            failures.push(format!(
                "{}: filename {:?} != {:?}",
                case.name, got.filename, case.want_filename
            ));
        }
        let got_reminder = got
            .reminder
            .as_ref()
            .map(|r| (r.date, r.kind, r.source, r.is_past));
        if got_reminder != case.want_reminder {
            failures.push(format!(
                "{}: reminder {:?} != {:?}",
                case.name, got_reminder, case.want_reminder
            ));
        }
        for field in case.want_doubtful {
            if !got.doubtful_fields.iter().any(|f| f == field) {
                failures.push(format!(
                    "{}: doubtful {:?} missing {field}",
                    case.name, got.doubtful_fields
                ));
            }
        }
        if paths::sanitize_component(&got.filename) != got.filename {
            failures.push(format!(
                "{}: filename not sanitized {:?}",
                case.name, got.filename
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "varied failures:\n{}",
        failures.join("\n")
    );
}
#[test]
fn report_table_of_test_documents() {
    println!("| Document | Date | Check | Drawer | Kind | Name | Reminder |");
    println!("| --- | --- | --- | --- | --- | --- | --- |");
    for case in cases().into_iter().chain(varied_cases()) {
        let got = case.run();
        let shelf = got
            .shelf
            .map(|s| s.folder_name().to_string())
            .unwrap_or_else(|| "none".to_string());
        let reminder = match &got.reminder {
            Some(r) => format!(
                "{} ({:?}, {:?}, past={})",
                r.date, r.kind, r.source, r.is_past
            ),
            None => "none".to_string(),
        };
        println!(
            "| {} | {} | {} | {} | {:?} | {} | {} |",
            case.name, got.date, got.date_needs_check, shelf, got.doc_kind, got.filename, reminder
        );
    }
}

#[test]
fn suggestion_is_deterministic_on_repeated_calls() {
    let case = cases()
        .into_iter()
        .find(|case| case.name == "electricity_bill")
        .expect("electricity case should exist");
    let first = case.run();
    let second = case.run();
    assert_eq!(first, second);
}

#[test]
fn date_order_for_region_uses_known_regions_and_defaults_to_dmy() {
    assert_eq!(date_order_for_region(Some("US")), DateOrder::Mdy);
    assert_eq!(date_order_for_region(Some("PH")), DateOrder::Mdy);
    assert_eq!(date_order_for_region(Some("GB")), DateOrder::Dmy);
    assert_eq!(date_order_for_region(Some("DE")), DateOrder::Dmy);
    assert_eq!(date_order_for_region(Some("AU")), DateOrder::Dmy);
    assert_eq!(date_order_for_region(None), DateOrder::Dmy);
}

#[test]
fn exif_timestamp_parser_accepts_camera_format_and_rejects_bad_dates() {
    assert_eq!(parse_exif_date("2026:02:20 14:30:00"), Some(d(2026, 2, 20)));
    assert_eq!(parse_exif_date("2026:02:20"), Some(d(2026, 2, 20)));
    assert_eq!(parse_exif_date("2026-02-20"), Some(d(2026, 2, 20)));
    assert_eq!(parse_exif_date("2025:02:29 10:00:00"), None);
    assert_eq!(parse_exif_date("not a date"), None);
    assert_eq!(parse_exif_date(""), None);
}

#[test]
fn month_name_dates_cover_english_filipino_ordinals_and_ocr_noise() {
    for (text, want) in [
        ("Date: 14 March 2026", d(2026, 3, 14)),
        ("Date: March 14, 2026", d(2026, 3, 14)),
        ("Date: 14 Mar 2026", d(2026, 3, 14)),
        ("Date: 14th of March 2026", d(2026, 3, 14)),
        ("Date: March 14th, 2026", d(2026, 3, 14)),
        ("Date: 1st day of September 2026", d(2026, 9, 1)),
        ("Petsa: 14 Marso 2026", d(2026, 3, 14)),
        ("Petsa: Marso 14, 2026", d(2026, 3, 14)),
        ("Petsa: ika-14 ng Marso, 2026", d(2026, 3, 14)),
        ("Petsa: 14 ng Marso 2026", d(2026, 3, 14)),
        ("Date: 14 Mar 2O26", d(2026, 3, 14)),
        ("Date: Disyembre 31, 2026", d(2026, 12, 31)),
    ] {
        let text = format!("ACME HARDWARE\nSALES INVOICE\n{text}\n");
        let got = checked_suggest(input("scan.pdf", &text));
        assert_eq!(got.date, want, "text: {text}");
        assert!(
            !got.date_needs_check,
            "unambiguous date should not be flagged: {text}"
        );
    }
}

#[test]
fn impossible_dates_are_rejected_and_fall_back_to_today_with_date_doubtful() {
    let text = "ACME HARDWARE\nSALES INVOICE\n\
                Printed: 31/02/2026\n\
                Reviewed: 29/02/2025\n\
                Checked: 2026-04-31\n\
                Filed: 13/13/2026\n\
                Thing: 00/00/2026\n";
    let got = checked_suggest(input("scan.pdf", text));
    assert_eq!(got.date, today());
    assert!(!got.date_needs_check);
    assert!(got.doubtful_fields.iter().any(|field| field == "date"));
    assert_eq!(got.reminder, None);

    let leap = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nSALES INVOICE\nDate: 29/02/2024\n",
    ));
    assert_eq!(leap.date, d(2024, 2, 29));
    assert!(!leap.date_needs_check);
    assert!(!leap.doubtful_fields.iter().any(|field| field == "date"));
}

#[test]
fn phone_account_amount_time_and_serial_numbers_are_not_dates() {
    let text = "ACME HARDWARE\nOFFICIAL RECEIPT\n\
                Phone: 0917-123-4567\n\
                Account No: 1234-5678-9012\n\
                Time: 10:30:45\n\
                Serial No: 2026-04-15-001\n\
                Reference: 12-04-2026\n\
                Amount: 03/04/2026\n\
                Date: 2026-03-14\n";
    let got = checked_suggest(input("scan.pdf", text));
    assert_eq!(got.date, d(2026, 3, 14));
    assert_eq!(got.reminder, None);

    let only_numbers = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nOFFICIAL RECEIPT\n\
         Phone: 0917-123-4567\n\
         Account No: 1234-5678-9012\n\
         Time: 10:30:45\n\
         Serial No: 2026-04-15-001\n\
         Amount: 03/04/2026\n",
    ));
    assert_eq!(only_numbers.date, today());
    assert!(only_numbers
        .doubtful_fields
        .iter()
        .any(|field| field == "date"));
}

#[test]
fn fallback_order_is_exif_then_modified_then_today_and_marks_date_doubtful() {
    let text = "Lorem ipsum notes with no dates at all.\n";
    let exif = checked_suggest(SuggestInput {
        filename: "IMG_0042.jpg",
        text,
        today: today(),
        date_order: DateOrder::Dmy,
        exif_date: Some(d(2026, 2, 20)),
        modified_date: Some(d(2026, 3, 1)),
    });
    assert_eq!(exif.date, d(2026, 2, 20));
    assert!(exif.doubtful_fields.iter().any(|field| field == "date"));
    assert!(!exif.date_needs_check);

    let modified = checked_suggest(SuggestInput {
        filename: "IMG_0042.jpg",
        text,
        today: today(),
        date_order: DateOrder::Dmy,
        exif_date: None,
        modified_date: Some(d(2026, 3, 1)),
    });
    assert_eq!(modified.date, d(2026, 3, 1));
    assert!(modified.doubtful_fields.iter().any(|field| field == "date"));

    let fallback_today = checked_suggest(input("IMG_0042.jpg", text));
    assert_eq!(fallback_today.date, today());
    assert!(fallback_today
        .doubtful_fields
        .iter()
        .any(|field| field == "date"));
    assert!(!fallback_today.date_needs_check);

    let filename_found = checked_suggest(input("2026-03-14_scan.pdf", text));
    assert_eq!(filename_found.date, d(2026, 3, 14));
    assert!(!filename_found
        .doubtful_fields
        .iter()
        .any(|field| field == "date"));
}

#[test]
fn compact_filename_date_is_read_but_not_compact_text_numbers() {
    let compact_name = checked_suggest(input(
        "IMG_20260314_183000.jpg",
        "ACME HARDWARE\nRECEIPT\nTotal: 42.10\n",
    ));
    assert_eq!(compact_name.date, d(2026, 3, 14));

    let compact_text = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nRECEIPT\nSerial: 20260314\nTotal: 42.10\n",
    ));
    assert_eq!(compact_text.date, today());
}

#[test]
fn sensitive_numbers_never_reach_store_item_or_filename() {
    let got = checked_suggest(input(
        "bill.pdf",
        "METRO POWER BILLING\n\
         ELECTRICITY BILL\n\
         Date: 2026-03-14\n\
         Merchant: Juan Store 123456789012\n\
         Account No: 9876-5432-1098\n\
         Meter No: 4455667788\n\
         Customer ID: 123456789\n",
    ));
    assert_eq!(got.store.as_deref(), Some("Juan Store"));
    assert_eq!(got.filename, "2026-03-14_Juan-Store_electricity-bill.pdf");
    for secret in [
        "123456789012",
        "9876",
        "5432",
        "1098",
        "4455667788",
        "123456789",
    ] {
        assert!(!got.filename.contains(secret), "filename leaked {secret}");
        assert!(
            !got.store.as_deref().unwrap_or("").contains(secret),
            "store leaked {secret}"
        );
        assert!(
            !got.item.as_deref().unwrap_or("").contains(secret),
            "item leaked {secret}"
        );
    }

    let passport = checked_suggest(input(
        "id.pdf",
        "REPUBLIC OF THE PHILIPPINES\n\
         Department of Foreign Affairs\n\
         PASSPORT\n\
         Passport No: P1234567A\n\
         Date of Issue: 2021-05-12\n\
         Date of Expiry: 2031-05-11\n",
    ));
    assert_eq!(
        passport.filename,
        "2021-05-12_Department-of-Foreign-Affairs_passport.pdf"
    );
    assert!(!passport.filename.contains("P1234567A"));
}

#[test]
fn huge_text_is_capped_and_processed_quickly() {
    let filler = "lorem ipsum dolor sit amet 0123456789 / - . O0O0 \n";
    let repeated = filler.repeat(MAX_TEXT_BYTES / filler.len() + 1);
    let at_cap = &repeated[..MAX_TEXT_BYTES];
    let mut past_cap = String::with_capacity(MAX_TEXT_BYTES * 4 + 32);
    for _ in 0..4 {
        past_cap.push_str(at_cap);
    }
    past_cap.push_str("\nDate: 2026-03-14\n");
    assert_eq!(at_cap.len(), MAX_TEXT_BYTES);
    assert!(past_cap.len() > MAX_TEXT_BYTES * 4);

    let small = best_duration(5, "rules at the text cap", || {
        let started = Instant::now();
        let got = checked_suggest(input("huge.pdf", at_cap));
        let elapsed = started.elapsed();
        assert_eq!(got.date, today());
        elapsed
    });
    let large = best_duration(5, "rules past the text cap", || {
        let started = Instant::now();
        let got = checked_suggest(input("huge.pdf", &past_cap));
        let elapsed = started.elapsed();
        assert_eq!(
            got.date,
            today(),
            "date past the examined cap must be ignored"
        );
        elapsed
    });
    let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-9);
    eprintln!(
        "capped text growth: {} bytes {small:?}, {} bytes {large:?} ({ratio:.2}x)",
        at_cap.len(),
        past_cap.len()
    );
    assert!(
        ratio < 2.5,
        "text past the cap must cost about the same as text at the cap: at cap took {small:?}, past cap took {large:?} ({ratio:.1}x)"
    );

    let mut near_cap = "ACME HARDWARE\nOFFICIAL RECEIPT\n".to_string();
    near_cap.push_str(&"x".repeat(MAX_TEXT_BYTES));
    near_cap.push_str("\nDate: 2026-03-14\n");
    let got_cap = checked_suggest(input("huge.pdf", &near_cap));
    assert_eq!(got_cap.date, today());
}

#[test]
fn unusual_unicode_does_not_panic_and_keeps_a_safe_filename() {
    let filename = "résumé-2026-03-14-👩🏽‍💻-\u{202e}فpdf\u{200b}.pdf";
    let text = "\u{0}\u{feff}ACME HARDWARE\u{200b}\n\
                OFFICIAL RECEIPT\n\
                Date: 2026-03-14\n\
                Item: café \u{0301} 42 ™ \u{202e} reversed\n\
                Total: ₱1,250.00\n";
    let got = checked_suggest(input(filename, text));
    assert_eq!(got.date, d(2026, 3, 14));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(
        paths::sanitize_component(&got.filename),
        got.filename,
        "filename must already be sanitized"
    );
    assert!(got.filename.ends_with(".pdf"));

    let long_unicode = format!(
        "ACME HARDWARE\nOFFICIAL RECEIPT\nDate: 2026-03-14\nItem: {}\n",
        "漢".repeat(500)
    );
    let got_long = checked_suggest(input("scan.pdf", &long_unicode));
    assert_eq!(
        paths::sanitize_component(&got_long.filename),
        got_long.filename
    );
    assert!(got_long.filename.encode_utf16().count() <= 120);
    assert!(got_long.filename.len() <= 255);
}

#[test]
fn filipino_and_english_keywords_cover_real_paper_kinds() {
    let cases = [
        ("opisyal na resibo", ShelfKind::Receipts, DocKind::Receipt),
        ("warranty card", ShelfKind::Warranties, DocKind::Warranty),
        ("electricity bill", ShelfKind::Bills, DocKind::Bill),
        ("driver's license", ShelfKind::Ids, DocKind::Id),
        ("prescription", ShelfKind::Medical, DocKind::Medical),
        ("school letter", ShelfKind::Important, DocKind::Letter),
    ];
    for (phrase, shelf, kind) in cases {
        let text = format!("ACME HARDWARE\n{phrase}\nDate: 2026-03-14\n");
        let got = checked_suggest(input("scan.pdf", &text));
        assert_eq!(got.shelf, Some(shelf), "phrase: {phrase}");
        assert_eq!(got.doc_kind, kind, "phrase: {phrase}");
    }
}

#[test]
fn reminder_candidate_fields_expose_a_past_flag() {
    let got = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nBILL\nDue Date: 2025-12-31\n",
    ));
    let reminder: &ReminderCandidate = got.reminder.as_ref().expect("reminder should be found");
    assert_eq!(reminder.date, d(2025, 12, 31));
    assert!(reminder.is_past);
    assert_eq!(reminder.kind, ReminderKind::Bill);
    assert_eq!(reminder.source, ReminderSource::ExplicitDate);
}

#[test]
fn filename_ambiguous_date_uses_injected_order_and_alt_date() {
    let dmy = checked_suggest(input(
        "03-04-2026_invoice.pdf",
        "ACME HARDWARE\nSALES INVOICE\n",
    ));
    assert_eq!(dmy.date, d(2026, 4, 3));
    assert!(dmy.date_needs_check);
    assert_eq!(dmy.alt_date, Some(d(2026, 3, 4)));
    assert!(dmy.doubtful_fields.iter().any(|field| field == "date"));

    let mdy = checked_suggest(SuggestInput {
        filename: "03-04-2026_invoice.pdf",
        text: "ACME HARDWARE\nSALES INVOICE\n",
        today: today(),
        date_order: DateOrder::Mdy,
        exif_date: None,
        modified_date: None,
    });
    assert_eq!(mdy.date, d(2026, 3, 4));
    assert!(mdy.date_needs_check);
    assert_eq!(mdy.alt_date, Some(d(2026, 4, 3)));
}

#[test]
fn iso_datetime_dot_dates_and_month_abbreviations_are_understood() {
    let iso_datetime = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nRECEIPT\nIssued: 2026-03-14T10:22:01\n",
    ));
    assert_eq!(iso_datetime.date, d(2026, 3, 14));

    let dotted = checked_suggest(SuggestInput {
        filename: "scan.pdf",
        text: "ACME HARDWARE\nSALES INVOICE\nDate: 03.04.2026\n",
        today: today(),
        date_order: DateOrder::Dmy,
        exif_date: None,
        modified_date: None,
    });
    assert_eq!(dotted.date, d(2026, 4, 3));
    assert!(dotted.date_needs_check);
    assert_eq!(dotted.alt_date, Some(d(2026, 3, 4)));

    for (raw, want) in [
        ("Sept. 14, 2026", d(2026, 9, 14)),
        ("14 Sept 2026", d(2026, 9, 14)),
        ("Enero 5, 2026", d(2026, 1, 5)),
        ("5 ng Enero 2026", d(2026, 1, 5)),
        ("14 Mayo 2026", d(2026, 5, 14)),
        ("Marso 14, 2026", d(2026, 3, 14)),
        ("14 Mar 26", d(2026, 3, 14)),
    ] {
        let text = format!("ACME HARDWARE\nSALES INVOICE\nDate: {raw}\n");
        let got = checked_suggest(input("scan.pdf", &text));
        assert_eq!(got.date, want, "raw date: {raw}");
        assert!(
            !got.date_needs_check,
            "raw date should be unambiguous: {raw}"
        );
    }

    let mismatched_separators = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nSALES INVOICE\nDate: 03/04-2026\n",
    ));
    assert_eq!(mismatched_separators.date, today());
}

#[test]
fn clock_times_and_serial_numbers_do_not_become_dates() {
    let dot_time = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nRECEIPT\nLogged at 10.30.45 am\n",
    ));
    assert_eq!(
        dot_time.date,
        today(),
        "a dotted clock time must not be read as a date"
    );

    let serial = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nOFFICIAL RECEIPT\nSN 2026-03-14-001\nDate: 2026-03-15\n",
    ));
    assert_eq!(serial.date, d(2026, 3, 15));

    let time_only = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nRECEIPT\nTime: 10.30.45\n",
    ));
    assert_eq!(time_only.date, today());
}

#[test]
fn conflicting_explicit_issue_dates_are_flagged_with_alt_date() {
    let got = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nSALES INVOICE\nInvoice Date: 2026-03-14\nIssued: 2026-03-15\n",
    ));
    assert_eq!(got.date, d(2026, 3, 14));
    assert!(got.date_needs_check);
    assert_eq!(got.alt_date, Some(d(2026, 3, 15)));
    assert!(got.doubtful_fields.iter().any(|field| field == "date"));
}

#[test]
fn multiple_store_or_item_labels_are_flagged_doubtful() {
    let store_conflict = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nOFFICIAL RECEIPT\nMerchant: Alpha Shop\nMerchant: Beta Shop\nDate: 2026-03-14\n",
    ));
    assert_eq!(store_conflict.store.as_deref(), Some("Alpha Shop"));
    assert!(store_conflict
        .doubtful_fields
        .iter()
        .any(|field| field == "store"));

    let item_conflict = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nOFFICIAL RECEIPT\nItem: Hammer\nItem: Saw\nDate: 2026-03-14\n",
    ));
    assert_eq!(item_conflict.item.as_deref(), Some("Hammer"));
    assert!(item_conflict
        .doubtful_fields
        .iter()
        .any(|field| field == "item"));
}

#[test]
fn duration_reminders_cover_years_hyphens_words_and_filipino() {
    for (purchase_line, duration_line, want) in [
        (
            "Purchased: 29 February 2024",
            "Warranty: 2 years",
            d(2026, 2, 28),
        ),
        (
            "Purchased: 2026-01-31",
            "Warranty: 24-month coverage",
            d(2028, 1, 31),
        ),
        (
            "Purchased: 2026-03-14",
            "Coverage: two years",
            d(2028, 3, 14),
        ),
        (
            "Purchased: 2026-03-14",
            "Garantiya: 24 na buwan",
            d(2028, 3, 14),
        ),
    ] {
        let text = format!(
            "Northstar Appliances\nWARRANTY CARD\nProduct: Electric Kettle\n{purchase_line}\n{duration_line}\n"
        );
        let got = checked_suggest(input("warranty.pdf", &text));
        let reminder = got.reminder.expect("duration should produce a reminder");
        assert_eq!(reminder.date, want, "duration line: {duration_line}");
        assert_eq!(reminder.kind, ReminderKind::Warranty);
        assert_eq!(reminder.source, ReminderSource::Duration);
    }
}

#[test]
fn filipino_expiry_wording_produces_an_explicit_reminder() {
    let got = checked_suggest(input(
        "warranty.pdf",
        "Northstar Appliances\nWARRANTY CARD\nProduct: Electric Kettle\n\
         Purchased: 14 Marso 2026\nMag-eexpire sa 14 Marso 2028\n",
    ));
    assert_eq!(got.date, d(2026, 3, 14));
    let reminder = got.reminder.expect("expiry should be found");
    assert_eq!(reminder.date, d(2028, 3, 14));
    assert_eq!(reminder.kind, ReminderKind::Warranty);
    assert_eq!(reminder.source, ReminderSource::ExplicitDate);
    assert!(!reminder.is_past);
}

#[test]
fn explicit_item_with_an_id_number_is_scrubbed() {
    let got = checked_suggest(input(
        "id.pdf",
        "REPUBLIC OF THE PHILIPPINES\nDepartment of Foreign Affairs\nPASSPORT\n\
         Item: Passport P1234567A\nPassport No: P1234567A\n\
         Date of Issue: 2021-05-12\nDate of Expiry: 2031-05-11\n",
    ));
    assert_eq!(got.item.as_deref(), Some("Passport"));
    assert!(!got.filename.contains("1234567"));
    assert!(!got.filename.contains("P1234567A"));
    let debug = format!("{got:?}");
    assert!(!debug.contains("P1234567A"));
}

#[test]
fn uppercase_and_missing_extensions_are_handled_in_the_suggested_name() {
    let upper = checked_suggest(input(
        "SCAN.PDF",
        "ACME HARDWARE\nOFFICIAL RECEIPT\nDate: 2026-03-14\nItem: Hammer\n",
    ));
    assert_eq!(
        upper.filename,
        "2026-03-14_Acme-Hardware_hammer-receipt.pdf"
    );

    let none = checked_suggest(input(
        "scan",
        "ACME HARDWARE\nOFFICIAL RECEIPT\nDate: 2026-03-14\nItem: Hammer\n",
    ));
    assert_eq!(none.filename, "2026-03-14_Acme-Hardware_hammer-receipt");

    let numeric_extension = checked_suggest(input(
        "scan.12345678",
        "ACME HARDWARE\nOFFICIAL RECEIPT\nDate: 2026-03-14\nItem: Hammer\n",
    ));
    assert_eq!(
        numeric_extension.filename,
        "2026-03-14_Acme-Hardware_hammer-receipt"
    );
}

#[test]
fn adversarial_digit_and_ocr_noise_input_stays_linear() {
    let build = |len: usize| {
        let mut text = "1".repeat(len / 4);
        let unit = "O0O0-//.. 999999999 ";
        while text.len() < len {
            text.push_str(unit);
        }
        text.truncate(len);
        text
    };
    let small_text = build(MAX_TEXT_BYTES / 4);
    let large_text = build(MAX_TEXT_BYTES);
    assert_eq!(small_text.len(), MAX_TEXT_BYTES / 4);
    assert_eq!(large_text.len(), MAX_TEXT_BYTES);

    let small = best_duration(5, "rules adversarial input at 1/4 cap", || {
        let started = Instant::now();
        let got = checked_suggest(input("noise.pdf", &small_text));
        let elapsed = started.elapsed();
        assert_eq!(got.date, today());
        assert_eq!(got.shelf, None);
        elapsed
    });
    let large = best_duration(5, "rules adversarial input at cap", || {
        let started = Instant::now();
        let got = checked_suggest(input("noise.pdf", &large_text));
        let elapsed = started.elapsed();
        assert_eq!(got.date, today());
        assert_eq!(got.shelf, None);
        elapsed
    });
    let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-9);
    eprintln!(
        "adversarial input growth: {} bytes {small:?}, {} bytes {large:?} ({ratio:.2}x)",
        small_text.len(),
        large_text.len()
    );
    assert!(
        ratio < 8.0,
        "adversarial input must stay linear: {} bytes took {small:?}, {} bytes took {large:?} ({ratio:.1}x)",
        small_text.len(),
        large_text.len()
    );

    let unicode = "ACME HARDWARE\nOFFICIAL RECEIPT\nDate: 2026-03-14\n\
                   Item: ١٢٣٤٥٦٧٨٩ ＋ ①②③ \u{0301}\u{200d}\n";
    let got_unicode = checked_suggest(input("unicode.pdf", unicode));
    assert_eq!(got_unicode.date, d(2026, 3, 14));
    assert_eq!(
        paths::sanitize_component(&got_unicode.filename),
        got_unicode.filename
    );
}

#[test]
fn birth_date_alone_falls_back_and_never_creates_a_reminder() {
    let got = checked_suggest(input(
        "scan.jpg",
        "Department of Foreign Affairs\nPASSPORT\nDate of Birth: 2030-04-01\n",
    ));
    assert_eq!(got.date, today());
    assert_eq!(got.reminder, None);
    assert!(!got.date_needs_check);
    assert!(got.doubtful_fields.iter().any(|field| field == "date"));
}

#[test]
fn unclear_label_value_pairing_gives_no_reminder() {
    let got = checked_suggest(input(
        "resident-pass.jpg",
        "VALLEY OF NOWHERE\nRESIDENT PASS\nIssued Valid until\n18 Jan 2022\n",
    ));
    assert_eq!(got.shelf, Some(ShelfKind::Ids));
    assert_eq!(got.date, d(2022, 1, 18));
    assert_eq!(got.reminder, None);

    let two_values = checked_suggest(input(
        "resident-pass.jpg",
        "VALLEY OF NOWHERE\nRESIDENT PASS\nIssued Valid until\n18 Jan 2022 17 Jan 2027\n",
    ));
    assert_eq!(two_values.date, d(2022, 1, 18));
    let reminder = two_values.reminder.expect("two labels match two values");
    assert_eq!(reminder.date, d(2027, 1, 17));
}

#[test]
fn title_case_keeps_short_acronyms_and_sentence_headings_are_rejected() {
    let sss = checked_suggest(input("id.pdf", "SSS\nOFFICIAL RECEIPT\nDate: 2026-03-14\n"));
    assert_eq!(sss.store.as_deref(), Some("SSS"));
    assert!(sss.filename.starts_with("2026-03-14_SSS_"));

    let bir = checked_suggest(input(
        "receipt.pdf",
        "BIR FORMS\nOFFICIAL RECEIPT\nDate: 2026-03-14\n",
    ));
    assert_eq!(bir.store.as_deref(), Some("BIR Forms"));
    assert!(bir.filename.starts_with("2026-03-14_BIR-Forms_"));

    let ibm = checked_suggest(input(
        "receipt.pdf",
        "IBM PHILIPPINES\nOFFICIAL RECEIPT\nDate: 2026-03-14\n",
    ));
    assert_eq!(ibm.store.as_deref(), Some("IBM Philippines"));

    let contract = checked_suggest(input(
        "contract.pdf",
        "CONTRACT OF LEASE\nThis agreement is made on 1 September 2026.\nThe lease expires on 31 August 2027.\n",
    ));
    assert_eq!(contract.store, None);
}

#[test]
fn unknown_paper_name_uses_cleaned_original_or_paper_for_camera_names() {
    let camera = checked_suggest(input(
        "IMG_4821.JPG",
        "Lorem ipsum notes without a kind or a date.\n",
    ));
    assert_eq!(camera.filename, "2026-12-22_paper.jpg");
    assert!(!camera.filename.contains("document"));

    let meaningful = checked_suggest(input(
        "tax-note-2026.pdf",
        "Lorem ipsum notes without a kind or a date.\n",
    ));
    assert_eq!(meaningful.filename, "2026-12-22_tax-note-2026.pdf");
}

#[test]
fn product_line_item_cleans_specs_and_modifiers_and_amounts_are_never_items() {
    let warranty = checked_suggest(input(
        "warranty.pdf",
        "HARBOURSIDE\nWARRANTY CARD\nProduct Cordless hedge trimmer, 40 V\n\
         Bought 4 March 2026\nCovered until 4 March 2028\nPaid $189.00\n",
    ));
    assert_eq!(warranty.item.as_deref(), Some("hedge trimmer"));
    assert_eq!(
        warranty.filename,
        "2026-03-04_Harbourside_hedge-trimmer-warranty.pdf"
    );

    let receipt = checked_suggest(input(
        "receipt.jpg",
        "FENNEL & RYE\nSUBTOTAL 60.31\nTOTAL $63.33\n18/12/2026\nthank you\n",
    ));
    assert_eq!(receipt.item, None);
    assert_eq!(receipt.filename, "2026-12-18_Fennel-and-Rye_receipt.jpg");
}

#[test]
fn expiry_and_due_dates_are_excluded_from_document_date_even_with_exif_modified() {
    let got = checked_suggest(SuggestInput {
        filename: "umid.pdf",
        text: "Social Security System\nUNIFIED MULTI-PURPOSE ID\nDate of Expiry: 14 March 2030\n",
        today: today(),
        date_order: DateOrder::Dmy,
        exif_date: None,
        modified_date: Some(d(2026, 12, 20)),
    });
    assert_eq!(got.date, d(2026, 12, 20));
    assert!(got.doubtful_fields.iter().any(|field| field == "date"));
    assert_eq!(
        got.reminder.map(|reminder| reminder.date),
        Some(d(2030, 3, 14))
    );
}

fn mdy_input<'a>(filename: &'a str, text: &'a str) -> SuggestInput<'a> {
    SuggestInput {
        filename,
        text,
        today: today(),
        date_order: DateOrder::Mdy,
        exif_date: None,
        modified_date: Some(d(2026, 12, 20)),
    }
}

fn mdy_input_modified<'a>(
    filename: &'a str,
    text: &'a str,
    modified: NaiveDate,
) -> SuggestInput<'a> {
    SuggestInput {
        filename,
        text,
        today: today(),
        date_order: DateOrder::Mdy,
        exif_date: None,
        modified_date: Some(modified),
    }
}

#[test]
fn item1_receipt_words_need_money_in_the_right_place() {
    let recipe = checked_suggest(mdy_input(
        "recipe.jpg",
        "Beef stew\nTotal time 2 hours\nServes 4\nCard: grandma\nThank you for reading\n",
    ));
    assert_eq!(recipe.shelf, None);
    assert_eq!(recipe.doc_kind, DocKind::Unknown);
    assert_eq!(recipe.store, None);
    assert_eq!(recipe.item, None);
    assert_eq!(recipe.date, d(2026, 12, 20));
    assert!(recipe.doubtful_fields.iter().any(|field| field == "shelf"));
    assert!(!recipe.filename.contains("Serves-4"));

    let variant = checked_suggest(mdy_input(
        "dinner.pdf",
        "Chicken curry\nTotal time 1 hour\nServes 2\nCash: mom\nThank you for sharing\n",
    ));
    assert_eq!(variant.shelf, None);
    assert_eq!(variant.doc_kind, DocKind::Unknown);
    assert_eq!(variant.store, None);
    assert!(variant.doubtful_fields.iter().any(|field| field == "shelf"));

    let unrelated_money = checked_suggest(mdy_input(
        "lunch.pdf",
        "Soup\nTotal time 20 minutes\nServes 1\nCost 5.00\nThank you\n",
    ));
    assert_eq!(unrelated_money.shelf, None);
    assert_eq!(unrelated_money.doc_kind, DocKind::Unknown);
    assert_eq!(unrelated_money.store, None);
}

#[test]
fn item2_date_ranges_use_the_end_date_and_reject_bad_ranges() {
    let payslip = checked_suggest(mdy_input(
        "payslip.pdf",
        "ACME CORP\nPAYSLIP\nPay period Dec 1-15, 2026\nNet pay 18,500.00\nEmployee no. 004512\n",
    ));
    assert_eq!(payslip.date, d(2026, 12, 15));
    assert!(!payslip.date_needs_check);
    assert!(!payslip.doubtful_fields.iter().any(|field| field == "date"));

    let day_first = checked_suggest(mdy_input(
        "timesheet.pdf",
        "ACME CORP\nTIMESHEET\nPeriod: 1-15 December 2026\nRate 250.00\n",
    ));
    assert_eq!(day_first.date, d(2026, 12, 15));
    assert!(!day_first.date_needs_check);
    assert!(!day_first
        .doubtful_fields
        .iter()
        .any(|field| field == "date"));

    let two_month = checked_suggest(mdy_input(
        "payslip2.pdf",
        "ACME CORP\nPAYSLIP\nPay period Dec 16 - Jan 15, 2027\nNet pay 18,500.00\n",
    ));
    assert_eq!(two_month.date, d(2027, 1, 15));
    assert!(!two_month.date_needs_check);
    assert!(!two_month
        .doubtful_fields
        .iter()
        .any(|field| field == "date"));

    let two_month_day_first = checked_suggest(mdy_input(
        "payslip3.pdf",
        "ACME CORP\nPAYSLIP\nPeriod 16 Dec - 15 Jan 2027\nNet pay 18,500.00\n",
    ));
    assert_eq!(two_month_day_first.date, d(2027, 1, 15));

    let en_dash = checked_suggest(mdy_input(
        "payslip4.pdf",
        "ACME CORP\nPAYSLIP\nPeriod Jan 3–9, 2027\nNet pay 9,500.00\n",
    ));
    assert_eq!(en_dash.date, d(2027, 1, 9));

    let unclear = checked_suggest(mdy_input_modified(
        "payslip5.pdf",
        "ACME CORP\nPAYSLIP\nPeriod Dec 1-15\nNet pay 18,500.00\n",
        d(2026, 12, 10),
    ));
    assert_ne!(unclear.date, d(2015, 12, 1));
    assert_eq!(unclear.date, d(2026, 12, 10));
    assert!(unclear.doubtful_fields.iter().any(|field| field == "date"));
    assert!(unclear.date_needs_check);

    let backwards = checked_suggest(mdy_input_modified(
        "payslip6.pdf",
        "ACME CORP\nPAYSLIP\nPeriod Dec 15 - Dec 1, 2026\n",
        d(2026, 12, 10),
    ));
    assert!(backwards
        .doubtful_fields
        .iter()
        .any(|field| field == "date"));
}

#[test]
fn item3_deadlines_are_reminders_not_the_document_date() {
    let notice = checked_suggest(mdy_input(
        "letter.pdf",
        "FINAL NOTICE\nDear tenant,\nYou must pay overdue rent by January 5, 2027 or vacate.\nDecember 18, 2026\nLarkspur Realty\n",
    ));
    assert_eq!(notice.date, d(2026, 12, 18));
    assert!(!notice.date_needs_check);
    assert_eq!(notice.shelf, Some(ShelfKind::Important));
    assert_eq!(notice.doc_kind, DocKind::Letter);
    assert_eq!(notice.store.as_deref(), Some("Larkspur Realty"));
    let reminder = notice.reminder.expect("deadline should be a reminder");
    assert_eq!(reminder.date, d(2027, 1, 5));
    assert_eq!(reminder.source, ReminderSource::ExplicitDate);
    assert!(!reminder.is_past);

    let settle = checked_suggest(mdy_input(
        "letter2.pdf",
        "RENT REMINDER\nDear tenant,\nPlease settle the balance by March 3, 2027.\nFebruary 10, 2027\nLarkspur Realty\n",
    ));
    assert_eq!(settle.date, d(2027, 2, 10));
    assert_eq!(settle.store.as_deref(), Some("Larkspur Realty"));
    assert_eq!(
        settle.reminder.map(|reminder| reminder.date),
        Some(d(2027, 3, 3))
    );

    let no_later = checked_suggest(mdy_input(
        "letter3.pdf",
        "PAST DUE NOTICE\nDear tenant,\nThis amount must be paid no later than April 9, 2027.\nMarch 21, 2027\nOak Properties\n",
    ));
    assert_eq!(no_later.date, d(2027, 3, 21));
    assert_eq!(no_later.store.as_deref(), Some("Oak Properties"));
    assert_eq!(
        no_later.reminder.map(|reminder| reminder.date),
        Some(d(2027, 4, 9))
    );
}

#[test]
fn item4_titles_and_id_holders_are_not_stores() {
    let license = checked_suggest(mdy_input(
        "license.pdf",
        "REPUBLIC OF THE PHILIPPINES\nDRIVER'S LICENSE\nSAMPLE, ROBIN\nDate of Birth 1990/02/14\nExpiration Date 2032/02/14\nLicense No. N01-23-456789\n",
    ));
    assert_eq!(license.shelf, Some(ShelfKind::Ids));
    assert_eq!(license.store, None);
    assert_eq!(
        license.reminder.map(|reminder| reminder.date),
        Some(d(2032, 2, 14))
    );

    let license_with_office = checked_suggest(mdy_input(
        "license2.pdf",
        "REPUBLIC OF THE PHILIPPINES\nDRIVER'S LICENSE\nLand Transportation Office\nSAMPLE, ROBIN\nDate of Birth 1990/02/14\nExpiration Date 2032/02/14\n",
    ));
    assert_eq!(
        license_with_office.store.as_deref(),
        Some("Land Transportation Office")
    );

    let holder_no_comma = checked_suggest(mdy_input(
        "license3.pdf",
        "REPUBLIC OF THE PHILIPPINES\nDRIVER'S LICENSE\nROBIN SAMPLE\nDate of Birth 1990/02/14\nExpiration Date 2032/02/14\n",
    ));
    assert_eq!(holder_no_comma.store, None);

    let demand = checked_suggest(mdy_input(
        "demand.pdf",
        "FINAL DEMAND\nDear tenant,\nYou must pay overdue rent by January 5, 2027.\nDecember 18, 2026\nHarbor Realty\n",
    ));
    assert_eq!(demand.store.as_deref(), Some("Harbor Realty"));
}

#[test]
fn item5_card_numbers_in_original_names_never_leak() {
    for (filename, expected) in [
        ("4111111111111111.pdf", "2026-12-20_paper.pdf"),
        ("4111 1111 1111 1111.pdf", "2026-12-20_paper.pdf"),
        ("4111_1111_1111_1111.pdf", "2026-12-20_paper.pdf"),
        ("4111-1111-1111-1111.pdf", "2026-12-20_paper.pdf"),
        ("4111.1111.1111.1111.pdf", "2026-12-20_paper.pdf"),
    ] {
        let got = checked_suggest(mdy_input(filename, ""));
        assert_eq!(got.filename, expected, "filename: {filename}");
        assert_eq!(got.date, d(2026, 12, 20));
        assert!(got.doubtful_fields.iter().any(|field| field == "date"));
        assert!(got.doubtful_fields.iter().any(|field| field == "shelf"));
    }

    let camera = checked_suggest(mdy_input("IMG_3310.jpg", ""));
    assert_eq!(camera.filename, "2026-12-20_paper.jpg");
    let camera_meaningful = checked_suggest(mdy_input(
        "IMG_3310.jpg",
        "ACME HARDWARE\nRECEIPT\nDate: 2026-12-18\n",
    ));
    assert_eq!(
        camera_meaningful.filename,
        "2026-12-18_Acme-Hardware_receipt.jpg"
    );
}

#[test]
fn item6_every_shelf_none_sample_has_shelf_doubtful() {
    for (filename, text) in [
        ("", ""),
        ("tiny.pdf", "a"),
        (
            "boarding-pass.pdf",
            "BOARDING PASS\nName: R. Sample\nFlight AB 123\nDate: 2026-12-18\nSeat 12A\n",
        ),
        (
            "payslip.pdf",
            "ACME CORP\nPAYSLIP\nPay period Dec 1-15, 2026\n",
        ),
        (
            "recipe.jpg",
            "Beef stew\nTotal time 2 hours\nServes 4\nCard: grandma\nThank you for reading\n",
        ),
        (
            "gym-card.jpg",
            "GYM CARD\nMember: R. Sample\nExpires 03/28\n",
        ),
    ] {
        let got = checked_suggest(mdy_input(filename, text));
        assert_eq!(got.shelf, None, "text: {text}");
        assert!(
            got.doubtful_fields.iter().any(|field| field == "shelf"),
            "shelf None must include shelf doubtful for {filename}: {:?}",
            got.doubtful_fields
        );
    }
}

#[test]
fn item7_found_date_beside_a_time_is_not_doubtful() {
    let pharmacy = checked_suggest(mdy_input_modified(
        "receipt.jpg",
        "CARE PHARMACY\nOFFICIAL RECEIPT\n12/20/2026 09:14\nAmoxicillin 500mg 21 pcs 315.00\nTotal 315.00\nCash 500.00 Change 185.00\n",
        d(2026, 12, 10),
    ));
    assert_eq!(pharmacy.date, d(2026, 12, 20));
    assert!(!pharmacy.date_needs_check);
    assert!(!pharmacy.doubtful_fields.iter().any(|field| field == "date"));
    assert_eq!(pharmacy.shelf, Some(ShelfKind::Receipts));
    assert_eq!(pharmacy.store.as_deref(), Some("Care Pharmacy"));
    assert_eq!(pharmacy.filename, "2026-12-20_Care-Pharmacy_receipt.jpg");

    let variant = checked_suggest(mdy_input_modified(
        "receipt2.jpg",
        "CARE PHARMACY\nOFFICIAL RECEIPT\n12/21/2026 10:05\nParacetamol 500mg 10 pcs 85.00\nTotal 85.00\nCash 100.00 Change 15.00\n",
        d(2026, 12, 1),
    ));
    assert_eq!(variant.date, d(2026, 12, 21));
    assert!(!variant.doubtful_fields.iter().any(|field| field == "date"));

    let labelled = checked_suggest(mdy_input_modified(
        "receipt3.jpg",
        "CARE PHARMACY\nOFFICIAL RECEIPT\nDate: 12/20/2026 09:14\nTotal 315.00\n",
        d(2026, 12, 1),
    ));
    assert_eq!(labelled.date, d(2026, 12, 20));
    assert!(!labelled.doubtful_fields.iter().any(|field| field == "date"));
}

fn review3_input<'a>(filename: &'a str, text: &'a str) -> SuggestInput<'a> {
    SuggestInput {
        filename,
        text,
        today: today(),
        date_order: DateOrder::Mdy,
        exif_date: None,
        modified_date: Some(d(2026, 12, 17)),
    }
}

#[test]
fn item1_ordinary_till_receipts_are_recognised_by_structure() {
    let supermarket = checked_suggest(review3_input(
        "IMG_3310.jpg",
        "SUNRISE SUPERMARKET\nVAT REG TIN 000-123-456-000\n12-19-26 18:02\nRice 5kg 289.00\nEggs 12s 118.50\nTOTAL DUE 407.50\nGCASH 407.50\n",
    ));
    assert_eq!(supermarket.shelf, Some(ShelfKind::Receipts));
    assert_eq!(supermarket.doc_kind, DocKind::Receipt);
    assert_eq!(supermarket.store.as_deref(), Some("Sunrise Supermarket"));
    assert_eq!(supermarket.date, d(2026, 12, 19));
    assert!(!supermarket.date_needs_check);
    assert!(!supermarket
        .doubtful_fields
        .iter()
        .any(|field| field == "date"));
    assert_eq!(supermarket.item, None);
    assert_eq!(
        supermarket.filename,
        "2026-12-19_Sunrise-Supermarket_receipt.jpg"
    );

    let mart = checked_suggest(review3_input(
        "scan.jpg",
        "FRESH MART\n12/18/26 09:15\nMilk 1L 89.00\nBread 55.00\nTOTAL 144.00\nMAYA 144.00\n",
    ));
    assert_eq!(mart.shelf, Some(ShelfKind::Receipts));
    assert_eq!(mart.doc_kind, DocKind::Receipt);
    assert_eq!(mart.store.as_deref(), Some("Fresh Mart"));
    assert_eq!(mart.date, d(2026, 12, 18));

    let paid_cash = checked_suggest(review3_input(
        "scan.jpg",
        "CORNER STORE\nRice 249.00\nCooking oil 98.50\nTOTAL DUE 347.50\nCASH 500.00 CHANGE 152.50\n",
    ));
    assert_eq!(paid_cash.shelf, Some(ShelfKind::Receipts));
    assert_eq!(paid_cash.doc_kind, DocKind::Receipt);
    assert_eq!(paid_cash.store.as_deref(), Some("Corner Store"));
    assert_eq!(paid_cash.date, d(2026, 12, 17));
    assert!(paid_cash
        .doubtful_fields
        .iter()
        .any(|field| field == "date"));

    let card = checked_suggest(review3_input(
        "scan.jpg",
        "QUICK MART\n12-20-26 08:30\nSandwich 75.00\nCoffee 45.00\nTOTAL 120.00\nVISA 120.00\n",
    ));
    assert_eq!(card.shelf, Some(ShelfKind::Receipts));
    assert_eq!(card.store.as_deref(), Some("Quick Mart"));
    assert_eq!(card.date, d(2026, 12, 20));
}

#[test]
fn item1_recipe_menu_and_essay_stay_unknown() {
    let recipe = checked_suggest(review3_input(
        "recipe.jpg",
        "Beef stew\nTotal time 2 hours\nServes 4\nCard: grandma\nThank you for reading\n",
    ));
    assert_eq!(recipe.shelf, None);
    assert_eq!(recipe.doc_kind, DocKind::Unknown);
    assert_eq!(recipe.store, None);

    let menu = checked_suggest(review3_input(
        "menu.jpg",
        "MENU\nBurger 120.00\nFries 80.00\nTOTAL 200.00\nServed daily 10:00 to 22:00\n",
    ));
    assert_eq!(menu.shelf, None);
    assert_eq!(menu.doc_kind, DocKind::Unknown);
    assert_eq!(menu.store, None);

    let essay = checked_suggest(review3_input(
        "essay.pdf",
        "The history of receipts\nReceipts record payment. Total value matters. Thank you for reading.\n",
    ));
    assert_eq!(essay.shelf, None);
    assert_eq!(essay.doc_kind, DocKind::Unknown);
    assert_eq!(essay.store, None);

    let bill = checked_suggest(review3_input(
        "bill.pdf",
        "NORTHSTAR POWER\nELECTRICITY BILL\nAmount due 1,250.00\nDue date 01-05-2027\n",
    ));
    assert_eq!(bill.shelf, Some(ShelfKind::Bills));
    assert_eq!(bill.doc_kind, DocKind::Bill);
    assert_eq!(
        bill.reminder.map(|reminder| reminder.date),
        Some(d(2027, 1, 5))
    );
}

#[test]
fn item2_id_birthday_is_not_the_document_date_or_filename() {
    let card = checked_suggest(review3_input(
        "id.jpg",
        "PHILIPPINE IDENTIFICATION CARD\n1234-5678-9012-3456\nSAMPLE\nROBIN\nFEBRUARY 14, 1990\nMANILA\n",
    ));
    assert_eq!(card.shelf, Some(ShelfKind::Ids));
    assert_eq!(card.doc_kind, DocKind::Id);
    assert_eq!(card.store, None);
    assert_eq!(card.date, d(2026, 12, 17));
    assert!(card.doubtful_fields.iter().any(|field| field == "date"));
    assert_eq!(card.reminder, None);
    assert!(!card.filename.contains("1990"));
    assert_eq!(card.filename, "2026-12-17_id.jpg");

    let umid = checked_suggest(review3_input(
        "scan.jpg",
        "UNIFIED MULTI-PURPOSE ID\n1234-5678-9012-3456\nSAMPLE, ROBIN\n05/06/1990\nMANILA\n",
    ));
    assert_eq!(umid.shelf, Some(ShelfKind::Ids));
    assert_eq!(umid.store, None);
    assert_eq!(umid.date, d(2026, 12, 17));
    assert!(umid.doubtful_fields.iter().any(|field| field == "date"));
    assert_eq!(umid.reminder, None);
    assert!(!umid.filename.contains("1990"));

    let labelled = checked_suggest(review3_input(
        "id.jpg",
        "REPUBLIKA NG PILIPINAS\nPHILIPPINE IDENTIFICATION CARD\nDate of Issue: 14 February 2021\nDate of Expiry: 14 February 2031\nSAMPLE, ROBIN\n",
    ));
    assert_eq!(labelled.shelf, Some(ShelfKind::Ids));
    assert_eq!(labelled.store, None);
    assert_eq!(labelled.date, d(2021, 2, 14));
    assert!(!labelled.doubtful_fields.iter().any(|field| field == "date"));
    assert_eq!(
        labelled.reminder.map(|reminder| reminder.date),
        Some(d(2031, 2, 14))
    );
}

#[test]
fn item3_receipt_words_in_sentences_do_not_make_a_receipt() {
    let policy = checked_suggest(review3_input(
        "policy.pdf",
        "Refund policy\nKeep your official receipt. Items may be returned within 7 days.\nEffective January 1, 2025\n",
    ));
    assert_eq!(policy.shelf, None);
    assert_eq!(policy.doc_kind, DocKind::Unknown);
    assert_eq!(policy.store, None);
    assert_eq!(policy.date, d(2025, 1, 1));
    assert!(policy.doubtful_fields.iter().any(|field| field == "shelf"));
    assert!(!policy.filename.contains("Effective"));

    let returns = checked_suggest(review3_input(
        "returns.pdf",
        "Return instructions\nPlease keep your sales invoice for exchanges within 30 days.\nValid from March 4, 2026\n",
    ));
    assert_eq!(returns.shelf, None);
    assert_eq!(returns.doc_kind, DocKind::Unknown);
    assert_eq!(returns.store, None);

    let proof = checked_suggest(review3_input(
        "proof.pdf",
        "Store policy\nAn official receipt is proof of purchase.\nEffective April 2, 2026\n",
    ));
    assert_eq!(proof.shelf, None);
    assert_eq!(proof.doc_kind, DocKind::Unknown);
    assert_eq!(proof.store, None);
}

#[test]
fn item3_lines_mostly_dates_are_not_stores() {
    let letter = checked_suggest(review3_input(
        "letter.pdf",
        "FINAL NOTICE\nDear tenant,\nDecember 18 2026\nPlease pay overdue rent by January 5 2027.\nLarkspur Realty\n",
    ));
    assert_eq!(letter.shelf, Some(ShelfKind::Important));
    assert_eq!(letter.store.as_deref(), Some("Larkspur Realty"));
    assert_eq!(letter.date, d(2026, 12, 18));
    assert_eq!(
        letter.reminder.map(|reminder| reminder.date),
        Some(d(2027, 1, 5))
    );
}

#[test]
fn item4_periods_of_cover_use_start_date_and_end_reminder() {
    let insurance = checked_suggest(review3_input(
        "policy.pdf",
        "HARBOR INSURANCE INC\nPolicy schedule\nPolicy no. 99-8812-01\nPeriod of cover: 1 January 2027 to 31 December 2027\nPremium 8,400.00\n",
    ));
    assert_eq!(insurance.date, d(2027, 1, 1));
    assert!(!insurance.date_needs_check);
    assert!(!insurance
        .doubtful_fields
        .iter()
        .any(|field| field == "date"));
    assert_eq!(insurance.shelf, Some(ShelfKind::Important));
    assert_eq!(insurance.store.as_deref(), Some("Harbor Insurance Inc"));
    let reminder = insurance.reminder.expect("cover end should be a reminder");
    assert_eq!(reminder.date, d(2027, 12, 31));
    assert_eq!(reminder.source, ReminderSource::ExplicitDate);

    let validity = checked_suggest(review3_input(
        "policy2.pdf",
        "MERIDIAN INSURANCE\nINSURANCE POLICY\nValidity: 15 March 2027 to 14 March 2028\nPremium 4,200.00\n",
    ));
    assert_eq!(validity.date, d(2027, 3, 15));
    assert_eq!(
        validity.reminder.map(|reminder| reminder.date),
        Some(d(2028, 3, 14))
    );

    let term = checked_suggest(review3_input(
        "policy3.pdf",
        "HARBOR INSURANCE\nPolicy schedule\nTerm: 1 June 2026 to 31 May 2027\n",
    ));
    assert_eq!(term.date, d(2026, 6, 1));
    assert_eq!(
        term.reminder.map(|reminder| reminder.date),
        Some(d(2027, 5, 31))
    );

    let lease = checked_suggest(review3_input(
        "lease.pdf",
        "CONTRACT OF LEASE\nThis agreement is made on 5 October 2026 between A. Example and B. Sample.\nTerm: November 1, 2026 to October 31, 2027\n",
    ));
    assert_eq!(lease.date, d(2026, 10, 5));
    assert_eq!(
        lease.reminder.map(|reminder| reminder.date),
        Some(d(2027, 10, 31))
    );

    let billing = checked_suggest(review3_input(
        "bill.pdf",
        "CITY POWER\nELECTRICITY BILL\nBilling period: 1 November 2026 to 30 November 2026\nDue date: 15 December 2026\n",
    ));
    assert_eq!(billing.shelf, Some(ShelfKind::Bills));
    assert_eq!(billing.date, d(2026, 11, 30));
    assert_eq!(
        billing.reminder.map(|reminder| reminder.date),
        Some(d(2026, 12, 15))
    );
}

#[test]
fn item5_warranties_written_in_words_produce_reminders() {
    let warranty = checked_suggest(review3_input(
        "warranty.pdf",
        "WARRANTY CARD\nModel: CoolBreeze fan X2\nDate of purchase: March 3, 2026\nThis product is warranted for one (1) year\n",
    ));
    assert_eq!(warranty.date, d(2026, 3, 3));
    assert_eq!(warranty.shelf, Some(ShelfKind::Warranties));
    assert_eq!(warranty.doc_kind, DocKind::Warranty);
    let reminder = warranty.reminder.expect("worded warranty should remind");
    assert_eq!(reminder.date, d(2027, 3, 3));
    assert_eq!(reminder.kind, ReminderKind::Warranty);
    assert_eq!(reminder.source, ReminderSource::Duration);

    let guaranteed = checked_suggest(review3_input(
        "guarantee.pdf",
        "GUARANTEE CARD\nItem: Blender\nPurchased: 15 January 2026\nGuaranteed for twelve (12) months\n",
    ));
    assert_eq!(guaranteed.shelf, Some(ShelfKind::Warranties));
    assert_eq!(guaranteed.date, d(2026, 1, 15));
    assert_eq!(
        guaranteed.reminder.map(|reminder| reminder.date),
        Some(d(2027, 1, 15))
    );

    let plain = checked_suggest(review3_input(
        "fan.pdf",
        "CoolBreeze fan\nDate of purchase: March 3, 2026\nThis product is warranted for two years\n",
    ));
    assert_eq!(plain.shelf, Some(ShelfKind::Warranties));
    assert_eq!(plain.date, d(2026, 3, 3));
    assert_eq!(
        plain.reminder.map(|reminder| reminder.date),
        Some(d(2028, 3, 3))
    );

    let eleven = checked_suggest(review3_input(
        "kettle.pdf",
        "Product: Kettle\nBought: 10 February 2026\nWarranted for eleven (11) months\n",
    ));
    assert_eq!(eleven.date, d(2026, 2, 10));
    assert_eq!(
        eleven.reminder.map(|reminder| reminder.date),
        Some(d(2027, 1, 10))
    );
}

#[test]
fn ocr_digit_and_letter_swaps_in_heads_and_dates_are_understood() {
    let got = checked_suggest(input(
        "scan.pdf",
        "S0LAR HARDWARE\nOFFICIAL RECEIPT\nDate: l4 March 2O26\nTotal: 100.00\n",
    ));
    assert_eq!(got.date, d(2026, 3, 14));
    assert_eq!(got.store.as_deref(), Some("Solar Hardware"));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));

    let prescription = checked_suggest(input(
        "scan.pdf",
        "MASAYA MEDICAL CLINIC\nPRESCRlPTION\nDate: May 20, 2026\nRx: Paracetamol\n",
    ));
    assert_eq!(prescription.shelf, Some(ShelfKind::Medical));
    assert_eq!(prescription.date, d(2026, 5, 20));
}

#[test]
fn missing_spaces_in_titles_and_labels_still_work() {
    let receipt = checked_suggest(input(
        "scan.pdf",
        "BAYANIHAN HARDWARE\nOPISYALNARESIBO\nPetsa: 5 Pebrero 2026\nTotal: 145.00\nBayad: 200.00\nSalamatpo\n",
    ));
    assert_eq!(receipt.shelf, Some(ShelfKind::Receipts));
    assert_eq!(receipt.date, d(2026, 2, 5));

    let bill = checked_suggest(input(
        "scan.pdf",
        "LUNGSOD WATERWORKS\nWATERBILL\nDate: 21 October 2026\nDUEDATE: 06 November 2026\nAmount Due: PHP 480.00\n",
    ));
    assert_eq!(bill.shelf, Some(ShelfKind::Bills));
    assert_eq!(bill.date, d(2026, 10, 21));
    assert_eq!(
        bill.reminder.map(|reminder| reminder.date),
        Some(d(2026, 11, 6))
    );
}

#[test]
fn document_titles_and_addresses_do_not_become_the_store() {
    let order = checked_suggest(input(
        "scan.pdf",
        "ORDER CONFIRMATION\nSUNRISE COFFEE ROASTERS\n1234 Maple Ave, Portland, OR\nJul 03, 2026\nSubtotal 42.50\nTax 3.40\nTOTAL DUE 45.90\nVISA 45.90\n",
    ));
    assert_eq!(order.shelf, Some(ShelfKind::Receipts));
    assert_eq!(order.store.as_deref(), Some("Sunrise Coffee Roasters"));

    let hospital = checked_suggest(input(
        "scan.pdf",
        "ST. ALDATE'S HOSPITAL\n10 Market Street, Oxford\nDISCHARGE SUMMARY\nDate: 09 January 2026\nPatient: Alex Sample\n",
    ));
    assert_eq!(hospital.shelf, Some(ShelfKind::Medical));
    assert_eq!(hospital.store.as_deref(), Some("St. Aldate's Hospital"));
}

#[test]
fn bare_date_labels_and_footer_codes_do_not_steal_the_date() {
    let got = checked_suggest(input(
        "scan.pdf",
        "THORNBURY STATIONERS\nVAT No. GB 2026-04-12\nTAX INVOICE\nReceipt No 00931\nDate 14/01/2026\nSubtotal 18.50\nTOTAL 22.20\nCARD 22.20\n",
    ));
    assert_eq!(got.date, d(2026, 1, 14));
    assert!(!got.date_needs_check);

    let only_footer = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nOFFICIAL RECEIPT\nVAT No. GB 2026-04-12\nTotal: 22.20\n",
    ));
    assert_eq!(only_footer.date, today());
    assert!(only_footer.doubtful_fields.iter().any(|f| f == "date"));
}

#[test]
fn filipino_duration_words_create_reminders() {
    let isang = checked_suggest(input(
        "scan.pdf",
        "LOLO PEDRO FURNITURE\nWARRANTY CARD\nDate of Purchase: 30 Abril 2026\nSaklaw: isang taon\n",
    ));
    assert_eq!(isang.date, d(2026, 4, 30));
    assert_eq!(
        isang.reminder.map(|reminder| reminder.date),
        Some(d(2027, 4, 30))
    );

    let dalawa = checked_suggest(input(
        "scan.pdf",
        "SOLID STEEL HARDWARE\nGARANTIYA\nPetsa ng Pagbili: 15 Marso 2026\nSaklaw: dalawang taon\n",
    ));
    assert_eq!(dalawa.date, d(2026, 3, 15));
    assert_eq!(
        dalawa.reminder.map(|reminder| reminder.date),
        Some(d(2028, 3, 15))
    );
}

#[test]
fn utility_topic_words_on_a_receipt_do_not_beat_the_receipt_title() {
    let got = checked_suggest(input(
        "scan.pdf",
        "RAMOS ELECTRICAL SERVICES\nTIN 000-2026-08-08\nOPISYAL NA RESIBO\nNo. 00341\nPetsa: 8 Agosto 2026\nSerbisyo sa kuryente 850.00\nTotal 1,170.00\nBayad sa cash 1,200.00\nSalamat po\n",
    ));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.date, d(2026, 8, 8));
}

#[test]
fn agency_names_keep_their_full_heading_and_ocr_confusables_are_cleaned() {
    let pagibig = checked_suggest(input(
        "id.pdf",
        "PAG-IBIG FUND\nPAG-IBIG ID\nDate Issued: 09 April 2026\nValid Until: 09 April 2031\n",
    ));
    assert_eq!(pagibig.shelf, Some(ShelfKind::Ids));
    assert!(pagibig
        .store
        .as_deref()
        .expect("store")
        .eq_ignore_ascii_case("Pag-IBIG Fund"));

    let prc = checked_suggest(input(
        "scan.pdf",
        "PR0FESSIONAL REGULATION C0MMISSION\nPRC ID\nDate Issued: 10 October 2026\nValid Until: 10 October 2036\n",
    ));
    assert_eq!(prc.shelf, Some(ShelfKind::Ids));
    assert!(prc
        .store
        .as_deref()
        .expect("store")
        .eq_ignore_ascii_case("Professional Regulation Commission"));

    let print = checked_suggest(input(
        "scan.pdf",
        "BAYANIHAN PRlNT SHOP\nOFFICIAL RECEIPT\nDate: 2026-09-09\nTotal: 100.00\n",
    ));
    assert_eq!(print.store.as_deref(), Some("Bayanihan Print Shop"));
}
