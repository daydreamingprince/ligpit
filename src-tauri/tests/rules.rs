//! Golden cases for deterministic filing suggestions. All documents,
//! names, numbers and addresses below are invented for tests.

mod common;

use chrono::NaiveDate;
use common::best_cpu_duration;
use ligpit_lib::paths::{self, ShelfKind};
use ligpit_lib::rules::{
    date_order_for_region, parse_exif_date, suggest, DateOrder, DocKind, ReminderCandidate,
    ReminderKind, ReminderSource, SuggestInput, Suggestion, MAX_TEXT_BYTES,
};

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
            want_shelf: Some(ShelfKind::Medical),
            want_kind: DocKind::Medical,
            want_store: Some("Sample Hospital"),
            want_filename: "2026-12-03_Sample-Hospital.pdf",
            want_reminder: Some((
                d(2026, 12, 29),
                ReminderKind::Other,
                ReminderSource::ExplicitDate,
                false,
            )),
            ..base_case(
                "review_hospital_statement_of_account_is_medical",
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
            want_item: Some("Sourdough loaf"),
            want_filename: "2026-12-18_Fennel-and-Rye_sourdough-loaf-receipt.jpg",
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
fn french_spanish_german_month_names_and_japanese_dates_are_read() {
    let french = [
        ("janvier", 1),
        ("février", 2),
        ("mars", 3),
        ("avril", 4),
        ("mai", 5),
        ("juin", 6),
        ("juillet", 7),
        ("août", 8),
        ("septembre", 9),
        ("octobre", 10),
        ("novembre", 11),
        ("décembre", 12),
    ];
    let spanish = [
        ("enero", 1),
        ("febrero", 2),
        ("marzo", 3),
        ("abril", 4),
        ("mayo", 5),
        ("junio", 6),
        ("julio", 7),
        ("agosto", 8),
        ("septiembre", 9),
        ("octubre", 10),
        ("noviembre", 11),
        ("diciembre", 12),
    ];
    let german = [
        ("Januar", 1),
        ("Februar", 2),
        ("März", 3),
        ("April", 4),
        ("Mai", 5),
        ("Juni", 6),
        ("Juli", 7),
        ("August", 8),
        ("September", 9),
        ("Oktober", 10),
        ("November", 11),
        ("Dezember", 12),
    ];
    for (month, number) in french {
        let text = format!("ACME HARDWARE\nSALES INVOICE\nDate: 5 {month} 2026\n");
        let got = checked_suggest(input("scan.pdf", &text));
        assert_eq!(got.date, d(2026, number, 5), "French {month}");
    }
    for (month, number) in spanish {
        let text = format!("ACME HARDWARE\nSALES INVOICE\nFecha: 5 de {month} de 2026\n");
        let got = checked_suggest(input("scan.pdf", &text));
        assert_eq!(got.date, d(2026, number, 5), "Spanish {month}");
    }
    for (month, number) in german {
        let text = format!("ACME HARDWARE\nRECHNUNG\nDatum: 5. {month} 2026\n");
        let got = checked_suggest(input("scan.pdf", &text));
        assert_eq!(got.date, d(2026, number, 5), "German {month}");
    }
    let first = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nSALES INVOICE\nDate: 1er mars 2026\n",
    ));
    assert_eq!(first.date, d(2026, 3, 1));
    let spanish_de = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nSALES INVOICE\nFecha: 3 de abril de 2026\n",
    ));
    assert_eq!(spanish_de.date, d(2026, 4, 3));
    let japanese = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nSALES INVOICE\nDate: 2026年12月5日\n",
    ));
    assert_eq!(japanese.date, d(2026, 12, 5));
    let filipino_dis = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nSALES INVOICE\nPetsa: 14 Dis 2026\n",
    ));
    assert_eq!(filipino_dis.date, d(2026, 12, 14));
}

#[test]
fn new_month_words_do_not_turn_shops_or_items_into_dates() {
    for word in [
        "janvier",
        "février",
        "mars",
        "avril",
        "mai",
        "juin",
        "juillet",
        "août",
        "septembre",
        "octobre",
        "novembre",
        "décembre",
        "enero",
        "febrero",
        "marzo",
        "abril",
        "mayo",
        "junio",
        "julio",
        "agosto",
        "septiembre",
        "octubre",
        "noviembre",
        "diciembre",
        "Januar",
        "Februar",
        "März",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Dezember",
        "gennaio",
        "febbraio",
        "aprile",
        "maggio",
        "giugno",
        "luglio",
        "ottobre",
        "dicembre",
        "janeiro",
        "fevereiro",
        "março",
        "maio",
        "junho",
        "julho",
        "setembro",
        "outubro",
        "novembro",
        "dezembro",
        "januari",
        "februari",
        "maart",
        "mei",
        "augustus",
        "maret",
        "mac",
        "julai",
        "agustus",
        "ogos",
        "disember",
        "desember",
    ] {
        let upper = word.to_uppercase();
        let text = format!("CAFE {upper}\nRECEIPT\n{upper} BAR 2.00\nTotal 2.00\nCash 5.00\n");
        let got = checked_suggest(input("scan.pdf", &text));
        assert_eq!(got.date, today(), "month word {word} must not make a date");
        assert!(
            got.store
                .as_deref()
                .is_some_and(|store| store.to_lowercase().contains(&word.to_lowercase())),
            "month word {word} should keep its shop: {:?}",
            got.store
        );
        assert!(
            got.item
                .as_deref()
                .is_some_and(|item| item.to_lowercase().contains(&word.to_lowercase())),
            "month word {word} should keep its item: {:?}",
            got.item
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
    assert!(compact_name.date_needs_check);
    assert!(compact_name
        .doubtful_fields
        .iter()
        .any(|field| field == "date"));

    let compact_text = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nRECEIPT\nSerial: 20260314\nTotal: 42.10\n",
    ));
    assert_eq!(compact_text.date, today());
}

#[test]
fn camera_and_chat_file_names_date_only_when_page_has_none() {
    let printed = "ACME HARDWARE\nRECEIPT\nDate: 2026-03-14\nTotal: 42.10\n";
    for filename in [
        "IMG_20261223_101500.jpg",
        "PXL_20261223_101500.jpg",
        "IMG-20261223-WA0001.jpg",
        "Screenshot_20261223_101500.png",
        "WhatsApp Image 2026-12-23 at 10.15.00.jpeg",
        "20261223_101500.jpg",
    ] {
        let got = checked_suggest(input(filename, printed));
        assert_eq!(
            got.date,
            d(2026, 3, 14),
            "page date should win for {filename}"
        );
        assert!(
            !got.date_needs_check,
            "a printed page date needs no check for {filename}"
        );
    }

    for filename in [
        "IMG_20261223_101500.jpg",
        "PXL_20261223_101500.jpg",
        "IMG-20261223-WA0001.jpg",
        "Screenshot_20261223_101500.png",
        "WhatsApp Image 2026-12-23 at 10.15.00.jpeg",
        "20261223_101500.jpg",
    ] {
        let got = checked_suggest(input(filename, "ACME HARDWARE\nRECEIPT\nTotal: 42.10\n"));
        assert_eq!(got.date, d(2026, 12, 23), "camera date for {filename}");
        assert!(
            got.date_needs_check,
            "camera date needs a check for {filename}"
        );
        assert!(
            got.doubtful_fields.iter().any(|field| field == "date"),
            "camera date is doubtful for {filename}"
        );
    }

    let typed = checked_suggest(input("2026-01-05 dentist.pdf", printed));
    assert_eq!(typed.date, d(2026, 1, 5));
    assert!(!typed.date_needs_check);
    assert!(!typed.doubtful_fields.iter().any(|field| field == "date"));

    let typed_without_page = checked_suggest(input(
        "2026-01-05 dentist.pdf",
        "ACME HARDWARE\nRECEIPT\nTotal: 42.10\n",
    ));
    assert_eq!(typed_without_page.date, d(2026, 1, 5));
    assert!(!typed_without_page.date_needs_check);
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

    ligpit_lib::rules::testing::reset_examined_text_bytes();
    let got_at_cap = checked_suggest(input("huge.pdf", at_cap));
    let examined_at_cap = ligpit_lib::rules::testing::examined_text_bytes();
    assert_eq!(got_at_cap.date, today());

    ligpit_lib::rules::testing::reset_examined_text_bytes();
    let got_past_cap = checked_suggest(input("huge.pdf", &past_cap));
    let examined_past_cap = ligpit_lib::rules::testing::examined_text_bytes();
    eprintln!(
        "capped text examined: {} bytes at cap -> {examined_at_cap} bytes, {} bytes past cap -> {examined_past_cap} bytes",
        at_cap.len(),
        past_cap.len()
    );
    assert_eq!(
        got_past_cap.date,
        today(),
        "date past the examined cap must be ignored"
    );
    assert_eq!(got_past_cap.shelf, got_at_cap.shelf);
    assert!(examined_at_cap > 0);
    assert!(
        examined_at_cap <= MAX_TEXT_BYTES,
        "rules examined {examined_at_cap} bytes of text at the cap"
    );
    assert!(
        examined_past_cap <= MAX_TEXT_BYTES,
        "rules examined {examined_past_cap} bytes of a {} byte text; text past the cap must not be processed",
        past_cap.len()
    );
    assert_eq!(
        examined_past_cap, examined_at_cap,
        "text past the cap must cost the same work as text at the cap"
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
    assert_eq!(item_conflict.item, None);
    assert!(!item_conflict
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

    let small = best_cpu_duration(2, "rules adversarial input at 1/4 cap", || {
        let got = checked_suggest(input("noise.pdf", &small_text));
        assert_eq!(got.date, today());
        assert_eq!(got.shelf, None);
    });
    let large = best_cpu_duration(2, "rules adversarial input at cap", || {
        let got = checked_suggest(input("noise.pdf", &large_text));
        assert_eq!(got.date, today());
        assert_eq!(got.shelf, None);
    });
    let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-9);
    eprintln!(
        "adversarial input growth: {} bytes {small:?} cpu, {} bytes {large:?} cpu ({ratio:.2}x)",
        small_text.len(),
        large_text.len()
    );
    assert!(
        ratio < 8.0,
        "adversarial input must stay linear: {} bytes took {small:?} cpu, {} bytes took {large:?} cpu ({ratio:.1}x)",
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
    assert_eq!(pharmacy.item.as_deref(), Some("Amoxicillin 500mg"));
    assert_eq!(
        pharmacy.filename,
        "2026-12-20_Care-Pharmacy_amoxicillin-500mg-receipt.jpg"
    );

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
    assert!(!supermarket
        .doubtful_fields
        .iter()
        .any(|field| field == "item"));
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
fn a_total_followed_by_a_currency_sign_still_reads_as_a_till_receipt() {
    let plain = checked_suggest(input(
        "scan.jpg",
        "Greenleaf Grocery\n11 Dec 2026\nBread 49.99\nTotal 49.99\n",
    ));
    let signed = checked_suggest(input(
        "scan.jpg",
        "Greenleaf Grocery\n11 Dec 2026\nBread 49.99€\nTotal 49.99€\n",
    ));
    assert_eq!(signed.shelf, plain.shelf);
}

#[test]
fn the_same_receipt_with_and_without_each_trailing_sign_gives_the_same_shelf() {
    for sign in ligpit_lib::ocr::group::TRAILING_CURRENCY_SIGNS {
        let plain_till = "Greenleaf Grocery\n11 Dec 2026\nBread 49.99\nTotal 49.99\n";
        let signed_till =
            format!("Greenleaf Grocery\n11 Dec 2026\nBread 49.99\nTotal 49.99{sign}\n");
        let plain_till_result = checked_suggest(input("scan.jpg", plain_till));
        let signed_till_result = checked_suggest(input("scan.jpg", &signed_till));
        assert_eq!(
            plain_till_result.shelf,
            Some(ShelfKind::Receipts),
            "plain till baseline"
        );
        assert_eq!(
            signed_till_result.shelf, plain_till_result.shelf,
            "till receipt with {sign}"
        );

        let plain_total = "Greenleaf Grocery\nBread 10.00\nSUB-TOTAL 10.00\nTOTAL 10.00\n";
        let signed_total =
            format!("Greenleaf Grocery\nBread 10.00\nSUB-TOTAL 10.00{sign}\nTOTAL 10.00{sign}\n");
        let plain_total_result = checked_suggest(input("scan.jpg", plain_total));
        let signed_total_result = checked_suggest(input("scan.jpg", &signed_total));
        assert_eq!(
            plain_total_result.shelf,
            Some(ShelfKind::Receipts),
            "plain subtotal/total baseline"
        );
        assert_eq!(
            signed_total_result.shelf, plain_total_result.shelf,
            "subtotal/total receipt with {sign}"
        );

        let plain_tax = "Greenleaf Grocery\nSUB-TOTAL 10.00\nVAT 1.23\n";
        let signed_tax = format!("Greenleaf Grocery\nSUB-TOTAL 10.00{sign}\nVAT 1.23{sign}\n");
        let plain_tax_result = checked_suggest(input("scan.pdf", plain_tax));
        let signed_tax_result = checked_suggest(input("scan.pdf", &signed_tax));
        assert_eq!(
            plain_tax_result.shelf,
            Some(ShelfKind::Receipts),
            "plain subtotal/tax baseline"
        );
        assert_eq!(
            signed_tax_result.shelf, plain_tax_result.shelf,
            "subtotal/tax receipt with {sign}"
        );
    }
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

#[test]
fn hard_page_headers_are_not_store_names() {
    let got = checked_suggest(input(
        "scan.pdf",
        "PAGE 1 OF 3\nACME HARDWARE SUPPLY\n12 Sampaguita Street, Malinao City\nTel 0917-555-0100\n\
         PAGE 1 OF 1\n--------------------------------\nOFFICIAL SALES RECEIPT\n\
         Receipt No: OR-0001\nDate: 2026-03-14\nQTY DESCRIPTION AMOUNT\n1 Claw Hammer 450.00\n\
         TOTAL 450.00\nCASH 500.00\nCHANGE 50.00\nPAGE 2 OF 3 CONTINUED ON NEXT PAGE\n\
         Issued by Acme Hardware Supply.\nPAGE 3 OF 3\n",
    ));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.store.as_deref(), Some("Acme Hardware Supply"));
}

#[test]
fn hard_receipt_titles_and_products_are_recognised() {
    let service = checked_suggest(input(
        "scan.pdf",
        "PINEHAVEN AUTO WORKS\nSERVICE RECEIPT / JOB ORDER\nDate Received: September 18, 2026\n\
         Completed: September 18, 2026\nDESCRIPTION AMOUNT\nBrake Pads Front Set 148.00\n\
         Wheel Alignment 95.00\nTOTAL 243.00\nPAID VIA CARD 243.00\n\
         Service work is guaranteed for 30 days from completion date.\n",
    ));
    assert_eq!(service.shelf, Some(ShelfKind::Receipts));
    assert_eq!(service.item, None);
    assert!(!service.doubtful_fields.iter().any(|field| field == "item"));
    assert_eq!(service.reminder, None);

    let refill = checked_suggest(input(
        "scan.pdf",
        "HARBOUR SPRING REFILL\nWATER REFILLING RECEIPT\nDate: 21 May 2026\n\
         DESCRIPTION QTY PRICE AMOUNT\nPurified Water 20L 4 2.50 10.00\nTOTAL 10.00\nCASH 10.00\n",
    ));
    assert_eq!(refill.shelf, Some(ShelfKind::Receipts));
    assert_eq!(refill.item.as_deref(), Some("Purified Water 20L"));

    let bakery = checked_suggest(input(
        "scan.pdf",
        "SAGAR SWEET HOUSE\nBAKERY ORDER RECEIPT\nOrder Date: 08 August 2026\n\
         ITEM QTY PRICE TOTAL\nMilk Cake 500g 2 180.00 360.00\nTOTAL 360.00\nCASH 400.00\n",
    ));
    assert_eq!(bakery.shelf, Some(ShelfKind::Receipts));
    assert_eq!(bakery.item.as_deref(), Some("Milk Cake 500g"));

    let pharmacy = checked_suggest(input(
        "scan.pdf",
        "MALINAO FAMILY PHARMACY\nPHARMACY PRESCRIPTION RECEIPT\nDate: 26 April 2026\n\
         MEDICATION / ITEM QTY PRICE TOTAL\nVitamin D3 Capsule 1 box 620.00 620.00\n\
         TOTAL 620.00\nCASH 620.00\n",
    ));
    assert_eq!(pharmacy.shelf, Some(ShelfKind::Medical));
    assert_eq!(pharmacy.item.as_deref(), Some("Vitamin D3 Capsule"));
}

#[test]
fn hard_table_headers_are_not_item_names() {
    let bill = checked_suggest(input(
        "scan.pdf",
        "MALINAO WATER DISTRICT\nWATER UTILITY STATEMENT\nDate: March 10, 2026\n\
         DESCRIPTION QTY PRICE AMOUNT\nMinimum charge 220.00\nTotal 220.00\nDue Date: March 25, 2026\n",
    ));
    assert_eq!(bill.shelf, Some(ShelfKind::Bills));
    assert_eq!(bill.item.as_deref(), Some("water"));

    let receipt = checked_suggest(input(
        "scan.pdf",
        "MALINAO HARDWARE SUPPLY\nSUPERMARKET RECEIPT\nDate: February 5, 2026\n\
         ITEM QTY PRICE TOTAL\nRice 25kg 1 1250.00 1250.00\nTOTAL 1250.00\nCASH 1500.00\nCHANGE 250.00\n",
    ));
    assert_eq!(receipt.shelf, Some(ShelfKind::Receipts));
    assert_eq!(receipt.item.as_deref(), Some("Rice 25kg"));
}

#[test]
fn price_per_liter_header_is_not_an_item() {
    let fuel = checked_suggest(input(
        "scan.jpg",
        "ALON POLARIS FUEL STATION\nBrgy. Masaya, Sample City\nSALES RECEIPT\n\
         Pump 03  Date: 11 Nov 2026\nDiesel 25.00 L\nPrice/Liter PHP 29.00/L\n\
         TOTAL PHP 725.00\nCASH PHP 1,000.00\nCHANGE PHP 275.00\n\
         Thank you for fueling with us!\n",
    ));
    assert_eq!(fuel.shelf, Some(ShelfKind::Receipts));
    assert_ne!(fuel.item.as_deref(), Some("Price/Liter"));
    assert_eq!(fuel.item, None);
}

#[test]
fn hard_bill_titles_survive_valid_id_boilerplate() {
    for (name, text, want_item) in [
        (
            "electric",
            "MALINAO ELECTRIC COOPERATIVE\nELECTRICITY BILL / STATEMENT OF ACCOUNT\n\
             Statement Date: April 5, 2026\nAmount Due: PHP 1,738.50\nDue Date: April 25, 2026\n\
             Senior citizen discounts require a valid ID copy.\n",
            Some("electricity"),
        ),
        (
            "credit",
            "CASCADE CARD SERVICES\nCREDIT CARD STATEMENT\nStatement Date: June 12, 2026\n\
             Amount Due: USD 744.85\nDue Date: July 2, 2026\n\
             Senior citizen discounts require a valid ID copy.\n",
            None,
        ),
        (
            "broadband",
            "SAGAR BROADBAND SERVICES\nBROADBAND STATEMENT OF ACCOUNT\n\
             Statement Date: August 25, 2026\nAmount Due: INR 1,000.64\nDue Date: September 10, 2026\n\
             Senior citizen discounts require a valid ID copy.\n",
            Some("broadband"),
        ),
        (
            "tuition",
            "SANTA CLARA LEARNING ACADEMY\nSCHOOL TUITION STATEMENT\n\
             Statement Date: June 1, 2026\nTotal Amount Due: PHP 6,220.00\nDue Date: June 15, 2026\n\
             Senior citizen discounts require a valid ID copy.\n",
            Some("tuition"),
        ),
        (
            "premium",
            "SOL Y MAR SEGUROS\nINSURANCE PREMIUM NOTICE\nStatement Date: April 14, 2026\n\
             Total Premium Due: MXN 1,625.00\nDue Date: May 5, 2026\n\
             Senior citizen discounts require a valid ID copy.\n",
            Some("insurance premium"),
        ),
    ] {
        let got = checked_suggest(input("scan.pdf", text));
        assert_eq!(got.shelf, Some(ShelfKind::Bills), "{name}: shelf");
        assert_eq!(got.item.as_deref(), want_item, "{name}: item");
    }
}

#[test]
fn hard_more_id_titles_are_recognised() {
    for (name, text, want_store, want_item, want_expiry) in [
        (
            "voter",
            "PORT MERIDIAN ELECTORAL OFFICE\nVOTER REGISTRATION CARD\n\
             Date of Birth: 11 February 1985\nDate Registered: 01 June 2026\n\
             Valid Until: 01 June 2032\nVoter No: VR-0000048\n",
            "Port Meridian Electoral Office",
            "voter registration card",
            d(2032, 6, 1),
        ),
        (
            "health",
            "HARBOUR SHIELD INSURANCE\nHEALTH INSURANCE MEMBERSHIP CARD\n\
             Date of Birth: 27 April 1993\nDate Issued: 14 June 2026\n\
             Validity Date: 14 June 2027\nMember No: HI-0000050\n",
            "Harbour Shield Insurance",
            "health insurance",
            d(2027, 6, 14),
        ),
        (
            "social",
            "SOCIAL PENSION OFFICE\nSOCIAL INSURANCE MEMBERSHIP CARD\n\
             Date of Birth: 10 October 1984\nDate Issued: 14 February 2026\n\
             Valid Until: 14 February 2031\nMember No: SI-0000053\n",
            "Social Pension Office",
            "social insurance",
            d(2031, 2, 14),
        ),
        (
            "tax",
            "BUREAU OF INTERNAL REVENUE\nTAX IDENTIFICATION CARD\n\
             Date of Birth: 25 January 1995\nDate Issued: June 1, 2026\n\
             Valid Until: June 1, 2031\nTIN: TIN-0000052\n",
            "Bureau of Internal Revenue",
            "tax identification card",
            d(2031, 6, 1),
        ),
        (
            "professional",
            "PROFESSIONAL REGULATION BOARD\nPROFESSIONAL LICENSE / REGISTRATION CARD\n\
             Date of Birth: May 17, 1989\nDate Issued: October 10, 2026\n\
             Valid Until: October 10, 2036\nLicense No: PL-0000054\n",
            "Professional Regulation Board",
            "professional license",
            d(2036, 10, 10),
        ),
    ] {
        let got = checked_suggest(input("scan.pdf", text));
        assert_eq!(got.shelf, Some(ShelfKind::Ids), "{name}: shelf");
        assert_eq!(got.store.as_deref(), Some(want_store), "{name}: store");
        assert_eq!(got.item.as_deref(), Some(want_item), "{name}: item");
        assert_eq!(
            got.reminder.map(|entry| entry.date),
            Some(want_expiry),
            "{name}: reminder"
        );
    }
    let health = checked_suggest(input(
        "scan.pdf",
        "HARBOUR SHIELD INSURANCE\nHEALTH INSURANCE MEMBERSHIP CARD\n\
         Date Issued: 14 June 2026\nValidity Date: 14 June 2027\n",
    ));
    assert_eq!(health.date, d(2026, 6, 14));
    assert!(!health.date_needs_check);
    assert!(!health.doubtful_fields.iter().any(|field| field == "date"));
}

#[test]
fn hard_medical_report_titles_are_recognised() {
    for (name, text, want_item) in [
        (
            "ultrasound",
            "PINEHAVEN IMAGING CENTER\nULTRASOUND REPORT / IMAGING\nStudy Date: May 11, 2026\n\
             Patient: Rowan Sample\nFindings: normal.\n",
            Some("ultrasound report"),
        ),
        (
            "therapy",
            "THORNFIELD PHYSIO CLINIC\nPHYSICAL THERAPY PLAN\nDate: 09 January 2026\n\
             Patient: Sienna Sample\nCondition: low back strain\n",
            Some("physical therapy plan"),
        ),
        (
            "ecg",
            "SAGAR HEART CENTRE\nECG REPORT / ELECTROCARDIOGRAM\nRecorded: 19 September 2026\n\
             Patient: Priya Sample\nPhysician: Dr. S. Menon\n",
            Some("ecg report"),
        ),
        (
            "dental",
            "MASAYA DENTAL CLINIC\nDENTAL TREATMENT PLAN\nDate: May 15, 2026\n\
             Patient: Danilo Sample\nDentist: Dr. F. Lumbao\n",
            Some("dental treatment plan"),
        ),
        (
            "vaccine",
            "NEUSTADT KINDERKLINIK\nVACCINATION RECORD CARD\nCurrent visit date: 19 August 2026\n\
             Patient: Lukas Sample\nNext dose due on 19 February 2027.\n",
            Some("vaccination record"),
        ),
        (
            "pediatric",
            "HARBOUR CHILDREN'S CLINIC\nPEDIATRIC CONSULTATION RECORD\nVisit Date: 01 December 2026\n\
             Patient: Mei Sample\nNext well-child visit: 15 December 2026.\n",
            Some("pediatric consultation"),
        ),
        (
            "discharge",
            "PORT MERIDIAN GENERAL HOSPITAL\nDISCHARGE SUMMARY\nAdmitted: March 28, 2026\n\
             Discharged: 03 April 2026\nPatient: Owen Sample\n\
             Follow-up clinic visit scheduled on 17 April 2026.\n",
            Some("discharge summary"),
        ),
    ] {
        let got = checked_suggest(input("scan.pdf", text));
        assert_eq!(got.shelf, Some(ShelfKind::Medical), "{name}: shelf");
        assert_eq!(got.item.as_deref(), want_item, "{name}: item");
    }
}

#[test]
fn hard_primary_dates_beat_secondary_and_report_dates() {
    let lab = checked_suggest(input(
        "scan.pdf",
        "MASAYA MEDICAL CLINIC\nLABORATORY REPORT / COMPLETE BLOOD COUNT\n\
         Patient: Tala Sample\nCollected: March 3, 2026\nReported: March 4, 2026\nWBC 6.2\n",
    ));
    assert_eq!(lab.date, d(2026, 3, 4));
    assert!(!lab.date_needs_check);

    let discharge = checked_suggest(input(
        "scan.pdf",
        "PORT MERIDIAN GENERAL HOSPITAL\nDISCHARGE SUMMARY\nAdmitted: March 28, 2026\n\
         Discharged: 03 April 2026\nPatient: Owen Sample\n\
         Follow-up clinic visit scheduled on 17 April 2026.\n",
    ));
    assert_eq!(discharge.date, d(2026, 4, 3));
    assert_eq!(
        discharge.reminder.map(|entry| entry.date),
        Some(d(2026, 4, 17))
    );

    let folio = checked_suggest(input(
        "scan.pdf",
        "HARBOUR BREEZE LODGE\nGUEST FOLIO / RECEIPT\nIssued: 12 October 2026\n\
         Check-in: 10 October 2026   Check-out: 12 October 2026\nRoom: 204\n\
         TOTAL 580.00\nSETTLED BY CARD\n\
         Promo rate was valid for bookings made 1 September 2026 to 15 October 2026.\n",
    ));
    assert_eq!(folio.date, d(2026, 10, 12));
    assert!(!folio.date_needs_check);
    assert_eq!(folio.reminder, None);

    let bill = checked_suggest(input(
        "scan.pdf",
        "MALINAO ELECTRIC COOPERATIVE\nELECTRICITY BILL / STATEMENT OF ACCOUNT\n\
         Statement Date: April 5, 2026\nBilling Period: 4 March 2026 to 4 April 2026\n\
         Reading Date: 4 April 2026\nAmount Due: PHP 1,738.50\nDue Date: April 25, 2026\n",
    ));
    assert_eq!(bill.date, d(2026, 4, 5));
    assert!(!bill.date_needs_check);

    let pickup = checked_suggest(input(
        "scan.pdf",
        "THORNFIELD PRINT SHOP\nPRINT SHOP JOB RECEIPT\nOrder Date: 30 November 2026\n\
         Pickup Date: 1 December 2026\nTotal 140.00\nPAID VIA CARD\n",
    ));
    assert_eq!(pickup.date, d(2026, 11, 30));
    assert!(!pickup.date_needs_check);
}

#[test]
fn hard_promo_and_points_dates_are_not_receipt_reminders() {
    let points = checked_suggest(input(
        "scan.pdf",
        "MASAGANA FRESH MARKET\nSUPERMARKET RECEIPT\nDate: Pebrero 5, 2026\n\
         Rice 25kg 1250.00\nTOTAL 1250.00\nCASH 1500.00\n\
         Promo period: 01 Pebrero 2026 to 28 Pebrero 2026\n\
         Points expire on 31 Mayo 2026.\n",
    ));
    assert_eq!(points.shelf, Some(ShelfKind::Receipts));
    assert_eq!(points.reminder, None);

    let service = checked_suggest(input(
        "scan.pdf",
        "PINEHAVEN AUTO WORKS\nSERVICE RECEIPT / JOB ORDER\nDate Received: September 18, 2026\n\
         Brake Pads 148.00\nTOTAL 148.00\nCASH 200.00\n\
         Service work is guaranteed for 30 days from completion date.\n",
    ));
    assert_eq!(service.reminder, None);

    let folio = checked_suggest(input(
        "scan.pdf",
        "HARBOUR BREEZE LODGE\nGUEST FOLIO / RECEIPT\nIssued: 12 October 2026\n\
         Check-in: 10 October 2026   Check-out: 12 October 2026\nRoom: 204\n\
         TOTAL 580.00\nSETTLED BY CARD\n\
         Mini-bar items are settled at check-out.\n\
         Promo rate was valid for bookings made 1 September 2026 to 15 October 2026.\n",
    ));
    assert_eq!(folio.shelf, Some(ShelfKind::Receipts));
    assert_eq!(folio.reminder, None);
}

#[test]
fn hard_coverage_period_end_yields_to_explicit_due_date() {
    let got = checked_suggest(input(
        "scan.pdf",
        "SOL Y MAR SEGUROS\nINSURANCE PREMIUM NOTICE\nStatement Date: 14 April 2026\n\
         Coverage Period: 14 April 2026 to 14 April 2027\n\
         Total Premium Due: MXN 1,625.00\nDue Date: 05 May 2026\n",
    ));
    assert_eq!(got.shelf, Some(ShelfKind::Bills));
    assert_eq!(got.reminder.map(|entry| entry.date), Some(d(2026, 5, 5)));
}

#[test]
fn hard_filipino_contract_end_and_follow_up_make_reminders() {
    let rental = checked_suggest(input(
        "scan.pdf",
        "GINOONG RAMON VILLANUEVA\nKONTRATA SA UPAHAN / RENTAL CONTRACT\n\
         Petsa: Mayo 9, 2026\nUpahan bawat buwan: PHP 8,000.00\n\
         Magtatapos ang kontrata: Hunyo 9, 2026.\n",
    ));
    assert_eq!(rental.shelf, Some(ShelfKind::Important));
    assert_eq!(rental.item.as_deref(), Some("rental contract"));
    assert_eq!(rental.reminder.map(|entry| entry.date), Some(d(2026, 6, 9)));

    let clinic = checked_suggest(input(
        "scan.pdf",
        "MASAYA DENTAL CLINIC\nDENTAL TREATMENT PLAN\nDate: May 15, 2026\n\
         Patient: Danilo Sample\nNext appointment: June 12, 2026.\n",
    ));
    assert_eq!(clinic.shelf, Some(ShelfKind::Medical));
    assert_eq!(
        clinic.reminder.map(|entry| entry.date),
        Some(d(2026, 6, 12))
    );
}

#[test]
fn hard_important_titles_set_specific_items() {
    for (name, text, want_item) in [
        (
            "permit",
            "CITY LICENSING OFFICE\nBUSINESS PERMIT\nDate Issued: February 3, 2026\n\
             Valid Until: December 31, 2026\nBusiness Name: Masagana Hardware Trading\n\
             This permit must be displayed at the business premises.\n",
            Some("business permit"),
        ),
        (
            "deed",
            "PORT MERIDIAN LAND REGISTRY\nDEED OF SALE\nDate Executed: 19 February 2026\n\
             Notices may be delivered by hand or registered mail.\n",
            Some("deed of sale"),
        ),
        (
            "poa",
            "HARBOUR LEGAL CHAMBERS\nSPECIAL POWER OF ATTORNEY\nDate: 26 October 2026\n\
             Valid Until: 26 October 2027\nThis letter authorizes an agent.\n",
            Some("power of attorney"),
        ),
        (
            "admission",
            "SAGAR INSTITUTE OF TECHNOLOGY\nADMISSION LETTER / OFFER OF ENROLLMENT\n\
             Date: 02 May 2026\nWe are pleased to offer you a place in Diploma in Computer Applications.\n\
             Please confirm acceptance by 2 June 2026.\n",
            Some("school letter"),
        ),
        (
            "declaration",
            "CITY ASSESSOR'S OFFICE\nTAX DECLARATION\nDate: July 14, 2026\n\
             Next Revision: March 31, 2027\nThis declaration reflects the assessed value.\n",
            Some("tax declaration"),
        ),
        (
            "registration",
            "KAURI BAY TRANSPORT OFFICE\nCERTIFICATE OF REGISTRATION\nDate Issued: 03 April 2026\n\
             Registration Expires: 03 April 2027\nRegistered Owner: Thabo Sample\n",
            Some("certificate of registration"),
        ),
    ] {
        let got = checked_suggest(input("scan.pdf", text));
        assert_eq!(got.shelf, Some(ShelfKind::Important), "{name}: shelf");
        assert_eq!(got.item.as_deref(), want_item, "{name}: item");
    }
}

#[test]
fn hard_warranty_product_labels_and_dash_free_labels_are_recognised() {
    for (name, text, want_item) in [
        (
            "tool",
            "SAMPAGUITA TOOLS\nLIMITED WARRANTY CERTIFICATE\nTool / Equipment: Cordless Drill\n\
             Purchase Date: 03/03/2026\nValid Until: March 3, 2028\n",
            Some("Cordless Drill"),
        ),
        (
            "furniture",
            "LOLO PEDRO FURNITURE HOUSE\nFURNITURE WARRANTY CERTIFICATE\nFurniture: Dining Table\n\
             Date of Purchase: April 30, 2026\nCoverage Until: April 30, 2029\n",
            Some("Dining Table"),
        ),
        (
            "battery",
            "SAGAR AUTO PARTS\nBATTERY WARRANTY CARD\nBattery: Motorcycle Battery\n\
             Purchase Date: 19 September 2026\nReplacement Eligibility Until: 19 March 2028\n",
            Some("Motorcycle Battery"),
        ),
        (
            "solar",
            "THORNFIELD SOLAR CO\nPERFORMANCE WARRANTY DOCUMENT\nSystem: Solar Panels\n\
             Installation / Purchase Date: 12 October 2026\nWarranty Expiry: 12 October 2036\n",
            Some("Solar Panels"),
        ),
        (
            "device",
            "NORTHLINE ELECTRONICS\nPRODUCT WARRANTY AND PROTECTION PLAN\nDevice: Laptop\n\
             Purchase Date: August 19, 2026\nWarranty End Date: August 19, 2028\n",
            Some("Laptop"),
        ),
    ] {
        let got = checked_suggest(input("scan.pdf", text));
        assert_eq!(got.shelf, Some(ShelfKind::Warranties), "{name}: shelf");
        assert_eq!(got.item.as_deref(), want_item, "{name}: item");
    }
}

#[test]
fn hard_unknown_plain_dates_are_flagged_for_checking() {
    let shopping = checked_suggest(input(
        "scan.pdf",
        "PAMILIHAN / GROCERY LIST\nStore: Sa palengke muna\nBigas 2 kilo\nItlog 12\nTawagan si Nanay sa 0918-555-0101\n",
    ));
    assert_eq!(shopping.shelf, None);
    assert_eq!(shopping.store, None);
    assert!(shopping.date_needs_check || shopping.doubtful_fields.iter().any(|f| f == "date"));

    let notes = checked_suggest(input(
        "scan.pdf",
        "WEEKLY TO-DO LIST\nWeek of 12 January 2026\nWater the herbs\nSort the mail\n",
    ));
    assert_eq!(notes.shelf, None);
    assert!(notes.date_needs_check || notes.doubtful_fields.iter().any(|f| f == "date"));
}

#[test]
fn q1b_a_invoice_date_uses_invoice_date() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Marlow Tools\nINVOICE\nOrder placed: 2026-10-28\nDate: 2026-11-03\n\
         Bill to: Sam Reyes\nDescription Qty Price\nHex key set 1 250.00\nTotal 250.00\n",
    ));
    assert_eq!(got.date, d(2026, 11, 3));
    assert!(!got.date_needs_check);
    assert_eq!(got.store.as_deref(), Some("Marlow Tools"));
    assert_eq!(got.item.as_deref(), Some("Hex key set"));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.reminder, None);
}

#[test]
fn q1b_b_cafe_name_with_branch_word_is_not_trimmed() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Olive Branch Cafe\nOfficial Receipt\nDate: 14 Nov 2026\n\
         Flat white 1 150.00\nBanana loaf 1 95.00\nTotal 245.00\n",
    ));
    assert_eq!(got.date, d(2026, 11, 14));
    assert_eq!(got.store.as_deref(), Some("Olive Branch Cafe"));
    assert_eq!(got.item, None);
    assert!(!got.doubtful_fields.iter().any(|field| field == "item"));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.reminder, None);
}

#[test]
fn q1b_c_furniture_world_is_store_not_item_label() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Furniture World\nSales Invoice\nDate: 14 Nov 2026\n\
         Oak side table 1 4,500.00\nFelt pads 1 80.00\nTotal 4,580.00\n",
    ));
    assert_eq!(got.date, d(2026, 11, 14));
    assert_eq!(got.store.as_deref(), Some("Furniture World"));
    assert_eq!(got.item, None);
    assert!(!got.doubtful_fields.iter().any(|field| field == "item"));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
}

#[test]
fn q1b_d_admission_offer_deadline_is_reminder() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Harbor College\nAdmission Letter\nDate: 1 Dec 2026\n\
         We are pleased to offer you a place.\nAccept this offer by 15 Jan 2027.\n",
    ));
    assert_eq!(got.date, d(2026, 12, 1));
    assert_eq!(got.store.as_deref(), Some("Harbor College"));
    assert_eq!(got.shelf, Some(ShelfKind::Important));
    assert_eq!(got.reminder.map(|r| r.date), Some(d(2027, 1, 15)));
}

#[test]
fn q1b_e_points_advert_does_not_hide_payment_due_date() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Northwind Bank\nCredit Card Statement\nStatement Date: 5 Dec 2026\n\
         You earned 420 points this month.\nPayment due date: 30 Dec 2026\n\
         Total amount due 3,200.00\n",
    ));
    assert_eq!(got.date, d(2026, 12, 5));
    assert_eq!(got.store.as_deref(), Some("Northwind Bank"));
    assert_eq!(got.shelf, Some(ShelfKind::Bills));
    assert_eq!(got.reminder.map(|r| r.date), Some(d(2026, 12, 30)));
}

#[test]
fn q1b_f_grocery_receipt_stays_in_receipts() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Greenleaf Grocery\nOfficial Receipt\nDate: 9 Dec 2026\n\
         Dental floss 1 85.00\nRice 5kg 1 310.00\nTotal 395.00\n",
    ));
    assert_eq!(got.date, d(2026, 12, 9));
    assert_eq!(got.store.as_deref(), Some("Greenleaf Grocery"));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.reminder, None);
}

#[test]
fn q1b_g_las_vegas_water_bill_item_is_water_not_gas() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Desert Water District\nWater Bill\nLas Vegas NV\nBill Date: 3 Dec 2026\n\
         Due Date: 28 Dec 2026\nAmount due 61.20\n",
    ));
    assert_eq!(got.date, d(2026, 12, 3));
    assert_eq!(got.store.as_deref(), Some("Desert Water District"));
    assert_eq!(got.shelf, Some(ShelfKind::Bills));
    assert_eq!(got.item.as_deref(), Some("water"));
    assert_eq!(got.reminder.map(|r| r.date), Some(d(2026, 12, 28)));
}

#[test]
fn q1b_h_seller_label_names_shop_when_no_letterhead() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Order Receipt\nSeller: Bright Lamps\nDate: 2 Dec 2026\n\
         Desk lamp 1 899.00\nShipping 1 60.00\nTotal 959.00\n",
    ));
    assert_eq!(got.date, d(2026, 12, 2));
    assert_eq!(got.store.as_deref(), Some("Bright Lamps"));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.reminder, None);
}

#[test]
fn q1b_i_service_receipt_title_is_not_store_and_item_is_full() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Volt Garage\nService Receipt\nDate: 2 Dec 2026\n\
         Battery replacement labour 1 1,200.00\nBrake fluid 1 300.00\nTotal 1,500.00\n",
    ));
    assert_eq!(got.date, d(2026, 12, 2));
    assert_eq!(got.store.as_deref(), Some("Volt Garage"));
    assert_eq!(got.item, None);
    assert!(!got.doubtful_fields.iter().any(|field| field == "item"));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
}

#[test]
fn q1b_j_receipt_warranty_duration_still_reminds() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Cool Home Appliances\nOfficial Receipt\nDate: 2 Dec 2026\n\
         Electric fan 1 1,900.00\nWarranty: 1 year from date of purchase\nTotal 1,900.00\n",
    ));
    assert_eq!(got.date, d(2026, 12, 2));
    assert_eq!(got.store.as_deref(), Some("Cool Home Appliances"));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.reminder.map(|r| r.date), Some(d(2027, 12, 2)));
}

#[test]
fn q1b_k_warranty_card_rice_cooker() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Cool Home Appliances\nWarranty Card\nProduct: Rice cooker\n\
         Date of purchase: 2 Dec 2026\nWarranty period: 1 year\n",
    ));
    assert_eq!(got.date, d(2026, 12, 2));
    assert_eq!(got.store.as_deref(), Some("Cool Home Appliances"));
    assert_eq!(got.item.as_deref(), Some("Rice cooker"));
    assert_eq!(got.shelf, Some(ShelfKind::Warranties));
    assert_eq!(got.reminder.map(|r| r.date), Some(d(2027, 12, 2)));
}

#[test]
fn q1b_l_rental_contract_end_date_reminder() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Rental Contract\nLandlord: Ana Cruz\nDated 1 Dec 2026\n\
         The tenant may renew with special offer terms.\nContract ends on 30 Nov 2027\n",
    ));
    assert_eq!(got.date, d(2026, 12, 1));
    assert_eq!(got.store.as_deref(), Some("Ana Cruz"));
    assert_eq!(got.item.as_deref(), Some("rental contract"));
    assert_eq!(got.shelf, Some(ShelfKind::Important));
    assert_eq!(got.reminder.map(|r| r.date), Some(d(2027, 11, 30)));
}

#[test]
fn q1b_m_electricity_bill_with_gas_word_item_is_electricity() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Bay Power\nElectricity Bill\nStatement Date: 1 Dec 2026\nDue date: 20 Dec 2026\n\
         Generation from natural gas 40.20\nTransmission 20.10\nTotal amount due 60.30\n",
    ));
    assert_eq!(got.date, d(2026, 12, 1));
    assert_eq!(got.store.as_deref(), Some("Bay Power"));
    assert_eq!(got.shelf, Some(ShelfKind::Bills));
    assert_eq!(got.item.as_deref(), Some("electricity"));
    assert_eq!(got.reminder.map(|r| r.date), Some(d(2026, 12, 20)));
}

#[test]
fn q1b_n_parking_receipt_has_no_time_out_item() {
    let got = checked_suggest(input(
        "scan.pdf",
        "City Parking\nReceipt No 5521\nDate: 7 Dec 2026\n\
         Time in 09:14\nTime out 11.30\nParking fee 60.00\nTotal 60.00\n",
    ));
    assert_eq!(got.date, d(2026, 12, 7));
    assert_eq!(got.store.as_deref(), Some("City Parking"));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.item, None);
    assert_eq!(got.reminder, None);
}

#[test]
fn q1b_o_reward_advert_does_not_hide_pay_by_reminder() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Safe Harbor Insurance\nPremium Notice\nDate: 1 Dec 2026\n\
         Reward members save more.\nPay by 31 Dec 2026\nAmount due 5,000.00\n",
    ));
    assert_eq!(got.date, d(2026, 12, 1));
    assert_eq!(got.store.as_deref(), Some("Safe Harbor Insurance"));
    assert_eq!(got.shelf, Some(ShelfKind::Bills));
    assert_eq!(got.reminder.map(|r| r.date), Some(d(2026, 12, 31)));
}

#[test]
fn q1b_p_voucher_expiry_is_not_document_date_or_reminder() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Pizza Corner\nFree drink voucher\nOffer valid until 31 Jan 2027\n",
    ));
    assert_eq!(got.date, today());
    assert_eq!(got.reminder, None);
    assert_eq!(got.shelf, None);
    assert!(got.doubtful_fields.iter().any(|field| field == "date"));
}

#[test]
fn q1b_q_vaccination_inside_item_line_does_not_beat_receipt_title() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Paws Vet Supply\nOfficial Receipt\nDate: 6 Dec 2026\n\
         Dog vaccination card holder 1 120.00\nLeash 1 250.00\nTotal 370.00\n",
    ));
    assert_eq!(got.date, d(2026, 12, 6));
    assert_eq!(got.store.as_deref(), Some("Paws Vet Supply"));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.reminder, None);
}

#[test]
fn q1b_r_system_company_item_is_internet_not_one_internet() {
    let got = checked_suggest(input(
        "scan.pdf",
        "System One Internet\nInternet Bill\nBill Date: 1 Dec 2026\nDue Date: 21 Dec 2026\n\
         System maintenance on Sunday\nTotal amount due 1,499.00\n",
    ));
    assert_eq!(got.date, d(2026, 12, 1));
    assert_eq!(got.store.as_deref(), Some("System One Internet"));
    assert_eq!(got.shelf, Some(ShelfKind::Bills));
    assert_eq!(got.item.as_deref(), Some("internet"));
    assert!(!got.doubtful_fields.iter().any(|field| field == "item"));
    assert_eq!(got.reminder.map(|r| r.date), Some(d(2026, 12, 21)));
}

#[test]
fn q1b_gas_word_inside_a_place_name_does_not_make_a_gas_item() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Desert Card Services\nCredit Card Statement\nLas Vegas NV\n\
         Statement Date: 3 Dec 2026\nTotal amount due 61.20\n",
    ));
    assert_eq!(got.shelf, Some(ShelfKind::Bills));
    assert_eq!(got.item, None);
}

#[test]
fn q1b_date_label_guard_stops_at_the_end_of_its_line() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Harbor College\nADMISSION LETTER\nDate:\nDescription of visit\n1 Dec 2026\n\
         Date: 5 Dec 2026\n",
    ));
    assert_eq!(got.date, d(2026, 12, 1));
    assert!(got.date_needs_check);
    assert_eq!(got.alt_date, Some(d(2026, 12, 5)));
}

#[test]
fn q1b_extra_papers_hold_the_line() {
    struct ExtraCase {
        name: &'static str,
        text: &'static str,
        date: NaiveDate,
        store: Option<&'static str>,
        item: Option<&'static str>,
        shelf: Option<ShelfKind>,
        reminder: Option<NaiveDate>,
    }
    use ShelfKind::{Bills, Important, Receipts, Warranties};
    let cases = [
        ExtraCase {
            name: "e1_points_before_card_due",
            text: "Harbor Credit Union\nCredit Card Statement\nStatement Date: 4 Jan 2027\n\
                   Bonus points posted this week.\nPayment due date: 29 Jan 2027\n\
                   Total amount due 1,200.00\n",
            date: d(2027, 1, 4),
            store: Some("Harbor Credit Union"),
            item: None,
            shelf: Some(Bills),
            reminder: Some(d(2027, 1, 29)),
        },
        ExtraCase {
            name: "e2_promo_receipt_points_expiry",
            text: "Cedar Grocery\nOfficial Receipt\nDate: 8 Jan 2027\n\
                   Bread 1 50.00\nMilk 1 80.00\nPromo points valid until 31 Mar 2027\nTotal 130.00\n",
            date: d(2027, 1, 8),
            store: Some("Cedar Grocery"),
            item: None,
            shelf: Some(Receipts),
            reminder: None,
        },
        ExtraCase {
            name: "e3_coupon_offer",
            text: "Beach Cafe\nCold drink voucher\nOffer valid until 28 Feb 2027\n",
            date: today(),
            store: Some("Beach Cafe"),
            item: None,
            shelf: None,
            reminder: None,
        },
        ExtraCase {
            name: "e4_reward_before_premium_due",
            text: "Summit Insurance\nPremium Notice\nDate: 2 Jan 2027\n\
                   Members earn rewards on every payment.\nPay by 27 Jan 2027\nAmount due 4,000.00\n",
            date: d(2027, 1, 2),
            store: Some("Summit Insurance"),
            item: None,
            shelf: Some(Bills),
            reminder: Some(d(2027, 1, 27)),
        },
        ExtraCase {
            name: "e5_offer_terms_before_contract_end",
            text: "Lease Contract\nLandlord: Marta Silva\nDated 15 Jan 2027\n\
                   Ask about our special offer terms.\nContract ends on 14 Jan 2028\n",
            date: d(2027, 1, 15),
            store: Some("Marta Silva"),
            item: Some("tenancy letter"),
            shelf: Some(Important),
            reminder: Some(d(2028, 1, 14)),
        },
        ExtraCase {
            name: "e6_receipt_with_warranty_years",
            text: "Bright Home\nOfficial Receipt\nDate: 20 Feb 2027\n\
                   Blender 1 2,500.00\nKettle 1 500.00\nWarranty: 2 years from purchase\nTotal 3,000.00\n",
            date: d(2027, 2, 20),
            store: Some("Bright Home"),
            item: None,
            shelf: Some(Receipts),
            reminder: Some(d(2029, 2, 20)),
        },
        ExtraCase {
            name: "e7_service_guarantee_is_not_warranty",
            text: "Fixit Garage\nService Receipt\nDate: 6 Mar 2027\n\
                   Oil change 1 900.00\nBrake check 1 200.00\n\
                   Service work is guaranteed for 60 days from completion date.\n\
                   Total 1,100.00\n",
            date: d(2027, 3, 6),
            store: Some("Fixit Garage"),
            item: None,
            shelf: Some(Receipts),
            reminder: None,
        },
        ExtraCase {
            name: "e8_seller_without_letterhead",
            text: "Order Receipt\nSeller: Ironwood Tools\nDate: 9 Mar 2027\n\
                   Wrench 1 500.00\nScrewdriver 1 100.00\nTotal 600.00\n",
            date: d(2027, 3, 9),
            store: Some("Ironwood Tools"),
            item: None,
            shelf: Some(Receipts),
            reminder: None,
        },
        ExtraCase {
            name: "e9_furniture_shop_and_colon_product",
            text: "Furniture Barn\nSales Invoice\nDate: 10 Mar 2027\n\
                   Furniture: Oak chair 1 3,000.00\nTotal 3,000.00\n",
            date: d(2027, 3, 10),
            store: Some("Furniture Barn"),
            item: Some("Oak chair"),
            shelf: Some(Receipts),
            reminder: None,
        },
        ExtraCase {
            name: "e10_system_shop_internet_bill",
            text: "System Works\nInternet Bill\nBill Date: 12 Mar 2027\nDue Date: 30 Mar 2027\n\
                   Total amount due 999.00\n",
            date: d(2027, 3, 12),
            store: Some("System Works"),
            item: Some("internet"),
            shelf: Some(Bills),
            reminder: Some(d(2027, 3, 30)),
        },
        ExtraCase {
            name: "e11_battery_shop_warranty",
            text: "Battery House\nBattery Warranty Card\nBattery: 12V Battery\n\
                   Purchase Date: 14 Mar 2027\nWarranty: 18 months\n",
            date: d(2027, 3, 14),
            store: Some("Battery House"),
            item: Some("12V Battery"),
            shelf: Some(Warranties),
            reminder: Some(d(2028, 9, 14)),
        },
        ExtraCase {
            name: "e12_vaccination_record_folder_receipt",
            text: "Paws & Claws\nOfficial Receipt\nDate: 16 Mar 2027\n\
                   Vaccination record folder 1 150.00\nCat toy 1 200.00\nTotal 350.00\n",
            date: d(2027, 3, 16),
            store: Some("Paws & Claws"),
            item: None,
            shelf: Some(Receipts),
            reminder: None,
        },
        ExtraCase {
            name: "e13_warranty_card_item_receipt",
            text: "Corner Shop\nOfficial Receipt\nDate: 17 Mar 2027\n\
                   Warranty card 1 20.00\nPen 1 15.00\nTotal 35.00\n",
            date: d(2027, 3, 17),
            store: Some("Corner Shop"),
            item: None,
            shelf: Some(Receipts),
            reminder: None,
        },
        ExtraCase {
            name: "e14_passport_cover_receipt",
            text: "Travel Store\nOfficial Receipt\nDate: 18 Mar 2027\n\
                   Passport cover 1 250.00\nMap 1 120.00\nTotal 370.00\n",
            date: d(2027, 3, 18),
            store: Some("Travel Store"),
            item: None,
            shelf: Some(Receipts),
            reminder: None,
        },
        ExtraCase {
            name: "e15_contract_paper_receipt",
            text: "Stationery Hub\nOfficial Receipt\nDate: 19 Mar 2027\n\
                   Contract paper 1 80.00\nFolder 1 40.00\nTotal 120.00\n",
            date: d(2027, 3, 19),
            store: Some("Stationery Hub"),
            item: None,
            shelf: Some(Receipts),
            reminder: None,
        },
        ExtraCase {
            name: "e16_points_before_policy_cover",
            text: "Harbor Insurance\nInsurance Policy\nDate: 5 Jan 2027\n\
                   Members earn points on every renewal.\n\
                   Coverage Period: 1 Jan 2027 to 31 Dec 2027\n",
            date: d(2027, 1, 5),
            store: Some("Harbor Insurance"),
            item: Some("insurance policy"),
            shelf: Some(Important),
            reminder: Some(d(2027, 12, 31)),
        },
        ExtraCase {
            name: "e17_promo_period_receipt",
            text: "Maple Mart\nOfficial Receipt\nDate: 2 Mar 2027\n\
                   Soap 1 60.00\nShampoo 1 90.00\nPromo Period: 1 Mar 2027 to 31 Mar 2027\nTotal 150.00\n",
            date: d(2027, 3, 2),
            store: Some("Maple Mart"),
            item: None,
            shelf: Some(Receipts),
            reminder: None,
        },
        ExtraCase {
            name: "e18_gaslight_credit_card",
            text: "Gaslight Card Services\nCredit Card Statement\nGaslight ON\n\
                   Statement Date: 4 Apr 2027\nTotal amount due 90.00\n",
            date: d(2027, 4, 4),
            store: Some("Gaslight Card Services"),
            item: None,
            shelf: Some(Bills),
            reminder: None,
        },
        ExtraCase {
            name: "e19_numbered_branch_label",
            text: "Corner Supply\nOfficial Receipt\nStore: Acme Tools Branch 12\n\
                   Date: 5 Apr 2027\nHammer 1 300.00\nNails 1 50.00\nTotal 350.00\n",
            date: d(2027, 4, 5),
            store: Some("Acme Tools"),
            item: None,
            shelf: Some(Receipts),
            reminder: None,
        },
        ExtraCase {
            name: "e20_letterhead_beats_seller",
            text: "Sunrise Wholesale\nOrder Receipt\nSeller: Corner Lights\n\
                   Date: 6 Apr 2027\nLamp 1 500.00\nBulb 1 50.00\nTotal 550.00\n",
            date: d(2027, 4, 6),
            store: Some("Sunrise Wholesale"),
            item: None,
            shelf: Some(Receipts),
            reminder: None,
        },
    ];
    for case in cases {
        let got = checked_suggest(input("scan.pdf", case.text));
        assert_eq!(got.date, case.date, "{}: date", case.name);
        if case.item.is_none() {
            // Some bill types leave item empty; any confident wrong item is still caught below.
            assert_eq!(got.item.as_deref(), None, "{}: item", case.name);
        } else {
            assert_eq!(got.item.as_deref(), case.item, "{}: item", case.name);
        }
        assert_eq!(got.store.as_deref(), case.store, "{}: store", case.name);
        assert_eq!(got.shelf, case.shelf, "{}: shelf", case.name);
        assert_eq!(
            got.reminder.map(|r| r.date),
            case.reminder,
            "{}: reminder",
            case.name
        );
        let actual_ask =
            got.date_needs_check || got.shelf.is_none() || !got.doubtful_fields.is_empty();
        assert_eq!(actual_ask, case.shelf.is_none(), "{}: ask", case.name);
    }
}

#[test]
fn q1b_same_line_advert_words_do_not_hide_clear_deadlines() {
    let due = checked_suggest(input(
        "scan.pdf",
        "Northwind Bank\nCredit Card Statement\nStatement Date: 5 Dec 2026\n\
         You earned 420 points this month. Payment due date: 30 Dec 2026\n\
         Total amount due 3,200.00\n",
    ));
    assert_eq!(due.reminder.map(|r| r.date), Some(d(2026, 12, 30)));

    let payby = checked_suggest(input(
        "scan.pdf",
        "Safe Harbor Insurance\nPremium Notice\nDate: 1 Dec 2026\n\
         Reward members save more. Pay by 31 Dec 2026\nAmount due 5,000.00\n",
    ));
    assert_eq!(payby.reminder.map(|r| r.date), Some(d(2026, 12, 31)));

    let ends = checked_suggest(input(
        "scan.pdf",
        "Rental Contract\nLandlord: Ana Cruz\nDated 1 Dec 2026\n\
         Ask about special offer terms. Contract ends on 30 Nov 2027\n",
    ));
    assert_eq!(ends.reminder.map(|r| r.date), Some(d(2027, 11, 30)));
}

#[test]
fn q1c_sentence_scope_keeps_lease_and_quietens_vouchers() {
    let s8 = checked_suggest(input(
        "scan.pdf",
        "Lease Agreement\nDated 15 June 2026\n\
         Tenant receives a loyalty discount. Lease expires on 14 June 2027.\n",
    ));
    assert_eq!(s8.date, d(2026, 6, 15));
    assert_eq!(s8.shelf, Some(ShelfKind::Important));
    assert_eq!(s8.reminder.map(|r| r.date), Some(d(2027, 6, 14)));

    let s2 = checked_suggest(input(
        "scan.pdf",
        "Lucky Mart\nOfficial Receipt\nDate: 10 Dec 2026\n\
         Milk 1 95.00\nVoucher valid until 31 Dec 2026\nTotal 95.00\n",
    ));
    assert_eq!(s2.date, d(2026, 12, 10));
    assert_eq!(s2.reminder, None);

    let p = checked_suggest(input(
        "scan.pdf",
        "Pizza Corner\nFree drink voucher\nOffer valid until 31 Jan 2027\n",
    ));
    assert_eq!(p.reminder, None);
    assert!(p.doubtful_fields.iter().any(|field| field == "date"));

    let s7 = checked_suggest(input(
        "scan.pdf",
        "Harbor Bank Credit Card Statement\nStatement date 12 Dec 2026\n\
         Reward points expire 31 Mar 2027\nPayment due 3 Jan 2027\n",
    ));
    assert_eq!(s7.date, d(2026, 12, 12));
    assert_eq!(s7.store.as_deref(), Some("Harbor Bank"));
    assert_eq!(s7.shelf, Some(ShelfKind::Bills));
    assert_eq!(s7.reminder.map(|r| r.date), Some(d(2027, 1, 3)));

    let s1 = checked_suggest(input(
        "scan.pdf",
        "Coastal Gas\nGas Bill\nBill Date: 10 Dec 2026\n\
         Special offer inside! Pay by 5 Jan 2027\nAmount due 700.00\n",
    ));
    assert_eq!(s1.reminder.map(|r| r.date), Some(d(2027, 1, 5)));

    let s12 = checked_suggest(input(
        "scan.pdf",
        "Safe Harbor Insurance\nInsurance Policy\n\
         Policy period: 1 Dec 2026 to 1 Dec 2027\n\
         Points and rewards available to members\n",
    ));
    assert_eq!(s12.date, d(2026, 12, 1));
    assert_eq!(s12.reminder.map(|r| r.date), Some(d(2027, 12, 1)));
}

#[test]
fn q1c_advert_sentence_scope_lines_english_and_filipino() {
    let cases: [(&str, &str, Option<NaiveDate>); 22] = [
        (
            "en_points_expire",
            "Reward points expire 31 Mar 2027.",
            None,
        ),
        ("en_offer_ends", "Special offer ends 31 Jan 2027.", None),
        (
            "en_lease_ends",
            "Lease ends 14 June 2027 with a loyalty discount.",
            Some(d(2027, 6, 14)),
        ),
        (
            "en_voucher_valid_until",
            "Voucher valid until 28 Feb 2027.",
            None,
        ),
        (
            "en_offer_ends_on",
            "Special offer ends on 31 Jan 2027.",
            None,
        ),
        (
            "en_coupon_expires",
            "Loyalty coupon expires 15 Apr 2027.",
            None,
        ),
        (
            "en_decimal_price_offer_ends",
            "Loyalty offer price 4.5 ends 31 Dec 2026.",
            None,
        ),
        (
            "fil_puntos_expire",
            "Ang mga puntos ay mag-eexpire sa 31 Marso 2027.",
            None,
        ),
        (
            "fil_kupon_hanggang",
            "Ang kupon ay may bisa hanggang 30 Abril 2027.",
            None,
        ),
        (
            "fil_alok_matatapos",
            "Ang alok ay magtatapos sa 15 Mayo 2027.",
            None,
        ),
        (
            "fil_diskwento_expire",
            "Ang diskwento ay mag-eexpire sa 30 Hunyo 2027.",
            None,
        ),
        (
            "en_reward_then_lease_expires",
            "Tenant receives a loyalty discount. Lease expires on 14 June 2027.",
            Some(d(2027, 6, 14)),
        ),
        (
            "en_no_short_form_offer_expires",
            "Membership offer No. 12 expires on 31 July 2027.",
            None,
        ),
        (
            "en_decimal_price_promo_ends",
            "Policy promo 4.5 ends on 1 Aug 2027.",
            None,
        ),
        (
            "en_years_lease_expires",
            "Lease with loyalty bonus lasts 2 years. Lease expires on 14 June 2027.",
            Some(d(2027, 6, 14)),
        ),
        (
            "en_contract_ends",
            "Contract ends on 30 Nov 2027 with special loyalty terms.",
            Some(d(2027, 11, 30)),
        ),
        (
            "en_permit_valid_until",
            "Permit valid until 31 Dec 2027 with promo conditions.",
            Some(d(2027, 12, 31)),
        ),
        (
            "fil_discount_then_lease_expires",
            "May loyalty discount ang tenant. Ang lease ay mag-eexpire sa 14 Hunyo 2027.",
            Some(d(2027, 6, 14)),
        ),
        (
            "fil_contract_ends",
            "Ang kontrata ay may promo. Ang kontrata ay magtatapos sa 30 Nobyembre 2027.",
            Some(d(2027, 11, 30)),
        ),
        (
            "fil_rewards_then_passport_expires",
            "May rewards ang carrier. Ang pasaporte ay mag-eexpire sa 8 Agosto 2036.",
            Some(d(2036, 8, 8)),
        ),
        (
            "fil_policy_with_points_expires",
            "Ang polisa ay mag-eexpire sa 1 Disyembre 2027 dahil sa loyalty points.",
            Some(d(2027, 12, 1)),
        ),
        (
            "en_points_then_valid_until_on_policy",
            "You earned points this month. Policy valid until 31 Dec 2027.",
            Some(d(2027, 12, 31)),
        ),
    ];
    for (name, line, want_reminder) in cases {
        let text = format!("Harbor Office\nLease Agreement\nDate: 1 Jan 2027\n{line}\n");
        let got = checked_suggest(input("scan.pdf", &text));
        assert_eq!(got.date, d(2027, 1, 1), "{name}: date");
        assert_eq!(
            got.reminder.map(|r| r.date),
            want_reminder,
            "{name}: reminder"
        );
    }
}

#[test]
fn q1d_due_dates_beat_end_or_expiry_dates() {
    let t5 = checked_suggest(input(
        "scan.pdf",
        "Skyline Mobile\nPostpaid Mobile Bill\nBill date: 12 Dec 2026\n\
         Plan 499 promo ends 28 Feb 2027\nDue date 2 Jan 2027\nAmount due 499.00\n",
    ));
    assert_eq!(t5.date, d(2026, 12, 12));
    assert_eq!(t5.reminder.map(|r| r.date), Some(d(2027, 1, 2)));

    let cases: [(&str, &str, NaiveDate, NaiveDate); 12] = [
        (
            "en_promo_end_above_due",
            "Coastline Power\nElectricity Bill\nBill date: 12 Dec 2026\n\
             Promo ends 20 Feb 2027\nPayment due date: 5 Jan 2027\nAmount due 700.00\n",
            d(2026, 12, 12),
            d(2027, 1, 5),
        ),
        (
            "en_plan_expiry_below_due",
            "Cityline Corp\nInternet Bill\nBill date: 12 Dec 2026\n\
             Due date: 8 Jan 2027\nPlan expires 30 Jun 2027\nAmount due 900.00\n",
            d(2026, 12, 12),
            d(2027, 1, 8),
        ),
        (
            "en_contract_end_below_due",
            "Harbor Telecom\nMobile Bill\nBill date: 12 Dec 2026\n\
             Pay before 12 Jan 2027\nContract ends on 31 Mar 2027\nAmount due 550.00\n",
            d(2026, 12, 12),
            d(2027, 1, 12),
        ),
        (
            "en_card_expiry_below_pay_by",
            "Northpoint Card\nCredit Card Statement\nBill date: 12 Dec 2026\n\
             Pay by 12 Jan 2027\nCard expires 31 Dec 2027\nTotal amount due 2,000.00\n",
            d(2026, 12, 12),
            d(2027, 1, 12),
        ),
        (
            "en_offer_end_above_on_or_before",
            "Bay Broadband\nInternet Bill\nBill date: 12 Dec 2026\n\
             Offer ends 28 Feb 2027\nPay on or before 15 Jan 2027\nAmount due 800.00\n",
            d(2026, 12, 12),
            d(2027, 1, 15),
        ),
        (
            "en_deadline_above_plan_promo_end",
            "Skyline Mobile\nPostpaid Mobile Bill\nBill date: 12 Dec 2026\n\
             Deadline: 18 Jan 2027\nPlan 499 promo ends 28 Feb 2027\nAmount due 499.00\n",
            d(2026, 12, 12),
            d(2027, 1, 18),
        ),
        (
            "fil_promo_above_bayaran_bago",
            "Tubig ng Bayan\nBill sa Tubig\nPetsa: 12 Disyembre 2026\n\
             May promo hanggang 28 Pebrero 2027\nBayaran bago ang 5 Enero 2027\nKabuuan 500.00\n",
            d(2026, 12, 12),
            d(2027, 1, 5),
        ),
        (
            "fil_dapat_bayaran_above_plan_expire",
            "Kuryente ng Lungsod\nBill sa Kuryente\nPetsa: 12 Disyembre 2026\n\
             Dapat bayaran sa 8 Enero 2027\nAng plano ay mag-eexpire sa 30 Hunyo 2027\nKabuuan 900.00\n",
            d(2026, 12, 12),
            d(2027, 1, 8),
        ),
        (
            "fil_alok_above_bayaran_hanggang",
            "Internet ng Bayan\nBill sa Internet\nPetsa: 12 Disyembre 2026\n\
             Ang alok ay magtatapos sa 28 Pebrero 2027\nBayaran hanggang 6 Enero 2027\nKabuuan 700.00\n",
            d(2026, 12, 12),
            d(2027, 1, 6),
        ),
        (
            "fil_takdang_petsa_above_kontrata_end",
            "Telepono ng Bayan\nBill sa Telepono\nPetsa: 12 Disyembre 2026\n\
             Takdang petsa: 9 Enero 2027\nAng kontrata ay magtatapos sa 31 Marso 2027\nKabuuan 600.00\n",
            d(2026, 12, 12),
            d(2027, 1, 9),
        ),
        (
            "fil_kupon_above_bayaran_bago",
            "Seguro ng Bahay\nPremium Notice\nPetsa: 12 Disyembre 2026\n\
             Ang kupon ay mag-eexpire sa 15 Pebrero 2027\nBayaran bago ang 10 Enero 2027\nKabuuan 1,000.00\n",
            d(2026, 12, 12),
            d(2027, 1, 10),
        ),
        (
            "fil_bayaran_hanggang_above_promo_end",
            "School ng Barangay\nTuition Statement\nPetsa: 12 Disyembre 2026\n\
             Bayaran hanggang 12 Enero 2027\nAng promo ay magtatapos sa 28 Pebrero 2027\nKabuuan 5,000.00\n",
            d(2026, 12, 12),
            d(2027, 1, 12),
        ),
    ];
    for (name, text, want_date, want_reminder) in cases {
        let got = checked_suggest(input("scan.pdf", text));
        assert_eq!(got.date, want_date, "{name}: date");
        assert_eq!(
            got.reminder.map(|r| r.date),
            Some(want_reminder),
            "{name}: reminder"
        );
    }
}

#[test]
fn q1d_nearest_subject_and_membership_date() {
    let t1 = checked_suggest(input(
        "scan.pdf",
        "Hilltop Climbing Club\nMembership Card\nMember since 1 Oct 2026\n\
         Membership rewards you with free classes. Valid until 30 Sep 2027\n",
    ));
    assert_eq!(t1.date, d(2026, 10, 1));
    assert!(!t1.date_needs_check);
    assert!(!t1.doubtful_fields.iter().any(|field| field == "date"));
    assert_eq!(t1.reminder.map(|r| r.date), Some(d(2027, 9, 30)));

    let t2 = checked_suggest(input(
        "scan.pdf",
        "Tubig ng Bayan\nBill sa Tubig\nPetsa: 15 Disyembre 2026\n\
         May alok kami ngayon! Bayaran bago ang 9 Enero 2027\nKabuuan 320.00\n",
    ));
    assert_eq!(t2.date, d(2026, 12, 15));
    assert_eq!(t2.reminder.map(|r| r.date), Some(d(2027, 1, 9)));

    let t3 = checked_suggest(input(
        "scan.pdf",
        "City of Example\nBusiness Permit\nDate issued 4 Jan 2027\n\
         This permit expires 31 Dec 2027. Special offer on renewals.\n",
    ));
    assert_eq!(t3.date, d(2027, 1, 4));
    assert_eq!(t3.reminder.map(|r| r.date), Some(d(2027, 12, 31)));

    let t4 = checked_suggest(input(
        "scan.pdf",
        "Lucky Mart\nOfficial Receipt\nDate: 10 Dec 2026\n\
         Bread 1 60.00\nYou have 40 points. Points valid until 31 Dec 2027\nTotal 60.00\n",
    ));
    assert_eq!(t4.date, d(2026, 12, 10));
    assert_eq!(t4.reminder, None);

    let plan_promo = checked_suggest(input(
        "scan.pdf",
        "Skyline Mobile\nPostpaid Mobile Bill\nBill date: 12 Dec 2026\n\
         Plan 499 promo ends 28 Feb 2027\nAmount due 499.00\n",
    ));
    assert_eq!(plan_promo.reminder, None);

    let promo_plan_contract = checked_suggest(input(
        "scan.pdf",
        "Harbor Telecom\nMobile Bill\nBill date: 12 Dec 2026\n\
         Promo plan contract ends on 30 Nov 2027\nAmount due 499.00\n",
    ));
    assert_eq!(
        promo_plan_contract.reminder.map(|r| r.date),
        Some(d(2027, 11, 30))
    );

    let promo_plan = checked_suggest(input(
        "scan.pdf",
        "Skyline Mobile\nPostpaid Mobile Bill\nBill date: 12 Dec 2026\n\
         Promo plan ends 28 Feb 2027\nAmount due 499.00\n",
    ));
    assert_eq!(promo_plan.reminder.map(|r| r.date), Some(d(2027, 2, 28)));

    let fil_plan_promo = checked_suggest(input(
        "scan.pdf",
        "Skyline Mobile\nBill sa Telepono\nPetsa: 12 Disyembre 2026\n\
         Plan 499 promo ay magtatapos sa 28 Pebrero 2027\nKabuuan 499.00\n",
    ));
    assert_eq!(fil_plan_promo.reminder, None);

    let fil_promo_plan_contract = checked_suggest(input(
        "scan.pdf",
        "Harbor Telecom\nBill sa Telepono\nPetsa: 12 Disyembre 2026\n\
         Promo plano kontrata ay magtatapos sa 30 Nobyembre 2027\nKabuuan 499.00\n",
    ));
    assert_eq!(
        fil_promo_plan_contract.reminder.map(|r| r.date),
        Some(d(2027, 11, 30))
    );
}

// ---------------------------------------------------------------------------
// Made-up papers photographed and read with Apple Vision on this Mac. The text
// below is the reader output, kept verbatim as test data.
// ---------------------------------------------------------------------------
struct ReaderPaper {
    name: &'static str,
    text: &'static str,
    want_date: NaiveDate,
    want_reminder: Option<NaiveDate>,
    want_item: Option<&'static str>,
    want_shelf: Option<ShelfKind>,
}
fn reader_paper(
    name: &'static str,
    text: &'static str,
    want_date: NaiveDate,
    want_reminder: Option<NaiveDate>,
    want_item: Option<&'static str>,
    want_shelf: Option<ShelfKind>,
) -> ReaderPaper {
    ReaderPaper {
        name,
        text,
        want_date,
        want_reminder,
        want_item,
        want_shelf,
    }
}
fn reader_papers() -> Vec<ReaderPaper> {
    vec![
        reader_paper(
            "01_simple_shirt",
            r##"Pine Threads
Receipt
Date: 4 Jan 2027
Shirt 1 500.00
Total 500.00"##,
            d(2027, 1, 4),
            None,
            Some("Shirt"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "02_simple_milk_short_decimal",
            r##"Corner Dairy
Receipt
Date: 5 Jan 2027
Milk 1 95.0
Total 95.0"##,
            d(2027, 1, 5),
            None,
            Some("Milk"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "03_simple_fan",
            r##"Cool Home Appliances
Official Receipt
Date: 3 Jan 2027
Electric fan 1 1,900.00
Total 1,900.00"##,
            d(2027, 1, 3),
            None,
            Some("Electric fan"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "04_simple_lamp_multi",
            r##"Bright Lamps
Order Receipt
Date: 6 Jan 2027
Desk lamp 1 899.00
Bulb 1 50.00
Total 949.00"##,
            d(2027, 1, 6),
            None,
            None,
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "05_simple_cooker",
            r##"Sunrise Mart
Sales Receipt
Date: 7 Jan 2027
Rice cooker 1 2,450.00
Cash 2,500.00
Change 50.00
Total 2,450.00"##,
            d(2027, 1, 7),
            None,
            Some("Rice cooker"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "06_columns_shirt_single",
            r##"Pine Threads
Receipt
Date: 8 Jan 2027
Shirt 500.00
Total 500.00"##,
            d(2027, 1, 8),
            None,
            Some("Shirt"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "07_columns_multi_header",
            r##"Maple Kitchen
Receipt
Date: 9 Jan 2027
Item Qty Price
Canvas bag 1 450.00
Belt 320.00
Total 770.00"##,
            d(2027, 1, 9),
            None,
            None,
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "08_columns_wide_single",
            r##"Home Needs
Receipt
Date: 10 Jan 2027
Laundry basket 750.00
Total 750.00"##,
            d(2027, 1, 10),
            None,
            Some("Laundry basket"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "09_columns_noise_before_item",
            r##"Good Threads
Receipt
Date: 11 Jan 2027
Table 4 2
12 Sampaguita Street, Brgy. San Roque
Service charge 1 50.00
Delivery 1 40.00
Discount 1 30.00
VAT 1 60.00
Change 1 40.00
Cash 1 600.00
Card 1 100.00
Shirt 1 500.00
Total 500.00"##,
            d(2027, 1, 11),
            None,
            Some("Shirt"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "10_columns_noise_after_item",
            r##"Corner Store
Receipt
Date: 12 Jan 2027
Milk 2 190.00
Bread 1 55.00
Subtotal 1 245.00
VAT 1 29.40
Service charge 1 10.00
Delivery 1 25.00
Discount 1 15.00
Change 1 50.00
Cash 1 300.00
Card 1 100.00
Table 4 2
12 Sampaguita Street, Brgy. San Roque
Total 245.00"##,
            d(2027, 1, 12),
            None,
            None,
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "11_water_wrap_year",
            r##"Luntian Water Works
Bill sa Tubig
Petsa: 15 Dec 2026
May alok kami ngayon! Bayaran bago ang 9 Jan
2027
Kabuuan 320.00"##,
            d(2026, 12, 15),
            Some(d(2027, 1, 9)),
            Some("water"),
            Some(ShelfKind::Bills),
        ),
        reader_paper(
            "12_bill_payment_due_split",
            r##"Mabini Power
Electricity Bill
Statement Date: 5 Dec 2026
You earned 40 points this month.
Payment
due date
14 Jan 2027
Amount due 1,250.00"##,
            d(2026, 12, 5),
            Some(d(2027, 1, 14)),
            Some("electricity"),
            Some(ShelfKind::Bills),
        ),
        reader_paper(
            "13_bill_pay_by_split",
            r##"Sampaguita Fiber
Internet Bill
Bill Date: 6 Dec 2026
Pay
by 18 Feb 2027
Amount due 999.00"##,
            d(2026, 12, 6),
            Some(d(2027, 2, 18)),
            Some("internet"),
            Some(ShelfKind::Bills),
        ),
        reader_paper(
            "14_bank_day_month_wrap",
            r##"Northstar Bank
Credit Card Statement
Statement date
3 Dec 2026
Payment due date
9
Jan 2027
Minimum amount due 480.00"##,
            d(2026, 12, 3),
            Some(d(2027, 1, 9)),
            None,
            Some(ShelfKind::Bills),
        ),
        reader_paper(
            "15_warranty_split_coverage",
            r##"Northstar Appliances
Warranty Card
Product: Electric Kettle
Purchased: 4 Mar 2026
Coverage
ends
9 Apr
2027
Warranty: 12 months"##,
            d(2026, 3, 4),
            Some(d(2027, 4, 9)),
            Some("Electric Kettle"),
            Some(ShelfKind::Warranties),
        ),
        reader_paper(
            "16_prices_single",
            r##"Pine Threads
Receipt
Date: 4 Jan 2027
Shirt 1
500.00
Total 500.00"##,
            d(2027, 1, 4),
            None,
            Some("Shirt"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "17_prices_multi",
            r##"Maple Kitchen
Receipt
Date: 5 Jan 2027
Kettle 1
Mug 2
1,250.00
180.00
Total 1,430.00"##,
            d(2027, 1, 5),
            None,
            None,
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "18_prices_names_only",
            r##"Corner Dairy
Receipt
Date: 6 Jan 2027
Milk
Bread
95.00
55.00
Total 150.00"##,
            d(2027, 1, 6),
            None,
            None,
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "19_prices_furniture",
            r##"Oak Furniture
Receipt
Date: 7 Jan 2027
Chair 1
Table 1
2,500.00
4,800.00
Total 7,300.00"##,
            d(2027, 1, 7),
            None,
            None,
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "20_prices_lamp",
            r##"Bright Lamps
Order Receipt
Date: 8 Jan 2027
Desk lamp 1
Bulb 2
899.00
100.00
Total 999.00"##,
            d(2027, 1, 8),
            None,
            None,
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "21_confusable_milk",
            r##"Corner Dairy
Receipt
Date: 3 Jan 2027
M1lk 1 95.0
Total 95.O"##,
            d(2027, 1, 3),
            None,
            Some("Milk"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "22_confusable_shirt_price",
            r##"Good Threads
Receipt
Date: 4 Jan 2027
Shirt 1 500.00
Total 500.00"##,
            d(2027, 1, 4),
            None,
            Some("Shirt"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "23_confusable_fan_qty",
            r##"Cool Home Appliances
Official Receipt
Date: 5 Jan 2027
Electric fan | 1,900.00
Total 1,900.00"##,
            d(2027, 1, 5),
            None,
            Some("Electric fan"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "24_missing_decimal_rice",
            r##"Sunrise Mart
Sales Receipt
Date: 6 Jan 2027
Rice 1 95.0
Total 95.0"##,
            d(2027, 1, 6),
            None,
            Some("Rice"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "25_confusable_date_lamp",
            r##"Bright Lamps
Order Receipt
Date: 10 Jan 2027
Desk lamp | 899.0
Total 899.O"##,
            d(2027, 1, 10),
            None,
            Some("Desk lamp"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "26_tilt_simple_shirt",
            r##"PINE THREADS
Receipt
Date: 11 Jan 2027
Shirt 1 500.00
Total 500.00"##,
            d(2027, 1, 11),
            None,
            Some("Shirt"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "27_tilt_columns_kettle",
            r##"Maple Kitchen
Receipt
Date: 12 Jan 2027
Kettle 1 1,250.0
Mug 2 180.00
Total 1,430.00"##,
            d(2027, 1, 12),
            None,
            None,
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "28_tilt_wrapped_water",
            r##"Luntian Water Works
Bill sa Tubig
Petsa: 15 Dec 2026
Bayaran bago ang 9 Jan
2027
Kabuuan 320.00"##,
            d(2026, 12, 15),
            Some(d(2027, 1, 9)),
            Some("water"),
            Some(ShelfKind::Bills),
        ),
        reader_paper(
            "29_tilt_wide_basket",
            r##"Home Needs
Receipt
Date: 13 Jan 2027
Laundry basket 750.00
Total 750.00"##,
            d(2027, 1, 13),
            None,
            Some("Laundry basket"),
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "30_tilt_prices_milk",
            r##"Corner Dairy
Receipt
Date: 14 Jan 2027
Milk 1
Bread 2
95.00
110.00
Total 205.00"##,
            d(2027, 1, 14),
            None,
            None,
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "31_trap_no_item_noise",
            r##"Good Threads
Receipt
Date: 15 Jan 2027
Table 4 2
12 Sampaguita Street, Brgy. San Roque
Subtotal 1 500.00
VAT 1 60.00
Discount 1 20.00
Service charge 1 50.00
Delivery 1 40.00
Change 1 40.00
Cash 1 600.00
Card 1 100.00
Total 500.00"##,
            d(2027, 1, 15),
            None,
            None,
            Some(ShelfKind::Receipts),
        ),
        reader_paper(
            "32_trap_item_after_noise",
            r##"Good Threads
Receipt
Date: 16 Jan 2027
Table 4 2
12 Sampaguita Street, Brgy. San Roque
Service charge 1 50.00
Delivery 1 40.00
Discount 1 30.00
VAT 1 60.00
Change 1 40.00
Cash 1 600.00
Card 1 100.00
Shirt 1 500.00
Total 500.00"##,
            d(2027, 1, 16),
            None,
            Some("Shirt"),
            Some(ShelfKind::Receipts),
        ),
    ]
}

#[test]
fn photographed_papers_keep_their_dates_items_and_drawers() {
    for paper in reader_papers() {
        let got = checked_suggest(input("scan.png", paper.text));
        assert_eq!(
            got.date, paper.want_date,
            "{}: date\n{}",
            paper.name, paper.text
        );
        assert_eq!(
            got.reminder.as_ref().map(|entry| entry.date),
            paper.want_reminder,
            "{}: reminder\n{}",
            paper.name,
            paper.text
        );
        assert_eq!(
            got.item.as_deref(),
            paper.want_item,
            "{}: item\n{}",
            paper.name,
            paper.text
        );
        assert_eq!(
            got.shelf, paper.want_shelf,
            "{}: shelf\n{}",
            paper.name, paper.text
        );
    }
}

#[test]
fn reported_water_bill_wrapped_due_date_is_not_lost() {
    let got = checked_suggest(input(
        "scan.jpg",
        "Tubig ng Bayan\nBill sa Tubig\nPetsa: 15 Dec 2026\n\
         May alok kami ngayon! Bayaran bago ang 9 Jan\n2027\nKabuuan 320.00\n",
    ));
    assert_eq!(got.date, d(2026, 12, 15));
    assert_eq!(got.store.as_deref(), Some("Tubig ng Bayan"));
    assert_eq!(got.shelf, Some(ShelfKind::Bills));
    assert_eq!(got.item.as_deref(), Some("water"));
    let reminder = got.reminder.expect("wrapped due date should be a reminder");
    assert_eq!(reminder.date, d(2027, 1, 9));
    assert_eq!(reminder.kind, ReminderKind::Bill);
    assert_eq!(reminder.source, ReminderSource::ExplicitDate);
}

#[test]
fn wrapped_dates_and_split_labels_are_joined_only_when_clear() {
    for (name, text, want_reminder) in [
        (
            "pay_by_split",
            "Sampaguita Fiber\nInternet Bill\nBill Date: 6 Dec 2026\n\
             Pay\nby 18 Feb 2027\nAmount due 999.00\n",
            Some(d(2027, 2, 18)),
        ),
        (
            "payment_due_split",
            "Mabini Power\nElectricity Bill\nStatement Date: 5 Dec 2026\n\
             Payment\ndue date\n14 Jan 2027\nAmount due 1,250.00\n",
            Some(d(2027, 1, 14)),
        ),
        (
            "label_then_date",
            "Northstar Bank\nCredit Card Statement\nStatement date\n3 Dec 2026\n\
             Payment due date\n21 Dec 2026\nMinimum amount due 480.00\n",
            Some(d(2026, 12, 21)),
        ),
        (
            "day_and_month_split",
            "Northstar Bank\nCredit Card Statement\nStatement date\n3 Dec 2026\n\
             Payment due date\n9\nJan 2027\nMinimum amount due 480.00\n",
            Some(d(2027, 1, 9)),
        ),
        (
            "month_and_day_year_split",
            "Northstar Bank\nCredit Card Statement\nStatement date\n3 Dec 2026\n\
             Payment due date\nJan\n9 2027\nMinimum amount due 480.00\n",
            Some(d(2027, 1, 9)),
        ),
        (
            "three_line_wrap",
            "Northstar Bank\nCredit Card Statement\nStatement date\n3 Dec 2026\n\
             Payment due date\n9\nJan\n2027\nMinimum amount due 480.00\n",
            Some(d(2027, 1, 9)),
        ),
        (
            "coverage_split_and_year_wrap",
            "Northstar Appliances\nWarranty Card\nProduct: Electric Kettle\n\
             Purchased: 4 Mar 2026\nCoverage\nends\n9 Apr\n2027\nWarranty: 12 months\n",
            Some(d(2027, 4, 9)),
        ),
    ] {
        let got = checked_suggest(input("scan.pdf", text));
        assert_eq!(
            got.reminder.as_ref().map(|entry| entry.date),
            want_reminder,
            "{name}: reminder"
        );
    }

    for (name, text) in [
        (
            "price_after_day_month",
            "ACME HARDWARE\nBILL\nDue date: 15 Dec\n320.00\nTotal 320.00\n",
        ),
        (
            "quantity_after_day_month",
            "ACME HARDWARE\nBILL\nDue date: 15 Dec\n95\nTotal 95.00\n",
        ),
        (
            "phone_after_day_month",
            "ACME HARDWARE\nBILL\nDue date: 15 Dec\n09171234567\n",
        ),
    ] {
        let got = checked_suggest(input("scan.pdf", text));
        assert_eq!(
            got.reminder, None,
            "{name}: must not glue a non-year number"
        );
        assert_ne!(got.date, d(2095, 12, 15), "{name}: must not invent a date");
    }

    let other_date = checked_suggest(input(
        "scan.pdf",
        "ACME HARDWARE\nBILL\nDate: 15 Dec\n2027-01-09\n",
    ));
    assert_eq!(other_date.date, d(2027, 1, 9));
}

#[test]
fn simple_item_lines_are_used_for_name() {
    for (name, line, want_item) in [
        ("fan", "Electric fan 1 1,900.00", "Electric fan"),
        ("shirt", "Shirt 1 500.00", "Shirt"),
        ("milk", "Milk 1 95.00", "Milk"),
        ("milk_short_decimal", "Milk 1 95.0", "Milk"),
        ("columns_no_qty", "Shirt 500.00", "Shirt"),
        ("wide_columns", "Laundry basket 750.00", "Laundry basket"),
    ] {
        let text = format!("Good Threads\nReceipt\nDate: 4 Jan 2027\n{line}\nTotal 500.00\n");
        let got = checked_suggest(input("scan.pdf", &text));
        assert_eq!(got.item.as_deref(), Some(want_item), "{name}: item");
        assert_eq!(got.shelf, Some(ShelfKind::Receipts), "{name}: shelf");
    }
}

#[test]
fn separate_price_blocks_are_paired_when_clear() {
    for (name, body, want_item) in [
        ("single", "Shirt 1\n500.00\n", Some("Shirt")),
        ("several", "Kettle 1\nMug 2\n1,250.00\n180.00\n", None),
        ("names_only", "Milk\nBread\n95.00\n55.00\n", None),
        ("mismatch", "Kettle 1\nMug 2\n1,250.00\n", None),
    ] {
        let text = format!("Maple Kitchen\nReceipt\nDate: 5 Jan 2027\n{body}Total 1,430.00\n");
        let got = checked_suggest(input("scan.pdf", &text));
        assert_eq!(got.item.as_deref(), want_item, "{name}: item");
    }
}

#[test]
fn confusable_amount_tokens_and_quantities_are_read() {
    for (name, line, want_item) in [
        ("o_for_zero_price", "Milk 1 95.O", "Milk"),
        ("o_for_zero_big_price", "Shirt 1 5OO.OO", "Shirt"),
        (
            "letter_l_quantity",
            "Electric fan l 1,9OO.OO",
            "Electric fan",
        ),
        ("bar_quantity", "Electric fan | 1,900.00", "Electric fan"),
        ("one_for_i", "M1lk 1 95.0", "Milk"),
    ] {
        let text = format!("Good Threads\nReceipt\nDate: 4 Jan 2027\n{line}\nTotal 500.00\n");
        let got = checked_suggest(input("scan.pdf", &text));
        assert_eq!(got.item.as_deref(), Some(want_item), "{name}: item");
    }
}

#[test]
fn summary_delivery_and_address_lines_never_become_items() {
    let noise = "Table 4 2\n12 Sampaguita Street, Brgy. San Roque\n\
                 Subtotal 1 500.00\nVAT 1 60.00\nDiscount 1 20.00\n\
                 Service charge 1 50.00\nDelivery 1 40.00\nChange 1 40.00\n\
                 Cash 1 600.00\nCard 1 100.00\nTotal 500.00\n";
    let none = checked_suggest(input(
        "scan.pdf",
        &format!("Good Threads\nReceipt\nDate: 15 Jan 2027\n{noise}"),
    ));
    assert_eq!(none.item, None);

    let with_item = checked_suggest(input(
        "scan.pdf",
        &format!("Good Threads\nReceipt\nDate: 16 Jan 2027\n{noise}Shirt 1 500.00\n"),
    ));
    assert_eq!(with_item.item.as_deref(), Some("Shirt"));

    let parking = checked_suggest(input(
        "scan.pdf",
        "City Parking\nReceipt No 5521\nDate: 7 Dec 2026\nParking fee 60.00\nTotal 60.00\n",
    ));
    assert_eq!(parking.item, None);
}

#[test]
fn ordinary_till_receipts_use_clear_simple_item_lines() {
    for (name, text, want_item) in [
        (
            "milk",
            "Corner Dairy\n12-19-26 18:02\nMilk 1 95.00\nTOTAL 95.00\nCASH 100.00\nCHANGE 5.00\n",
            Some("Milk"),
        ),
        (
            "shirt",
            "Pine Threads\n12-19-26 18:02\nShirt 1 500.00\nTOTAL 500.00\nCASH 600.00\n",
            Some("Shirt"),
        ),
        (
            "fan",
            "Cool Home Appliances\n12-19-26 18:02\nElectric fan 1 1,900.00\nTOTAL 1,900.00\nCASH 2,000.00\n",
            Some("Electric fan"),
        ),
        (
            "prices_without_quantity_with_two_things_have_no_item",
            "Corner Dairy\n12-19-26 18:02\nMilk 1L 89.00\nBread 55.00\nTOTAL 144.00\nCASH 200.00\n",
            None,
        ),
    ] {
        let got = checked_suggest(input("scan.jpg", text));
        assert_eq!(got.shelf, Some(ShelfKind::Receipts), "{name}: shelf");
        assert_eq!(got.item.as_deref(), want_item, "{name}: item");
    }
}

// ---------------------------------------------------------------------------
// Coordinator 27 made-up papers.
// ---------------------------------------------------------------------------
struct N27Paper {
    name: &'static str,
    text: &'static str,
    want_date: NaiveDate,
    want_store: Option<&'static str>,
    want_item: Option<&'static str>,
    want_shelf: Option<ShelfKind>,
}
fn n27_papers() -> Vec<N27Paper> {
    vec![
        N27Paper {
            name: "N1",
            text: r##"Paper Trail
Official Receipt
Date: 3 Dec 2026
Notebook 2 90.00
Pencil 1 12.00
Total 102.00"##,
            want_date: d(2026, 12, 3),
            want_store: Some("Paper Trail"),
            want_item: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N2",
            text: r##"Cotton Lane
Official Receipt
Date: 4 Dec 2026
Cardigan 1 1,250.00
Socks 2 200.00
Total 1,450.00"##,
            want_date: d(2026, 12, 4),
            want_store: Some("Cotton Lane"),
            want_item: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N3",
            text: r##"Greenleaf Grocery
Official Receipt
Date: 5 Dec 2026
Cashew nuts 1 180.00
Total 180.00"##,
            want_date: d(2026, 12, 5),
            want_store: Some("Greenleaf Grocery"),
            want_item: Some("Cashew nuts"),
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N4",
            text: r##"Greenleaf Grocery
Official Receipt
5 Dec 2026
Tin foil 1 85.00
Rice 5 kg 1 310.00
Total 395.00"##,
            want_date: d(2026, 12, 5),
            want_store: Some("Greenleaf Grocery"),
            want_item: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N5",
            text: r##"Corner Store
Receipt
Dec 6, 2026
Telephone cord 1 75.00
TOTAL 75.00"##,
            want_date: d(2026, 12, 6),
            want_store: Some("Corner Store"),
            want_item: Some("Telephone cord"),
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N6",
            text: r##"Kape Corner
Official Receipt
Table 4
Server: Ana
Date: 7 Dec 2026
2 Latte 240.00
1 Ensaymada 65.00
Subtotal 305.00
VAT 12% 36.60
Total 341.60"##,
            want_date: d(2026, 12, 7),
            want_store: Some("Kape Corner"),
            want_item: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N7",
            text: r##"Metro Tools
12 Rizal St 1000.00
Tel 0917 555 0101
Official Receipt
Date: 8 Dec 2026
Hammer 1 350.00
Total 350.00"##,
            want_date: d(2026, 12, 8),
            want_store: Some("Metro Tools"),
            want_item: Some("Hammer"),
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N8",
            text: r##"Bay Power
Electricity Bill
Bill date 12 Dec 2026
Payment due 28 Dec
2026
Total due 1,820.00"##,
            want_date: d(2026, 12, 12),
            want_store: Some("Bay Power"),
            want_item: Some("electricity"),
            want_shelf: Some(ShelfKind::Bills),
        },
        N27Paper {
            name: "N9",
            text: r##"Coastal Gas
Gas Bill
Date 5 Dec 2026
Please pay by 20 Dec
2000
Thank you"##,
            want_date: d(2026, 12, 5),
            want_store: Some("Coastal Gas"),
            want_item: Some("gas"),
            want_shelf: Some(ShelfKind::Bills),
        },
        N27Paper {
            name: "N10",
            text: r##"Coastal Gas
Gas Bill
Date 5 Dec 2026
Please pay by 20 Dec
1850"##,
            want_date: d(2026, 12, 5),
            want_store: Some("Coastal Gas"),
            want_item: Some("gas"),
            want_shelf: Some(ShelfKind::Bills),
        },
        N27Paper {
            name: "N11",
            text: r##"Skyline Mobile
Postpaid Mobile Bill
Statement date
14 Dec 2026
Payment due date
11 Jan 2027
Amount due
899.00"##,
            want_date: d(2026, 12, 14),
            want_store: Some("Skyline Mobile"),
            want_item: Some("postpaid mobile"),
            want_shelf: Some(ShelfKind::Bills),
        },
        N27Paper {
            name: "N12",
            text: r##"Skyline Mobile
Mobile Bill
Statement date
Payment due date
Amount due
14 Dec 2026
11 Jan 2027
899.00"##,
            want_date: d(2026, 12, 14),
            want_store: Some("Skyline Mobile"),
            want_item: Some("phone"),
            want_shelf: Some(ShelfKind::Bills),
        },
        N27Paper {
            name: "N13",
            text: r##"Safe Harbor Insurance
Insurance Policy
Date 1 Dec 2026
Coverage
ends 1 December
2027"##,
            want_date: d(2026, 12, 1),
            want_store: Some("Safe Harbor Insurance"),
            want_item: Some("insurance policy"),
            want_shelf: Some(ShelfKind::Important),
        },
        N27Paper {
            name: "N14",
            text: r##"Lucky Mart
Official Receipt
Date: 9 Dec 2026
Milk
Bread
Eggs
95.00
60.00
Total
155.00"##,
            want_date: d(2026, 12, 9),
            want_store: Some("Lucky Mart"),
            want_item: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N15",
            text: r##"Lucky Mart
Official Receipt
Date: 9 Dec 2026
Milk
Bread
95.00
60.00
Total
155.00"##,
            want_date: d(2026, 12, 9),
            want_store: Some("Lucky Mart"),
            want_item: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N16",
            text: r##"Lucky Mart
Official Receipt
Cashier Ana Cruz
Date: 9 Dec 2026
Shampoo
220.00
Total
220.00"##,
            want_date: d(2026, 12, 9),
            want_store: Some("Lucky Mart"),
            want_item: Some("Shampoo"),
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N17",
            text: r##"VOLT DEPOT
12/09/2026 14:22
HDMI cable $12.99
Tax $1.07
TOTAL $14.06"##,
            want_date: d(2026, 12, 9),
            want_store: Some("Volt Depot"),
            want_item: Some("HDMI cable"),
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N18",
            text: r##"Cotton Lane
Official Receipt
Date: 9 Dec 2026
Loyalty 10% 50.00
Shirt 1 500.00
Total 450.00"##,
            want_date: d(2026, 12, 9),
            want_store: Some("Cotton Lane"),
            want_item: Some("Shirt"),
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N19",
            text: r##"Meridian Water
Water Bill
Bill date 14 Dec 2026
Previous reading 1 204.00
Present reading 1 221.00
Consumption 17.00
Pay before 5 Jan
2027"##,
            want_date: d(2026, 12, 14),
            want_store: Some("Meridian Water"),
            want_item: Some("water"),
            want_shelf: Some(ShelfKind::Bills),
        },
        N27Paper {
            name: "N20",
            text: r##"Bay Power
Electricity Bill
Bill date 14 Dec 2026
Generation 210 1,240.50
Transmission 210 180.10
Due date: 4 Jan 2027"##,
            want_date: d(2026, 12, 14),
            want_store: Some("Bay Power"),
            want_item: Some("electricity"),
            want_shelf: Some(ShelfKind::Bills),
        },
        N27Paper {
            name: "N21",
            text: r##"REPUBLIC OF EXAMPLE
DRIVER'S LICENSE
Date of birth 4 May
1990
Expires 8 Aug
2030"##,
            want_date: d(2026, 12, 22),
            want_store: Some("Republic of Example"),
            want_item: Some("driver's license"),
            want_shelf: Some(ShelfKind::Ids),
        },
        N27Paper {
            name: "N22",
            text: r##"Boulangerie du Port
Ticket de caisse
9 dec 2026
Baguette 2 2.40
Croissant 1 1.30
Total TTC 3.70"##,
            want_date: d(2026, 12, 9),
            want_store: None,
            want_item: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N23",
            text: r##"Volt Garage
Service Receipt
Date 9 Dec 2026
Oil filter 1 450.00
Labor 1 500.00
Total 950.00"##,
            want_date: d(2026, 12, 9),
            want_store: Some("Volt Garage"),
            want_item: Some("Oil filter"),
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N24",
            text: r##"Leather Row
Official Receipt
Date 9 Dec 2026
Card holder 1 350.00
Belt 1 600.00
Total 950.00"##,
            want_date: d(2026, 12, 9),
            want_store: Some("Leather Row"),
            want_item: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N25",
            text: r##"Botika ni Aling Nena
Official Receipt
Date 9 Dec 2026
Paracetamol 500 mg 10 45.00
Vitamin C 20 100.00
Total 145.00"##,
            want_date: d(2026, 12, 9),
            want_store: Some("Botika ni Aling Nena"),
            want_item: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N26",
            text: r##"Harbor Inn
Official Receipt
Date 9 Dec 2026
Room 12 May
2027
Total 3,000.00"##,
            want_date: d(2026, 12, 9),
            want_store: Some("Harbor Inn"),
            want_item: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        N27Paper {
            name: "N27",
            text: r##"City Cab
Receipt
9 Dec 2026
Taxi fare 1 320.00
Total 320.00"##,
            want_date: d(2026, 12, 9),
            want_store: Some("City Cab"),
            want_item: Some("Taxi fare"),
            want_shelf: Some(ShelfKind::Receipts),
        },
    ]
}

#[test]
fn coordinator_27_papers_match_expected_fields() {
    let mut failures: Vec<String> = Vec::new();
    for paper in n27_papers() {
        let got = if paper.name == "N17" {
            checked_suggest(mdy_input("scan.jpg", paper.text))
        } else {
            checked_suggest(input("scan.jpg", paper.text))
        };
        if got.date != paper.want_date {
            failures.push(format!(
                "{} date {:?} != {:?}",
                paper.name, got.date, paper.want_date
            ));
        }
        if got.store.as_deref() != paper.want_store {
            failures.push(format!(
                "{} store {:?} != {:?}",
                paper.name, got.store, paper.want_store
            ));
        }
        if got.item.as_deref() != paper.want_item {
            failures.push(format!(
                "{} item {:?} != {:?}",
                paper.name, got.item, paper.want_item
            ));
        }
        if got.shelf != paper.want_shelf {
            failures.push(format!(
                "{} shelf {:?} != {:?}",
                paper.name, got.shelf, paper.want_shelf
            ));
        }
        let reminder = got.reminder.as_ref().map(|entry| entry.date);
        let reminder_ok = match paper.name {
            "N9" | "N10" => reminder.is_none() || reminder == Some(d(2026, 12, 20)),
            "N12" => reminder.is_none() || reminder == Some(d(2027, 1, 11)),
            "N8" => reminder == Some(d(2026, 12, 28)),
            "N11" => reminder == Some(d(2027, 1, 11)),
            "N13" => reminder == Some(d(2027, 12, 1)),
            "N19" => reminder == Some(d(2027, 1, 5)),
            "N20" => reminder == Some(d(2027, 1, 4)),
            "N21" => reminder == Some(d(2030, 8, 8)),
            _ => reminder.is_none(),
        };
        if !reminder_ok {
            failures.push(format!(
                "{} reminder {:?} not allowed",
                paper.name, reminder
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "27-paper failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn products_that_begin_like_summary_words_survive() {
    let products = [
        ("Totally Tea 1 50.00", "Totally Tea"),
        ("Total amount book 1 50.00", "Total amount book"),
        ("Subtotal Snack Box 1 90.00", "Subtotal Snack Box"),
        ("Sub total kit 1 80.00", "Sub total kit"),
        ("Cashmere Scarf 1 500.00", "Cashmere Scarf"),
        ("Changer Cable 1 200.00", "Changer Cable"),
        ("Vat Dye Kit 1 300.00", "Vat Dye Kit"),
        ("Taxi fare 1 320.00", "Taxi fare"),
        ("Discount Novel 1 250.00", "Discount Novel"),
        ("Lesson Book 1 100.00", "Lesson Book"),
        ("Amount scale 1 200.00", "Amount scale"),
        ("Balanced Diet Book 1 300.00", "Balanced Diet Book"),
        ("Paddle Board 1 500.00", "Paddle Board"),
        ("Payment plan book 1 200.00", "Payment plan book"),
        ("Duet Book 1 100.00", "Duet Book"),
        ("Date book 1 200.00", "Date book"),
        ("Statement Lamp 1 300.00", "Statement Lamp"),
        ("Billfold Wallet 1 400.00", "Billfold Wallet"),
        ("Bill tote bag 1 200.00", "Bill tote bag"),
        ("Ship tote bag 1 200.00", "Ship tote bag"),
        ("Invoice pad 1 100.00", "Invoice pad"),
        ("Orderly Desk 1 500.00", "Orderly Desk"),
        ("Receipt book 1 150.00", "Receipt book"),
        ("Page turner book 1 200.00", "Page turner book"),
        ("Continental Breakfast 1 150.00", "Continental Breakfast"),
        ("Telephone cord 1 75.00", "Telephone cord"),
        ("Phone case 1 300.00", "Phone case"),
        ("Mobile stand 1 200.00", "Mobile stand"),
        ("Timer Switch 1 300.00", "Timer Switch"),
        ("Promotional Mug 1 100.00", "Promotional Mug"),
        ("Office Chair 1 2,000.00", "Office Chair"),
        ("Valet Tray 1 200.00", "Valet Tray"),
        ("Terminal Block 1 100.00", "Terminal Block"),
        ("Notebook 2 90.00", "Notebook"),
        ("Notepad 1 50.00", "Notepad"),
        ("Room fan 1 500.00", "Room fan"),
        ("Floor lamp 1 900.00", "Floor lamp"),
        ("Unit converter 1 500.00", "Unit converter"),
        ("Lotion Bottle 1 120.00", "Lotion Bottle"),
        ("Black Marker 1 50.00", "Black Marker"),
        ("Block Set 1 300.00", "Block Set"),
        ("Address book 1 200.00", "Address book"),
        ("Street lamp 1 800.00", "Street lamp"),
        ("Road bike 1 5,000.00", "Road bike"),
        ("Avenue sign 1 200.00", "Avenue sign"),
        ("Barangay shirt 1 250.00", "Barangay shirt"),
        ("Brgy hoodie 1 250.00", "Brgy hoodie"),
        ("Tin foil 1 85.00", "Tin foil"),
        ("Vat regulator 1 100.00", "Vat regulator"),
        ("Custom mug 1 150.00", "Custom mug"),
        ("Cashier stand 1 200.00", "Cashier stand"),
        ("Account book 1 200.00", "Account book"),
        ("Meter cover 1 80.00", "Meter cover"),
        ("Issued stamp holder 1 100.00", "Issued stamp holder"),
        (
            "Service charge controller 1 500.00",
            "Service charge controller",
        ),
        ("Service fee tracker 1 100.00", "Service fee tracker"),
        ("Shipping label roll 1 90.00", "Shipping label roll"),
        ("Delivery van toy 1 150.00", "Delivery van toy"),
        ("Cardigan 1 1,250.00", "Cardigan"),
        ("Card holder 1 350.00", "Card holder"),
        ("Credit card holder 1 200.00", "Credit card holder"),
        ("Debit card holder 1 200.00", "Debit card holder"),
        ("Gcash shirt 1 200.00", "Gcash shirt"),
        ("Maya bag 1 200.00", "Maya bag"),
        ("Paymaya shirt 1 200.00", "Paymaya shirt"),
        ("Paypal shirt 1 200.00", "Paypal shirt"),
        ("Grabpay shirt 1 200.00", "Grabpay shirt"),
        ("Visor cap 1 250.00", "Visor cap"),
        ("Mastercard holder 1 200.00", "Mastercard holder"),
        ("Amex holder 1 200.00", "Amex holder"),
        ("Jcb holder 1 200.00", "Jcb holder"),
        ("E-wallet holder 1 200.00", "E-wallet holder"),
        ("Instapay shirt 1 200.00", "Instapay shirt"),
        ("Pesonet shirt 1 200.00", "Pesonet shirt"),
        ("Deposit box 1 200.00", "Deposit box"),
        ("Rounding plane 1 300.00", "Rounding plane"),
        ("Tip jar 1 150.00", "Tip jar"),
        ("Gratuity book 1 100.00", "Gratuity book"),
        ("Parking sign 1 100.00", "Parking sign"),
        ("Latex gloves 1 150.00", "Latex gloves"),
        ("Processing kit 1 200.00", "Processing kit"),
        ("Transaction book 1 100.00", "Transaction book"),
        ("Convenience kit 1 100.00", "Convenience kit"),
        ("Membership mug 1 100.00", "Membership mug"),
        ("Annual report 1 100.00", "Annual report"),
        ("Feed bag 1 200.00", "Feed bag"),
        ("Interesting novel 1 200.00", "Interesting novel"),
        ("Penalty book 1 100.00", "Penalty book"),
        ("Surcharge book 1 100.00", "Surcharge book"),
        ("Charger cable 1 300.00", "Charger cable"),
        ("Senior mug 1 100.00", "Senior mug"),
        ("Member mug 1 100.00", "Member mug"),
        ("Quilt cover 1 500.00", "Quilt cover"),
        ("Quantum book 1 200.00", "Quantum book"),
        ("Descriptive book 1 100.00", "Descriptive book"),
        ("Desk lamp 1 800.00", "Desk lamp"),
        ("Particular book 1 100.00", "Particular book"),
        ("Item holder 1 100.00", "Item holder"),
        ("Items box 1 100.00", "Items box"),
        ("Product box 1 200.00", "Product box"),
        ("Purchase order book 1 200.00", "Purchase order book"),
        ("Name tag 1 50.00", "Name tag"),
        ("Planter pot 1 200.00", "Planter pot"),
    ];
    let mut failures = Vec::new();
    for (line, want) in products {
        let text =
            format!("Good Threads\nOfficial Receipt\nDate: 4 Jan 2027\n{line}\nTotal 9,999.00\n");
        let got = checked_suggest(input("scan.jpg", &text));
        if got.item.as_deref() != Some(want) {
            failures.push(format!("{line}: got {:?}, want {:?}", got.item, Some(want)));
        }
    }
    assert!(
        failures.is_empty(),
        "product survival failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn summary_lines_are_not_stores() {
    let n6 = n27_papers()
        .into_iter()
        .find(|p| p.name == "N6")
        .expect("N6 exists");
    let got = checked_suggest(input("scan.jpg", n6.text));
    assert_eq!(got.store.as_deref(), Some("Kape Corner"));
    let trap = checked_suggest(input(
        "scan.jpg",
        "Good Threads\nReceipt\nDate: 15 Jan 2027\nTable 4 2\n12 Sampaguita Street, Brgy. San Roque\nSubtotal 1 500.00\nVAT 1 60.00\nDiscount 1 20.00\nService charge 1 50.00\nDelivery 1 40.00\nChange 1 40.00\nCash 1 600.00\nCard 1 100.00\nTotal 500.00\n",
    ));
    assert_eq!(trap.store.as_deref(), Some("Good Threads"));
}

#[test]
fn doubtful_first_priced_line_stops_item_search() {
    let got = checked_suggest(input(
        "scan.jpg",
        "Good Threads\nOfficial Receipt\nDate: 4 Jan 2027\nWarranty plan 1 100.00\nShirt 1 500.00\nTotal 600.00\n",
    ));
    assert_eq!(got.item, None);
}

// ---------------------------------------------------------------------------
// Coordinator P1-P25 made-up papers.
// ---------------------------------------------------------------------------
struct P25Paper {
    name: &'static str,
    text: &'static str,
    want_date: NaiveDate,
    want_store: Option<&'static str>,
    want_item: Option<&'static str>,
    want_reminder: Option<NaiveDate>,
    want_shelf: Option<ShelfKind>,
}
fn p25_papers() -> Vec<P25Paper> {
    vec![
        P25Paper {
            name: "P1",
            text: r##"Juniper Home
Tel: 02 8555 0147
Official Receipt
Date: 11 Dec 2026
Tea towel 2 240.00
Cushion cover 1 399.00
Total 639.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Juniper Home"),
            want_item: None,
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P2",
            text: r##"Leather Row
Receipt
11 Dec 2026
Change purse 1 250.00
Total 250.00
Cash 500.00
Change 250.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Leather Row"),
            want_item: Some("Change purse"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P3",
            text: r##"Rainy Day Store
Official Receipt
Date 11 Dec 2026
Umbrella 1 420.00
Card 420.00
Visa 1234 420.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Rainy Day Store"),
            want_item: Some("Umbrella"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P4",
            text: r##"Harbor Inn
Official Receipt
Date 11 Dec 2026
Room 204 2 nights 3,000.00
City tax 60.00
Total 3,060.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Harbor Inn"),
            want_item: Some("Room"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P5",
            text: r##"Lakeside Water
Water Bill
Bill date: 18 Dec 2026
Pay on or before 2 January
2027
Amount due 412.50"##,
            want_date: d(2026, 12, 18),
            want_store: Some("Lakeside Water"),
            want_item: Some("water"),
            want_reminder: Some(d(2027, 1, 2)),
            want_shelf: Some(ShelfKind::Bills),
        },
        P25Paper {
            name: "P6",
            text: r##"REPUBLIC OF EXAMPLE
PASSPORT
Date of issue 15 Mar
2026
Date of expiry 14 Mar
2036"##,
            want_date: d(2026, 3, 15),
            want_store: Some("Republic of Example"),
            want_item: Some("passport"),
            want_reminder: Some(d(2036, 3, 14)),
            want_shelf: Some(ShelfKind::Ids),
        },
        P25Paper {
            name: "P7",
            text: r##"Cool Home Appliances
Warranty Card
Product: Freezer
Purchased 10 Nov 2026
Valid until 10 Nov
2031"##,
            want_date: d(2026, 11, 10),
            want_store: Some("Cool Home Appliances"),
            want_item: Some("Freezer"),
            want_reminder: Some(d(2031, 11, 10)),
            want_shelf: Some(ShelfKind::Warranties),
        },
        P25Paper {
            name: "P8",
            text: r##"Safe Harbor Insurance
Insurance Policy
Issued 1 Jul 2026
Coverage ends 30 June
2028"##,
            want_date: d(2026, 7, 1),
            want_store: Some("Safe Harbor Insurance"),
            want_item: Some("insurance policy"),
            want_reminder: Some(d(2028, 6, 30)),
            want_shelf: Some(ShelfKind::Important),
        },
        P25Paper {
            name: "P9",
            text: r##"Volt Depot
Official Receipt
Date: 3 May 2018
Rice cooker 1 1,500.00
Warranty until 3 May
2019"##,
            want_date: d(2018, 5, 3),
            want_store: Some("Volt Depot"),
            want_item: Some("Rice cooker"),
            want_reminder: Some(d(2019, 5, 3)),
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P10",
            text: r##"Paper Trail
Official Receipt
Date: 11 Dec 2026
Photo frame 1 300.00
Senior discount 20% 60.00
Total 240.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Paper Trail"),
            want_item: Some("Photo frame"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P11",
            text: r##"Greenleaf Grocery
Official Receipt
11 Dec 2026
Water 1.5L 2 60.00
Total 60.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Greenleaf Grocery"),
            want_item: Some("Water"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P12",
            text: r##"Metro Tools
Official Receipt
Date: 11 Dec 2026
Screwdriver set PHP 650.00
Total PHP 650.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Metro Tools"),
            want_item: Some("Screwdriver set"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P13",
            text: r##"Backhaus Mitte
Kassenbon
11.12.2026
Brot 1 3,20
Summe 3,20"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Backhaus Mitte"),
            want_item: Some("Brot"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P14",
            text: r##"Kape Corner
Official Receipt
11 Dec 2026
2 x Flat white 320.00
1 x Banana bread 110.00
Total 430.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Kape Corner"),
            want_item: None,
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P15",
            text: r##"Bright Lamps
Order Receipt
Order 10045
11 Dec 2026
Desk lamp 1 980.00
Shipping 80.00
Total 1,060.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Bright Lamps"),
            want_item: Some("Desk lamp"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P16",
            text: r##"Skyline Mobile
Mobile Bill
Statement date 20 Dec 2026
Plan 999 999.00
Extra data 50.00
Due date 9 Jan 2027"##,
            want_date: d(2026, 12, 20),
            want_store: Some("Skyline Mobile"),
            want_item: Some("phone"),
            want_reminder: Some(d(2027, 1, 9)),
            want_shelf: Some(ShelfKind::Bills),
        },
        P25Paper {
            name: "P17",
            text: r##"Bright Smile Dental
Official Receipt
Date: 11 Dec 2026
Tooth filling 1 1,800.00
Total 1,800.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Bright Smile Dental"),
            want_item: Some("Tooth filling"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P18",
            text: r##"Total Tools
Official Receipt
Date: 11 Dec 2026
Claw hammer 1 450.00
Total 450.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Total Tools"),
            want_item: Some("Claw hammer"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P19",
            text: r##"Cash & Carry Mart
Official Receipt
Date: 11 Dec 2026
Sugar 1 kg 1 85.00
Total 85.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Cash & Carry Mart"),
            want_item: Some("Sugar"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P20",
            text: r##"Card Factory
Official Receipt
Date: 11 Dec 2026
Birthday card 2 90.00
Total 90.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Card Factory"),
            want_item: Some("Birthday card"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P21",
            text: r##"Hope Shelter
Donation Receipt
11 Dec 2026
Donation 1,000.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Hope Shelter"),
            want_item: Some("Donation"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P22",
            text: r##"City Parking
Receipt
11 Dec 2026
Parking fee 60.00
Total 60.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("City Parking"),
            want_item: None,
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P23",
            text: r##"Sunrise Academy
Tuition Statement
Date 11 Dec 2026
Second payment due
15 Jan 2027
Exam week 20 Mar
2027"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Sunrise Academy"),
            want_item: Some("tuition"),
            want_reminder: Some(d(2027, 1, 15)),
            want_shelf: Some(ShelfKind::Bills),
        },
        P25Paper {
            name: "P24",
            text: r##"Sunrise Academy
Official Receipt
11 Dec 2026
Science textbook 1 750.00
ID lace 1 50.00
Total 800.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Sunrise Academy"),
            want_item: None,
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
        P25Paper {
            name: "P25",
            text: r##"Coastal Fuel
Official Receipt
11 Dec 2026
Diesel 20.5 L 1,230.00
Total 1,230.00"##,
            want_date: d(2026, 12, 11),
            want_store: Some("Coastal Fuel"),
            want_item: Some("Diesel"),
            want_reminder: None,
            want_shelf: Some(ShelfKind::Receipts),
        },
    ]
}

#[test]
fn coordinator_p25_papers_match_expected_fields() {
    let mut failures: Vec<String> = Vec::new();
    for paper in p25_papers() {
        let got = checked_suggest(input("scan.jpg", paper.text));
        if got.date != paper.want_date {
            failures.push(format!(
                "{} date {:?} != {:?}",
                paper.name, got.date, paper.want_date
            ));
        }
        if got.store.as_deref() != paper.want_store {
            failures.push(format!(
                "{} store {:?} != {:?}",
                paper.name, got.store, paper.want_store
            ));
        }
        if got.shelf != paper.want_shelf {
            failures.push(format!(
                "{} shelf {:?} != {:?}",
                paper.name, got.shelf, paper.want_shelf
            ));
        }
        let reminder = got.reminder.as_ref().map(|entry| entry.date);
        if reminder != paper.want_reminder {
            failures.push(format!(
                "{} reminder {:?} != {:?}",
                paper.name, reminder, paper.want_reminder
            ));
        }
        let item_ok = match paper.name {
            "P4" => matches!(got.item.as_deref(), None | Some("Room")),
            "P13" => matches!(got.item.as_deref(), None | Some("Brot")),
            "P16" => matches!(got.item.as_deref(), None | Some("phone")),
            "P21" => matches!(got.item.as_deref(), None | Some("Donation")),
            "P25" => matches!(
                got.item.as_deref(),
                None | Some("Diesel") | Some("Diesel 20.5 L")
            ),
            _ => got.item.as_deref() == paper.want_item,
        };
        if !item_ok {
            failures.push(format!(
                "{} item {:?} != {:?}",
                paper.name, got.item, paper.want_item
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "P1-P25 failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn currency_before_price_is_not_part_of_the_item_name() {
    let cases = [
        ("Screwdriver set PHP 650.00", "Screwdriver set"),
        ("Screwdriver set Php 650.00", "Screwdriver set"),
        ("Screwdriver set PHP650.00", "Screwdriver set"),
        ("Screwdriver set P650.00", "Screwdriver set"),
        ("Screwdriver set P 650.00", "Screwdriver set"),
        ("Screwdriver set 1 PHP 650.00", "Screwdriver set"),
        ("Hammer @ ₱350.00", "Hammer"),
        ("Hammer ₱350.00", "Hammer"),
        ("Hammer $350.00", "Hammer"),
        ("Hammer US$ 350.00", "Hammer"),
        ("Hammer USD 350.00", "Hammer"),
        ("Hammer €350.00", "Hammer"),
        ("Hammer EUR 350.00", "Hammer"),
        ("Hammer £350.00", "Hammer"),
        ("Hammer GBP 350.00", "Hammer"),
        ("Hammer SGD 350.00", "Hammer"),
        ("Hammer S$350.00", "Hammer"),
        ("Hammer S$ 350.00", "Hammer"),
        ("Vitamin P 45.00", "Vitamin P"),
    ];
    let mut failures = Vec::new();
    for (line, want) in cases {
        let text =
            format!("Good Threads\nOfficial Receipt\nDate: 4 Jan 2027\n{line}\nTotal 9,999.00\n");
        let got = checked_suggest(input("scan.jpg", &text));
        if got.item.as_deref() != Some(want) {
            failures.push(format!("{line}: got {:?}, want {:?}", got.item, Some(want)));
        }
    }
    assert!(
        failures.is_empty(),
        "currency failures:\n{}",
        failures.join("\n")
    );

    let summary_currency = checked_suggest(input(
        "scan.jpg",
        "Good Threads\nOfficial Receipt\nDate: 4 Jan 2027\nTotal PHP 650.00\nShirt 1 500.00\nTotal PHP 500.00\n",
    ));
    assert_eq!(summary_currency.item.as_deref(), Some("Shirt"));
    assert_eq!(summary_currency.store.as_deref(), Some("Good Threads"));
}

#[test]
fn quantity_x_prefixes_and_suffixes_are_removed_from_item_names() {
    let cases = [
        ("Claw Hammer 1 x 450.00", "Claw Hammer"),
        ("Desk Lamp 1 x 450.00", "Desk Lamp"),
        ("2 x Flat white 320.00", "Flat white"),
        ("2x Flat white 320.00", "Flat white"),
        ("x2 Flat white 320.00", "Flat white"),
        ("2 pcs Flat white 320.00", "Flat white"),
        ("Flat white 2 x 320.00", "Flat white"),
        ("Flat white 2x 320.00", "Flat white"),
        ("Flat white x2 320.00", "Flat white"),
        ("Flat white 2 pcs 320.00", "Flat white"),
        ("X-ray film 1 200.00", "X-ray film"),
        ("XL shirt 1 300.00", "XL shirt"),
    ];
    let mut failures = Vec::new();
    for (line, want) in cases {
        let text =
            format!("Kape Corner\nOfficial Receipt\nDate: 11 Dec 2026\n{line}\nTotal 9,999.00\n");
        let got = checked_suggest(input("scan.jpg", &text));
        if got.item.as_deref() != Some(want) {
            failures.push(format!("{line}: got {:?}, want {:?}", got.item, Some(want)));
        }
    }
    assert!(
        failures.is_empty(),
        "quantity-x failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn document_titles_are_never_the_store_in_any_line_order() {
    let titles = [
        "Sales Invoice",
        "Sales Invoice No. 7788",
        "Sales Invoice #7788",
        "Sales Invoice Nr 7788",
        "Official Receipt No. 12",
        "Service Invoice #4",
        "Billing Invoice Nr. 9",
        "Statement of Account No. 55",
        "Delivery Receipt 7788",
        "Acknowledgement Receipt #2",
        "Acknowledgment Receipt No 3",
    ];
    for title in titles {
        let only = format!("{title}\nDate: 11 Dec 2026\nClaw Hammer 1 450.00\nTotal 450.00\n");
        let got = checked_suggest(input("scan.jpg", &only));
        assert_eq!(got.store, None, "title-only store for {title:?}");
        for text in [
            format!("ILAW ELECTRIC\n{title}\n12 Mabini Street, Brgy. San Roque\nDate: 11 Dec 2026\nClaw Hammer 1 450.00\nTotal 450.00\n"),
            format!("Total 450.00\nClaw Hammer 1 450.00\nDate: 11 Dec 2026\n12 Mabini Street, Brgy. San Roque\n{title}\nILAW ELECTRIC\n"),
        ] {
            let got = checked_suggest(input("scan.jpg", &text));
            assert_eq!(got.store.as_deref(), Some("Ilaw Electric"), "store for {title:?} in {text:?}");
            assert_eq!(got.date, d(2026, 12, 11), "date for {title:?}");
        }
    }
    for text in [
        "ILAW ELECTRIC\nSALES INVOICE No. 7788\n12 Mabini Street, Brgy. San Roque\nDate: 11 Dec 2026\nClaw Hammer 1 450.00\nTotal 450.00\n",
        "Total 450.00\nClaw Hammer 1 450.00\nDate: 11 Dec 2026\n12 Mabini Street, Brgy. San Roque\nSALES INVOICE No. 7788\nILAW ELECTRIC\n",
    ] {
        let got = checked_suggest(input("scan.jpg", text));
        assert_eq!(got.store.as_deref(), Some("Ilaw Electric"));
        assert_eq!(got.item.as_deref(), Some("Claw Hammer"));
        assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    }
}

#[test]
fn set_menu_item_keeps_the_word_set() {
    let got = checked_suggest(input(
        "scan.pdf",
        "Blue Door Cafe\nOfficial Receipt 1207\n6 Dec 2026\n\
         Set Menu A 2 x 350.00\nIced tea 2 x 60.00\nTotal 820.00\nGCash 820.00\n",
    ));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.store.as_deref(), Some("Blue Door Cafe"));
    assert_eq!(got.item, None);
    assert!(!got.doubtful_fields.iter().any(|field| field == "item"));
}

#[test]
fn warranty_booklet_is_filed_in_warranties_and_receipt_warranty_footers_stay_receipts() {
    let booklet = checked_suggest(input(
        "scan.pdf",
        "Lakeside Appliances warranty booklet\n\
         Page 1 of 24\n\
         Date of purchase: 5 Nov 2026\n\
         Warranty period: 24 months\n",
    ));
    assert_eq!(booklet.date, d(2026, 11, 5));
    assert_eq!(booklet.shelf, Some(ShelfKind::Warranties));
    assert_eq!(booklet.doc_kind, DocKind::Warranty);
    assert_eq!(booklet.item, None);
    let reminder = booklet.reminder.expect("booklet warranty should remind");
    assert_eq!(reminder.date, d(2028, 11, 5));
    assert_eq!(reminder.kind, ReminderKind::Warranty);

    let receipt = checked_suggest(input(
        "scan.pdf",
        "Bay Hardware\nOfficial Receipt\nDate: 6 Nov 2026\n\
         Claw hammer 1 450.00\nWarranty: 1 year from purchase\n\
         See warranty booklet for details\nTotal 450.00\n",
    ));
    assert_eq!(receipt.shelf, Some(ShelfKind::Receipts));
    assert_eq!(receipt.doc_kind, DocKind::Receipt);
    assert_eq!(receipt.item.as_deref(), Some("Claw hammer"));
    let reminder = receipt.reminder.expect("receipt warranty should remind");
    assert_eq!(reminder.date, d(2027, 11, 6));
}

#[test]
fn price_with_a_unit_like_1_5_is_not_taken_as_the_item_price() {
    let got = checked_suggest(input(
        "scan.jpg",
        "Greenleaf Grocery\nOfficial Receipt\n11 Dec 2026\nWater 1.5L 2 60.00\nTotal 60.00\n",
    ));
    assert_eq!(got.item.as_deref(), Some("Water"));
    let tile = checked_suggest(input(
        "scan.jpg",
        "Good Threads\nOfficial Receipt\nDate: 4 Jan 2027\nTile 1.5kg 1 90.00\nTotal 90.00\n",
    ));
    assert_eq!(tile.item.as_deref(), Some("Tile"));
}

fn country_input<'a>(text: &'a str, order: DateOrder) -> SuggestInput<'a> {
    SuggestInput {
        filename: "scan.jpg",
        text,
        today: today(),
        date_order: order,
        exif_date: None,
        modified_date: None,
    }
}

#[test]
fn total_due_paid_by_eftpos_stays_a_receipt() {
    for (text, order, shop, date, item) in [
        (
            "HARBOUR HARDWARE\n14/02/2026 10:12\nHammer 24.00\nNails 6.50\nTOTAL DUE $30.50\nEFTPOS $30.50\n",
            DateOrder::Dmy,
            "Harbour Hardware",
            d(2026, 2, 14),
            None,
        ),
        (
            "ROSIE'S DINER\n03/09/2026\nBurger 11.00\nFries 4.00\nTotal Due $15.00\nCredit Card $15.00\n",
            DateOrder::Mdy,
            "Rosie's Diner",
            d(2026, 3, 9),
            None,
        ),
        (
            "CORK HEALTH FOODS\n5 Jan 2026\nOat milk 3.10\nTOTAL DUE 3.10\nDebit Card 3.10\n",
            DateOrder::Dmy,
            "Cork Health Foods",
            d(2026, 1, 5),
            Some("Oat milk"),
        ),
    ] {
        let got = checked_suggest(country_input(text, order));
        assert_eq!(got.shelf, Some(ShelfKind::Receipts), "{shop}");
        assert_eq!(got.store.as_deref(), Some(shop));
        assert_eq!(got.date, date);
        assert_eq!(got.item.as_deref(), item);
        assert_eq!(got.reminder, None);
    }
}

#[test]
fn member_number_on_a_receipt_does_not_make_it_an_id() {
    let got = checked_suggest(country_input(
        "FRESHWAY MARKET\n12/03/2026 14:22\nMember ID: 4471\nMilk 2.49\nBread 1.99\nTOTAL 4.48\nCASH 5.00\nCHANGE 0.52\n",
        DateOrder::Dmy,
    ));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.store.as_deref(), Some("Freshway Market"));
    assert_eq!(got.date, d(2026, 3, 12));
    assert_eq!(got.item, None);
    assert!(!got.doubtful_fields.iter().any(|field| field == "item"));
}

const PH_SALES_INVOICE_SHAPE: &str = "SAMPAGUITA TRADING INC\n\
North Harbor Branch\n\
VAT REG TIN 000-000-000-00000\n\
12 Mabini Street, Brgy. Masaya, Maynila\n\
SN: 00000001\n\
MIN: 00000002\n\
****************************************\n\
SALES INVOICE\n\
****************************************\n\
Name: ____________________\n\
TIN: ____________________\n\
ID No: ____________________\n\
Address: ____________________\n\
Signature: ____________________\n\
Pandesal 10 pcs 50.00 V\n\
Kape 1 pack 87.00 V\n\
Sabon 2 pcs 100.00 N\n\
TOTAL P237.00\n\
VISA ************1234\n\
Vatable 87.00\n\
VAT Exempt Sales 50.00\n\
Zero Rated Sales 100.00\n\
VAT 10.44\n\
Total 237.00\n\
Total Items 3\n\
Cashier: 01 Ana Reyes\n\
Str No: 0377 Date:12/27/2026 Time:10:02:31\n\
Terminal No: 01\n\
Trans ID: 000123\n\
This serves as your Sales Invoice\n\
SI No: 000123\n\
PN: 000123\n\
SPM: 000123\n";

fn ph_invoice_input(text: &str) -> SuggestInput<'_> {
    SuggestInput {
        filename: "scan.jpg",
        text,
        today: today(),
        date_order: date_order_for_region(Some("PH")),
        exif_date: None,
        modified_date: None,
    }
}

fn assert_ph_sales_invoice(text: &str, label: &str) {
    let got = checked_suggest(ph_invoice_input(text));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts), "{label}: shelf");
    assert_eq!(got.doc_kind, DocKind::Receipt, "{label}: kind");
    assert_eq!(
        got.store.as_deref(),
        Some("Sampaguita Trading Inc"),
        "{label}: store"
    );
    assert_eq!(got.date, d(2026, 12, 27), "{label}: date");
    assert!(
        !got.date_needs_check,
        "{label}: date should not need a check"
    );
    let reading = ligpit_lib::amounts::read_total(
        text,
        ligpit_lib::amounts::DocumentKind::Receipt,
        &ligpit_lib::amounts::ReadContext::default(),
    );
    assert_eq!(reading.total_minor, Some(23700), "{label}: total");
    assert_eq!(
        reading.currency.as_deref(),
        Some("PHP"),
        "{label}: currency"
    );
}

#[test]
fn ph_sales_invoice_with_blank_id_line_is_a_receipt() {
    assert_ph_sales_invoice(PH_SALES_INVOICE_SHAPE, "blank id line");
}

#[test]
fn ph_sales_invoice_with_blank_discount_id_lines_is_a_receipt() {
    let text = PH_SALES_INVOICE_SHAPE.replace(
        "ID No: ____________________\n",
        "OSCA ID No: ____________________\n\
         SC/PWD ID No: ____________________\n\
         Senior Citizen ID: ____________________\n\
         SC ID: ____________________\n\
         PWD ID: ____________________\n\
         Solo Parent ID: ____________________\n\
         NAAC ID: ____________________\n\
         Business Style: ____________________\n\
         ID No: ____________________\n\
         Cardholder signature: ____________________\n",
    );
    assert_ph_sales_invoice(&text, "blank discount id lines");
}

#[test]
fn ph_sales_invoice_with_filled_customer_lines_is_a_receipt() {
    let text = PH_SALES_INVOICE_SHAPE
        .replace("Name: ____________________\n", "Name: Rosa Dela Cruz\n")
        .replace("TIN: ____________________\n", "TIN: 000-000-000\n")
        .replace(
            "ID No: ____________________\n",
            "ID No: SC-0001234\nOSCA ID No: OSCA-000123\nPWD ID No: PWD-000456\n",
        )
        .replace(
            "Address: ____________________\n",
            "Address: 5 Mabini Street, Maynila\n",
        )
        .replace(
            "Signature: ____________________\n",
            "Signature: Rosa Dela Cruz\n",
        );
    assert_ph_sales_invoice(&text, "filled customer lines");
}

#[test]
fn ph_receipt_headings_are_receipts() {
    for heading in [
        "OFFICIAL RECEIPT",
        "CASH INVOICE",
        "SERVICE INVOICE",
        "SALES INVOICE",
    ] {
        let text = PH_SALES_INVOICE_SHAPE.replace("SALES INVOICE\n", &format!("{heading}\n"));
        assert_ph_sales_invoice(&text, heading);
    }
}

#[test]
fn ph_sales_invoice_small_reading_mistakes_are_receipts() {
    for (label, text) in [
        (
            "heading followed by stars",
            PH_SALES_INVOICE_SHAPE.replace("SALES INVOICE\n", "SALES INVOICE *******\n"),
        ),
        (
            "total without decimal point",
            PH_SALES_INVOICE_SHAPE.replace("TOTAL P237.00", "TOTAL P237 00"),
        ),
        (
            "id line without colon",
            PH_SALES_INVOICE_SHAPE.replace("ID No: ", "ID No "),
        ),
        (
            "company inc with period",
            PH_SALES_INVOICE_SHAPE.replace("SAMPAGUITA TRADING INC\n", "SAMPAGUITA TRADING INC.\n"),
        ),
    ] {
        assert_ph_sales_invoice(&text, label);
    }
}

#[test]
fn invented_senior_citizen_and_pwd_cards_stay_ids() {
    let senior = checked_suggest(input(
        "senior-card.jpg",
        "OFFICE OF THE SENIOR CITIZENS AFFAIRS\n\
         SENIOR CITIZEN ID\n\
         Name: Lola Maria Santos\n\
         OSCA ID No: OSCA-000123\n\
         Date of Birth: 12 June 1950\n\
         Date Issued: 14 March 2021\n\
         Valid Until: 14 March 2031\n",
    ));
    assert_eq!(senior.shelf, Some(ShelfKind::Ids), "senior citizen card");
    assert_eq!(senior.doc_kind, DocKind::Id, "senior citizen card");

    let pwd = checked_suggest(input(
        "pwd-card.jpg",
        "NORTH HARBOR PERSONS WITH DISABILITY OFFICE\n\
         PERSON WITH DISABILITY ID\n\
         Name: Pedro Ramos\n\
         PWD ID No: PWD-000456\n\
         Date of Birth: 5 May 1988\n\
         Date Issued: 10 January 2026\n\
         Valid Until: 10 January 2031\n",
    ));
    assert_eq!(pwd.shelf, Some(ShelfKind::Ids), "PWD card");
    assert_eq!(pwd.doc_kind, DocKind::Id, "PWD card");
}

#[test]
fn invented_membership_card_and_school_id_stay_ids() {
    let membership = checked_suggest(input(
        "membership-card.jpg",
        "HILLTOP CLIMBING CLUB\n\
         MEMBERSHIP CARD\n\
         Name: Clara Mendoza\n\
         Member No: HC-000789\n\
         Date Issued: 1 October 2026\n\
         Valid Until: 30 September 2027\n",
    ));
    assert_eq!(membership.shelf, Some(ShelfKind::Ids), "membership card");
    assert_eq!(membership.doc_kind, DocKind::Id, "membership card");

    let school = checked_suggest(input(
        "school-id.jpg",
        "SAINT ISIDRO ACADEMY\n\
         STUDENT ID\n\
         Name: Mateo Garcia\n\
         Student No: 2026-00412\n\
         School Year: 2026-2027\n",
    ));
    assert_eq!(school.shelf, Some(ShelfKind::Ids), "school ID");
    assert_eq!(school.doc_kind, DocKind::Id, "school ID");
}

#[test]
fn medical_certificate_with_id_no_line_keeps_its_kind() {
    let cert = checked_suggest(input(
        "scan.pdf",
        "NORTH HARBOR MEDICAL CLINIC\n\
         MEDICAL CERTIFICATE\n\
         Date: 27 December 2026\n\
         Name: Rosa Dela Cruz\n\
         ID No: ____________________\n\
         Address: 5 Mabini Street, Maynila\n\
         Signature: ____________________\n\
         This certifies that Rosa Dela Cruz was examined on 27 December 2026.\n",
    ));
    assert_eq!(cert.shelf, Some(ShelfKind::Medical));
    assert_eq!(cert.doc_kind, DocKind::Medical);
}

#[test]
fn bill_with_id_no_line_keeps_its_kind() {
    let bill = checked_suggest(input(
        "scan.pdf",
        "BAYANIHAN ELECTRIC COOPERATIVE\n\
         ELECTRICITY BILL\n\
         Bill Date: 14 March 2026\n\
         Due Date: 03 April 2026\n\
         Account No: 1234-5678-9012\n\
         Name: Rosa Dela Cruz\n\
         ID No: 000-000-000\n\
         Amount Due: PHP 2,845.50\n",
    ));
    assert_eq!(bill.shelf, Some(ShelfKind::Bills));
    assert_eq!(bill.doc_kind, DocKind::Bill);
}

#[test]
fn returns_window_on_a_paid_receipt_is_not_money_owed() {
    for (text, order, shop, date, item) in [
        (
            "BAYANI HARDWARE\nOFFICIAL RECEIPT\n01/20/2026\nPaint 450.00\nTotal 450.00\nCash 500.00\nReturns accepted no later than 7 days after purchase.\n",
            DateOrder::Mdy,
            "Bayani Hardware",
            d(2026, 1, 20),
            "Paint",
        ),
        (
            "MAPLE SHOES\n2026-02-11\nBoots 120.00\nTotal 120.00\nVisa 120.00\nExchanges no later than 30 days.\n",
            DateOrder::Dmy,
            "Maple Shoes",
            d(2026, 2, 11),
            "Boots",
        ),
    ] {
        let got = checked_suggest(country_input(text, order));
        assert_eq!(got.shelf, Some(ShelfKind::Receipts), "{shop}");
        assert_eq!(got.store.as_deref(), Some(shop));
        assert_eq!(got.date, date);
        assert_eq!(got.item.as_deref(), Some(item));
    }
}

#[test]
fn instructions_received_from_a_client_do_not_mark_an_invoice_paid() {
    for (text, order, shop, date) in [
        (
            "HARTLEY & COLE SOLICITORS\nTax Invoice 2041\nDate: 4 March 2026\nInstructions received from Ms J. Tan\nProfessional fees 900.00\nGST 90.00\nAmount due 990.00\n",
            DateOrder::Dmy,
            "Hartley & Cole Solicitors",
            d(2026, 3, 4),
        ),
        (
            "PENN AND ROWE\nService Invoice 77\nDate: 9 Feb 2026\nRecords received from client on 2 Feb\nFee 300.00\nAmount due 300.00\n",
            DateOrder::Dmy,
            "Penn and Rowe",
            d(2026, 2, 9),
        ),
    ] {
        let got = checked_suggest(country_input(text, order));
        assert_eq!(got.shelf, Some(ShelfKind::Bills), "{shop}");
        assert_eq!(got.store.as_deref(), Some(shop));
        assert_eq!(got.date, date);
    }
}

#[test]
fn premium_notice_quoting_its_policy_number_is_still_a_bill() {
    let first = checked_suggest(country_input(
        "ARDEN COVER\nPremium Notice\nInsurance Policy No: AC-1\nTotal Premium 500.00\nPlease pay by 5 May 2026\n",
        DateOrder::Dmy,
    ));
    assert_eq!(first.shelf, Some(ShelfKind::Bills));
    assert_eq!(first.item.as_deref(), Some("insurance premium"));
    let second = checked_suggest(country_input(
        "LION ASSURANCE\nPremium Notice\nInsurance Policy: LA-9\nAmount Due S$120.00\nDue Date: 10/06/2026\n",
        DateOrder::Dmy,
    ));
    assert_eq!(second.shelf, Some(ShelfKind::Bills));
    assert_eq!(second.item.as_deref(), Some("insurance premium"));
    assert_eq!(
        second.reminder.map(|entry| entry.date),
        Some(d(2026, 6, 10))
    );
}

#[test]
fn shop_named_pan_de_manila_keeps_its_name() {
    for (text, order, shop, date, item) in [
        (
            "Pan de Manila\nQuezon City\nOfficial Receipt 0012\n01/15/2026\nPandesal 10 x 3.00 30.00\nTotal 30.00\nCash 50.00\n",
            DateOrder::Mdy,
            "Pan de Manila",
            d(2026, 1, 15),
            "Pandesal",
        ),
        (
            "Tin Hau Cafe\nCauseway Bay\nReceipt 55\n12/02/2026\nMilk tea 22.00\nTotal 22.00\nCash 22.00\n",
            DateOrder::Dmy,
            "Tin Hau Cafe",
            d(2026, 2, 12),
            "Milk tea",
        ),
        (
            "Swift Couriers\nLeeds Depot\nReceipt 8\n3 March 2026\nParcel 7.50\nTotal 7.50\nCash 10.00\n",
            DateOrder::Dmy,
            "Swift Couriers",
            d(2026, 3, 3),
            "Parcel",
        ),
    ] {
        let got = checked_suggest(country_input(text, order));
        assert_eq!(got.shelf, Some(ShelfKind::Receipts), "{shop}");
        assert_eq!(got.store.as_deref(), Some(shop));
        assert_eq!(got.date, date);
        assert_eq!(got.item.as_deref(), Some(item));
    }
}

#[test]
fn return_policy_footer_does_not_make_a_receipt_a_warranty() {
    let got = checked_suggest(country_input(
        "GADGET HUB\n05/02/2026\nUSB Cable 199.00\nTotal 199.00\nCash 200.00\nWarranty / Return Policy: 7 days\n",
        DateOrder::Mdy,
    ));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.store.as_deref(), Some("Gadget Hub"));
    assert_eq!(got.date, d(2026, 5, 2));
    assert_eq!(got.item.as_deref(), Some("USB Cable"));
    assert_eq!(got.reminder, None);
}

#[test]
fn a_model_called_rx_350_is_not_a_prescription() {
    let service = checked_suggest(country_input(
        "NORTHSIDE LEXUS\nService Invoice 8812\nDate: 2 Feb 2026\nRX 350 Rego ABC123\nLabour 220.00\nTotal 220.00\nPaid by card\n",
        DateOrder::Dmy,
    ));
    assert_eq!(service.shelf, Some(ShelfKind::Receipts));
    assert_eq!(service.store.as_deref(), Some("Northside Lexus"));
    let warranty = checked_suggest(country_input(
        "PIXELHAUS\nWarranty Card\nRX 7800 XT 16GB\nPurchased 4 April 2026\n2 years warranty\n",
        DateOrder::Dmy,
    ));
    assert_eq!(warranty.shelf, Some(ShelfKind::Warranties));
    assert_eq!(warranty.store.as_deref(), Some("Pixelhaus"));
    assert_eq!(warranty.item.as_deref(), Some("RX 7800 XT"));
}

#[test]
fn new_rates_on_or_after_date_is_not_the_bill_due_date() {
    let water = checked_suggest(country_input(
        "CITY WATER DISTRICT\nWater Bill\nStatement Date: 03/01/2026\nNew rates apply to usage on or after 1 April 2026.\nAmount Due 640.00\nDue Date: 03/20/2026\n",
        DateOrder::Mdy,
    ));
    assert_eq!(water.shelf, Some(ShelfKind::Bills));
    assert_eq!(water.date, d(2026, 3, 1));
    assert_eq!(water.reminder.map(|entry| entry.date), Some(d(2026, 3, 20)));
    let energy = checked_suggest(country_input(
        "NORTHERN POWER\nElectricity Bill\nBill date: 2 May 2026\nPrices change for supply on or after 1 July 2026\nPlease pay by 25 May 2026\nAmount due 82.10\n",
        DateOrder::Dmy,
    ));
    assert_eq!(energy.shelf, Some(ShelfKind::Bills));
    assert_eq!(energy.date, d(2026, 5, 2));
    assert_eq!(
        energy.reminder.map(|entry| entry.date),
        Some(d(2026, 5, 25))
    );
}

#[test]
fn uk_driving_licence_goes_to_ids() {
    let got = checked_suggest(country_input(
        "DVLA\nDRIVING LICENCE\nDate of issue 4 Apr 2023\nExpiry date 3 Apr 2033\n",
        DateOrder::Dmy,
    ));
    assert_eq!(got.shelf, Some(ShelfKind::Ids));
    assert_eq!(got.store.as_deref(), Some("DVLA"));
    assert_eq!(got.date, d(2023, 4, 4));
    assert_eq!(got.item.as_deref(), Some("driver's license"));
}

#[test]
fn rand_total_is_a_receipt_total() {
    let got = checked_suggest(country_input(
        "KAROO OUTFITTERS\n2026-04-02\nHat 250.00\nTotal due R250.00\nContactless R250.00\n",
        DateOrder::Dmy,
    ));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.store.as_deref(), Some("Karoo Outfitters"));
    assert_eq!(got.date, d(2026, 4, 2));
    assert_eq!(got.item.as_deref(), Some("Hat"));
}

fn noisy_receipt(text: &str, order: DateOrder) -> Suggestion {
    checked_suggest(country_input(text, order))
}

#[test]
fn bir_footer_date_issued_is_not_the_sale_date() {
    for (text, shop, date, item) in [
        (
            "ALING NENA MART\nOFFICIAL RECEIPT\n03/02/2026 14:22\nCoffee 45.00\nT0TAL 45.00\nCASH 50.00\nPTU No. FP012020-0001\nDate Issued: 01/15/2020\n",
            "Aling Nena Mart",
            d(2026, 3, 2),
            "Coffee",
        ),
        (
            "BOTIKA SAN JOSE\nOFFICIAL RECEIPT\n05/11/2026 09:03\nBiogesic 6.50\nTOTAL 6.50\nCASH 10.00\nAccreditation No. 0455\nDate Issued: 08/01/2021\n",
            "Botika San Jose",
            d(2026, 5, 11),
            "Biogesic",
        ),
    ] {
        let got = noisy_receipt(text, DateOrder::Mdy);
        assert_eq!(got.shelf, Some(ShelfKind::Receipts), "{shop}");
        assert_eq!(got.store.as_deref(), Some(shop));
        assert_eq!(got.date, date, "{shop}");
        assert_eq!(got.item.as_deref(), Some(item), "{shop}");
    }
}

#[test]
fn pin_code_line_is_not_the_item() {
    let indian = noisy_receipt(
        "SHARMA GENERAL STORES\nMG Road, Pune - 411001\nCASH BILL / RECEIPT\nDate: 03/02/26\nAtta 5kg 250\nSugar 1kg 48\nTotal 298\nCash 300\n",
        DateOrder::Dmy,
    );
    assert_eq!(indian.shelf, Some(ShelfKind::Receipts));
    assert_eq!(indian.store.as_deref(), Some("Sharma General Stores"));
    assert_eq!(indian.date, d(2026, 2, 3));
    assert_eq!(
        indian
            .item
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("atta")
    );
    let us = noisy_receipt(
        "QUICKSTOP\nRECEIPT\nTrans 004512\n04/06/2026\nTOTAL 8.40\nCASH 10.00\n",
        DateOrder::Mdy,
    );
    assert_eq!(us.shelf, Some(ShelfKind::Receipts));
    assert_eq!(us.store.as_deref(), Some("Quickstop"));
    assert_eq!(us.date, d(2026, 4, 6));
    assert_eq!(us.item, None);
    let sg = noisy_receipt(
        "TIONG COFFEE\n21 Jalan Besar\nRECEIPT\n07/03/2026\nTOTAL 4.20\nCASH 5.00\n",
        DateOrder::Dmy,
    );
    assert_eq!(sg.shelf, Some(ShelfKind::Receipts));
    assert_eq!(sg.store.as_deref(), Some("Tiong Coffee"));
    assert_eq!(sg.date, d(2026, 3, 7));
    assert_eq!(sg.item, None);
}

#[test]
fn copy_marks_and_welcome_lines_are_not_the_shop() {
    for (text, order, shop, date, item) in [
        (
            "ORIGINAL FOR RECIPIENT\nMEHTA ELECTRICALS\nTax Invoice\nDate: 12/02/2026\nFan 1450.00\nTotal 1450.00\n",
            DateOrder::Dmy,
            "Mehta Electricals",
            d(2026, 2, 12),
            "Fan",
        ),
        (
            "MERCHANT COPY\nBONDI SURF SUPPLY\nRECEIPT\nDate: 09/01/2026\nWax 8.00\nTotal 8.00\nCash 10.00\n",
            DateOrder::Dmy,
            "Bondi Surf Supply",
            d(2026, 1, 9),
            "Wax",
        ),
        (
            "REPRINT\nMILLER FEED CO\nRECEIPT\nDate: 03/14/2026\nOats 22.00\nTotal 22.00\nCash 30.00\n",
            DateOrder::Mdy,
            "Miller Feed Co",
            d(2026, 3, 14),
            "Oats",
        ),
        (
            "WELCOME TO\nTHE CORNER PANTRY\nRECEIPT\nDate: 2 May 2026\nJam 3.20\nTotal 3.20\nCash 5.00\n",
            DateOrder::Dmy,
            "The Corner Pantry",
            d(2026, 5, 2),
            "Jam",
        ),
        (
            "*** DUPLICATE ***\nLUZ BAKERY\nRECEIPT\nDate: 03/08/2026\nEnsaymada 25.00\nTotal 25.00\nCash 50.00\n",
            DateOrder::Mdy,
            "Luz Bakery",
            d(2026, 3, 8),
            "Ensaymada",
        ),
    ] {
        let got = noisy_receipt(text, order);
        assert_eq!(got.shelf, Some(ShelfKind::Receipts), "{shop}");
        assert_eq!(got.store.as_deref(), Some(shop));
        assert_eq!(got.date, date, "{shop}");
        assert_eq!(got.item.as_deref(), Some(item), "{shop}");
    }
}

#[test]
fn vatable_sales_line_is_never_the_item() {
    let ph = noisy_receipt(
        "SUKI MINIMART\nOFFICIAL RECEIPT\nDate: 04/18/2026\nC2 GREEN TEA 25.00V\nSKYFLAKES 20.00V\nTOTAL 45.00\nCASH 100.00\nCHANGE 55.00\nVATable Sales 40.18\nVAT Amount 4.82\n",
        DateOrder::Mdy,
    );
    assert_eq!(ph.shelf, Some(ShelfKind::Receipts));
    assert_eq!(ph.item, None);
    assert!(!ph.doubtful_fields.iter().any(|field| field == "item"));
    let indian = noisy_receipt(
        "SPICE GARDEN RESTAURANT\nTax Invoice\nDate: 21/03/2026\nPaneer Tikka\n1\n250.00\nCGST 6.25\nSGST 6.25\nTotal 262.50\n",
        DateOrder::Dmy,
    );
    assert_eq!(
        indian
            .item
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("paneer tikka")
    );
    let sg = noisy_receipt(
        "HARBOUR CAFE\nRECEIPT\nDate: 11/04/2026\nKaya Toast\n2\n7.00\nGST 0.63\nTotal 7.63\nCash 10.00\n",
        DateOrder::Dmy,
    );
    assert_eq!(
        sg.item.as_deref().map(str::to_ascii_lowercase).as_deref(),
        Some("kaya toast")
    );
}

#[test]
fn column_header_is_not_the_item() {
    for (text, order, shop, date, item) in [
        (
            "GUPTA HARDWARE\nTax Invoice\nDate: 04/05/2026\nDescription Qty U/Price Amt\nHinge 4 30.00 120.00\nTotal 120.00\n",
            DateOrder::Dmy,
            "Gupta Hardware",
            d(2026, 5, 4),
            "Hinge",
        ),
        (
            "MATIBAY BUILDERS SUPPLY\nSALES INVOICE\nDate: 02/27/2026\nParticulars Qty Unit Cost Amount\nCement 2 260.00 520.00\nTotal 520.00\nCash 520.00\n",
            DateOrder::Mdy,
            "Matibay Builders Supply",
            d(2026, 2, 27),
            "Cement",
        ),
    ] {
        let got = noisy_receipt(text, order);
        assert_eq!(got.shelf, Some(ShelfKind::Receipts), "{shop}");
        assert_eq!(got.store.as_deref(), Some(shop));
        assert_eq!(got.date, date);
        assert_eq!(
            got.item.as_deref().map(str::to_ascii_lowercase).as_deref(),
            Some(item.to_ascii_lowercase().as_str()),
            "{shop}"
        );
    }
}

#[test]
fn terms_line_starting_subject_to_is_not_the_item() {
    for (text, order, shop, date, item) in [
        (
            "KAVERI TEXTILES\nTax Invoice\nDate: 15/01/2026\nSaree 2100.00\nTotal 2100.00\nSubject to Mumbai Jurisdiction\n",
            DateOrder::Dmy,
            "Kaveri Textiles",
            d(2026, 1, 15),
            "Saree",
        ),
        (
            "OAK STREET DELI\nRECEIPT\nRE-PRINT\nDate: 05/09/2026\nBagel 3.50\nTotal 3.50\nCash 5.00\n",
            DateOrder::Mdy,
            "Oak Street Deli",
            d(2026, 5, 9),
            "Bagel",
        ),
        (
            "COAST NURSERY\nRECEIPT\nDate: 13/02/2026\nFern 18.00\nTotal 18.00\nCash 20.00\nSubject to stock availability\n",
            DateOrder::Dmy,
            "Coast Nursery",
            d(2026, 2, 13),
            "Fern",
        ),
    ] {
        let got = noisy_receipt(text, order);
        assert_eq!(got.shelf, Some(ShelfKind::Receipts), "{shop}");
        assert_eq!(got.store.as_deref(), Some(shop));
        assert_eq!(got.date, date);
        assert_eq!(got.item.as_deref(), Some(item), "{shop}");
    }
}

#[test]
fn shop_joined_with_the_date_column_keeps_its_name() {
    let ph = noisy_receipt(
        "ACE HARDWARE      Date: 03/02/2026\nQuezon City\nOFFICIAL RECEIPT\nNails 35.00\nTotal 35.00\nCash 50.00\n",
        DateOrder::Mdy,
    );
    assert_eq!(ph.shelf, Some(ShelfKind::Receipts));
    assert_eq!(ph.store.as_deref(), Some("Ace Hardware"));
    assert_eq!(ph.date, d(2026, 3, 2));
    assert_eq!(ph.item.as_deref(), Some("Nails"));
    let sg = noisy_receipt(
        "LIM PROVISION  Tel: 6222 0000\nAng Mo Kio\nRECEIPT\nDate: 06/04/2026\nRice 9.80\nTotal 9.80\nCash 10.00\n",
        DateOrder::Dmy,
    );
    assert_eq!(sg.shelf, Some(ShelfKind::Receipts));
    assert_eq!(sg.store.as_deref(), Some("Lim Provision"));
    assert_eq!(sg.date, d(2026, 4, 6));
    assert_eq!(sg.item.as_deref(), Some("Rice"));
}

#[test]
fn card_bank_line_does_not_name_the_shop() {
    for (text, order, shop, date, item) in [
        (
            "NILGIRI BOOKS\nTax Invoice\nDate: 08/03/2026\nAtlas 650.00\nTotal 650.00\nBank: HDFC BANK\nCard 650.00\n",
            DateOrder::Dmy,
            "Nilgiri Books",
            d(2026, 3, 8),
            "Atlas",
        ),
        (
            "ISLA SPORTS\nOFFICIAL RECEIPT\nDate: 01/22/2026\nBall 800.00\nTotal 800.00\nBank: BDO\nCard 800.00\n",
            DateOrder::Mdy,
            "Isla Sports",
            d(2026, 1, 22),
            "Ball",
        ),
    ] {
        let got = noisy_receipt(text, order);
        assert_eq!(got.shelf, Some(ShelfKind::Receipts), "{shop}");
        assert_eq!(got.store.as_deref(), Some(shop));
        assert_eq!(got.date, date);
        assert_eq!(got.item.as_deref(), Some(item));
    }
}

#[test]
fn shop_name_with_one_for_l_is_not_respelled_with_i() {
    let coles = noisy_receipt(
        "CO1ES\nRECEIPT\nDate: 10/02/2026\nBread 3.00\nTotal 3.00\nCash 5.00\n",
        DateOrder::Dmy,
    );
    assert_eq!(coles.shelf, Some(ShelfKind::Receipts));
    assert_eq!(coles.store.as_deref(), Some("Coles"));
    assert_eq!(coles.date, d(2026, 2, 10));
    let aldi = noisy_receipt(
        "A1di\nRECEIPT\nDatum 03.02.2026\nButter 2.19\nTotal 2.19\nCash 5.00\n",
        DateOrder::Dmy,
    );
    assert_eq!(aldi.shelf, Some(ShelfKind::Receipts));
    assert_eq!(aldi.store.as_deref(), Some("Aldi"));
    assert_eq!(aldi.date, d(2026, 2, 3));
    assert_eq!(aldi.item.as_deref(), Some("Butter"));
}

#[test]
fn member_since_is_not_the_purchase_date() {
    let got = noisy_receipt(
        "GREENLEAF MARKET\nRECEIPT\nMember since 05/2019\n04/07/2026 17:40\nKale 2.99\nTotal 2.99\nCash 5.00\n",
        DateOrder::Mdy,
    );
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.store.as_deref(), Some("Greenleaf Market"));
    assert_eq!(got.date, d(2026, 4, 7));
    assert_eq!(got.item.as_deref(), Some("Kale"));
}

#[test]
fn zero_in_month_name_still_reads_the_date() {
    let uk = noisy_receipt(
        "HOLLY BOOKS\nRECEIPT\n12 0ct 2026\nDiary 6.00\nTotal 6.00\nCash 10.00\n",
        DateOrder::Dmy,
    );
    assert_eq!(uk.date, d(2026, 10, 12));
    assert_eq!(uk.store.as_deref(), Some("Holly Books"));
    let sg = noisy_receipt(
        "ORCHID FLORIST\nRECEIPT\n3 N0v 2026\nLily 12.00\nTotal 12.00\nCash 20.00\n",
        DateOrder::Dmy,
    );
    assert_eq!(sg.date, d(2026, 11, 3));
    assert_eq!(sg.store.as_deref(), Some("Orchid Florist"));
}

#[test]
fn item_broken_across_lines_is_not_glued_into_one_word() {
    let ph = noisy_receipt(
        "TINDAHAN NI ROSA\nRECEIPT\nDate: 03/19/2026\nIce\ntea 45.00\nTotal 45.00\nCash 50.00\n",
        DateOrder::Mdy,
    );
    assert_eq!(ph.shelf, Some(ShelfKind::Receipts));
    assert_eq!(ph.store.as_deref(), Some("Tindahan ni Rosa"));
    assert_eq!(ph.date, d(2026, 3, 19));
    assert_eq!(ph.item.as_deref(), Some("Ice tea"));
    let us = noisy_receipt(
        "FARM STAND\nRECEIPT\nDate: 04/02/2026\nBrown\negg 6.00\nTotal 6.00\nCash 10.00\n",
        DateOrder::Mdy,
    );
    assert_eq!(us.shelf, Some(ShelfKind::Receipts));
    assert_eq!(us.store.as_deref(), Some("Farm Stand"));
    assert_eq!(us.date, d(2026, 4, 2));
    assert_eq!(us.item.as_deref(), Some("Brown egg"));
}

#[test]
fn payslip_with_employee_id_is_not_an_id() {
    let text = "NORTHWIND TRADING INC\nPAYSLIP\nEmployee ID: 10023\n\
                PhilHealth ID: 12-345678901-2\nBasic 15,000.00\nSSS 500.00\n\
                PhilHealth 300.00\nPag-IBIG 200.00\nNet pay 14,000.00\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.shelf, None, "a payslip must not be filed as an ID");
    assert!(got.doubtful_fields.iter().any(|field| field == "shelf"));
    assert_eq!(got.store.as_deref(), Some("Northwind Trading Inc"));
    assert_ne!(got.item.as_deref(), Some("PhilHealth"));
}

#[test]
fn visa_is_not_a_passport_and_expires() {
    let text = "SCHENGEN VISA\nVALID FOR SCHENGEN STATES\n\
                FROM 10-05-26 UNTIL 09-08-26\nPASSPORT NO P1234567A\nSANTOS MARIA\n";
    let got = checked_suggest(input("visa.jpg", text));
    assert_eq!(got.shelf, Some(ShelfKind::Ids));
    assert_eq!(got.item.as_deref(), Some("visa"));
    let reminder = got.reminder.as_ref().expect("visa expiry reminder");
    assert_eq!(reminder.date, d(2026, 8, 9));
}

#[test]
fn form_revision_is_not_a_purchase_date() {
    let text = "WARRANTY CARD\nKOOLAIR APPLIANCES\nDate of Purchase: ________\n\
                Dealer: ________\nThis product has a 1 year warranty\nForm rev. 01/2024\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.shelf, Some(ShelfKind::Warranties));
    assert_eq!(got.date, today());
    assert!(!got.date_needs_check);
    assert!(got.doubtful_fields.iter().any(|field| field == "date"));
    assert_eq!(got.reminder, None);
    assert_eq!(got.item, None, "a form revision is not an item");
}

#[test]
fn plate_line_is_not_the_item() {
    let text = "SM PARKING\nOFFICIAL RECEIPT\n03/02/2026 12:30\nPlate ABC 1234\nTotal 50.00\nCash 100.00\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.item, None);
}

#[test]
fn confirmation_line_is_not_the_item() {
    let text = "BPI\nFund Transfer\nTransfer to: Juan Cruz\nAmount PHP 5,000.00\n\
                Date 03/02/2026\nConfirmation 884411\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.item, None);
}

#[test]
fn currency_amount_is_not_the_shop() {
    let text = "9:41\nBayanWallet\nPayment Receipt\nPayment Sent\nYou sent\nPHP 1,250.00\n\
                To: Marisol Hardware\nFrom: Savings Wallet\nDate: 15 Nov 2026 02:35 PM\n\
                Reference No. 778899123\nStatus: Successful\nThank you for using BayanWallet";
    let got = checked_suggest(country_input(text, DateOrder::Dmy));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.store.as_deref(), Some("BayanWallet"));
    assert_eq!(got.item, None);
}

#[test]
fn sender_is_not_the_shop() {
    let text = "GCash\nExpress Send\nFrom: MARIA SANTOS\nTo: JUAN CRUZ\n\
                Amount 500.00\nTotal ₱500.00\nMar 2, 2026 10:15 AM\nRef No. 1234 567 890\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.store.as_deref(), Some("GCash"));
}

#[test]
fn greeting_is_not_the_shop() {
    let text = "amazon.com\nOrder Confirmation\nHello Maria,\nOrder date: March 2, 2026\n\
                Order Total: $23.99\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert!(
        got.store.is_none() || got.store.as_deref() == Some("Amazon.com"),
        "greeting must not be the shop: {:?}",
        got.store
    );
}

#[test]
fn receipt_subject_is_not_the_item() {
    let text = "Subject: Your receipt from Cloudbox\nCloudbox\nDate: 2 March 2026\n\
                Total: $2.99\nPaid with Visa\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.shelf, Some(ShelfKind::Receipts));
    assert_eq!(got.item, None);
}

#[test]
fn set_of_pieces_is_not_a_date() {
    let text = "HOME CORNER\nMUG SET 6 24 PCS\nTOTAL 450.00\nCASH 500.00\n03/02/2026\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.date, d(2026, 3, 2));
    assert_ne!(got.date, d(2024, 9, 6));
}

#[test]
fn insurance_period_end_reminds() {
    let text = "PILAR ASSURANCE\nMOTOR INSURANCE POLICY\nPolicy No MC-8812\n\
                Period of Insurance: 05/01/2026 to 05/01/2027\nPremium 4,500.00\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.shelf, Some(ShelfKind::Important));
    assert_eq!(got.date, d(2026, 5, 1));
    let reminder = got
        .reminder
        .as_ref()
        .expect("insurance period end reminder");
    assert_eq!(reminder.date, d(2027, 5, 1));
}

#[test]
fn extended_cover_end_wins() {
    let text = "GUARANTEE CERTIFICATE\nBRIGHT APPLIANCES\nDate of purchase: 10 Feb 2026\n\
                Guarantee 2 years\nExtended cover: 10 Feb 2028 to 9 Feb 2031\nModel: KX-20\n";
    let got = checked_suggest(input("scan.jpg", text));
    assert_eq!(got.shelf, Some(ShelfKind::Warranties));
    assert_eq!(got.date, d(2026, 2, 10));
    assert_eq!(got.store.as_deref(), Some("Bright Appliances"));
    assert_eq!(got.item.as_deref(), Some("KX-20"));
    let reminder = got.reminder.as_ref().expect("extended cover reminder");
    assert_eq!(reminder.date, d(2031, 2, 9));
}

#[test]
fn rx_alone_is_a_prescription() {
    let text = "DR. ANA REYES\nINTERNAL MEDICINE\nRx\nAmoxicillin 500mg #21\n\
                Sig: 1 cap three times a day\nDate: 03/02/2026\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.shelf, Some(ShelfKind::Medical));
    assert_eq!(got.item.as_deref(), Some("prescription"));
}

#[test]
fn hematology_is_a_lab_result() {
    let text = "ST. JUDE DIAGNOSTIC CENTER\nHEMATOLOGY\nPatient: Juan Cruz\n\
                Date: 03/02/2026\nHemoglobin 135 g/L\nHematocrit 0.41\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.shelf, Some(ShelfKind::Medical));
    assert_eq!(got.item.as_deref(), Some("lab result"));
}

#[test]
fn covid_vaccination_card_is_medical() {
    let text = "COVID-19 VACCINATION CARD\nName: Juan Cruz\nDate of birth 01/12/1990\n\
                1st dose 05/03/2021 Pfizer\n2nd dose 05/24/2021 Pfizer\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.shelf, Some(ShelfKind::Medical));
    assert_eq!(got.item.as_deref(), Some("vaccination record"));
    assert_eq!(got.date, d(2021, 5, 3));
}

#[test]
fn documents_without_keyword_headings_are_filed() {
    let lto = checked_suggest(country_input(
        "LAND TRANSPORTATION OFFICE\nCERTIFICATE OF REGISTRATION\n\
         PLATE NO ABC 1234\nDate: 03/15/2026\nMAKE TOYOTA\n",
        DateOrder::Mdy,
    ));
    assert_eq!(lto.shelf, Some(ShelfKind::Important));
    assert_eq!(lto.item.as_deref(), Some("certificate of registration"));

    let nbi = checked_suggest(country_input(
        "NATIONAL BUREAU OF INVESTIGATION\nNBI CLEARANCE\nName: Juan Cruz\n\
         Date issued: 03/02/2026\nValid until: 03/02/2027\n",
        DateOrder::Mdy,
    ));
    assert_eq!(nbi.shelf, Some(ShelfKind::Ids));
    assert_eq!(nbi.item.as_deref(), Some("NBI clearance"));
    assert_eq!(
        nbi.reminder.as_ref().map(|entry| entry.date),
        Some(d(2027, 3, 2))
    );

    let diploma = checked_suggest(country_input(
        "MAPUA UNIVERSITY\nhas conferred upon\nJUAN CRUZ\nthe degree of\n\
         Bachelor of Science in Civil Engineering\nGiven this 15th day of April 2024\n",
        DateOrder::Mdy,
    ));
    assert_eq!(diploma.shelf, Some(ShelfKind::Important));
    assert_eq!(diploma.item.as_deref(), Some("diploma"));
    assert_eq!(diploma.store.as_deref(), Some("Mapua University"));

    let permit = checked_suggest(input(
        "scan.jpg",
        "RESIDENCE PERMIT\nUNITED KINGDOM\nSurname SANTOS\n\
         Date of issue 05/03/2026\nDate of expiry 04/03/2029\n",
    ));
    assert_eq!(permit.shelf, Some(ShelfKind::Ids));
    assert_eq!(permit.item.as_deref(), Some("residence permit"));
    assert_eq!(permit.store, None);
    assert_eq!(
        permit.reminder.as_ref().map(|entry| entry.date),
        Some(d(2029, 3, 4))
    );

    let birth = checked_suggest(input(
        "scan.jpg",
        "CERTIFIED COPY OF AN ENTRY\nBIRTH\nRegistration district Leeds\n\
         When and where born 12 January 1990\nCertified 2 March 2026\n",
    ));
    assert_eq!(birth.shelf, Some(ShelfKind::Important));
    assert_eq!(birth.item.as_deref(), Some("birth certificate"));
    assert_eq!(birth.date, d(2026, 3, 2));
}

#[test]
fn employment_contract_item_is_contract_and_not_the_shop() {
    let text = "EMPLOYMENT CONTRACT\nentered into this 3rd day of March 2026\n\
                between Northwind Trading and Juan Cruz\nTerm ends 03/02/2027\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.shelf, Some(ShelfKind::Important));
    assert_eq!(got.item.as_deref(), Some("contract"));
    assert_eq!(got.store, None);
    assert_eq!(got.date, d(2026, 3, 3));
}

#[test]
fn full_month_names_in_more_languages_are_read() {
    let months = [
        ("gennaio", 1),
        ("febbraio", 2),
        ("marzo", 3),
        ("aprile", 4),
        ("maggio", 5),
        ("giugno", 6),
        ("luglio", 7),
        ("agosto", 8),
        ("settembre", 9),
        ("ottobre", 10),
        ("novembre", 11),
        ("dicembre", 12),
        ("janeiro", 1),
        ("fevereiro", 2),
        ("março", 3),
        ("abril", 4),
        ("maio", 5),
        ("junho", 6),
        ("julho", 7),
        ("agosto", 8),
        ("setembro", 9),
        ("outubro", 10),
        ("novembro", 11),
        ("dezembro", 12),
        ("januari", 1),
        ("februari", 2),
        ("maart", 3),
        ("april", 4),
        ("mei", 5),
        ("juni", 6),
        ("juli", 7),
        ("augustus", 8),
        ("september", 9),
        ("oktober", 10),
        ("november", 11),
        ("december", 12),
        ("januari", 1),
        ("februari", 2),
        ("maret", 3),
        ("mac", 3),
        ("mei", 5),
        ("juni", 6),
        ("juli", 7),
        ("agustus", 8),
        ("september", 9),
        ("oktober", 10),
        ("november", 11),
        ("disember", 12),
        ("desember", 12),
        ("julai", 7),
        ("ogos", 8),
    ];
    for (word, month) in months {
        let text = format!("RECEIPT\nDate: 14 {word} 2026\nTotal 2.00\n");
        let got = checked_suggest(country_input(&text, DateOrder::Dmy));
        assert_eq!(
            got.date,
            d(2026, month, 14),
            "month word {word} should be read as month {month}"
        );
    }
    let de = checked_suggest(country_input(
        "RECIBO\nFecha: 3 de abril de 2026\nTotal 2.00\n",
        DateOrder::Dmy,
    ));
    assert_eq!(de.date, d(2026, 4, 3));
    let first = checked_suggest(country_input(
        "TICKET DE CAISSE\nDate: 1er mars 2026\nTotal 2.00\n",
        DateOrder::Dmy,
    ));
    assert_eq!(first.date, d(2026, 3, 1));
}

#[test]
fn foreign_due_labels_make_reminders() {
    let labels = [
        ("Vencimiento: 22/03/2026", d(2026, 3, 22)),
        ("Échéance: 22/03/2026", d(2026, 3, 22)),
        ("Zahlbar bis: 22.03.2026", d(2026, 3, 22)),
        ("Fällig am: 22.03.2026", d(2026, 3, 22)),
        ("Scadenza: 22/03/2026", d(2026, 3, 22)),
        ("Vencimento: 22/03/2026", d(2026, 3, 22)),
        ("Vervaldatum: 22/03/2026", d(2026, 3, 22)),
        ("Jatuh tempo: 22/03/2026", d(2026, 3, 22)),
        ("Bayar sebelum: 22/03/2026", d(2026, 3, 22)),
    ];
    for (label, due) in labels {
        let text = format!("ACME\nRECEIPT\nDate: 02/03/2026\n{label}\nTotal 12.50\n");
        let got = checked_suggest(country_input(&text, DateOrder::Dmy));
        assert_eq!(
            got.date,
            d(2026, 3, 2),
            "due label {label} must not become the date"
        );
        let reminder = got
            .reminder
            .as_ref()
            .unwrap_or_else(|| panic!("missing reminder for {label}"));
        assert_eq!(reminder.date, due, "due label {label}");
    }
}

#[test]
fn foreign_receipt_titles_file_receipts_and_do_not_take_addresses() {
    for title in [
        "FACTURA SIMPLIFICADA",
        "TICKET DE CAISSE",
        "KASSENBON",
        "QUITTUNG",
        "SCONTRINO",
        "DOCUMENTO COMMERCIALE",
        "CUPOM FISCAL",
        "RECIBO",
        "KASSABON",
        "STRUK",
        "RESIT",
    ] {
        for address in ["Via Roma 100", "12 rue de la Gare"] {
            let text = format!("{title}\n{address}\nTotal 12.50\n");
            let got = checked_suggest(country_input(&text, DateOrder::Dmy));
            assert_eq!(
                got.shelf,
                Some(ShelfKind::Receipts),
                "{title} should file a receipt"
            );
            assert_eq!(
                got.item, None,
                "{title} must not take address {address} as item"
            );
        }
    }
    for title in ["FACTURA", "FACTURE", "RECHNUNG", "FATTURA", "FACTUUR"] {
        let text = format!("{title}\nDate: 02/03/2026\nTotal 12.50\n");
        let got = checked_suggest(country_input(&text, DateOrder::Dmy));
        assert_eq!(got.shelf, None, "bare {title} must not file a receipt");
    }
}

#[test]
fn tagalog_water_notice_is_a_bill() {
    let text = "PATUBIG NG BARANGAY\nSINGIL SA TUBIG\nPetsa: Marso 2, 2026\n\
                Halaga 320.00\nBayaran bago: Marso 20, 2026\n";
    let got = checked_suggest(country_input(text, DateOrder::Mdy));
    assert_eq!(got.shelf, Some(ShelfKind::Bills));
    assert_eq!(got.item.as_deref(), Some("water"));
    assert_eq!(got.date, d(2026, 3, 2));
    assert_eq!(
        got.reminder.as_ref().map(|entry| entry.date),
        Some(d(2026, 3, 20))
    );
}

#[test]
fn q35_non_shop_headings_and_sample_marks_never_name_the_shop() {
    let mut failures = Vec::new();
    let document_titles = [
        "AGREEMENT",
        "AGREEMENT TO SELL",
        "CERTIFICATE OF EMPLOYMENT",
        "CERTIFICATE",
        "PASSPORT",
        "BUSINESS PERMIT",
        "PERMIT",
        "DRIVING LICENCE",
        "LICENCE",
        "APPLICATION FORM",
        "FORM",
        "BANK STATEMENT",
        "STATEMENT",
        "OFFICIAL RECEIPT",
        "KASUNDUAN SA PAGBIBILI",
        "SERTIPIKO NG KATAPATAN",
        "PASAPORTE",
        "PAHINTULOT SA NEGOSYO",
        "LISENSYA SA PAGMAMANEHO",
        "PORMA NG APLIKASYON",
        "PAHAYAG NG ACCOUNT",
        "CONTRATO DE ALQUILER",
        "CERTIFICADO DE EMPLEO",
        "PERMISO DE CONDUCIR",
        "LICENCIA DE NEGOCIO",
        "FORMULARIO DE SOLICITUD",
        "ESTADO DE CUENTA",
        "CONTRAT DE LOCATION",
        "CERTIFICAT DE TRAVAIL",
        "PERMIS DE CONDUIRE",
        "FORMULAIRE DE DEMANDE",
        "RELEVE DE COMPTE",
        "VERTRAG",
        "BESCHEINIGUNG",
        "FUHRERSCHEIN",
        "ANTRAG",
        "FORMULAR",
        "KONTOAUSZUG",
        "CONTRATTO DI LAVORO",
        "CERTIFICATO",
        "PERMESSO",
        "PATENTE",
        "MODULO",
        "ESTRATTO CONTO",
        "CONTRATO",
        "CERTIDAO DE NASCIMENTO",
        "LICENCA DE FUNCIONAMENTO",
        "FORMULARIO DE PEDIDO",
        "EXTRATO DE CONTA",
        "OVEREENKOMST",
        "CERTIFICAAT",
        "VERGUNNING",
        "RIJBEWIJS",
        "FORMULIER",
        "AFSCHRIFT",
        "PERJANJIAN KERJA",
        "SERTIFIKAT",
        "IZIN TINGGAL",
        "FORMULIR PENDAFTARAN",
        "LAPORAN KEUANGAN",
    ];
    let body_tail = "Date: 11 Dec 2026\nClaw Hammer 1 450.00\nTotal 450.00\n";
    for title in document_titles {
        let only = format!("{title}\n{body_tail}");
        let got = checked_suggest(input("scan.pdf", &only));
        if got.store.is_some() {
            failures.push(format!("title-only {title:?}: got {:?}", got.store));
        }
        let named = format!("{title}\nLAKESIDE BOOKS\n{body_tail}");
        let got = checked_suggest(input("scan.pdf", &named));
        if got.store.as_deref() != Some("Lakeside Books") {
            failures.push(format!("title {title:?} before name: got {:?}", got.store));
        }
    }

    let headings = [
        ("PAYMENT", "Lakeside Books"),
        ("PAYMENT: CASH", "Lakeside Books"),
        ("PAYMENT METHOD: GCASH", "Lakeside Books"),
        ("MODE OF PAYMENT", "Lakeside Books"),
        ("PAYMENT RECEIVED", "Lakeside Books"),
        ("PAID BY CARD", "Lakeside Books"),
        ("PARKING AREA", "Harbor Point Mall"),
        ("PARKING TICKET NO. 0045", "Harbor Point Mall"),
        ("TICKET NO 0045", "Harbor Point Mall"),
        ("ADMISSION TICKET", "Harbor Point Mall"),
        ("BIG SALE TODAY", "Lakeside Books"),
        ("SALE", "Lakeside Books"),
        ("PROMO", "Lakeside Books"),
        ("50% OFF", "Lakeside Books"),
        ("BUY 1 TAKE 1", "Lakeside Books"),
        ("CLEARANCE SALE", "Lakeside Books"),
        ("SAMPLE", "Lakeside Cafe"),
        ("SPECIMEN", "Lakeside Cafe"),
        ("SAMPLE COPY", "Lakeside Cafe"),
        ("SAMPLE ONLY", "Lakeside Cafe"),
    ];
    for (heading, name) in headings {
        let only = format!("{heading}\n{body_tail}");
        let got = checked_suggest(input("scan.pdf", &only));
        if got.store.as_deref() != Some(name) && got.store.is_some() {
            failures.push(format!("heading-only {heading:?}: got {:?}", got.store));
        }
        let named = format!("{heading}\n{name}\n{body_tail}");
        let got = checked_suggest(input("scan.pdf", &named));
        if got.store.as_deref() != Some(name) {
            failures.push(format!(
                "heading {heading:?} before {name:?}: got {:?}",
                got.store
            ));
        }
    }

    let sample_label = checked_suggest(input(
        "scan.pdf",
        "Store: SAMPLE\nDate: 11 Dec 2026\nClaw Hammer 1 450.00\nTotal 450.00\n",
    ));
    if sample_label.store.is_some() {
        failures.push(format!(
            "sample-only store label: got {:?}",
            sample_label.store
        ));
    }

    for (name, body) in [
        (
            "SM Parking",
            "SM PARKING\nTicket No 0045\nDate: 11 Dec 2026\nTotal 50.00\n",
        ),
        (
            "City Parking",
            "City Parking\nParking fee 60.00\nDate: 11 Dec 2026\nTotal 60.00\n",
        ),
    ] {
        let got = checked_suggest(input("scan.pdf", body));
        if got.store.as_deref() != Some(name) {
            failures.push(format!("real name {name:?}: got {:?}", got.store));
        }
    }

    assert!(
        failures.is_empty(),
        "q35 shop names:\n{}",
        failures.join("\n")
    );
}

#[test]
fn q35_split_heading_joins_the_next_line_or_stays_empty() {
    let mut failures = Vec::new();
    for (heading, continuation, want) in [
        ("State of", "California", Some("State of California")),
        ("Government of", "Canada", Some("Government of Canada")),
        (
            "Office of",
            "City Treasurer",
            Some("Office of City Treasurer"),
        ),
        ("STATE OF", "NEW YORK", Some("State of New York")),
        (
            "Office of the",
            "City Treasurer",
            Some("Office of the City Treasurer"),
        ),
        ("Province of", "Ontario", Some("Province of Ontario")),
        ("Estado de", "California", Some("Estado de California")),
    ] {
        let text = format!(
            "{heading}\n{continuation}\nRECEIPT\nDate: 11 Dec 2026\nClaw Hammer 1 450.00\nTotal 450.00\n"
        );
        let got = checked_suggest(input("scan.pdf", &text));
        if got.store.as_deref() != want {
            failures.push(format!(
                "{heading:?} + {continuation:?}: got {:?}, want {:?}",
                got.store, want
            ));
        }
        // Also in a paper that names itself with a receipt title.
        let text = format!(
            "{heading}\n{continuation}\nSALES RECEIPT\nDate: 11 Dec 2026\nClaw Hammer 1 450.00\nTotal 450.00\n"
        );
        let got = checked_suggest(input("scan.pdf", &text));
        if got.store.as_deref() != want {
            failures.push(format!(
                "{heading:?} + {continuation:?} with receipt title: got {:?}, want {:?}",
                got.store, want
            ));
        }
    }

    for (heading, following) in [
        ("State of", "Date: 11 Dec 2026"),
        ("Government of", "SAMPLE"),
        ("Office of", "42 Sample Street"),
        ("State of", ""),
        ("Office of the", "PAYMENT: CASH"),
    ] {
        let text = format!("{heading}\n{following}\nClaw Hammer 1 450.00\nTotal 450.00\n");
        let got = checked_suggest(input("scan.pdf", &text));
        if got.store.is_some() {
            failures.push(format!(
                "{heading:?} with bad continuation {following:?}: got {:?}, want None",
                got.store
            ));
        }
    }

    let id_text = "PASSPORT\nOffice of the\nCity Civil Registrar\nSurname: SAMPLE\nGiven Name: Robin\nDate of Birth: 14 Feb 1990\n";
    let got = checked_suggest(input("scan.pdf", id_text));
    if got.store.as_deref() != Some("Office of the City Civil Registrar") {
        failures.push(format!(
            "passport split office heading: got {:?}",
            got.store
        ));
    }

    let label = checked_suggest(input(
        "scan.pdf",
        "Store: State of\nDate: 11 Dec 2026\nClaw Hammer 1 450.00\nTotal 450.00\n",
    ));
    if label.store.is_some() {
        failures.push(format!(
            "labeled incomplete heading: got {:?}, want None",
            label.store
        ));
    }

    assert!(
        failures.is_empty(),
        "q35 split headings:\n{}",
        failures.join("\n")
    );
}

#[test]
fn q35_branch_codes_brackets_and_company_endings_clean_the_same_everywhere() {
    let mut failures = Vec::new();
    let mut check = |name: &str, text: &str, want: &str| {
        let got = checked_suggest(input("scan.pdf", text));
        if got.store.as_deref() != Some(want) {
            failures.push(format!(
                "{name}: got {:?}, want {:?}\n  text: {text:?}",
                got.store, want
            ));
        }
    };
    let tail = "RECEIPT\nDate: 11 Dec 2026\nClaw Hammer 1 450.00\nTotal 450.00\n";

    check(
        "labeled branch",
        &format!("Store: Acme Tools Branch 12\n{tail}"),
        "Acme Tools",
    );
    check(
        "labeled branch number word",
        &format!("Store: Acme Tools Branch No. 12\n{tail}"),
        "Acme Tools",
    );
    check(
        "heading branch number",
        &format!("ACME TOOLS BRANCH 12\n{tail}"),
        "Acme Tools",
    );
    check(
        "heading store code hash",
        &format!("ACME TOOLS STORE #12\n{tail}"),
        "Acme Tools",
    );
    check(
        "heading store code words",
        &format!("ACME TOOLS STORE CODE 004\n{tail}"),
        "Acme Tools",
    );
    check(
        "heading store code no",
        &format!("ACME TOOLS STORE NO. 004\n{tail}"),
        "Acme Tools",
    );
    check(
        "heading outlet code",
        &format!("ACME TOOLS OUTLET 7\n{tail}"),
        "Acme Tools",
    );
    check(
        "heading bare hash code",
        &format!("ACME TOOLS #12\n{tail}"),
        "Acme Tools",
    );
    check(
        "heading unclosed bracket branch",
        &format!("ACME TOOLS (BRANCH 12\n{tail}"),
        "Acme Tools",
    );
    check(
        "heading unclosed bracket",
        &format!("ACME TOOLS (MAIN\n{tail}"),
        "Acme Tools",
    );
    check(
        "labeled unclosed bracket branch",
        &format!("Store: Acme Tools (BRANCH 12\n{tail}"),
        "Acme Tools",
    );
    check(
        "heading closed bracket branch",
        &format!("ACME TOOLS (BRANCH 12)\n{tail}"),
        "Acme Tools",
    );
    check(
        "heading closed bracket place kept",
        &format!("ACME TOOLS (WEST)\n{tail}"),
        "Acme Tools (West)",
    );
    check(
        "party branch number",
        "Order Receipt\nSeller: Acme Tools Branch 12\nDate: 11 Dec 2026\nClaw Hammer 1 450.00\nTotal 450.00\n",
        "Acme Tools",
    );
    check(
        "heading named branch with address",
        &format!("ACME TOOLS BRANCH MAKATI\n{tail}12 Makati City\n"),
        "Acme Tools",
    );
    check(
        "labeled named branch with address",
        &format!("Store: Acme Tools Branch Makati\n{tail}12 Makati City\n"),
        "Acme Tools",
    );

    for (name, heading, want) in [
        ("company ltd", "ACME TOOLS LTD", "Acme Tools Ltd"),
        (
            "company pty ltd",
            "ACME TOOLS PTY LTD",
            "Acme Tools Pty Ltd",
        ),
        (
            "company sdn bhd",
            "ACME TOOLS SDN BHD",
            "Acme Tools Sdn Bhd",
        ),
        ("company gmbh", "ACME TOOLS GMBH", "Acme Tools GmbH"),
        ("company inc", "ACME TOOLS INC", "Acme Tools Inc"),
        ("company corp", "ACME TOOLS CORP", "Acme Tools Corp"),
        ("company co", "ACME TOOLS CO", "Acme Tools Co"),
        ("company llc", "ACME TOOLS LLC", "Acme Tools LLC"),
        (
            "company ending before branch",
            "ACME TOOLS INC BRANCH 12",
            "Acme Tools Inc",
        ),
        (
            "company co before store code",
            "ACME TOOLS CO. STORE #12",
            "Acme Tools Co",
        ),
        (
            "company ltd unclosed bracket",
            "ACME TOOLS LTD (BRANCH 12",
            "Acme Tools Ltd",
        ),
    ] {
        check(name, &format!("{heading}\n{tail}"), want);
    }
    check(
        "labeled company ending before branch",
        &format!("Store: Acme Tools Ltd Branch 12\n{tail}"),
        "Acme Tools Ltd",
    );
    check(
        "known company ending kept",
        &format!("Harbor Insurance Inc\n{tail}"),
        "Harbor Insurance Inc",
    );
    check(
        "known co ending kept",
        &format!("Miller Feed Co\n{tail}"),
        "Miller Feed Co",
    );
    check(
        "olive branch cafe kept",
        "Olive Branch Cafe\nOfficial Receipt\nDate: 11 Dec 2026\nFlat white 1 150.00\nTotal 150.00\n",
        "Olive Branch Cafe",
    );

    assert!(
        failures.is_empty(),
        "q35 store cleaning:\n{}",
        failures.join("\n")
    );
}

#[test]
fn q35_date_pieces_foreign_totals_and_grades_are_not_items() {
    let mut failures = Vec::new();
    let receipt_head = "ACME HARDWARE\nRECEIPT\nDate: 14 Mar 2026\n";

    for candidate in [
        "14 Mar 2026",
        "March 2026",
        "2026",
        "Mar",
        "14/03/2026",
        "14 de Marzo de 2026",
        "Kabuuan",
        "Kabuuang halaga",
        "Summe",
        "Gesamtbetrag",
        "Montant",
        "Importe",
        "Totale",
        "Valor",
        "Jumlah",
        "Totaal",
        "TTC",
        "Diesel",
        "Premium",
        "Regular",
        "Unleaded",
        "RON 95",
        "XL",
        "Large",
        "Medium",
        "Small",
        "Size 10",
        "M",
        "US 9",
        "42",
        "3XL",
        "Extra Large",
        "One Size",
    ] {
        let text = format!("{receipt_head}Item: {candidate}\nTotal 120.00\n");
        let got = checked_suggest(input("scan.pdf", &text));
        if got.item.is_some() {
            failures.push(format!(
                "labeled Item: {candidate:?}: got {:?}, want None",
                got.item
            ));
        }
    }

    for (name, line) in [
        ("date day month year", "14 Mar 2026 120.00"),
        ("date month year", "March 2026 120.00"),
        ("date numeric", "14/03/2026 120.00"),
        ("date range", "14-15 Mar 2026 120.00"),
        ("filipino total", "KABUUAN 120.00"),
        ("filipino total phrase", "KABUUANG HALAGA 120.00"),
        ("filipino bayad", "BAYAD 120.00"),
        ("german summe", "SUMME 120.00"),
        ("german phrase", "GESAMTBETRAG 120.00"),
        ("german zu zahlen", "ZU ZAHLEN 120.00"),
        ("french montant", "MONTANT 120.00"),
        ("french ttc", "TOTAL TTC 120.00"),
        ("french a payer", "NET A PAYER 120.00"),
        ("spanish importe", "IMPORTE 120.00"),
        ("spanish a pagar", "TOTAL A PAGAR 120.00"),
        ("italian totale", "TOTALE 120.00"),
        ("italian euro", "TOTALE EURO 120.00"),
        ("italian da pagare", "DA PAGARE 120.00"),
        ("portuguese valor", "VALOR A PAGAR 120.00"),
        ("portuguese total geral", "TOTAL GERAL 120.00"),
        ("dutch te betalen", "TE BETALEN 120.00"),
        ("malay jumlah", "JUMLAH PERLU DIBAYAR 120.00"),
        ("indonesian jumlah", "JUMLAH BAYAR 120.00"),
        ("fuel diesel", "DIESEL 120.00"),
        ("fuel premium", "PREMIUM 120.00"),
        ("fuel regular", "REGULAR 120.00"),
        ("fuel unleaded", "UNLEADED 120.00"),
        ("fuel ron 95", "RON 95 120.00"),
        ("fuel petrol", "PETROL 120.00"),
        ("size xl", "XL 120.00"),
        ("size large", "LARGE 120.00"),
        ("size medium", "MEDIUM 120.00"),
        ("size small", "SMALL 120.00"),
        ("size number", "SIZE 10 120.00"),
        ("size us", "US 9 120.00"),
        ("size 3xl", "3XL 120.00"),
        ("size extra large", "EXTRA LARGE 120.00"),
        ("size one size", "ONE SIZE 120.00"),
    ] {
        let text = format!("{receipt_head}{line}\nTotal 120.00\nCash 150.00\n");
        let got = checked_suggest(input("scan.pdf", &text));
        if got.item.is_some() {
            failures.push(format!(
                "priced {name} ({line:?}): got {:?}, want None",
                got.item
            ));
        }
    }

    for (name, lines, want) in [
        (
            "real item after date piece",
            "March 2026 120.00\nSoy candle 2 240.00\nTotal 240.00\n",
            "Soy candle",
        ),
        (
            "real item after foreign total",
            "KABUUAN 50.00\nSoap 50.00\nTotal 50.00\n",
            "Soap",
        ),
        (
            "real item after fuel grade",
            "DIESEL 120.00\nEngine oil 120.00\nTotal 240.00\n",
            "Engine oil",
        ),
        (
            "real item after size grade",
            "XL 120.00\nCotton shirt 120.00\nTotal 240.00\n",
            "Cotton shirt",
        ),
    ] {
        let text = format!("{receipt_head}{lines}");
        let got = checked_suggest(input("scan.pdf", &text));
        if got.item.as_deref() != Some(want) {
            failures.push(format!("{name}: got {:?}, want Some({want:?})", got.item));
        }
    }

    for keep in [
        "Diesel Engine Oil",
        "Premium Coffee",
        "Regular Milk",
        "XL shirt",
        "Large Pizza",
        "Size 10 Shoes",
        "March Bar",
        "May Bar",
        "12V Battery",
        "Total Care Shampoo",
        "Value Pack",
    ] {
        let text = format!("{receipt_head}Item: {keep}\nTotal 120.00\n");
        let got = checked_suggest(input("scan.pdf", &text));
        if got.item.as_deref() != Some(keep) {
            failures.push(format!("kept item {keep:?}: got {:?}", got.item));
        }
        let priced = format!("{receipt_head}{keep} 1 250.00\nTotal 250.00\n");
        let got = checked_suggest(input("scan.pdf", &priced));
        if got.item.as_deref() != Some(keep) {
            failures.push(format!("kept priced item {keep:?}: got {:?}", got.item));
        }
    }

    assert!(failures.is_empty(), "q35 items:\n{}", failures.join("\n"));
}

#[test]
fn q35_paper_date_order_clue_and_due_date_share_order() {
    let mut failures = Vec::new();

    for order in [DateOrder::Mdy, DateOrder::Dmy] {
        let got = checked_suggest(country_input(
            "ACME HARDWARE\nSALES INVOICE\nInvoice Date: 03/04/2026\nDelivery: 25/04/2026\n",
            order,
        ));
        if got.date != d(2026, 4, 3)
            || got.date_needs_check
            || got.doubtful_fields.iter().any(|field| field == "date")
        {
            failures.push(format!(
                "day>12 proves Dmy under {order:?}: date={} check={} doubtful={:?}",
                got.date, got.date_needs_check, got.doubtful_fields
            ));
        }
    }

    for order in [DateOrder::Dmy, DateOrder::Mdy] {
        let got = checked_suggest(country_input(
            "ACME HARDWARE\nSALES INVOICE\nInvoice Date: 03/04/2026\nDelivery: 04/25/2026\n",
            order,
        ));
        if got.date != d(2026, 3, 4)
            || got.date_needs_check
            || got.doubtful_fields.iter().any(|field| field == "date")
        {
            failures.push(format!(
                "month>12 proves Mdy under {order:?}: date={} check={} doubtful={:?}",
                got.date, got.date_needs_check, got.doubtful_fields
            ));
        }
    }

    for (name, text, injected, want, want_check) in [
        (
            "country France suggests day-first but asks for a check",
            "ACME HARDWARE\n12 Rue de la Gare\nFRANCE\nSALES INVOICE\nInvoice Date: 03/04/2026\n",
            DateOrder::Mdy,
            d(2026, 4, 3),
            true,
        ),
        (
            "country United States suggests month-first but asks for a check",
            "ACME HARDWARE\nUNITED STATES\nSALES INVOICE\nInvoice Date: 03/04/2026\n",
            DateOrder::Dmy,
            d(2026, 3, 4),
            true,
        ),
        (
            "city Quezon City suggests Philippine order but asks for a check",
            "ACE HARDWARE\nQuezon City\nRECEIPT\nDate: 03/02/2026\n",
            DateOrder::Dmy,
            d(2026, 3, 2),
            true,
        ),
        (
            "currency PHP suggests Philippine order but asks for a check",
            "ACME XPRESS\nRECEIPT\nDate: 03/02/2026\nTotal PHP 50.00\n",
            DateOrder::Dmy,
            d(2026, 3, 2),
            true,
        ),
        (
            "country Germany suggests day-first but asks for a check",
            "MUSTER LADEN\nGERMANY\nRECHNUNG\nDatum: 03/04/2026\n",
            DateOrder::Mdy,
            d(2026, 4, 3),
            true,
        ),
        (
            "country clue cannot overrule another date with month above 12",
            "ACME HARDWARE\nFRANCE\nSALES INVOICE\nInvoice Date: 03/04/2026\nDelivery: 04/25/2026\n",
            DateOrder::Dmy,
            d(2026, 3, 4),
            false,
        ),
        (
            "no clue keeps injected Mdy and asks for a check",
            "ACME HARDWARE\nSALES INVOICE\nInvoice Date: 03/04/2026\n",
            DateOrder::Mdy,
            d(2026, 3, 4),
            true,
        ),
        (
            "no clue keeps injected Dmy and asks for a check",
            "ACME HARDWARE\nSALES INVOICE\nInvoice Date: 03/04/2026\n",
            DateOrder::Dmy,
            d(2026, 4, 3),
            true,
        ),
        (
            "named date day above 12 does not prove numeric order",
            "PINE UTILITY\nBILL\nBill Date: 03/04/2026\nVisit: 23 February 2026\n",
            DateOrder::Mdy,
            d(2026, 3, 4),
            true,
        ),
        (
            "ordinary word try is not a Turkish lira clue",
            "PINE UTILITY\nBILL\nTry our new tea shop\nBill Date: 03/04/2026\n",
            DateOrder::Mdy,
            d(2026, 3, 4),
            true,
        ),
    ] {
        let got = checked_suggest(country_input(text, injected));
        let has_date_doubt = got.doubtful_fields.iter().any(|field| field == "date");
        if got.date != want || got.date_needs_check != want_check || has_date_doubt != want_check {
            failures.push(format!(
                "{name}: date={} check={} doubtful={:?}, want {want} check={want_check}",
                got.date, got.date_needs_check, got.doubtful_fields
            ));
        }
    }

    for (name, text, injected, want_date, want_reminder, want_check) in [
        (
            "no proof both ambiguous follow injected Mdy",
            "PINE UTILITY\nBILL\nBill Date: 03/04/2026\nDue Date: 05/04/2026\n",
            DateOrder::Mdy,
            d(2026, 3, 4),
            d(2026, 5, 4),
            true,
        ),
        (
            "no proof both ambiguous follow injected Dmy",
            "PINE UTILITY\nBILL\nBill Date: 03/04/2026\nDue Date: 05/04/2026\n",
            DateOrder::Dmy,
            d(2026, 4, 3),
            d(2026, 4, 5),
            true,
        ),
        (
            "paper day>12 makes due date day-first too",
            "PINE UTILITY\nBILL\nBill Date: 25/03/2026\nDue Date: 03/04/2026\n",
            DateOrder::Mdy,
            d(2026, 3, 25),
            d(2026, 4, 3),
            false,
        ),
        (
            "due date day>12 proves the paper date day-first",
            "PINE UTILITY\nBILL\nBill Date: 03/04/2026\nDue Date: 25/04/2026\n",
            DateOrder::Mdy,
            d(2026, 4, 3),
            d(2026, 4, 25),
            false,
        ),
        (
            "country clue makes due date follow the same order and asks",
            "PINE UTILITY\nUNITED KINGDOM\nBILL\nBill Date: 03/04/2026\nDue Date: 05/04/2026\n",
            DateOrder::Mdy,
            d(2026, 4, 3),
            d(2026, 4, 5),
            true,
        ),
        (
            "country clue marks an ambiguous due date on a sure paper date",
            "PINE UTILITY\nUNITED KINGDOM\nBILL\nBill Date: 14 March 2026\nDue Date: 05/04/2026\n",
            DateOrder::Mdy,
            d(2026, 3, 14),
            d(2026, 4, 5),
            true,
        ),
        (
            "no clue marks an ambiguous due date on a sure paper date",
            "PINE UTILITY\nBILL\nBill Date: 14 March 2026\nDue Date: 05/04/2026\n",
            DateOrder::Mdy,
            d(2026, 3, 14),
            d(2026, 5, 4),
            true,
        ),
    ] {
        let got = checked_suggest(country_input(text, injected));
        let reminder = got.reminder.as_ref().map(|entry| entry.date);
        if got.date != want_date
            || reminder != Some(want_reminder)
            || got.date_needs_check != want_check
        {
            failures.push(format!(
                "{name}: date={} reminder={reminder:?} check={}, want {want_date} {want_reminder} check={want_check}",
                got.date, got.date_needs_check
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "q35 date order:\n{}",
        failures.join("\n")
    );
}

#[test]
fn q35b_places_only_hint_and_only_a_same_style_date_proves_order() {
    let mut failures = Vec::new();

    for (name, text, injected, want_date, want_check) in [
        (
            "Canadian paper with food and address",
            "SAMPLE FOODS, Toronto, ON Canada, 03/04/2026\nRECEIPT\nBread 1 5.00\nTotal 5.00\n",
            DateOrder::Dmy,
            d(2026, 3, 4),
            true,
        ),
        (
            "Made in USA on a paper from Cebu City",
            "SARI-SARI STORE\nCebu City\nMade in USA\nRECEIPT\nDate: 03/04/2026\n",
            DateOrder::Dmy,
            d(2026, 3, 4),
            true,
        ),
        (
            "shop named Texas Chicken gives no place clue",
            "TEXAS CHICKEN\nRECEIPT\nDate: 03/04/2026\n",
            DateOrder::Dmy,
            d(2026, 4, 3),
            true,
        ),
        (
            "shop named Hamilton Books gives no place clue",
            "HAMILTON BOOKS\nRECEIPT\nDate: 03/04/2026\n",
            DateOrder::Dmy,
            d(2026, 4, 3),
            true,
        ),
        (
            "US address with state letters and ZIP suggests month-first",
            "ACME HARDWARE\nAustin, TX 78701\nRECEIPT\nDate: 03/04/2026\n",
            DateOrder::Dmy,
            d(2026, 3, 4),
            true,
        ),
        (
            "Quezon City suggests month-first and asks",
            "ACME HARDWARE\nQuezon City\nRECEIPT\nDate: 03/04/2026\n",
            DateOrder::Dmy,
            d(2026, 3, 4),
            true,
        ),
        (
            "Metro Manila suggests month-first and asks",
            "ACME HARDWARE\nMetro Manila\nRECEIPT\nDate: 03/04/2026\n",
            DateOrder::Dmy,
            d(2026, 3, 4),
            true,
        ),
        (
            "two countries that disagree use the setting",
            "ACME HARDWARE\nCANADA\nGERMANY\nRECEIPT\nDate: 03/04/2026\n",
            DateOrder::Dmy,
            d(2026, 4, 3),
            true,
        ),
        (
            "two countries that disagree use the setting in month-first",
            "ACME HARDWARE\nCANADA\nGERMANY\nRECEIPT\nDate: 03/04/2026\n",
            DateOrder::Mdy,
            d(2026, 3, 4),
            true,
        ),
        (
            "day above 12 in another separator is not proof",
            "ACME HARDWARE\nSALES INVOICE\nInvoice Date: 03/04/2026\nDelivery: 25.04.2026\n",
            DateOrder::Mdy,
            d(2026, 3, 4),
            true,
        ),
        (
            "month above 12 in another separator is not proof",
            "ACME HARDWARE\nSALES INVOICE\nInvoice Date: 03/04/2026\nDelivery: 04.25.2026\n",
            DateOrder::Dmy,
            d(2026, 4, 3),
            true,
        ),
        (
            "ISO date is not proof for a slash date",
            "ACME HARDWARE\nSALES INVOICE\nInvoice Date: 03/04/2026\nExpires: 2026-04-25\n",
            DateOrder::Dmy,
            d(2026, 4, 3),
            true,
        ),
        (
            "same style day above 12 proves day-first even against a country",
            "ACME HARDWARE\nUNITED STATES\nSALES INVOICE\nInvoice Date: 03/04/2026\nDelivery: 25/04/2026\n",
            DateOrder::Mdy,
            d(2026, 4, 3),
            false,
        ),
    ] {
        let got = checked_suggest(country_input(text, injected));
        let has_date_doubt = got.doubtful_fields.iter().any(|field| field == "date");
        if got.date != want_date || got.date_needs_check != want_check || has_date_doubt != want_check {
            failures.push(format!(
                "{name}: date={} check={} doubtful={:?}, want {want_date} check={want_check}",
                got.date, got.date_needs_check, got.doubtful_fields
            ));
        }
    }

    for place in [
        "HAMILTON",
        "WASHINGTON",
        "VIRGINIA",
        "PHOENIX",
        "OXFORD",
        "NAGA",
        "ROXAS",
        "IMUS",
        "TEXAS",
        "TORONTO",
        "MANILA",
        "CALIFORNIA",
        "NEW YORK",
        "LONDON",
        "PARIS",
        "TOKYO",
        "BERLIN",
    ] {
        let text = format!("ACME HARDWARE\n{place}\nRECEIPT\nDate: 03/04/2026\n");
        let got = checked_suggest(country_input(&text, DateOrder::Dmy));
        if got.date != d(2026, 4, 3) || !got.date_needs_check {
            failures.push(format!(
                "{place} must not choose an order: date={} check={}",
                got.date, got.date_needs_check
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "q35b places and proof:\n{}",
        failures.join("\n")
    );
}

#[test]
fn q35b_business_endings_make_document_word_names_shops() {
    let tail = "RECEIPT\nDate: 14 Mar 2026\nClaw Hammer 1 450.00\nTotal 450.00\n";
    let mut failures = Vec::new();
    for (heading, want) in [
        ("PASSPORT OFFICE", Some("Passport Office")),
        ("LICENSING OFFICE", Some("Licensing Office")),
        ("CERTIFICATE FRAMES CO", Some("Certificate Frames Co")),
        ("BOOKS AND TOYS", Some("Books and Toys")),
        ("PASSPORT APPLICATION FORM", None),
        ("STATEMENT OF ACCOUNT", None),
    ] {
        let text = format!("{heading}\n{tail}");
        let got = checked_suggest(input("scan.pdf", &text));
        if got.store.as_deref() != want {
            failures.push(format!("{heading}: store={:?}, want {:?}", got.store, want));
        }
    }
    for heading in [
        "PASSPORT OFFICE",
        "LICENSING OFFICE",
        "CERTIFICATE FRAMES CO",
    ] {
        let text = format!("{heading}\n{tail}");
        let got = checked_suggest(input("scan.pdf", &text));
        let expected = match heading {
            "PASSPORT OFFICE" => "Passport Office",
            "LICENSING OFFICE" => "Licensing Office",
            _ => "Certificate Frames Co",
        };
        if got.store.as_deref() != Some(expected) {
            failures.push(format!("{heading}: store={:?}, want {expected}", got.store));
        }
    }
    assert!(
        failures.is_empty(),
        "q35b business endings:\n{}",
        failures.join("\n")
    );
}

#[test]
fn q35b_ordinary_english_total_words_with_quantity_are_items() {
    let mut failures = Vec::new();
    for (name, text, want) in [
        (
            "Pin without a Dutch sign is an item",
            "ACME HARDWARE\nRECEIPT\nDate: 14 Mar 2026\n2 Pin 45.00\nTotal 45.00\n",
            Some("Pin"),
        ),
        (
            "Bar without a German sign is an item",
            "ACME HARDWARE\nRECEIPT\nDate: 14 Mar 2026\n3 Bar 45.00\nTotal 45.00\n",
            Some("Bar"),
        ),
        (
            "Pin with a Dutch sign elsewhere is a total word",
            "ACME HARDWARE\nFACTUUR\nDatum: 14 Mar 2026\n2 Pin 45.00\nTotaal 45.00\n",
            None,
        ),
        (
            "Bar with a German sign elsewhere is a total word",
            "ACME HARDWARE\nRECHNUNG\nDatum: 14 Mar 2026\n2 Bar 45.00\nSumme 45.00\n",
            None,
        ),
        (
            "Pin standing among totals is a total word",
            "ACME HARDWARE\nRECEIPT\nDate: 14 Mar 2026\nTotal 100.00\n2 Pin 45.00\n",
            None,
        ),
    ] {
        let got = checked_suggest(input("scan.pdf", text));
        if got.item.as_deref() != want {
            failures.push(format!("{name}: item={:?}, want {want:?}", got.item));
        }
    }
    assert!(
        failures.is_empty(),
        "q35b ordinary English total words:\n{}",
        failures.join("\n")
    );
}

#[test]
fn q35b_foreign_articles_and_company_endings_keep_ordinary_capitals() {
    let tail = "RECEIPT\nDate: 14 Mar 2026\nClaw Hammer 1 450.00\nTotal 450.00\n";
    let mut failures = Vec::new();
    for (heading, want) in [
        ("TACOS EL REY", "Tacos El Rey"),
        ("LE PAIN", "Le Pain"),
        ("SAS SHOES", "Sas Shoes"),
        ("ACME TOOLS SAS", "Acme Tools SAS"),
        ("TACOS LA REY", "Tacos La Rey"),
        ("CASA DE MANILA", "Casa De Manila"),
        ("MÜLLER WERKZEUGE GMBH (BRANCH 4)", "Müller Werkzeuge GmbH"),
        (
            "KEDAI RUNCIT JAYA SDN BHD STORE CODE 007",
            "Kedai Runcit Jaya Sdn Bhd",
        ),
    ] {
        let text = format!("{heading}\n{tail}");
        let got = checked_suggest(input("scan.pdf", &text));
        if got.store.as_deref() != Some(want) {
            failures.push(format!("{heading}: store={:?}, want {want:?}", got.store));
        }
    }
    let mixed = format!("Tacos EL Rey\n{tail}");
    let got = checked_suggest(input("scan.pdf", &mixed));
    if got.store.as_deref() != Some("Tacos EL Rey") {
        failures.push(format!("mixed-case Tacos EL Rey: store={:?}", got.store));
    }
    assert!(
        failures.is_empty(),
        "q35b capitals:\n{}",
        failures.join("\n")
    );
}

#[test]
fn q35b_summary_and_total_words_share_one_list() {
    let source = include_str!("../src/rules.rs");
    assert!(
        source.contains("const COMMON_TOTAL_WORDS"),
        "summary and total words should share one common list"
    );
    assert!(
        source.contains("const SUMMARY_EXTRA_WORDS"),
        "summary-only words should live in a short differing list"
    );
    let total_start = source
        .find("fn is_total_word(word: &str) -> bool {")
        .expect("is_total_word exists");
    let total_end = total_start
        + source[total_start..]
            .find("\n}\n")
            .expect("is_total_word closes");
    let total_body = &source[total_start..total_end];
    assert!(
        total_body.contains("COMMON_TOTAL_WORDS"),
        "is_total_word should read the shared list"
    );
    let summary_start = source
        .find("fn is_summary_word(word: &str) -> bool {")
        .expect("is_summary_word exists");
    let summary_end = summary_start
        + source[summary_start..]
            .find("\n}\n")
            .expect("is_summary_word closes");
    let summary_body = &source[summary_start..summary_end];
    assert!(
        summary_body.contains("COMMON_TOTAL_WORDS") && summary_body.contains("SUMMARY_EXTRA_WORDS"),
        "is_summary_word should read both lists without duplicating words"
    );
}

#[test]
fn q45_one_thing_slips_keep_their_single_item() {
    let slips = [
        (
            "quantity_two",
            "Alder Corner\nOfficial Receipt\nDate: 9 Dec 2026\nOat drink 2 190.00\nTotal 190.00\n",
            "Oat drink",
        ),
        (
            "quantity_x",
            "Bramble Pantry\nOfficial Receipt\nDate: 9 Dec 2026\n2 x Oat drink 190.00\nTotal 190.00\n",
            "Oat drink",
        ),
        (
            "described_size",
            "Cedar Threads\nOfficial Receipt\nDate: 9 Dec 2026\nCotton shirt 1 500.00\nSize: L\nTotal 500.00\n",
            "Cotton shirt",
        ),
        (
            "described_colour",
            "Dune Wear\nOfficial Receipt\nDate: 9 Dec 2026\nCanvas cap 1 250.00\nColour: Navy Blue\nTotal 250.00\n",
            "Canvas cap",
        ),
        (
            "described_serial",
            "Ember Audio\nOfficial Receipt\nDate: 9 Dec 2026\nWired earphones 1 650.00\nSerial No: EX-4471\nTotal 650.00\n",
            "Wired earphones",
        ),
        (
            "described_barcode",
            "Fern Books\nOfficial Receipt\nDate: 9 Dec 2026\nPocket notebook 1 85.00\nBarcode: 4801234567890\nTotal 85.00\n",
            "Pocket notebook",
        ),
        (
            "service_charge_before",
            "Gale Diner\nOfficial Receipt\nDate: 9 Dec 2026\nService charge 1 18.00\nMushroom soup 1 180.00\nTotal 198.00\n",
            "Mushroom soup",
        ),
        (
            "bag_after",
            "Harbor Market\nOfficial Receipt\nDate: 9 Dec 2026\nLaundry soap 1 120.00\nPlastic bag 1 3.00\nTotal 123.00\n",
            "Laundry soap",
        ),
        (
            "bag_before",
            "Ivy Grocer\nOfficial Receipt\nDate: 9 Dec 2026\nPaper bag 1 2.00\nBrown eggs 1 95.00\nTotal 97.00\n",
            "Brown eggs",
        ),
        (
            "tip_after",
            "Juniper Cafe\nOfficial Receipt\nDate: 9 Dec 2026\nIced tea 1 110.00\nTip 1 20.00\nTotal 130.00\n",
            "Iced tea",
        ),
        (
            "deposit_before",
            "Kaya Drinks\nOfficial Receipt\nDate: 9 Dec 2026\nContainer deposit 1 10.00\nSparkling water 1 85.00\nTotal 95.00\n",
            "Sparkling water",
        ),
        (
            "discount_before",
            "Lark Outfitters\nOfficial Receipt\nDate: 9 Dec 2026\nEmployee discount 1 20.00\nRain poncho 1 420.00\nTotal 400.00\n",
            "Rain poncho",
        ),
        (
            "tax_before",
            "Moss Hardware\nOfficial Receipt\nDate: 9 Dec 2026\nCity tax 1 12.00\nPaint brush 1 160.00\nTotal 172.00\n",
            "Paint brush",
        ),
        (
            "rounding_after",
            "North Pier Store\nOfficial Receipt\nDate: 9 Dec 2026\nRope coil 1 240.00\nRounding 1 0.40\nTotal 240.40\n",
            "Rope coil",
        ),
        (
            "points_after",
            "Orchid Pharmacy\nOfficial Receipt\nDate: 9 Dec 2026\nVitamin drops 1 320.00\nPoints 1 20.00\nTotal 340.00\n",
            "Vitamin drops",
        ),
        (
            "change_after",
            "Pine Kiosk\nOfficial Receipt\nDate: 9 Dec 2026\nSticker sheet 1 60.00\nCash 100.00\nChange 1 40.00\nTotal 60.00\n",
            "Sticker sheet",
        ),
        (
            "warranty_text_after",
            "Quartz Appliances\nOfficial Receipt\nDate: 9 Dec 2026\nDesk fan 1 890.00\nWarranty: 1 year from purchase\nTotal 890.00\n",
            "Desk fan",
        ),
        (
            "same_thing_twice",
            "River Books\nOfficial Receipt\nDate: 9 Dec 2026\nSketch pad 1 95.00\nSketch pad 1 95.00\nTotal 190.00\n",
            "Sketch pad",
        ),
        (
            "same_thing_quantity",
            "Sage Tea House\nOfficial Receipt\nDate: 9 Dec 2026\nTea tin 2 400.00\nTea tin 1 200.00\nTotal 600.00\n",
            "Tea tin",
        ),
        (
            "delivery_fee_with_one_thing",
            "Tide Electronics\nOfficial Receipt\nDate: 9 Dec 2026\nUSB cable 1 180.00\nDelivery fee 1 50.00\nTotal 230.00\n",
            "USB cable",
        ),
    ];
    assert_eq!(slips.len(), 20);
    let mut failures = Vec::new();
    for (name, text, want_item) in slips {
        let got = checked_suggest(input("scan.png", text));
        if got.item.as_deref() != Some(want_item) {
            failures.push(format!(
                "{name}: item {:?}, want {want_item:?} (doubtful {:?})",
                got.item, got.doubtful_fields
            ));
        }
        if got.doubtful_fields.iter().any(|field| field == "item") {
            failures.push(format!(
                "{name}: one-thing slip should not flag item doubtful: {:?}",
                got.doubtful_fields
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "q45 one-thing slips:\n{}",
        failures.join("\n")
    );
}

#[test]
fn q45_several_things_slips_have_no_item_and_no_item_doubt() {
    let slips = [
        (
            "two_items",
            "Amber Grocery\nOfficial Receipt\nDate: 9 Dec 2026\nMilk 1 95.00\nBread 1 55.00\nTotal 150.00\n",
        ),
        (
            "quantities_two_items",
            "Birch Bakery\nOfficial Receipt\nDate: 9 Dec 2026\nTea 2 140.00\nCoffee 1 180.00\nTotal 320.00\n",
        ),
        (
            "x_quantities_two_items",
            "Coral Stationery\nOfficial Receipt\nDate: 9 Dec 2026\n2 x Pencil 20.00\n1 x Eraser 15.00\nTotal 35.00\n",
        ),
        (
            "table_header_two_items",
            "Dawn Office\nOfficial Receipt\nDate: 9 Dec 2026\nItem Qty Price\nNotebook 1 90.00\nPencil case 1 120.00\nTotal 210.00\n",
        ),
        (
            "price_block_quantities",
            "Elm Kitchen\nOfficial Receipt\nDate: 9 Dec 2026\nKettle 1\nMug 2\n1,250.00\n180.00\nTotal 1,430.00\n",
        ),
        (
            "price_block_names_only",
            "Fable Dairy\nOfficial Receipt\nDate: 9 Dec 2026\nMilk\nBread\n95.00\n55.00\nTotal 150.00\n",
        ),
        (
            "wrapped_name_then_second_item",
            "Grove Home\nOfficial Receipt\nDate: 9 Dec 2026\nHand soap\nRefill pouch 1 220.00\nToothbrush 1 85.00\nTotal 305.00\n",
        ),
        (
            "wrapped_name_price_on_first_line",
            "Hearth Linens\nOfficial Receipt\nDate: 9 Dec 2026\nLaundry\ndetergent 1 240.00\nFabric softener 1 180.00\nTotal 420.00\n",
        ),
        (
            "torn_column_price_under_name",
            "Inlet Market\nOfficial Receipt\nDate: 9 Dec 2026\nMilk 1 95.00\nBread\n55.00\nTotal 150.00\n",
        ),
        (
            "torn_columns_side_by_side",
            "Jade Pharmacy\nOfficial Receipt\nDate: 9 Dec 2026\nMilk 1        Bread 1\n95.00         55.00\nTotal 150.00\n",
        ),
        (
            "two_items_plus_service_charge",
            "Kite Hardware\nOfficial Receipt\nDate: 9 Dec 2026\nPaint brush 1 160.00\nSandpaper 1 70.00\nService charge 1 20.00\nTotal 250.00\n",
        ),
        (
            "two_items_plus_bag",
            "Loom Outfitters\nOfficial Receipt\nDate: 9 Dec 2026\nRain poncho 1 420.00\nCotton shirt 1 500.00\nBag 1 3.00\nTotal 923.00\n",
        ),
        (
            "three_items",
            "Maple Toys\nOfficial Receipt\nDate: 9 Dec 2026\nPuzzle box 1 350.00\nBuilding blocks 1 420.00\nSticker sheet 1 60.00\nTotal 830.00\n",
        ),
        (
            "cafe_two_items",
            "Nook Cafe\nOfficial Receipt\nDate: 9 Dec 2026\nFlat white 1 150.00\nBanana loaf 1 95.00\nTotal 245.00\n",
        ),
        (
            "measured_quantity_two_items",
            "Orion Fuel\nOfficial Receipt\nDate: 9 Dec 2026\nDiesel 20.5 L 1 1,230.00\nOil filter 1 450.00\nTotal 1,680.00\n",
        ),
        (
            "order_receipt_two_items",
            "Pearl Lane\nOrder Receipt\nDate: 9 Dec 2026\nDesk lamp 1 899.00\nBulb 1 50.00\nTotal 949.00\n",
        ),
        (
            "grocery_two_items",
            "Quill Wholesale\nOfficial Receipt\nDate: 9 Dec 2026\nRice 5 kg 1 310.00\nDental floss 1 85.00\nTotal 395.00\n",
        ),
        (
            "two_items_plus_warranty_text",
            "Reed Music\nOfficial Receipt\nDate: 9 Dec 2026\nGuitar strings 1 380.00\nTuner 1 250.00\nWarranty: 6 months\nTotal 630.00\n",
        ),
        (
            "two_items_between_described_lines",
            "Slate Studio\nOfficial Receipt\nDate: 9 Dec 2026\nSketch pad 1 95.00\nSize: L\nColour: Grey\nInk pen 1 60.00\nTotal 155.00\n",
        ),
        (
            "two_items_plus_delivery_fee",
            "Thorn Market\nOfficial Receipt\nDate: 9 Dec 2026\nSoap bar 1 80.00\nShampoo bottle 1 220.00\nDelivery fee 1 40.00\nTotal 340.00\n",
        ),
    ];
    assert_eq!(slips.len(), 20);
    let mut failures = Vec::new();
    for (name, text) in slips {
        let got = checked_suggest(input("scan.png", text));
        if got.shelf != Some(ShelfKind::Receipts) {
            failures.push(format!("{name}: shelf {:?}, want receipts", got.shelf));
        }
        if got.item.is_some() {
            failures.push(format!("{name}: item {:?}, want none", got.item));
        }
        if got.doubtful_fields.iter().any(|field| field == "item") {
            failures.push(format!(
                "{name}: item should be omitted, not doubtful: {:?}",
                got.doubtful_fields
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "q45 several-things slips:\n{}",
        failures.join("\n")
    );
}

#[test]
fn q45_labelled_subject_warranty_bill_medical_and_id_items_keep_today_behaviour() {
    let labelled = checked_suggest(input(
        "scan.png",
        "Good Threads\nOfficial Receipt\nDate: 9 Dec 2026\nItem: Replacement zip\nMilk 1 95.00\nBread 1 55.00\nTotal 150.00\n",
    ));
    assert_eq!(labelled.item.as_deref(), Some("Replacement zip"));
    assert!(!labelled.doubtful_fields.iter().any(|field| field == "item"));

    let subject = checked_suggest(input(
        "scan.png",
        "Bright Lamps\nOrder Receipt\nSubject: Replacement filter\nDate: 9 Dec 2026\nBulb 1 50.00\nCord 1 20.00\nTotal 70.00\n",
    ));
    assert_eq!(subject.item.as_deref(), Some("Replacement filter"));
    assert!(!subject.doubtful_fields.iter().any(|field| field == "item"));

    let warranty = checked_suggest(input(
        "scan.png",
        "Northstar Appliances\nWarranty Card\nProduct: Electric Kettle\nPurchased: 4 Mar 2026\nWarranty ends: 4 Mar 2028\nReplacement filter 1 100.00\nDescaling brush 1 50.00\nTotal 150.00\n",
    ));
    assert_eq!(warranty.shelf, Some(ShelfKind::Warranties));
    assert_eq!(warranty.item.as_deref(), Some("Electric Kettle"));
    assert!(!warranty.doubtful_fields.iter().any(|field| field == "item"));

    let bill = checked_suggest(input(
        "scan.png",
        "Bay Power\nElectricity Bill\nStatement Date: 1 Dec 2026\nDue date: 20 Dec 2026\nGeneration from natural gas 40.20\nTransmission 20.10\nTotal amount due 60.30\n",
    ));
    assert_eq!(bill.shelf, Some(ShelfKind::Bills));
    assert_eq!(bill.item.as_deref(), Some("electricity"));

    let medical = checked_suggest(input(
        "scan.png",
        "MIRANDA FAMILY PHARMACY\nPHARMACY PRESCRIPTION RECEIPT\nDate: 26 April 2026\nMEDICATION / ITEM QTY PRICE TOTAL\nVitamin D3 Capsule 1 box 620.00 620.00\nParacetamol 1 box 40.00 40.00\nTOTAL 660.00\nCASH 660.00\n",
    ));
    assert_eq!(medical.shelf, Some(ShelfKind::Medical));
    assert_eq!(medical.item.as_deref(), Some("Vitamin D3 Capsule"));

    let id = checked_suggest(input(
        "scan.png",
        "REPUBLIC OF EXAMPLE\nDRIVER'S LICENSE\nDate of birth 4 May 1990\nExpires 8 Aug 2030\nHeight 170 cm\nEyes Brown\n",
    ));
    assert_eq!(id.shelf, Some(ShelfKind::Ids));
    assert_eq!(id.item.as_deref(), Some("driver's license"));
}

#[test]
fn q45_itemless_receipt_keeps_shop_and_builds_kind_filename() {
    let with_shop = checked_suggest(input(
        "scan.png",
        "Good Threads\nOfficial Receipt\nDate: 9 Dec 2026\nMilk 1 95.00\nBread 1 55.00\nTotal 150.00\n",
    ));
    assert_eq!(with_shop.shelf, Some(ShelfKind::Receipts));
    assert_eq!(with_shop.item, None);
    assert_eq!(with_shop.store.as_deref(), Some("Good Threads"));
    assert!(!with_shop
        .doubtful_fields
        .iter()
        .any(|field| field == "item"));
    assert_eq!(with_shop.filename, "2026-12-09_Good-Threads_receipt.png");

    let no_shop = checked_suggest(input(
        "scan.png",
        "Official Receipt\nDate: 9 Dec 2026\nMilk 1 95.00\nBread 1 55.00\nTotal 150.00\n",
    ));
    assert_eq!(no_shop.shelf, Some(ShelfKind::Receipts));
    assert_eq!(no_shop.item, None);
    assert_eq!(no_shop.store, None);
    assert!(!no_shop.doubtful_fields.iter().any(|field| field == "item"));
    assert_eq!(no_shop.filename, "2026-12-09_receipt.png");
}

#[test]
fn q48_one_thing_slips_keep_their_name_with_non_thing_lines() {
    let slips = [
        (
            "dentist_paid_by_client",
            "Bright Smile Dental\nOfficial Receipt\nDate: 9 Dec 2026\nDental cleaning 1 95.00\nPaid by client 95.00\nTotal 95.00\n",
            "Dental cleaning",
        ),
        (
            "dentist_payment_guardian",
            "Liffey Dental\nReceipt\nDate: 9 Dec 2026\nScale and polish 1 95.00\nPayment by guardian\nSettled in cash\nTotal 95.00\n",
            "Scale and polish",
        ),
        (
            "dentist_received_customer",
            "North Maple Dental\nReceipt\nDate: 9 Dec 2026\nX-ray 1 140.00\nReceived from customer\nTotal 140.00\n",
            "X-ray",
        ),
        (
            "vet_insurance_paid",
            "Paws Clinic\nReceipt\nDate: 9 Dec 2026\nPet check-up 1 120.00\nInsurance paid\nTotal 120.00\n",
            "Pet check-up",
        ),
        (
            "vet_settled_cash_amount",
            "Tierklinik Nord\nReceipt\nDate: 9 Dec 2026\nSettled in cash 45.00\nCat vaccination 1 45.00\nTotal 45.00\n",
            "Cat vaccination",
        ),
        (
            "appliance_motor_warranty",
            "Bright Home Appliances\nSales Receipt\nDate: 9 Dec 2026\nElectric kettle 1 120.00\n3 YEARS MOTOR WARRANTY\nTotal 120.00\n",
            "Electric kettle",
        ),
        (
            "appliance_battery_guarantee",
            "Northline Appliances\nReceipt\nDate: 9 Dec 2026\nCordless vacuum 1 240.00\n10 yr battery guarantee\nTotal 240.00\n",
            "Cordless vacuum",
        ),
        (
            "appliance_guarantee_included",
            "Harbour Electrical\nTax Invoice\nDate: 9 Dec 2026\nToaster 1 55.00\n1 year guarantee included.\nTotal 55.00\n",
            "Toaster",
        ),
        (
            "appliance_warranty_parts_labour",
            "Southern Appliances\nTax Invoice\nDate: 9 Dec 2026\nWarranty 24 months parts and labour\nMicrowave oven 1 310.00\nTotal 310.00\n",
            "Microwave oven",
        ),
        (
            "appliance_guarantee_months",
            "Mabuhay Home Store\nOfficial Receipt\nDate: 9 Dec 2026\nBlender 1 2,500.00\nGuarantee: 6 months\nTotal 2,500.00\n",
            "Blender",
        ),
        (
            "appliance_delivery",
            "Summit Appliance Co\nSales Receipt\nDate: 9 Dec 2026\nDelivery 15.00\nMini fridge 1 420.00\nAmount tendered 500.00\nTotal 435.00\n",
            "Mini fridge",
        ),
        (
            "appliance_free_delivery",
            "Maple Appliances\nReceipt\nDate: 9 Dec 2026\nDish rack 1 70.00\nFree delivery\nTotal 70.00\n",
            "Dish rack",
        ),
        (
            "appliance_installation",
            "Elektro Haus\nReceipt\nDate: 9 Dec 2026\nInstallation 30.00\nWashing machine 1 890.00\nTotal 920.00\n",
            "Washing machine",
        ),
        (
            "appliance_motor_warranty_under_thing",
            "Crown Appliances\nTax Invoice\nDate: 9 Dec 2026\nCooker hood 1 450.00\n3 YEARS MOTOR WARRANTY\nTotal 450.00\n",
            "Cooker hood",
        ),
        (
            "appliance_warranty_labour_amount",
            "Northern Home\nReceipt\nDate: 9 Dec 2026\nWarranty 24 months parts and labour 120.00\nAir fryer 1 200.00\nTotal 200.00\n",
            "Air fryer",
        ),
        (
            "appliance_battery_charger_product",
            "Volt Phone Shop\nSales Receipt\nDate: 9 Dec 2026\nBattery charger 1 39.00\n10 yr battery guarantee\nTotal 39.00\n",
            "Battery charger",
        ),
        (
            "appliance_installation_kit_product",
            "Fixit Supply\nSales Receipt\nDate: 9 Dec 2026\nInstallation kit 1 65.00\nInstallation 30.00\nTotal 95.00\n",
            "Installation kit",
        ),
        (
            "appliance_warranty_card_holder_product",
            "Stationery World\nReceipt\nDate: 9 Dec 2026\nWarranty card holder 1 15.00\n1 year guarantee included.\nTotal 15.00\n",
            "Warranty card holder",
        ),
        (
            "appliance_delivery_bag_product",
            "Parcel Corner\nTax Invoice\nDate: 9 Dec 2026\nDelivery bag 1 12.00\nDelivery 15.00\nTotal 27.00\n",
            "Delivery bag",
        ),
        (
            "ac_haul_away",
            "Island Aircon\nReceipt\nDate: 9 Dec 2026\nHaul away 20.00\nAir conditioner 1 1,250.00\nTotal 1,270.00\n",
            "Air conditioner",
        ),
        (
            "ac_recycling_fee",
            "Breeze Aircon\nReceipt\nDate: 9 Dec 2026\nWall unit 1 1,900.00\nRecycling fee 12.00\nTotal 1,912.00\n",
            "Wall unit",
        ),
        (
            "tyre_assembly_fee",
            "Tread Fast Tyres\nTax Invoice\nDate: 9 Dec 2026\nTyre 1 450.00\nAssembly fee 25.00\nTotal 475.00\n",
            "Tyre",
        ),
        (
            "tyre_uk_recycling_fee",
            "Ring Road Tyres\nTax Invoice\nDate: 9 Dec 2026\nCar tyre 1 320.00\nRecycling fee 12.00\nTotal 332.00\n",
            "Car tyre",
        ),
        (
            "tyre_carriage",
            "Reifen Zentrum\nReceipt\nDate: 9 Dec 2026\nWinter tyre 1 520.00\nCarriage 25.00\nTotal 545.00\n",
            "Winter tyre",
        ),
        (
            "tyre_paid_visa",
            "Pit Stop Tyres\nSales Receipt\nDate: 9 Dec 2026\nPAID BY VISA 412.00\nAll season tyre 1 412.00\nTotal 412.00\n",
            "All season tyre",
        ),
        (
            "optician_insurance_paid",
            "Clear Vision Optical\nSales Receipt\nDate: 9 Dec 2026\nEyeglasses 1 350.00\nInsurance paid 200.00\nPaid by client 150.00\nTotal 350.00\n",
            "Eyeglasses",
        ),
        (
            "optician_amount_tendered",
            "Harbour Optical\nTax Invoice\nDate: 9 Dec 2026\nSunglasses 1 240.00\nAmount tendered\nTotal 240.00\n",
            "Sunglasses",
        ),
        (
            "hair_payment_guardian_amount",
            "Clip Joint Salon\nTax Invoice\nDate: 9 Dec 2026\nHaircut 1 45.00\nPayment by guardian 45.00\nTotal 45.00\n",
            "Haircut",
        ),
        (
            "hair_paid_client",
            "Curl Up Hair\nTax Invoice\nDate: 9 Dec 2026\nColour treatment 1 180.00\nPaid by client\nTotal 180.00\n",
            "Colour treatment",
        ),
        (
            "courier_carriage",
            "Outback Couriers\nTax Invoice\nDate: 9 Dec 2026\nBoxed parcel 1 22.00\nCarriage 25.00\nTotal 47.00\n",
            "Boxed parcel",
        ),
        (
            "courier_total_paid_by_card",
            "Green Post\nReceipt\nDate: 9 Dec 2026\nCourier satchel 1 9.00\nTotal paid by card 9.00\nTotal 9.00\n",
            "Courier satchel",
        ),
        (
            "phone_battery_guarantee",
            "Cell Express\nOfficial Receipt\nDate: 9 Dec 2026\nPower bank 1 1,290.00\n10 yr battery guarantee\nTotal 1,290.00\n",
            "Power bank",
        ),
        (
            "phone_installation",
            "Down Under Mobile\nTax Invoice\nDate: 9 Dec 2026\nSIM card 1 10.00\nInstallation 30.00\nTotal 40.00\n",
            "SIM card",
        ),
        (
            "phone_received_customer_amount",
            "Cell Zone\nSales Receipt\nDate: 9 Dec 2026\nPhone case 1 300.00\nReceived from customer 300.00\nTotal 300.00\n",
            "Phone case",
        ),
        (
            "school_balance",
            "Oakwood School\nTax Invoice\nDate: 9 Dec 2026\nBalance 0.00\nSchool jumper 1 24.00\nTotal 24.00\n",
            "School jumper",
        ),
        (
            "school_payment_guardian_amount",
            "Sunrise Academy\nOfficial Receipt\nDate: 9 Dec 2026\nScience textbook 1 850.00\nPayment by guardian 850.00\nTotal 850.00\n",
            "Science textbook",
        ),
        (
            "school_payday_planner_product",
            "Campus Store\nSales Receipt\nDate: 9 Dec 2026\nPayday planner 1 18.00\nPaid by client 18.00\nTotal 18.00\n",
            "Payday planner",
        ),
        (
            "fuel_pump_total_after",
            "Rapid Fuel Station\nOfficial Receipt\nDate: 9 Dec 2026\nDiesel 20.5 L 1 1,230.00\nPUMP TOTAL 1,230.00\nTotal 1,230.00\n",
            "Diesel",
        ),
        (
            "fuel_pump_total_before",
            "Southern Fuel\nTax Invoice\nDate: 9 Dec 2026\nPUMP TOTAL 1,230.00\nDiesel 20.5 L 1 1,230.00\nTotal 1,230.00\n",
            "Diesel",
        ),
        (
            "fuel_net_amount",
            "Highway Fuel\nReceipt\nDate: 9 Dec 2026\nPetrol 20 L 1 120.00\nNet amount 120.00\nTotal 120.00\n",
            "Petrol",
        ),
    ];
    assert_eq!(slips.len(), 40);
    let mut failures = Vec::new();
    for (name, text, want_item) in slips {
        let got = checked_suggest(input("scan.png", text));
        if got.shelf != Some(ShelfKind::Receipts) {
            failures.push(format!("{name}: shelf {:?}, want receipts", got.shelf));
        }
        if got.item.as_deref() != Some(want_item) {
            failures.push(format!("{name}: item {:?}, want {want_item:?}", got.item));
        }
        if got.doubtful_fields.iter().any(|field| field == "item") {
            failures.push(format!(
                "{name}: one-thing slip should not flag item doubtful: {:?}",
                got.doubtful_fields
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "q48 one-thing slips:\n{}",
        failures.join("\n")
    );
}

#[test]
fn q48_two_things_plus_non_thing_lines_keep_no_item() {
    let slips = [
        (
            "dentist_paid_by_client",
            "Bright Smile Dental\nOfficial Receipt\nDate: 9 Dec 2026\nDental cleaning 1 95.00\nFilling 1 120.00\nPaid by client 95.00\nTotal 215.00\n",
        ),
        (
            "vet_insurance_paid",
            "Riverbend Veterinary\nSales Receipt\nDate: 9 Dec 2026\nRabies vaccination 1 85.00\nWellness exam 1 150.00\nInsurance paid\nTotal 235.00\n",
        ),
        (
            "appliance_motor_warranty",
            "Bright Home Appliances\nSales Receipt\nDate: 9 Dec 2026\nElectric kettle 1 120.00\nToaster 1 55.00\n3 YEARS MOTOR WARRANTY\nTotal 175.00\n",
        ),
        (
            "appliance_battery_guarantee",
            "Northline Appliances\nReceipt\nDate: 9 Dec 2026\nCordless vacuum 1 240.00\nDish rack 1 70.00\n10 yr battery guarantee\nTotal 310.00\n",
        ),
        (
            "ac_installation",
            "Cool Air Center\nOfficial Receipt\nDate: 9 Dec 2026\nSplit air conditioner 1 2,400.00\nRemote control 1 25.00\nInstallation 30.00\nTotal 2,455.00\n",
        ),
        (
            "tyre_assembly_recycling",
            "Tread Fast Tyres\nTax Invoice\nDate: 9 Dec 2026\nTyre 1 450.00\nWheel balance 1 40.00\nAssembly fee 25.00\nRecycling fee 12.00\nTotal 527.00\n",
        ),
        (
            "optician_guarantee",
            "Lens Lane Opticians\nTax Invoice\nDate: 9 Dec 2026\nReading glasses 1 120.00\nLens cleaner 1 15.00\nGuarantee: 6 months\nTotal 135.00\n",
        ),
        (
            "hair_payment_guardian",
            "Clip Joint Salon\nTax Invoice\nDate: 9 Dec 2026\nHaircut 1 45.00\nBlow dry 1 60.00\nPayment by guardian 45.00\nTotal 105.00\n",
        ),
        (
            "courier_free_delivery",
            "Parcel Post Studio\nTax Invoice\nDate: 9 Dec 2026\nPadded mailer 1 8.00\nDocument envelope 1 12.00\nFree delivery\nTotal 20.00\n",
        ),
        (
            "phone_warranty_parts_labour",
            "Cell Express\nOfficial Receipt\nDate: 9 Dec 2026\nPower bank 1 1,290.00\nPhone case 1 300.00\nWarranty 24 months parts and labour\nTotal 1,590.00\n",
        ),
        (
            "school_received_customer",
            "Sunrise Academy\nOfficial Receipt\nDate: 9 Dec 2026\nScience textbook 1 850.00\nLab coat 1 120.00\nReceived from customer 300.00\nTotal 970.00\n",
        ),
        (
            "fuel_pump_total",
            "Rapid Fuel Station\nOfficial Receipt\nDate: 9 Dec 2026\nDiesel 20.5 L 1 1,230.00\nEngine oil 1 450.00\nPUMP TOTAL 1,230.00\nTotal 1,680.00\n",
        ),
        (
            "appliance_net_amount",
            "Maple Appliances\nReceipt\nDate: 9 Dec 2026\nDish rack 1 70.00\nMini fridge 1 420.00\nNet amount 490.00\nTotal 490.00\n",
        ),
        (
            "courier_total_paid_by_card",
            "Green Post\nReceipt\nDate: 9 Dec 2026\nCourier satchel 1 9.00\nBoxed parcel 1 22.00\nTotal paid by card 31.00\nTotal 31.00\n",
        ),
        (
            "tyre_carriage",
            "Reifen Zentrum\nReceipt\nDate: 9 Dec 2026\nWinter tyre 1 520.00\nCar tyre 1 320.00\nCarriage 25.00\nTotal 865.00\n",
        ),
        (
            "ac_haul_away",
            "Island Aircon\nReceipt\nDate: 9 Dec 2026\nAir conditioner 1 1,250.00\nWall unit 1 1,900.00\nHaul away 20.00\nTotal 3,170.00\n",
        ),
        (
            "dentist_settled_cash",
            "Smile Care Dental\nOfficial Receipt\nDate: 9 Dec 2026\nTooth extraction 1 950.00\nDental cleaning 1 95.00\nSettled in cash\nTotal 1,045.00\n",
        ),
        (
            "phone_guarantee_included",
            "Mobile Hub\nTax Invoice\nDate: 9 Dec 2026\nPhone charger 1 25.00\nSIM card 1 10.00\n1 year guarantee included.\nTotal 35.00\n",
        ),
        (
            "school_balance_amount_tendered",
            "Oakwood School\nTax Invoice\nDate: 9 Dec 2026\nBalance 0.00\nSchool jumper 1 24.00\nBackpack 1 45.00\nAmount tendered 100.00\nTotal 69.00\n",
        ),
        (
            "appliance_delivery_and_battery_charger",
            "Volt Phone Shop\nSales Receipt\nDate: 9 Dec 2026\nBattery charger 1 39.00\nPhone charger 1 25.00\nDelivery 15.00\nTotal 79.00\n",
        ),
    ];
    assert_eq!(slips.len(), 20);
    let mut failures = Vec::new();
    for (name, text) in slips {
        let got = checked_suggest(input("scan.png", text));
        if got.shelf != Some(ShelfKind::Receipts) {
            failures.push(format!("{name}: shelf {:?}, want receipts", got.shelf));
        }
        if got.item.is_some() {
            failures.push(format!("{name}: item {:?}, want none", got.item));
        }
        if got.doubtful_fields.iter().any(|field| field == "item") {
            failures.push(format!(
                "{name}: item should be omitted, not doubtful: {:?}",
                got.doubtful_fields
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "q48 two-things slips:\n{}",
        failures.join("\n")
    );
}

#[test]
fn q48_warranty_paper_and_receipt_with_guarantee_keep_drawer_and_reminder() {
    let booklet = checked_suggest(input(
        "scan.pdf",
        "Lakeside Appliances warranty booklet\n\
         Page 1 of 24\n\
         Date of purchase: 5 Nov 2026\n\
         Warranty period: 24 months\n",
    ));
    assert_eq!(booklet.shelf, Some(ShelfKind::Warranties));
    assert_eq!(booklet.doc_kind, DocKind::Warranty);
    assert_eq!(booklet.item, None);
    let reminder = booklet.reminder.expect("booklet warranty should remind");
    assert_eq!(reminder.date, d(2028, 11, 5));
    assert_eq!(reminder.kind, ReminderKind::Warranty);

    let guarantee = checked_suggest(input(
        "scan.pdf",
        "Northstar Appliances\nGUARANTEE CARD\nPurchased: 4 Mar 2026\n\
         Guarantee: 24 months\n",
    ));
    assert_eq!(guarantee.shelf, Some(ShelfKind::Warranties));
    assert_eq!(guarantee.date, d(2026, 3, 4));
    let reminder = guarantee.reminder.expect("guarantee paper should remind");
    assert_eq!(reminder.date, d(2028, 3, 4));

    let receipt = checked_suggest(input(
        "scan.pdf",
        "Bay Hardware\nOfficial Receipt\nDate: 6 Nov 2026\n\
         Claw hammer 1 450.00\n\
         Warranty: 1 year from purchase\n\
         1 year guarantee included.\n\
         Delivery 15.00\n\
         Total 465.00\n",
    ));
    assert_eq!(receipt.shelf, Some(ShelfKind::Receipts));
    assert_eq!(receipt.doc_kind, DocKind::Receipt);
    assert_eq!(receipt.item.as_deref(), Some("Claw hammer"));
    assert!(!receipt.doubtful_fields.iter().any(|field| field == "item"));
    let reminder = receipt.reminder.expect("receipt warranty should remind");
    assert_eq!(reminder.date, d(2027, 11, 6));
}

#[test]
fn japanese_korean_thai_and_polish_dates_are_read_in_their_own_words() {
    let japanese = checked_suggest(input(
        "scan.pdf",
        "東京日本語学校\n請求書\n令和5年1月1日\n授業料 ¥120,000\n合計 ¥158,000\n",
    ));
    assert_eq!(japanese.date, d(2023, 1, 1));

    let japanese_payment = checked_suggest(input(
        "scan.pdf",
        "令和7年度 住民税 納付書\n東京都世田谷区\n発行日 令和7年8月22日\n\
         納期限 令和7年9月8日\n納付金額 ¥32,500\n",
    ));
    assert_eq!(japanese_payment.date, d(2025, 8, 22));
    assert!(!japanese_payment.date_needs_check);
    assert_eq!(
        japanese_payment.reminder.map(|entry| entry.date),
        Some(d(2025, 9, 8))
    );

    let korean = checked_suggest(input(
        "scan.pdf",
        "행복마트\n서울시 마포구 월드컵로 10\n2023년 1월 1일 14:32\n합계 24,500원\n",
    ));
    assert_eq!(korean.date, d(2023, 1, 1));

    let thai = checked_suggest(input(
        "scan.pdf",
        "ร้านก๋วยเตี๋ยวป้าแดง\n15 พฤศจิกายน 2568\nรวมทั้งสิ้น 185.00 บาท\n",
    ));
    assert_eq!(thai.date, d(2025, 11, 15));

    let polish = checked_suggest(input(
        "scan.pdf",
        "SKLEP SPOŻYWCZY\nData: 15 listopada 2024\nRazem 25,00\n",
    ));
    assert_eq!(polish.date, d(2024, 11, 15));

    let danish = checked_suggest(input(
        "scan.pdf",
        "BAGERI\nDato: 8. marts 2025\nI alt 45,00 kr\n",
    ));
    assert_eq!(danish.date, d(2025, 3, 8));
}

#[test]
fn german_datum_and_period_range_pick_the_invoice_date_and_due_date() {
    let bill = checked_suggest(input(
        "scan.pdf",
        "STADTWERKE RHEINLAND\nAbrechnung Strom\nKunden-Nr. 00000000\n\
         Zeitraum 11.11.2024–08.12.2024\nDatum: 22.12.2024\n\
         Gesamtbetrag fällig 62,80 EUR\nZahlbar bis 08.01.2025\n",
    ));
    assert_eq!(bill.date, d(2024, 12, 22));
    assert!(!bill.date_needs_check);
    assert_eq!(bill.reminder.map(|entry| entry.date), Some(d(2025, 1, 8)));

    let warranty = checked_suggest(input(
        "scan.pdf",
        "KFZ-WERKSTATT\nRechnung\nDatum: 08.02.2025\nGewährleistung 24 Monate\n",
    ));
    assert_eq!(warranty.date, d(2025, 2, 8));
    assert_eq!(
        warranty.reminder.map(|entry| entry.date),
        Some(d(2027, 2, 8))
    );
}

#[test]
fn french_portuguese_and_japanese_duration_words_make_end_dates() {
    let french = checked_suggest(input(
        "scan.pdf",
        "ELECTRO SERVICE\nFacture\nDate: 15/07/2023\nGarantie 12 mois\n",
    ));
    assert_eq!(
        french.reminder.map(|entry| entry.date),
        Some(d(2024, 7, 15))
    );

    let portuguese = checked_suggest(input(
        "scan.pdf",
        "ASSISTÊNCIA TÉCNICA\nOrçamento nº 0042\nData 01/05/2025\nValidade 30 dias\n",
    ));
    assert_eq!(
        portuguese.reminder.map(|entry| entry.date),
        Some(d(2025, 5, 31))
    );

    let japanese = checked_suggest(input(
        "scan.pdf",
        "ヤマダ電機サービス\n修理受付票\n令和5年10月8日\n保証期間 1年\n",
    ));
    assert_eq!(
        japanese.reminder.map(|entry| entry.date),
        Some(d(2024, 10, 8))
    );
}

#[test]
fn issuer_labels_name_the_shop_beside_recipient_labels() {
    let issued = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\n\
         Date paid: 13 October 2026\n\
         ISSUED BY\n\
         Dalisay M. Halimbawa\n\
         Lead Gardener\n\
         Total Amount Paid: ₱2,500.00\n\
         Balance Due: ₱0.00\n",
    ));
    assert_eq!(issued.store.as_deref(), Some("Dalisay M. Halimbawa"));

    let billed = checked_suggest(input(
        "scan.jpg",
        "INVOICE\n\
         billed by: Garden Care Services\n\
         Bill To: Sample Hills Homeowners\n\
         Date: 13 October 2026\n\
         Total Due: ₱2,500.00\n",
    ));
    assert_eq!(billed.store.as_deref(), Some("Garden Care Services"));

    let sold = checked_suggest(input(
        "scan.jpg",
        "SALES INVOICE\n\
         SOLD BY\n\
         Garden Care Services\n\
         Design and garden maintenance\n\
         Date: 13 October 2026\n\
         Total: ₱2,500.00\n",
    ));
    assert_eq!(sold.store.as_deref(), Some("Garden Care Services"));

    let received = checked_suggest(input(
        "scan.jpg",
        "RECEIPT\n\
         Date: 13 October 2026\n\
         received by: Dalisay M. Halimbawa\n\
         Total: ₱450.00\n",
    ));
    assert_eq!(received.store.as_deref(), Some("Dalisay M. Halimbawa"));

    let from = checked_suggest(input(
        "scan.jpg",
        "INVOICE\n\
         FROM\n\
         Garden Care Services\n\
         Landscaping and garden maintenance\n\
         BILLED TO\n\
         Sample Hills Homeowners\n\
         Date: 13 October 2026\n\
         Total Due: ₱2,500.00\n",
    ));
    assert_eq!(from.store.as_deref(), Some("Garden Care Services"));

    let from_colon = checked_suggest(input(
        "scan.jpg",
        "INVOICE\n\
         from: Garden Care Services\n\
         BILL TO: Sample Hills Homeowners\n\
         Date: 13 October 2026\n\
         Total Due: ₱2,500.00\n",
    ));
    assert_eq!(from_colon.store.as_deref(), Some("Garden Care Services"));
}

#[test]
fn recipient_labels_are_never_the_shop_and_a_real_heading_beats_received_by() {
    for label in [
        "BILLED TO",
        "BILL TO",
        "SOLD TO",
        "RECEIVED FROM",
        "SHIP TO",
        "CUSTOMER",
    ] {
        let text = format!(
            "STATEMENT OF ACCOUNT\n\
             {label}\n\
             Sample Hills Homeowners\n\
             123 Garden Street, Sample City\n\
             Date: 13 October 2026\n\
             Amount Due: ₱2,500.00\n"
        );
        let got = checked_suggest(input("scan.jpg", &text));
        assert_eq!(
            got.store, None,
            "recipient label {label} became store {:?}",
            got.store
        );
    }
    for label in [
        "BILLED TO",
        "BILL TO",
        "SOLD TO",
        "RECEIVED FROM",
        "SHIP TO",
        "CUSTOMER",
    ] {
        let text = format!(
            "STATEMENT OF ACCOUNT\n\
             {label}: Sample Hills Homeowners\n\
             123 Garden Street, Sample City\n\
             Date: 13 October 2026\n\
             Amount Due: ₱2,500.00\n"
        );
        let got = checked_suggest(input("scan.jpg", &text));
        assert_eq!(
            got.store, None,
            "same-line recipient label {label} became store {:?}",
            got.store
        );
    }

    let bill_received = checked_suggest(input(
        "scan.jpg",
        "STATEMENT OF ACCOUNT\n\
         Statement Date: 13 October 2026\n\
         Received By\n\
         Ana Clerk\n\
         Amount Due: ₱1,000.00\n",
    ));
    assert_eq!(bill_received.store, None);

    let real_heading = checked_suggest(input(
        "scan.jpg",
        "CASA BUENO SUPERMARKET\n\
         Brgy. Masaya, Sample City\n\
         VAT REG TIN 000-123-456-000\n\
         SALES INVOICE\n\
         Date: 04 November 2026\n\
         Orange Juice 120.00\n\
         Total: ₱120.00\n\
         Received by: Ana Clerk\n",
    ));
    assert_eq!(
        real_heading.store.as_deref(),
        Some("Casa Bueno Supermarket")
    );
}

#[test]
fn service_subtitles_below_titles_are_not_the_issuer_when_an_issuer_label_exists() {
    let receipt = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\n\
         GARDEN CARE DESIGN AND MAINTENANCE\n\
         123 Garden Street, Sample City\n\
         Date paid: 13 October 2026\n\
         Total Amount Paid: ₱2,500.00\n\
         RECEIVED BY\n\
         Dalisay M. Halimbawa\n",
    ));
    assert_eq!(receipt.store.as_deref(), Some("Dalisay M. Halimbawa"));

    let invoice = checked_suggest(input(
        "scan.jpg",
        "INVOICE\n\
         GARDEN CARE, DESIGN & MAINTENANCE\n\
         Date: 13 October 2026\n\
         Total Due: ₱2,500.00\n\
         ISSUED BY\n\
         Dalisay M. Halimbawa\n",
    ));
    assert_eq!(invoice.store.as_deref(), Some("Dalisay M. Halimbawa"));

    let without_label = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\n\
         GARDEN CARE DESIGN AND MAINTENANCE\n\
         Date paid: 13 October 2026\n\
         Total Amount Paid: ₱2,500.00\n",
    ));
    assert_eq!(
        without_label.store.as_deref(),
        Some("Garden Care Design and Maintenance")
    );
}

#[test]
fn shop_heading_wins_over_person_and_till_issuer_labels() {
    let headings = [
        (
            "CASA BUENO SUPERMARKET\nBrgy. Masaya, Sample City\nVAT REG TIN 000-123-456-000\nOFFICIAL RECEIPT\n",
            "Casa Bueno Supermarket",
        ),
        (
            "HALAMAN TRADING INC\nDate: 13 October 2026\nOFFICIAL RECEIPT\n",
            "Halaman Trading Inc",
        ),
    ];
    let labels = ["issued by", "billed by", "sold by", "received by", "from"];
    let values = [
        "Ana R.",
        "ANA R.",
        "ana r.",
        "Cashier 3",
        "CASHIER 3",
        "cashier 3",
    ];
    for (heading, want) in headings {
        for label in labels {
            for label_text in [label.to_ascii_uppercase(), label.to_string()] {
                for value in values {
                    for (form, label_line) in [
                        ("inline", format!("{label_text}: {value}")),
                        ("next line", format!("{label_text}\n{value}")),
                    ] {
                        let text = format!(
                            "{heading}{label_line}\nBill To: Sample Hills Homeowners\nTotal Due: ₱2,500.00\n"
                        );
                        let got = checked_suggest(input("scan.jpg", &text));
                        assert_eq!(
                            got.store.as_deref(),
                            Some(want),
                            "{label_text} ({form}, {value}) replaced the shop heading in {text:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn papers_without_a_shop_heading_keep_a_person_issuer_label() {
    let labels = ["issued by", "billed by", "sold by", "received by", "from"];
    for label in labels {
        for label_text in [label.to_ascii_uppercase(), label.to_string()] {
            for (form, label_line) in [
                ("inline", format!("{label_text}: Dalisay M. Halimbawa")),
                ("next line", format!("{label_text}\nDalisay M. Halimbawa")),
            ] {
                let text = format!(
                    "OFFICIAL RECEIPT\nGARDEN CARE DESIGN AND MAINTENANCE\nDate paid: 13 October 2026\n{label_line}\nTotal Amount Paid: ₱2,500.00\n"
                );
                let got = checked_suggest(input("scan.jpg", &text));
                assert_eq!(
                    got.store.as_deref(),
                    Some("Dalisay M. Halimbawa"),
                    "{label_text} ({form}) must still name a paper without a shop heading in {text:?}"
                );
            }
        }
    }
}

#[test]
fn company_issuer_labels_may_still_win_beside_a_shop_heading() {
    let heading = "HALAMAN MARKETPLACE\n123 Garden Street, Sample City\nOFFICIAL RECEIPT\n";
    for label in ["issued by", "billed by", "sold by", "received by", "from"] {
        for label_text in [label.to_ascii_uppercase(), label.to_string()] {
            for (form, label_line) in [
                ("inline", format!("{label_text}: Halaman Trading Inc")),
                ("next line", format!("{label_text}\nHalaman Trading Inc")),
            ] {
                let text = format!(
                    "{heading}{label_line}\nBill To: Sample Hills Homeowners\nTotal Due: ₱2,500.00\n"
                );
                let got = checked_suggest(input("scan.jpg", &text));
                assert_eq!(
                    got.store.as_deref(),
                    Some("Halaman Trading Inc"),
                    "{label_text} ({form}) company must still win in {text:?}"
                );
            }
        }
    }
    for (value, want) in [
        ("Halaman Trading Inc", "Halaman Trading Inc"),
        ("Garden Care Services", "Garden Care Services"),
        ("Sample Hardware", "Sample Hardware"),
        ("Sample Mart", "Sample Mart"),
        ("Sample Store", "Sample Store"),
        ("Sample Cooperative", "Sample Cooperative"),
        ("Sample Co", "Sample Co"),
    ] {
        let text = format!(
            "{heading}Sold by: {value}\nBill To: Sample Hills Homeowners\nTotal Due: ₱2,500.00\n"
        );
        let got = checked_suggest(input("scan.jpg", &text));
        assert_eq!(got.store.as_deref(), Some(want), "{value} must still win");
    }
}

#[test]
fn shop_name_starting_with_to_keeps_its_name_with_an_address_below() {
    let cafe = checked_suggest(input(
        "scan.jpg",
        "To The Table Cafe\n123 Garden Street, Sample City\nOFFICIAL RECEIPT\nDate: 13 October 2026\nTotal: ₱450.00\n",
    ));
    assert_eq!(cafe.store.as_deref(), Some("To The Table Cafe"));

    let titled = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\nTo The Table Cafe\n123 Garden Street, Sample City\nDate: 13 October 2026\nTotal: ₱450.00\n",
    ));
    assert_eq!(titled.store.as_deref(), Some("To The Table Cafe"));
}

#[test]
fn item_table_picks_the_positive_description_not_rate_or_status_words() {
    let example_a = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\n\
         GARDEN CARE, DESIGN & MAINTENANCE\n\
         Date paid: 13 October 2026\n\
         DESCRIPTION RATE STATUS AMOUNT\n\
         Lawn Design & Updates\n\
         Standard No Charge ₱0.00\n\
         Tools & Storage\n\
         Garden Plan Included ₱0.00\n\
         Monthly Garden Care\n\
         Monthly Paid ₱2,500.00\n\
         Total Amount Paid: ₱2,500.00\n\
         Balance Due: ₱0.00\n",
    ));
    assert_eq!(example_a.item.as_deref(), Some("Monthly Garden Care"));

    let reordered = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\n\
         GARDEN CARE, DESIGN & MAINTENANCE\n\
         Date paid: 13 October 2026\n\
         DESCRIPTION AMOUNT STATUS RATE\n\
         Lawn Design & Updates ₱2,500.00 Monthly Paid\n\
         Tools & Storage ₱0.00 Garden Plan Included\n\
         Trim & Clean ₱0.00 Standard No Charge\n\
         Total Amount Paid: ₱2,500.00\n\
         Balance Due: ₱0.00\n",
    ));
    assert_eq!(reordered.item.as_deref(), Some("Lawn Design & Updates"));

    let meta_first = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\n\
         GARDEN CARE, DESIGN & MAINTENANCE\n\
         Date paid: 13 October 2026\n\
         RATE STATUS DESCRIPTION AMOUNT\n\
         Standard Waived Lawn Design & Updates ₱0.00\n\
         Cloud Tier Included Tools & Storage ₱0.00\n\
         Monthly Paid Monthly Garden Care ₱2,500.00\n\
         Total Amount Paid: ₱2,500.00\n\
         Balance Due: ₱0.00\n",
    ));
    assert_eq!(meta_first.item.as_deref(), Some("Monthly Garden Care"));

    let lower = checked_suggest(input(
        "scan.jpg",
        "RECEIPT\n\
         GARDEN CARE, DESIGN & MAINTENANCE\n\
         Date paid: 13 October 2026\n\
         description rate status amount\n\
         lawn design & updates\n\
         standard waived p0.00\n\
         monthly garden care\n\
         monthly paid p2,500.00\n\
         total amount paid: p2,500.00\n\
         balance due: p0.00\n",
    ));
    assert_eq!(
        lower
            .item
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("monthly garden care")
    );

    let colon_same_line = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\n\
         GARDEN CARE, DESIGN & MAINTENANCE\n\
         Date paid: 13 October 2026\n\
         Description: Lawn Design & Updates Rate: Standard Status: No Charge Amount: ₱0.00\n\
         Description: Tools & Storage Rate: Garden Plan Status: Included Amount: ₱0.00\n\
         Description: Monthly Garden Care Rate: Monthly Status: Paid Amount: ₱2,500.00\n\
         Total Amount Paid: ₱2,500.00\n\
         Balance Due: ₱0.00\n",
    ));
    assert_eq!(colon_same_line.item.as_deref(), Some("Monthly Garden Care"));
}

#[test]
fn item_table_with_several_positive_lines_suggests_none() {
    let several = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\n\
         GARDEN CARE, DESIGN & MAINTENANCE\n\
         Date paid: 13 October 2026\n\
         DESCRIPTION RATE STATUS AMOUNT\n\
         Lawn Design & Updates\n\
         Standard Waived ₱1,000.00\n\
         Monthly Garden Care\n\
         Standard Waived ₱1,500.00\n\
         Total Amount Paid: ₱2,500.00\n\
         Balance Due: ₱0.00\n",
    ));
    assert_eq!(several.item, None);

    let several_reordered = checked_suggest(input(
        "scan.jpg",
        "RECEIPT\n\
         GARDEN CARE, DESIGN & MAINTENANCE\n\
         Date paid: 13 October 2026\n\
         RATE STATUS DESCRIPTION AMOUNT\n\
         Standard Waived Lawn Design & Updates ₱1,000.00\n\
         Cloud Tier Included Tools & Storage ₱1,500.00\n\
         Total Amount Paid: ₱2,500.00\n\
         Balance Due: ₱0.00\n",
    ));
    assert_eq!(several_reordered.item, None);
}

#[test]
fn rate_and_status_words_are_never_the_item() {
    for phrase in [
        "Standard Waived",
        "Monthly Paid",
        "Cloud Tier Included",
        "Standard No Charge",
    ] {
        let text = format!(
            "OFFICIAL RECEIPT\n\
             GARDEN CARE, DESIGN & MAINTENANCE\n\
             Date paid: 13 October 2026\n\
             {phrase} ₱2,500.00\n\
             Total Amount Paid: ₱2,500.00\n\
             Balance Due: ₱0.00\n"
        );
        let got = checked_suggest(input("scan.jpg", &text));
        assert_eq!(got.item, None, "phrase {phrase} became {:?}", got.item);
    }

    let real_item_after_zero_status = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\n\
         GARDEN CARE, DESIGN & MAINTENANCE\n\
         Date paid: 13 October 2026\n\
         Standard Waived ₱0.00\n\
         Monthly Garden Care ₱2,500.00\n\
         Total Amount Paid: ₱2,500.00\n\
         Balance Due: ₱0.00\n",
    ));
    assert_eq!(
        real_item_after_zero_status.item.as_deref(),
        Some("Monthly Garden Care")
    );

    let ordinary = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\n\
         GARDEN CARE, DESIGN & MAINTENANCE\n\
         Date paid: 13 October 2026\n\
         Monthly Garden Care ₱2,500.00\n\
         Total Amount Paid: ₱2,500.00\n\
         Balance Due: ₱0.00\n",
    ));
    assert_eq!(ordinary.item.as_deref(), Some("Monthly Garden Care"));
}

#[test]
fn transfer_pages_name_the_to_party_and_never_start_with_to() {
    let cases = [
        (
            "Transfer Receipt\n\
             Date: 13 October 2026\n\
             From: Sample Sender\n\
             To: Dalisay M. Halimbawa\n\
             Amount PHP 4,000.00\n\
             Total Amount PHP 4,000.00\n\
             Ref No. 123456\n",
            "Dalisay M. Halimbawa",
        ),
        (
            "Fund Transfer\n\
             Date: 13 October 2026\n\
             From\n\
             Sample Sender\n\
             To\n\
             Dalisay M. Halimbawa\n\
             Amount PHP 4,000.00\n\
             Total Amount PHP 4,000.00\n",
            "Dalisay M. Halimbawa",
        ),
        (
            "BANK TRANSFER\n\
             Date: 13 October 2026\n\
             From Sample Sender\n\
             To Dalisay M. Halimbawa\n\
             Amount PHP 4,000.00\n\
             Total Amount PHP 4,000.00\n",
            "Dalisay M. Halimbawa",
        ),
        (
            "bank transfer\n\
             date: 13 october 2026\n\
             from: sample sender\n\
             to: dalisay m. halimbawa\n\
             amount php 4,000.00\n\
             total amount php 4,000.00\n",
            "dalisay m. halimbawa",
        ),
        (
            "Bank Transfer\n\
             Date: 13 October 2026\n\
             You sent\n\
             To: Dalisay M. Halimbawa\n\
             Amount PHP 4,000.00\n\
             Total Amount Sent PHP 4,000.00\n",
            "Dalisay M. Halimbawa",
        ),
    ];
    for (text, want) in cases {
        let got = checked_suggest(input("scan.jpg", text));
        assert_eq!(got.store.as_deref(), Some(want), "text {text:?}");
        assert!(
            !got.store
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase()
                .starts_with("to "),
            "store must not begin with To: {:?}",
            got.store
        );
        assert!(
            !got.filename.to_ascii_lowercase().contains("_to_"),
            "suggested name must not carry a To label: {:?}",
            got.filename
        );
        assert_eq!(got.item, None, "text {text:?}");
    }
}

#[test]
fn transfer_headings_win_and_other_receipts_ignore_to_labels() {
    let bpi = checked_suggest(input(
        "scan.jpg",
        "BPI\nFund Transfer\nTransfer to: Juan Cruz\nAmount PHP 5,000.00\n\
         Date 03/02/2026\nConfirmation 884411\n",
    ));
    assert_eq!(bpi.store.as_deref(), Some("BPI"));

    let gcash = checked_suggest(input(
        "scan.jpg",
        "GCash\nExpress Send\nFrom: MARIA SANTOS\nTo: JUAN CRUZ\n\
         Amount 500.00\nTotal ₱500.00\nMar 2, 2026 10:15 AM\nRef No. 1234 567 890\n",
    ));
    assert_eq!(gcash.store.as_deref(), Some("GCash"));

    let wallet = checked_suggest(input(
        "scan.jpg",
        "9:41\nBayanWallet\nPayment Receipt\nPayment Sent\nYou sent\nPHP 1,250.00\n\
         To: Marisol Hardware\nFrom: Savings Wallet\nDate: 15 Nov 2026 02:35 PM\n\
         Reference No. 778899123\nStatus: Successful\nThank you for using BayanWallet",
    ));
    assert_eq!(wallet.store.as_deref(), Some("BayanWallet"));

    let ordinary = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\n\
         Date: 13 October 2026\n\
         To: Dalisay M. Halimbawa\n\
         Total: ₱450.00\n",
    ));
    assert_eq!(
        ordinary.store, None,
        "a To label on an ordinary receipt is not the shop"
    );
}

#[test]
fn photo_heading_with_repeated_company_first_word_drops_a_stray_tail() {
    let photo = checked_suggest(input(
        "photo.jpg",
        "HALAMAN BE\n\
         HALAMAN GARDENMART INC\n\
         Date: 13 October 2026\n\
         Monthly Garden Care ₱2,500.00\n\
         Total Amount Paid: ₱2,500.00\n",
    ));
    assert_eq!(photo.store.as_deref(), Some("Halaman"));

    let blank_between = checked_suggest(input(
        "photo.jpg",
        "OFFICIAL RECEIPT\n\
         HALAMAN BE\n\
         \n\
         HALAMAN GARDENMART INC\n\
         Date: 13 October 2026\n\
         Monthly Garden Care ₱2,500.00\n\
         Total Amount Paid: ₱2,500.00\n",
    ));
    assert_eq!(blank_between.store.as_deref(), Some("Halaman"));

    let one_letter_tail = checked_suggest(input(
        "photo.jpg",
        "HALAMAN B\n\
         HALAMAN GARDENMART INC\n\
         Date: 13 October 2026\n\
         Total Amount Paid: ₱2,500.00\n",
    ));
    assert_eq!(one_letter_tail.store.as_deref(), Some("Halaman"));

    let three_letter_tail = checked_suggest(input(
        "photo.jpg",
        "HALAMAN POS\n\
         HALAMAN GARDENMART INC\n\
         Date: 13 October 2026\n\
         Total Amount Paid: ₱2,500.00\n",
    ));
    assert_eq!(three_letter_tail.store.as_deref(), Some("Halaman"));
}

#[test]
fn real_store_endings_are_kept_beside_a_repeated_first_word() {
    let cases = [
        (
            "OFFICIAL RECEIPT\nSHOP A1\nSHOP GARDENMART INC\nDate: 13 October 2026\n",
            "Shop A1",
        ),
        (
            "OFFICIAL RECEIPT\nCAFE 24\nCAFE GARDENMART INC\nDate: 13 October 2026\n",
            "Cafe 24",
        ),
        (
            "OFFICIAL RECEIPT\nHALAMAN CO\nHALAMAN GARDENMART INC\nDate: 13 October 2026\n",
            "Halaman Co",
        ),
        (
            "OFFICIAL RECEIPT\nHALAMAN INC\nHALAMAN GARDENMART INC\nDate: 13 October 2026\n",
            "Halaman Inc",
        ),
        (
            "OFFICIAL RECEIPT\nHALAMAN PH\nHALAMAN GARDENMART INC\nDate: 13 October 2026\n",
            "Halaman PH",
        ),
        (
            "OFFICIAL RECEIPT\nHALAMAN SM\nHALAMAN GARDENMART INC\nDate: 13 October 2026\n",
            "Halaman SM",
        ),
        (
            "OFFICIAL RECEIPT\nHALAMAN 7-ELEVEN\nHALAMAN GARDENMART INC\nDate: 13 October 2026\n",
            "Halaman 7-Eleven",
        ),
        (
            "OFFICIAL RECEIPT\nHALAMAN A1\nHALAMAN GARDENMART INC\nDate: 13 October 2026\n",
            "Halaman A1",
        ),
        (
            "OFFICIAL RECEIPT\nHALAMAN 24\nHALAMAN GARDENMART INC\nDate: 13 October 2026\n",
            "Halaman 24",
        ),
        (
            "OFFICIAL RECEIPT\nHALAMAN GARDEN\nHALAMAN GARDENMART INC\nDate: 13 October 2026\n",
            "Halaman Garden",
        ),
        (
            "OFFICIAL RECEIPT\nHALAMAN BE\nOTHER GARDENMART INC\nDate: 13 October 2026\n",
            "Halaman BE",
        ),
    ];
    for (text, want) in cases {
        let got = checked_suggest(input("photo.jpg", text));
        assert_eq!(got.store.as_deref(), Some(want), "text {text:?}");
    }
}

#[test]
fn sent_bank_page_names_the_to_person_not_the_bank_or_account() {
    let text = "Back to Notifications\nSent!\nCreated on\nMar 02, 2026 09:15 AM\n\
                Reference no.\nXX-20260302-00000000\nInvoice no.\n000000\nFavorite\n\
                To DALISAY HALIMBAWA\nSampaguita Bank Corporation\n000000000000\n\
                From NARRA SAVINGS ACCOUNT\n........0000\nAmount PHP 4,000.00\n\
                Send Money via\nTotal Amount PHP 4,000.00\nPrint\nOK\n";
    let got = checked_suggest(input("scan.jpg", text));
    assert_eq!(got.store.as_deref(), Some("Dalisay Halimbawa"));
    assert!(
        got.filename.contains("Dalisay") && !got.filename.contains("Sampaguita"),
        "filename should name the payee: {:?}",
        got.filename
    );
    assert_eq!(got.item, None);
}

#[test]
fn transfer_to_labels_name_the_party_in_any_case() {
    let labels = [
        "To",
        "Recipient",
        "Send to",
        "Sent to",
        "Transfer to",
        "Paid to",
        "Beneficiary",
    ];
    let names = [
        ("DALISAY HALIMBAWA", "Dalisay Halimbawa"),
        ("dalisay halimbawa", "dalisay halimbawa"),
        ("Dalisay Halimbawa", "Dalisay Halimbawa"),
    ];
    for label in labels {
        for (printed, want) in names {
            for party in [
                format!("{label} {printed}"),
                format!("{label}: {printed}"),
                format!("{label}\n{printed}"),
                format!("{label}:\n{printed}"),
            ] {
                let text = format!(
                    "Back to Notifications\nSent!\nCreated on\nMar 02, 2026 09:15 AM\n\
                     Reference no.\nXX-20260302-00000000\nInvoice no.\n000000\nFavorite\n\
                     {party}\nSampaguita Bank Corporation\n000000000000\n\
                     From NARRA SAVINGS ACCOUNT\n........0000\nAmount PHP 4,000.00\n\
                     Send Money via\nTotal Amount PHP 4,000.00\nPrint\nOK\n"
                );
                let got = checked_suggest(input("scan.jpg", &text));
                assert_eq!(
                    got.store.as_deref(),
                    Some(want),
                    "party {party:?} in {text:?}"
                );
            }
        }
    }
}

#[test]
fn ordinary_papers_with_to_and_from_are_not_transfer_pages() {
    let receipt = checked_suggest(input(
        "scan.jpg",
        "OFFICIAL RECEIPT\nDate: 13 October 2026\nFrom: Sampaguita Cafe\n\
         To: Dalisay M. Halimbawa\nPayment: Bank Transfer\nTotal: PHP 450.00\n",
    ));
    assert_eq!(receipt.store.as_deref(), Some("Sampaguita Cafe"));

    let invoice = checked_suggest(input(
        "scan.jpg",
        "INVOICE\nInvoice No. 0001\nDate: 13 October 2026\nFrom: Sampaguita Trading\n\
         To: Dalisay M. Halimbawa\nPaid by Fund Transfer\nTotal: PHP 4,000.00\n",
    ));
    assert_eq!(invoice.store.as_deref(), Some("Sampaguita Trading"));

    let delivery = checked_suggest(input(
        "scan.jpg",
        "DELIVERY NOTE\nDate: 13 October 2026\nFrom: Sampaguita Trading\n\
         To: Dalisay M. Halimbawa\nItem: Garden hose\nQuantity: 2\n",
    ));
    assert_eq!(delivery.store, None);

    let letter = checked_suggest(input(
        "scan.jpg",
        "October 1, 2026\nFrom: Sampaguita Trading\nTo: Dalisay M. Halimbawa\n\
         Dear Dalisay,\nPlease settle the invoice by fund transfer.\n",
    ));
    assert_eq!(letter.store, None);

    let email = checked_suggest(input(
        "scan.jpg",
        "From: Sampaguita Trading\nTo: Dalisay M. Halimbawa\nSubject: Your order\n\
         Date: 13 October 2026\nHello Dalisay,\n\
         Please send money by bank transfer for the total PHP 450.00.\n",
    ));
    assert_eq!(email.store, None);
}

#[test]
fn transfer_without_a_named_to_keeps_todays_result() {
    let missing = checked_suggest(input(
        "scan.jpg",
        "Sampaguita Bank\nBack to Notifications\nSent!\nCreated on\n\
         Mar 02, 2026 09:15 AM\nReference no.\nXX-20260302-00000000\nInvoice no.\n\
         000000\nFavorite\nFrom NARRA SAVINGS ACCOUNT\n........0000\n\
         Amount PHP 4,000.00\nSend Money via\nTotal Amount PHP 4,000.00\nPrint\nOK\n",
    ));
    assert_eq!(missing.store.as_deref(), Some("Sampaguita Bank"));

    let account = checked_suggest(input(
        "scan.jpg",
        "Back to Notifications\nSent!\nCreated on\nMar 02, 2026 09:15 AM\n\
         Reference no.\nXX-20260302-00000000\nInvoice no.\n000000\nFavorite\n\
         To 000000000000\nSampaguita Bank Corporation\n000000000000\n\
         From NARRA SAVINGS ACCOUNT\n........0000\nAmount PHP 4,000.00\n\
         Send Money via\nTotal Amount PHP 4,000.00\nPrint\nOK\n",
    ));
    assert_eq!(
        account.store.as_deref(),
        Some("Sampaguita Bank Corporation")
    );

    let titled = checked_suggest(input(
        "scan.jpg",
        "Transfer Receipt\nDate: 13 October 2026\nFrom: NARRA SAVINGS ACCOUNT\n\
         Amount PHP 4,000.00\nTotal Amount PHP 4,000.00\nRef No. 123456\n",
    ));
    assert_eq!(titled.store, None);
}
