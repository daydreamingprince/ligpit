//! Integration tests for understanding QR payloads.
//!
//! Every payload, name, account string and secret below is invented in test
//! code. No real QR code or personal data is used. All tests are offline.

mod common;

use common::{make_dir_link, make_file_symlink, read_file, sorted_tree, temp_dir, write_file};
use ligpit_lib::paths;
use ligpit_lib::qr::{
    numbered_file_name, qr_dir, read_record, record_path, suggested_file_name, understand,
    write_record, FixedAmount, LinkFlags, Marks, PaymentSummary, QrKind, QrRecord, QrStoreError,
    Secret, MAX_PAYLOAD_BYTES, MAX_QR_RECORD_BYTES, QR_RECORD_VERSION,
};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Invented fixture builders
// ---------------------------------------------------------------------------

fn tlv(id: &str, value: &str) -> String {
    assert_eq!(id.len(), 2);
    assert!(!value.is_empty());
    assert!(value.len() <= 99, "test TLV value too long");
    format!("{id}{:02}{value}", value.len())
}

fn crc16_bytes(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for byte in data {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            if crc & 0x8000 != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn append_object(body: &mut String, id: &str, value: &str) {
    body.push_str(&tlv(id, value));
}

fn nested_template(guid: &str, extra: &str) -> String {
    format!("{}{}", tlv("00", guid), extra)
}

fn sign_body(body: &str) -> String {
    let with_header = format!("{body}6304");
    format!("{with_header}{:04X}", crc16_bytes(with_header.as_bytes()))
}

fn valid_payment_body() -> String {
    let mut body = String::new();
    append_object(&mut body, "00", "01");
    append_object(&mut body, "01", "12");
    append_object(
        &mut body,
        "26",
        &nested_template("com.example.pay", &tlv("01", "ACCT-INVENTED-4242")),
    );
    append_object(&mut body, "52", "5999");
    append_object(&mut body, "53", "608");
    append_object(&mut body, "54", "125.50");
    append_object(&mut body, "58", "PH");
    append_object(&mut body, "59", "Ate Joy");
    append_object(&mut body, "60", "Quezon City");
    body
}

fn valid_payment() -> String {
    sign_body(&valid_payment_body())
}

fn section_b(serial: &str) -> String {
    let value = format!("014{serial}00AC AC 1234567890123    20KY");
    assert_eq!(value.len(), 42, "section B fixture length");
    value
}

fn boarding_pass(pnr: &str, passenger: &str, dep: &str, arr: &str, section_b: &str) -> String {
    assert!(pnr.len() <= 7);
    assert!(passenger.len() <= 20);
    assert_eq!(dep.len(), 3);
    assert_eq!(arr.len(), 3);
    let mut out = format!("M1{passenger:<20}E{pnr:<7}{dep}{arr}AC 0834 226F001A0025 1");
    let cond = format!(">600{:02X}{section_b}", section_b.len());
    out.push_str(&format!("{:02X}", cond.len()));
    out.push_str(&cond);
    out
}

fn invented_sha(seed: char) -> String {
    let mut out = String::new();
    out.push(seed);
    while out.len() < 64 {
        for ch in "0123456789abcdef".chars() {
            if ch != seed && out.len() < 64 {
                out.push(ch);
            }
        }
    }
    assert_eq!(out.len(), 64);
    out
}

fn assert_other(payload: &[u8]) {
    let got = understand(payload);
    assert_eq!(got.kind, QrKind::Other, "payload should be Other");
    assert!(got.needs_kind_choice, "Other must ask the person to choose");
    assert!(got.person_label.is_none());
    assert!(got.app_label.is_none());
    assert!(got.masked_details.is_empty());
    assert_eq!(got.marks, Marks::default());
    assert!(got.link.is_none());
    assert!(got.payment.is_none());
}

fn assert_signin_without_details(payload: &[u8]) {
    let got = understand(payload);
    assert_eq!(
        got.kind,
        QrKind::SignInCode,
        "payload should be a sign-in code"
    );
    assert!(!got.needs_kind_choice);
    assert!(got.person_label.is_none());
    assert!(got.app_label.is_none());
    assert!(got.masked_details.is_empty());
    assert_eq!(got.marks, Marks::default());
    assert!(got.link.is_none());
    assert!(got.payment.is_none());
}

fn record_file_contains(vault: &Path, needle: &str) -> bool {
    for path in sorted_tree(vault) {
        if path.is_file() {
            let bytes = read_file(&path);
            let text = String::from_utf8_lossy(&bytes);
            if text.contains(needle) {
                return true;
            }
            if path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().contains(needle))
            {
                return true;
            }
        }
    }
    false
}

fn assert_no_secret(
    secret: &str,
    understanding: &ligpit_lib::qr::Understanding,
    record: &QrRecord,
    vault: &Path,
) {
    let mut outputs = vec![
        format!("{understanding:?}"),
        format!("{record:?}"),
        format!("{:?}", understanding.marks),
        format!("{:?}", record.marks),
        serde_json::to_string(record).expect("record JSON"),
        serde_json::to_string_pretty(record).expect("record pretty JSON"),
    ];
    outputs.extend(record.masked_details.iter().cloned());
    outputs.extend(record.person_label.iter().cloned());
    outputs.extend(record.app_label.iter().cloned());
    if let Some(payment) = &understanding.payment {
        outputs.push(format!("{payment:?}"));
        outputs.extend(payment.masked_accounts.iter().cloned());
    }
    if let Some(link) = &understanding.link {
        outputs.push(format!("{link:?}"));
    }
    for output in outputs {
        assert!(
            !output.contains(secret),
            "secret leaked in output: {output:?}"
        );
    }
    assert!(
        !record_file_contains(vault, secret),
        "secret leaked into the vault"
    );
}

// ---------------------------------------------------------------------------
// Payment codes
// ---------------------------------------------------------------------------

#[test]
fn known_literal_payment_payload_is_confirmed() {
    // CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF) computed outside this
    // code with an independent implementation; the payload is invented.
    // Template 26 follows Table 4.2: ID 00 GUID plus a payment-network field.
    let payload = "00020101021226410015com.example.pay0118ACCT-INVENTED-42425204599953036085406125.505802PH5907Ate Joy6011Quezon City6304CFC1";
    let got = understand(payload);
    assert_eq!(got.kind, QrKind::Payment);
    assert!(!got.needs_kind_choice);
    assert_eq!(got.person_label.as_deref(), Some("Ate Joy"));
    assert_eq!(got.app_label, None);
    let payment = got.payment.as_ref().expect("payment summary");
    assert_eq!(payment.name.as_deref(), Some("Ate Joy"));
    assert_eq!(payment.city.as_deref(), Some("Quezon City"));
    assert_eq!(payment.country.as_deref(), Some("PH"));
    assert_eq!(payment.currency.as_deref(), Some("PHP"));
    assert_eq!(
        payment.fixed_amount,
        Some(FixedAmount {
            amount: "125.50".to_string(),
            currency: Some("PHP".to_string()),
        })
    );
    assert_eq!(
        got.marks.fixed_amount,
        Some(FixedAmount {
            amount: "125.50".to_string(),
            currency: Some("PHP".to_string()),
        })
    );
    assert!(got.marks.looks_single_use);
    assert_eq!(got.marks.expiry, None);
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "city: Quezon City"));
    assert!(got.masked_details.iter().any(|line| line == "country: PH"));
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "currency: PHP"));
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "account hidden"));
    assert!(!got
        .masked_details
        .iter()
        .any(|line| line.starts_with("account ending")));
    let debug = format!("{got:?}");
    assert!(!debug.contains("ACCT-INVENTED-4242"));
    assert!(!debug.contains("com.example.pay"));
}

#[test]
fn payment_reads_optional_fields_and_static_code() {
    let mut body = String::new();
    append_object(&mut body, "00", "01");
    append_object(&mut body, "02", "ACCT-INVENTED-9001");
    append_object(&mut body, "52", "5999");
    append_object(&mut body, "53", "840");
    append_object(&mut body, "58", "US");
    append_object(&mut body, "60", "Sample City");
    let got = understand(sign_body(&body));
    assert_eq!(got.kind, QrKind::Payment);
    assert!(!got.needs_kind_choice);
    assert_eq!(got.person_label, None);
    assert_eq!(got.app_label, None, "unknown templates never guess an app");
    let payment = got.payment.as_ref().expect("payment summary");
    assert_eq!(payment.name, None);
    assert_eq!(payment.city.as_deref(), Some("Sample City"));
    assert_eq!(payment.country.as_deref(), Some("US"));
    assert_eq!(payment.currency.as_deref(), Some("USD"));
    assert_eq!(payment.fixed_amount, None);
    assert!(!got.marks.looks_single_use);
    assert_eq!(got.marks.fixed_amount, None);
    assert_eq!(got.marks.expiry, None);
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "currency: USD"));
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "account ending 9001"));
}

#[test]
fn payment_accepts_known_optional_fields_and_explicit_expiry() {
    let mut body = String::new();
    append_object(&mut body, "00", "01");
    append_object(&mut body, "01", "11");
    append_object(&mut body, "02", "ACCT-INVENTED-9001");
    append_object(&mut body, "52", "5999");
    append_object(&mut body, "53", "608");
    append_object(&mut body, "58", "PH");
    append_object(&mut body, "59", "Ate Joy");
    append_object(&mut body, "60", "Manila");
    append_object(&mut body, "61", "1000");
    let nested = format!(
        "{}{}",
        tlv("05", "REF-INVENTED-77"),
        tlv("09", "EXP:2027-03-01")
    );
    append_object(&mut body, "62", &nested);
    let got = understand(sign_body(&body));
    assert_eq!(got.kind, QrKind::Payment);
    assert_eq!(got.marks.expiry.as_deref(), Some("2027-03-01"));
    assert!(!got.marks.looks_single_use);
    let debug = format!("{got:?}");
    assert!(!debug.contains("REF-INVENTED-77"));

    let mut bad_expiry_body = String::new();
    append_object(&mut bad_expiry_body, "00", "01");
    append_object(&mut bad_expiry_body, "02", "ACCT-INVENTED-9001");
    append_object(&mut bad_expiry_body, "52", "5999");
    append_object(&mut bad_expiry_body, "53", "608");
    append_object(&mut bad_expiry_body, "58", "PH");
    append_object(&mut bad_expiry_body, "62", &tlv("09", "EXP:soonish"));
    let got = understand(sign_body(&bad_expiry_body));
    assert_eq!(got.kind, QrKind::Payment);
    assert_eq!(got.marks.expiry, None);
}

#[test]
fn payment_wrong_or_missing_checksum_is_other_and_shows_nothing() {
    let good = valid_payment();
    let mut wrong_crc = good.clone();
    let last = wrong_crc.pop().expect("crc digit");
    wrong_crc.push(if last == '0' { '1' } else { '0' });
    assert_other(wrong_crc.as_bytes());

    let body = valid_payment_body();
    assert_other(body.as_bytes());
    assert_other(format!("{body}6304FFFF").as_bytes());

    let wrong_lower = format!(
        "{body}6304{:04x}",
        crc16_bytes(format!("{body}6304").as_bytes()) ^ 0x0001
    );
    assert_other(wrong_lower.as_bytes());

    // A wrong checksum must not fall through and show the merchant fields.
    let shown = understand(wrong_crc.as_bytes());
    assert_eq!(shown.kind, QrKind::Other);
    assert!(shown.person_label.is_none());
    assert!(shown.payment.is_none());
    assert!(shown.masked_details.is_empty());
}

#[test]
fn payment_accepts_lowercase_checksum_with_correct_value() {
    let body = valid_payment_body();
    let lower = format!(
        "{body}6304{:04x}",
        crc16_bytes(format!("{body}6304").as_bytes())
    );
    let got = understand(lower.as_bytes());
    assert_eq!(got.kind, QrKind::Payment);
    assert_eq!(got.person_label.as_deref(), Some("Ate Joy"));
    assert_eq!(
        got.payment.as_ref().expect("summary").currency.as_deref(),
        Some("PHP")
    );
}

#[test]
fn payment_requires_strict_tags_lengths_layout_and_values() {
    let good = valid_payment();
    let mut cases: Vec<(&str, String)> = Vec::new();

    cases.push(("trailing data after crc", format!("{good}00")));

    let mut missing_template = String::new();
    append_object(&mut missing_template, "00", "01");
    append_object(&mut missing_template, "52", "5999");
    append_object(&mut missing_template, "53", "608");
    append_object(&mut missing_template, "58", "PH");
    cases.push(("no merchant template", sign_body(&missing_template)));

    let mut duplicated = String::new();
    append_object(&mut duplicated, "00", "01");
    append_object(&mut duplicated, "01", "11");
    append_object(&mut duplicated, "01", "12");
    append_object(&mut duplicated, "02", "ACCT-INVENTED-4242");
    append_object(&mut duplicated, "52", "5999");
    append_object(&mut duplicated, "53", "608");
    append_object(&mut duplicated, "58", "PH");
    cases.push(("duplicate root id", sign_body(&duplicated)));

    let mut bad_country = String::new();
    append_object(&mut bad_country, "00", "01");
    append_object(&mut bad_country, "02", "ACCT-INVENTED-4242");
    append_object(&mut bad_country, "52", "5999");
    append_object(&mut bad_country, "53", "608");
    append_object(&mut bad_country, "58", "ph");
    cases.push(("lowercase country", sign_body(&bad_country)));

    let mut bad_currency = String::new();
    append_object(&mut bad_currency, "00", "01");
    append_object(&mut bad_currency, "02", "ACCT-INVENTED-4242");
    append_object(&mut bad_currency, "52", "5999");
    append_object(&mut bad_currency, "53", "60X");
    append_object(&mut bad_currency, "58", "PH");
    cases.push(("non numeric currency", sign_body(&bad_currency)));

    let mut bad_amount = String::new();
    append_object(&mut bad_amount, "00", "01");
    append_object(&mut bad_amount, "02", "ACCT-INVENTED-4242");
    append_object(&mut bad_amount, "52", "5999");
    append_object(&mut bad_amount, "53", "608");
    append_object(&mut bad_amount, "54", "12.3456");
    append_object(&mut bad_amount, "58", "PH");
    cases.push(("four decimal amount", sign_body(&bad_amount)));

    let mut long_name = String::new();
    append_object(&mut long_name, "00", "01");
    append_object(&mut long_name, "02", "ACCT-INVENTED-4242");
    append_object(&mut long_name, "52", "5999");
    append_object(&mut long_name, "53", "608");
    append_object(&mut long_name, "58", "PH");
    append_object(&mut long_name, "59", &"A".repeat(26));
    cases.push(("name over 25 chars", sign_body(&long_name)));

    let mut long_city = String::new();
    append_object(&mut long_city, "00", "01");
    append_object(&mut long_city, "02", "ACCT-INVENTED-4242");
    append_object(&mut long_city, "52", "5999");
    append_object(&mut long_city, "53", "608");
    append_object(&mut long_city, "58", "PH");
    append_object(&mut long_city, "60", &"B".repeat(16));
    cases.push(("city over 15 chars", sign_body(&long_city)));

    let mut control_name = String::new();
    append_object(&mut control_name, "00", "01");
    append_object(&mut control_name, "02", "ACCT-INVENTED-4242");
    append_object(&mut control_name, "52", "5999");
    append_object(&mut control_name, "53", "608");
    append_object(&mut control_name, "58", "PH");
    append_object(&mut control_name, "59", "Ate\nJoy");
    cases.push(("control char in name", sign_body(&control_name)));

    let mut zero_width_name = String::new();
    append_object(&mut zero_width_name, "00", "01");
    append_object(&mut zero_width_name, "02", "ACCT-INVENTED-4242");
    append_object(&mut zero_width_name, "52", "5999");
    append_object(&mut zero_width_name, "53", "608");
    append_object(&mut zero_width_name, "58", "PH");
    append_object(&mut zero_width_name, "59", "Ate\u{200B} Joy");
    cases.push(("zero width char in name", sign_body(&zero_width_name)));

    let mut bad_poi = String::new();
    append_object(&mut bad_poi, "00", "01");
    append_object(&mut bad_poi, "01", "13");
    append_object(&mut bad_poi, "02", "ACCT-INVENTED-4242");
    append_object(&mut bad_poi, "52", "5999");
    append_object(&mut bad_poi, "53", "608");
    append_object(&mut bad_poi, "58", "PH");
    cases.push(("unknown point of initiation", sign_body(&bad_poi)));

    let mut bad_nested = String::new();
    append_object(&mut bad_nested, "00", "01");
    append_object(&mut bad_nested, "02", "ACCT-INVENTED-4242");
    append_object(&mut bad_nested, "52", "5999");
    append_object(&mut bad_nested, "53", "608");
    append_object(&mut bad_nested, "58", "PH");
    append_object(&mut bad_nested, "62", "9903AB");
    cases.push(("truncated nested template", sign_body(&bad_nested)));

    let mut unknown_root = String::new();
    append_object(&mut unknown_root, "00", "01");
    append_object(&mut unknown_root, "02", "ACCT-INVENTED-4242");
    append_object(&mut unknown_root, "52", "5999");
    append_object(&mut unknown_root, "53", "608");
    append_object(&mut unknown_root, "58", "PH");
    append_object(&mut unknown_root, "99", "X");
    cases.push(("malformed unreserved template", sign_body(&unknown_root)));

    cases.push(("zero length object", "0002019900".to_string()));
    cases.push(("truncated object", "00020126".to_string()));
    cases.push(("non digit length", "0002012602ABCD".to_string()));
    cases.push(("format indicator wrong", "00020201".to_string()));
    cases.push(("crc not last", "0002016304ABCD".to_string()));

    for (name, payload) in cases {
        let got = understand(payload.as_bytes());
        assert_eq!(
            got.kind,
            QrKind::Other,
            "case {name} should not be a payment: {payload:?}"
        );
        assert!(got.needs_kind_choice, "case {name}");
        assert!(got.person_label.is_none(), "case {name}");
        assert!(got.masked_details.is_empty(), "case {name}");
        assert!(got.payment.is_none(), "case {name}");
        assert_eq!(got.marks, Marks::default(), "case {name}");
    }
}

// ---------------------------------------------------------------------------
// Wi-Fi and sign-in codes
// ---------------------------------------------------------------------------

#[test]
fn wifi_code_masks_password() {
    let secret = "wifi-secret-7z";
    let payload = format!("WIFI:T:WPA;S:Sample Home;P:{secret};H:true;;");
    let got = understand(payload.as_bytes());
    assert_eq!(got.kind, QrKind::Wifi);
    assert!(!got.needs_kind_choice);
    assert_eq!(got.person_label.as_deref(), Some("Sample Home"));
    assert_eq!(got.app_label, None);
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "security: WPA"));
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "hidden network"));
    assert!(got.link.is_none());
    assert!(got.payment.is_none());
    assert_eq!(got.marks, Marks::default());
    assert!(!format!("{got:?}").contains(secret));
    assert!(got.masked_details.iter().all(|line| !line.contains(secret)));

    let record = got.record(invented_sha('a'), "QR Codes/Wi-Fi/sample.png");
    let vault = temp_dir("qr-wifi-secret");
    ligpit_lib::qr::write_record(vault.path(), &record).expect("record writes");
    assert_no_secret(secret, &got, &record, vault.path());

    let escaped = understand(b"WIFI:S:Cafe\\;Sample;T:WPA;P:pw-invented-123;;");
    assert_eq!(escaped.kind, QrKind::Wifi);
    assert_eq!(escaped.person_label.as_deref(), Some("Cafe;Sample"));
}

#[test]
fn wifi_code_needs_valid_marker_fields_and_never_guesses() {
    let empty_name = understand(b"WIFI:T:WPA;S:;;");
    assert_eq!(empty_name.kind, QrKind::Wifi);
    assert!(!empty_name.needs_kind_choice);
    assert!(empty_name.person_label.is_none());
    assert!(empty_name
        .masked_details
        .iter()
        .any(|line| line == "security: WPA"));

    for payload in [
        "WIFI:T:WPA;P:invented-pw;;",
        "WIFI:T:WPA;S:Net;P:pw;P:other;;",
        "WIFI:T:WPA;S:Net;P:pw;broken;;",
        "WIFI:T:WPA;S",
    ] {
        let got = understand(payload.as_bytes());
        assert_eq!(got.kind, QrKind::Wifi, "payload {payload:?}");
        assert!(!got.needs_kind_choice);
        assert!(got.person_label.is_none(), "payload {payload:?}");
        assert!(got.masked_details.is_empty(), "payload {payload:?}");
        assert_eq!(got.marks, Marks::default());
        assert!(got.link.is_none());
        assert!(got.payment.is_none());
        assert!(!format!("{got:?}").contains("invented-pw"));
    }
}

#[test]
fn wifi_prefix_stays_wifi_for_numeric_or_empty_names_and_bad_hidden_field() {
    let secret = "bluecat99-INVENTED";
    let numeric = format!("WIFI:T:WPA;S:12345678;P:{secret};;");
    let got = understand(&numeric);
    assert_eq!(got.kind, QrKind::Wifi);
    assert!(!got.needs_kind_choice);
    assert_eq!(got.person_label, None);
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "security: WPA"));
    assert!(!format!("{got:?}").contains(secret));
    assert!(got.masked_details.iter().all(|line| !line.contains(secret)));

    let empty_name = format!("WIFI:T:WPA;S:;P:{secret};;");
    let got = understand(&empty_name);
    assert_eq!(got.kind, QrKind::Wifi);
    assert!(!got.needs_kind_choice);
    assert_eq!(got.person_label, None);
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "security: WPA"));
    assert!(!format!("{got:?}").contains(secret));

    for hidden in ["H:;;", "H:maybe;;"] {
        let payload = format!("WIFI:T:WPA;S:Sample Home;P:{secret};{hidden}");
        let got = understand(&payload);
        assert_eq!(got.kind, QrKind::Wifi, "payload {payload:?}");
        assert!(!got.needs_kind_choice);
        assert_eq!(got.person_label.as_deref(), Some("Sample Home"));
        assert!(got
            .masked_details
            .iter()
            .any(|line| line == "security: WPA"));
        assert!(got
            .masked_details
            .iter()
            .all(|line| line != "hidden network"));
        assert!(!format!("{got:?}").contains(secret));
    }

    let bare = understand("WIFI:");
    assert_eq!(bare.kind, QrKind::Wifi);
    assert!(!bare.needs_kind_choice);
    assert!(bare.person_label.is_none());
    assert!(bare.masked_details.is_empty());
    assert_eq!(bare.marks, Marks::default());
    assert!(bare.link.is_none());
    assert!(bare.payment.is_none());
}

#[test]
fn signin_code_masks_secret() {
    let secret = "INVENTEDOTPSECRET4242";
    let payload = format!(
        "otpauth://totp/Sample%20Issuer:demo-person-9001?secret={secret}&issuer=Sample%20Issuer&algorithm=SHA1&digits=6&period=30"
    );
    let got = understand(payload.as_bytes());
    assert_eq!(got.kind, QrKind::SignInCode);
    assert!(!got.needs_kind_choice);
    assert_eq!(got.person_label.as_deref(), Some("Sample Issuer"));
    assert_eq!(got.app_label, None);
    assert!(got.masked_details.iter().any(|line| line == "type: totp"));
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "account ending 9001"));
    assert_eq!(got.marks, Marks::default());
    assert!(!format!("{got:?}").contains(secret));
    assert!(got.masked_details.iter().all(|line| !line.contains(secret)));

    let record = got.record(invented_sha('b'), "QR Codes/Sign-in code/sample.png");
    let vault = temp_dir("qr-signin-secret");
    ligpit_lib::qr::write_record(vault.path(), &record).expect("record writes");
    assert_no_secret(secret, &got, &record, vault.path());

    let hotp = understand(format!(
        "otpauth://hotp/demo-person-9001?secret={secret}&counter=1"
    ));
    assert_eq!(hotp.kind, QrKind::SignInCode);
    assert_eq!(hotp.person_label, None);
    assert!(hotp.masked_details.iter().any(|line| line == "type: hotp"));
    assert!(hotp
        .masked_details
        .iter()
        .any(|line| line == "account ending 9001"));

    assert_signin_without_details(b"otpauth://totp/Sample?issuer=Sample");
    assert_signin_without_details(b"otpauth://totp/Sample?secret=");
    assert_signin_without_details(b"otpauth://steam/Sample?secret=abc");
    assert_signin_without_details(b"otpauth://totp/Sample?secret=%ZZ");
}

#[test]
fn otpauth_skips_a_pair_without_equals() {
    let secret = "INVENTEDOTPSECRET7788";
    let payload = format!("otpauth://totp/Acme:ana?secret={secret}&image");
    let got = understand(&payload);
    assert_eq!(got.kind, QrKind::SignInCode);
    assert!(!got.needs_kind_choice);
    assert_eq!(got.person_label.as_deref(), Some("Acme"));
    assert!(got.masked_details.iter().any(|line| line == "type: totp"));
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "account hidden"));
    assert!(!format!("{got:?}").contains(secret));
    assert!(got.masked_details.iter().all(|line| !line.contains(secret)));
}

#[test]
fn otpauth_prefix_stays_signin_without_details_when_unparsed() {
    let secret = "INVENTEDOTPSECRET4455";
    let steam = format!("otpauth://steam/Acme:ana?secret={secret}");
    for payload in [
        "otpauth://totp/Acme:ana",
        "otpauth:not-a-uri",
        steam.as_str(),
    ] {
        assert_signin_without_details(payload.as_bytes());
        let got = understand(payload.as_bytes());
        assert!(!format!("{got:?}").contains(secret));
        assert!(got.masked_details.iter().all(|line| !line.contains(secret)));
    }
}

#[test]
fn secret_type_never_prints_its_value() {
    let secret = Secret::new("INVENTED-SECRET-7788");
    assert_eq!(format!("{secret:?}"), "Secret([hidden])");
    assert!(!format!("{secret:?}").contains("INVENTED-SECRET-7788"));
    assert_eq!(secret.expose(), "INVENTED-SECRET-7788");
}

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------

#[test]
fn link_shows_full_address_and_real_host() {
    let address = "https://example.test/offers?id=7#top";
    let got = understand(address);
    assert_eq!(got.kind, QrKind::Link);
    assert!(!got.needs_kind_choice);
    let link = got.link.as_ref().expect("link preview");
    assert_eq!(link.address, address);
    assert_eq!(link.host, "example.test");
    assert_eq!(link.flags, LinkFlags::default());
    assert_eq!(got.marks, Marks::default());
    assert_eq!(got.person_label, None);
    assert_eq!(got.app_label, None);
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "host: example.test"));
    assert!(got
        .masked_details
        .iter()
        .all(|line| !line.contains("/offers") && !line.contains("?id=7")));

    let record = got.record(invented_sha('c'), "QR Codes/Link/sample.png");
    let json = serde_json::to_string(&record).expect("record JSON");
    assert!(!json.contains("/offers"));
    assert!(!json.contains("?id=7"));
    assert!(json.contains("example.test"));
}

#[test]
fn link_flags_http_user_info_and_lookalikes() {
    let http = understand("http://example.test/path");
    let http = http.link.as_ref().expect("link");
    assert!(http.flags.not_https);
    assert!(!http.flags.user_info_before_host);
    assert!(!http.flags.lookalike_letters);
    assert_eq!(http.host, "example.test");

    let user = understand("https://pay.example.test@evil.test/path");
    let user_link = user.link.as_ref().expect("link");
    assert_eq!(user_link.address, "https://pay.example.test@evil.test/path");
    assert_eq!(user_link.host, "evil.test");
    assert!(user_link.flags.user_info_before_host);
    assert!(!user_link.flags.not_https);
    assert!(!user_link.flags.lookalike_letters);

    let cyrillic = understand("https://ex\u{0430}mple.test/");
    let cyrillic_link = cyrillic.link.as_ref().expect("link");
    assert_eq!(cyrillic.kind, QrKind::Link);
    assert!(cyrillic_link.flags.lookalike_letters);
    assert_eq!(cyrillic_link.address, "https://ex\u{0430}mple.test/");

    let punycode = understand("https://xn--exmple-cua.test/");
    let puny_link = punycode.link.as_ref().expect("link");
    assert!(puny_link.flags.lookalike_letters);

    let uppercase = understand("HTTPS://Example.TEST/Path");
    let uppercase_link = uppercase.link.as_ref().expect("link");
    assert_eq!(uppercase_link.host, "example.test");
    assert!(!uppercase_link.flags.not_https);
    assert_eq!(uppercase_link.address, "HTTPS://Example.TEST/Path");
}

#[test]
fn link_rejects_unsafe_or_non_web_addresses() {
    for payload in [
        "ftp://example.test/file",
        "javascript:alert(1)",
        "mailto:sample@example.test",
        "tel:+10000001234",
        "https:///path",
        "https://",
        "https://exa mple.test/",
        "https://exa\u{200B}mple.test/",
        "https://example.test/\u{0000}",
        "http://user@",
    ] {
        assert_other(payload.as_bytes());
    }
}

// ---------------------------------------------------------------------------
// Contact, ticket/pass and event codes
// ---------------------------------------------------------------------------

#[test]
fn contact_vcard_and_mecard_mask_personal_details() {
    let vcard = "BEGIN:VCARD\nVERSION:3.0\nFN:Sample Person\nORG:Sample Org\nTEL:+10000001234\nEMAIL:sample.person@example.test\nEND:VCARD";
    let got = understand(vcard);
    assert_eq!(got.kind, QrKind::Contact);
    assert!(!got.needs_kind_choice);
    assert_eq!(got.person_label.as_deref(), Some("Sample Person"));
    assert_eq!(got.app_label, None);
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "phone ending 1234"));
    assert!(got
        .masked_details
        .iter()
        .any(|line| line.starts_with("email: ")));
    assert_eq!(got.marks, Marks::default());
    let all_details = got.masked_details.join(" ");
    assert!(!all_details.contains("+10000001234"));
    assert!(!all_details.contains("sample.person@example.test"));
    assert!(!format!("{got:?}").contains("sample.person@example.test"));

    let record = got.record(invented_sha('d'), "QR Codes/Contact/sample.png");
    let json = serde_json::to_string(&record).expect("record JSON");
    assert!(!json.contains("+10000001234"));
    assert!(!json.contains("sample.person@example.test"));

    let mecard = understand("MECARD:N:Sample Person;TEL:+10000001234;;");
    assert_eq!(mecard.kind, QrKind::Contact);
    assert_eq!(mecard.person_label.as_deref(), Some("Sample Person"));
    assert!(mecard
        .masked_details
        .iter()
        .any(|line| line == "phone ending 1234"));

    let zero_width = understand("BEGIN:VCARD\nFN:Sample\u{200B} Person\nEND:VCARD");
    assert_eq!(zero_width.kind, QrKind::Contact);
    assert_eq!(zero_width.person_label.as_deref(), Some("Sample Person"));

    assert_other(b"BEGIN:VCARD\nFN:Sample Person");
    assert_other(b"BEGIN:VCARD\nEND:VCARD");
}

#[test]
fn boarding_pass_shows_route_only_and_hides_booking_codes() {
    let serial = "1234567890";
    let payload = boarding_pass(
        "ABC123",
        "INVENTED/PERSON",
        "YUL",
        "FRA",
        &section_b(serial),
    );
    let got = understand(&payload);
    assert_eq!(got.kind, QrKind::TicketOrPass);
    assert!(!got.needs_kind_choice);
    assert_eq!(got.person_label.as_deref(), Some("YUL-FRA"));
    assert_eq!(got.app_label, None);
    assert!(got.masked_details.is_empty());
    assert_eq!(got.marks, Marks::default());

    let debug = format!("{got:?}");
    let record = got.record(invented_sha('7'), "QR Codes/Ticket or pass/sample.png");
    let json = serde_json::to_string(&record).expect("record JSON");
    let file_name = got.suggested_file_name("png");
    for secret in ["ABC123", serial, "INVENTED/PERSON"] {
        assert!(!debug.contains(secret), "Debug leaked {secret}");
        assert!(!json.contains(secret), "record leaked {secret}");
        assert!(!file_name.contains(secret), "file name leaked {secret}");
    }
    assert_eq!(file_name, "YUL-FRA_QR.png");

    let vault = temp_dir("qr-boarding-pass");
    write_record(vault.path(), &record).expect("record writes");
    assert_no_secret("ABC123", &got, &record, vault.path());
    assert_no_secret(serial, &got, &record, vault.path());
}

#[test]
fn boarding_pass_accepts_empty_and_short_optional_sections() {
    let exact = "M1DELACRUZ/JUAN       EABC123 MNLCEBPR 1845 012Y023A0045 100";
    assert_eq!(exact.len(), 60);
    let got = understand(exact);
    assert_eq!(got.kind, QrKind::TicketOrPass);
    assert_eq!(got.person_label.as_deref(), Some("MNL-CEB"));

    let short_optional = format!("{}02>6", &exact[..58]);
    let short = understand(&short_optional);
    assert_eq!(short.kind, QrKind::TicketOrPass);
    assert_eq!(short.person_label.as_deref(), Some("MNL-CEB"));

    let two_leg =
        "M2DELACRUZ/JUAN       EABC123 MNLCEBPR 1845 012Y023A0045 106>60000ABC123 CEBMNLPR 1846 013Y024B0056 100";
    let multi = understand(two_leg);
    assert_eq!(multi.kind, QrKind::TicketOrPass);
    assert_eq!(multi.person_label.as_deref(), Some("MNL-CEB, CEB-MNL"));

    let later_short =
        "M2DELACRUZ/JUAN       EABC123 MNLCEBPR 1845 012Y023A0045 106>60000ABC123 CEBMNLPR 1846 013Y024B0056 10200";
    let multi_short = understand(later_short);
    assert_eq!(multi_short.kind, QrKind::TicketOrPass);
    assert_eq!(
        multi_short.person_label.as_deref(),
        Some("MNL-CEB, CEB-MNL")
    );
}

#[test]
fn boarding_pass_needs_strict_iata_structure() {
    let valid = boarding_pass("ABC123", "INVENTED/PERSON", "YUL", "FRA", "");
    let mut wrong_format = valid.clone();
    wrong_format.replace_range(0..1, "S");
    let mut wrong_legs = valid.clone();
    wrong_legs.replace_range(1..2, "0");
    let mut two_legs = valid.clone();
    two_legs.replace_range(1..2, "2");
    let mut lower_route = valid.clone();
    lower_route.replace_range(30..33, "yul");
    let mut bad_size = valid.clone();
    let size_pos = valid.len() - 8;
    bad_size.replace_range(size_pos..size_pos + 2, "ZZ");
    let mut wrong_day_zero = valid.clone();
    wrong_day_zero.replace_range(44..47, "000");
    let mut wrong_day_high = valid.clone();
    wrong_day_high.replace_range(44..47, "367");
    let bad_inner_size = "M1DELACRUZ/JUAN       EABC123 MNLCEBPR 1845 012Y023A0045 106>6030X";
    let too_long_optional =
        "M1DELACRUZ/JUAN       EABC123 MNLCEBPR 1845 012Y023A0045 106".to_string();
    let short_one_byte =
        "M1DELACRUZ/JUAN       EABC123 MNLCEBPR 1845 012Y023A0045 101>".to_string();

    for payload in [
        String::new(),
        "M".to_string(),
        "M1".to_string(),
        wrong_format,
        wrong_legs,
        two_legs,
        lower_route,
        bad_size,
        valid[..valid.len() - 3].to_string(),
        wrong_day_zero,
        wrong_day_high,
        bad_inner_size.to_string(),
        too_long_optional,
        short_one_byte,
        "BEGIN:TICKET\nNAME:Sample Show\nEXPIRY:2027-01-31\nEND:TICKET".to_string(),
        "BEGIN:PASS\nNAME:Sample Pass\nEND:PASS".to_string(),
    ] {
        assert_other(payload.as_bytes());
    }
}

#[test]
fn event_reads_summary_location_and_explicit_end() {
    let payload = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:Sample Gathering\nLOCATION:Sample Hall\nDTSTART:2027-02-01T10:00:00Z\nDTEND:2027-02-01T11:00:00Z\nEND:VEVENT\nEND:VCALENDAR";
    let got = understand(payload);
    assert_eq!(got.kind, QrKind::Event);
    assert!(!got.needs_kind_choice);
    assert_eq!(got.person_label.as_deref(), Some("Sample Gathering"));
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "location: Sample Hall"));
    assert_eq!(got.marks.expiry.as_deref(), Some("2027-02-01T11:00:00Z"));
    assert!(!got.marks.looks_single_use);
    assert_eq!(got.marks.fixed_amount, None);

    let ical =
        understand("BEGIN:VEVENT\nSUMMARY:Sample Gathering\nDTEND:20270201T110000Z\nEND:VEVENT");
    assert_eq!(ical.kind, QrKind::Event);
    assert_eq!(ical.marks.expiry.as_deref(), Some("2027-02-01T11:00:00Z"));

    assert_other(b"BEGIN:VEVENT\nSUMMARY:Sample Gathering");
    assert_other(b"BEGIN:VEVENT\nEND:VEVENT");
}

#[test]
fn unsure_payloads_are_other_and_ask_for_kind() {
    for payload in [
        "",
        " ",
        "plain text with no marker",
        "BEGIN:UNKNOWN\nVALUE:1\nEND:UNKNOWN",
        "000201",
        "WIFI",
        "sample@example.test",
    ] {
        assert_other(payload.as_bytes());
    }
    assert_eq!(
        QrKind::ALL
            .iter()
            .map(|kind| kind.as_str())
            .collect::<Vec<_>>(),
        vec![
            "payment",
            "wifi",
            "link",
            "contact",
            "ticket_or_pass",
            "event",
            "sign_in_code",
            "other"
        ]
    );
    assert_eq!(QrKind::Wifi.display_name(), "Wi-Fi");
    assert_eq!(QrKind::TicketOrPass.display_name(), "Ticket or pass");
    assert_eq!(QrKind::SignInCode.display_name(), "Login code");
    assert_eq!(QrKind::Other.display_name(), "Unknown");
}

#[test]
fn kind_display_words_match_the_app_kind_names_for_every_kind() {
    let model_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/features/qr/model.ts");
    let source = fs::read_to_string(&model_path).expect("read the app QR model");
    let start = source
        .find("export const KIND_NAME")
        .expect("KIND_NAME block in the app QR model");
    let rest = &source[start..];
    let open = rest.find('{').expect("KIND_NAME object start");
    let close = rest[open..].find('}').expect("KIND_NAME object end") + open;
    let body = &rest[open + 1..close];

    let mut model: Vec<(String, String)> = Vec::new();
    for line in body.lines() {
        let line = line.trim().trim_end_matches(',');
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let (key, value) = line
            .split_once(':')
            .expect("kind entry has a key and a word");
        let key = key.trim().trim_matches(['\'', '"']).to_string();
        let value = value.trim().trim_matches(['\'', '"']).to_string();
        model.push((key, value));
    }

    assert_eq!(
        model.len(),
        QrKind::ALL.len(),
        "the app model should name every kind once: {model:?}"
    );
    for kind in QrKind::ALL {
        let (_, word) = model
            .iter()
            .find(|(key, _)| key == kind.as_str())
            .unwrap_or_else(|| panic!("the app model is missing kind {}", kind.as_str()));
        assert_eq!(
            kind.display_name(),
            word,
            "Rust display words differ from the app model for {}",
            kind.as_str()
        );
    }
}

// ---------------------------------------------------------------------------
// Suggested file names
// ---------------------------------------------------------------------------

#[test]
fn suggested_file_name_uses_safe_name_rules() {
    assert_eq!(
        suggested_file_name(Some("Ate Joy"), Some("GCash"), "png"),
        "Ate-Joy_GCash_QR.png"
    );
    assert_eq!(
        suggested_file_name(Some("Ate Joy"), None, ".PNG"),
        "Ate-Joy_QR.png"
    );
    assert_eq!(suggested_file_name(None, None, "png"), "QR.png");
    assert_eq!(suggested_file_name(None, None, "../bad"), "QR.png");
    assert_eq!(
        numbered_file_name("Ate-Joy_GCash_QR.png", 2),
        "Ate-Joy_GCash_QR (2).png"
    );

    let got = understand(valid_payment());
    let mut with_app = got.clone();
    assert_eq!(with_app.suggested_file_name("png"), "Ate-Joy_QR.png");
    with_app.app_label = Some("GCash".to_string());
    assert_eq!(with_app.suggested_file_name("png"), "Ate-Joy_GCash_QR.png");

    let unsafe_name = suggested_file_name(
        Some("../CON/\u{200B} Ate: Joy\u{0}"),
        Some("GCash?*"),
        "png",
    );
    assert!(!unsafe_name.contains('/'));
    assert!(!unsafe_name.contains('\\'));
    assert!(!unsafe_name.contains('\0'));
    assert!(!unsafe_name.contains('\u{200B}'));
    assert_eq!(unsafe_name, paths::sanitize_component(&unsafe_name));
    assert!(unsafe_name.ends_with(".png"));

    let long = suggested_file_name(Some(&"A".repeat(500)), Some(&"B".repeat(500)), "png");
    assert!(long.chars().count() <= paths::MAX_COMPONENT_CHARS);
    assert!(long.len() <= paths::MAX_COMPONENT_BYTES);
    assert!(long.ends_with(".png"));
    let second = numbered_file_name(&long, 2);
    assert!(second.ends_with(" (2).png"));
    assert!(second.chars().count() <= paths::MAX_COMPONENT_CHARS);
}

// ---------------------------------------------------------------------------
// Saved records
// ---------------------------------------------------------------------------

#[test]
fn record_roundtrip_uses_vault_qr_path_and_safe_replace() {
    let vault = temp_dir("qr-record-roundtrip");
    let got = understand(valid_payment());
    let sha = invented_sha('e');
    let mut record = got.record(&sha, "QR Codes/Payment/sample.png");
    assert_eq!(record.version, QR_RECORD_VERSION);
    assert_eq!(record.sha256, sha);
    assert_eq!(record.kind, QrKind::Payment);
    assert_eq!(
        qr_dir(vault.path()),
        vault.path().join(".ligpit").join("qr")
    );
    assert_eq!(
        record_path(vault.path(), &sha),
        vault
            .path()
            .join(".ligpit")
            .join("qr")
            .join(format!("{sha}.json"))
    );

    ligpit_lib::qr::write_record(vault.path(), &record).expect("record writes");
    let path = record_path(vault.path(), &sha);
    assert!(path.is_file());
    let read = read_record(vault.path(), &sha)
        .expect("record reads")
        .expect("record exists");
    assert_eq!(read, record);
    let qr_entries: Vec<String> = fs::read_dir(qr_dir(vault.path()))
        .expect("qr dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(qr_entries, vec![format!("{sha}.json")]);

    let value: Value = serde_json::from_slice(&read_file(&path)).expect("valid JSON");
    let keys: std::collections::BTreeSet<&str> = value
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "app_label",
            "kind",
            "last_known_rel_path",
            "masked_details",
            "marks",
            "person_label",
            "sha256",
            "version"
        ]
        .into_iter()
        .collect()
    );
    assert_eq!(value["version"], 1);
    assert_eq!(value["kind"], "payment");
    assert_eq!(value["marks"]["looks_single_use"], true);
    assert_eq!(value["marks"]["fixed_amount"]["amount"], "125.50");
    assert_eq!(value["marks"]["expiry"], Value::Null);

    record.person_label = Some("Ate Joy Edited".to_string());
    ligpit_lib::qr::write_record(vault.path(), &record).expect("record replaces");
    let updated = read_record(vault.path(), &sha)
        .expect("record reads")
        .expect("record exists");
    assert_eq!(updated.person_label.as_deref(), Some("Ate Joy Edited"));
    let names: Vec<String> = fs::read_dir(qr_dir(vault.path()))
        .expect("qr dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(names, vec![format!("{sha}.json")]);
}

#[test]
fn record_strictly_rejects_damaged_and_newer_files() {
    let vault = temp_dir("qr-record-strict");
    let dir = qr_dir(vault.path());
    fs::create_dir_all(&dir).expect("qr dir");
    let sha = invented_sha('f');
    let path = record_path(vault.path(), &sha);

    write_file(&path, b"{not json");
    assert!(matches!(
        read_record(vault.path(), &sha),
        Err(QrStoreError::Corrupt { .. })
    ));

    let missing_field = json!({
        "version": 1,
        "sha256": sha,
        "last_known_rel_path": "QR Codes/Other/sample.png",
        "kind": "other",
        "person_label": null,
        "app_label": null,
        "masked_details": [],
    });
    write_file(
        &path,
        serde_json::to_string(&missing_field).unwrap().as_bytes(),
    );
    assert!(matches!(
        read_record(vault.path(), &sha),
        Err(QrStoreError::Corrupt { .. })
    ));

    let unknown_field = json!({
        "version": 1,
        "sha256": sha,
        "last_known_rel_path": "QR Codes/Other/sample.png",
        "kind": "other",
        "person_label": null,
        "app_label": null,
        "masked_details": [],
        "marks": {"fixed_amount": null, "looks_single_use": false, "expiry": null},
        "unexpected": "value",
    });
    write_file(
        &path,
        serde_json::to_string(&unknown_field).unwrap().as_bytes(),
    );
    assert!(matches!(
        read_record(vault.path(), &sha),
        Err(QrStoreError::Corrupt { .. })
    ));

    let newer = json!({
        "version": 2,
        "sha256": sha,
        "last_known_rel_path": "QR Codes/Other/sample.png",
        "kind": "other",
        "person_label": null,
        "app_label": null,
        "masked_details": [],
        "marks": {"fixed_amount": null, "looks_single_use": false, "expiry": null},
        "new_field": true,
    });
    let newer_bytes = serde_json::to_vec_pretty(&newer).unwrap();
    write_file(&path, &newer_bytes);
    match read_record(vault.path(), &sha) {
        Err(QrStoreError::UnsupportedVersion { version, .. }) => assert_eq!(version, 2),
        other => panic!("expected unsupported version, got {other:?}"),
    }
    let good = understand("plain text").record(&sha, "QR Codes/Other/sample.png");
    match ligpit_lib::qr::write_record(vault.path(), &good) {
        Err(QrStoreError::UnsupportedVersion { version, .. }) => assert_eq!(version, 2),
        other => panic!("expected unsupported version on write, got {other:?}"),
    }
    assert_eq!(
        read_file(&path),
        newer_bytes,
        "newer file must be untouched"
    );

    // Corrupt existing records are never overwritten either.
    write_file(&path, b"{broken");
    assert!(ligpit_lib::qr::write_record(vault.path(), &good).is_err());
    assert_eq!(read_file(&path), b"{broken");

    // Unknown kind string is corruption.
    let unknown_kind = json!({
        "version": 1,
        "sha256": sha,
        "last_known_rel_path": "QR Codes/Other/sample.png",
        "kind": "mystery",
        "person_label": null,
        "app_label": null,
        "masked_details": [],
        "marks": {"fixed_amount": null, "looks_single_use": false, "expiry": null},
    });
    write_file(
        &path,
        serde_json::to_string(&unknown_kind).unwrap().as_bytes(),
    );
    assert!(matches!(
        read_record(vault.path(), &sha),
        Err(QrStoreError::Corrupt { .. })
    ));

    // Invalid fields are rejected before saving or after reading.
    let mut bad_path = good.clone();
    bad_path.last_known_rel_path = "../outside.png".to_string();
    assert!(matches!(
        ligpit_lib::qr::write_record(vault.path(), &bad_path),
        Err(QrStoreError::InvalidPath { .. })
    ));
    let mut hidden_store_path = good.clone();
    hidden_store_path.last_known_rel_path = ".ligpit/qr/sample.png".to_string();
    assert!(matches!(
        ligpit_lib::qr::write_record(vault.path(), &hidden_store_path),
        Err(QrStoreError::InvalidPath { .. })
    ));
    let mut bad_amount = good.clone();
    bad_amount.marks.fixed_amount = Some(FixedAmount {
        amount: "12.3456".to_string(),
        currency: Some("608".to_string()),
    });
    assert!(matches!(
        ligpit_lib::qr::write_record(vault.path(), &bad_amount),
        Err(QrStoreError::InvalidField { .. })
    ));
    let mut bad_currency = good.clone();
    bad_currency.marks.fixed_amount = Some(FixedAmount {
        amount: "12.00".to_string(),
        currency: Some("php".to_string()),
    });
    assert!(matches!(
        ligpit_lib::qr::write_record(vault.path(), &bad_currency),
        Err(QrStoreError::InvalidField { .. })
    ));
    let mut bad_expiry = good.clone();
    bad_expiry.marks.expiry = Some("not-a-date".to_string());
    assert!(matches!(
        ligpit_lib::qr::write_record(vault.path(), &bad_expiry),
        Err(QrStoreError::InvalidField { .. })
    ));
    let mut bad_details = good.clone();
    bad_details.masked_details = vec!["line\nbreak".to_string()];
    assert!(matches!(
        ligpit_lib::qr::write_record(vault.path(), &bad_details),
        Err(QrStoreError::InvalidField { .. })
    ));
    let mut bad_label = good.clone();
    bad_label.person_label = Some("bad\u{200B}label".to_string());
    assert!(matches!(
        ligpit_lib::qr::write_record(vault.path(), &bad_label),
        Err(QrStoreError::InvalidField { .. })
    ));
    let mut bad_version = good.clone();
    bad_version.version = 2;
    assert!(matches!(
        ligpit_lib::qr::write_record(vault.path(), &bad_version),
        Err(QrStoreError::UnsupportedVersion { .. })
    ));
}

#[test]
fn record_errors_never_repeat_values_from_a_changed_record() {
    let secret = "INVENTED-WIFI-PASSWORD-9911";
    let vault = temp_dir("qr-record-error-secret");
    let sha = invented_sha('e');
    let path = record_path(vault.path(), &sha);
    let good = understand("plain text").record(&sha, "QR Codes/Other/sample.png");
    let prefix = format!(
        r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"QR Codes/Other/sample.png""#
    );
    let changed = [
        format!(
            r#"{prefix},"kind":"{secret}","person_label":null,"app_label":null,"masked_details":[],"marks":{{"fixed_amount":null,"looks_single_use":false,"expiry":null}}}}"#
        ),
        format!(
            r#"{prefix},"kind":"other","person_label":null,"app_label":null,"masked_details":"{secret}","marks":{{"fixed_amount":null,"looks_single_use":false,"expiry":null}}}}"#
        ),
        format!(
            r#"{prefix},"kind":"other","person_label":null,"app_label":null,"masked_details":[],"marks":"{secret}"}}"#
        ),
        format!(
            r#"{prefix},"kind":"other","person_label":null,"app_label":null,"masked_details":[],"marks":{{"fixed_amount":"{secret}","looks_single_use":false,"expiry":null}}}}"#
        ),
        format!(
            r#"{prefix},"kind":"other","person_label":null,"app_label":null,"masked_details":[],"marks":{{"fixed_amount":null,"looks_single_use":"{secret}","expiry":null}}}}"#
        ),
    ];
    for bytes in changed {
        write_file(&path, bytes.as_bytes());
        let read_error = read_record(vault.path(), &sha).expect_err("changed record rejected");
        for shown in [format!("{read_error:?}"), read_error.to_string()] {
            assert!(
                !shown.contains(secret),
                "record read error leaked a changed value: {shown}"
            );
        }
        let write_error =
            write_record(vault.path(), &good).expect_err("write refuses changed record");
        for shown in [format!("{write_error:?}"), write_error.to_string()] {
            assert!(
                !shown.contains(secret),
                "record write error leaked a changed value: {shown}"
            );
        }
        assert_eq!(
            read_file(&path),
            bytes.as_bytes(),
            "changed record must stay untouched"
        );
    }
}

#[test]
fn record_rejects_unknown_fields_inside_nested_marks() {
    let vault = temp_dir("qr-record-nested-extra");
    let sha = invented_sha('d');
    let path = record_path(vault.path(), &sha);
    let good = understand("plain text").record(&sha, "QR Codes/Other/sample.png");

    let marks_extra = format!(
        r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"QR Codes/Other/sample.png","kind":"other","person_label":null,"app_label":null,"masked_details":[],"marks":{{"fixed_amount":null,"looks_single_use":false,"expiry":null,"unexpected":"value"}}}}"#
    );
    let fixed_extra = format!(
        r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"QR Codes/Other/sample.png","kind":"other","person_label":null,"app_label":null,"masked_details":[],"marks":{{"fixed_amount":{{"amount":"1.00","currency":null,"unexpected":"value"}},"looks_single_use":false,"expiry":null}}}}"#
    );
    for bytes in [marks_extra.as_bytes(), fixed_extra.as_bytes()] {
        write_file(&path, bytes);
        assert!(
            matches!(
                read_record(vault.path(), &sha),
                Err(QrStoreError::Corrupt { .. })
            ),
            "unknown nested field was accepted: {}",
            String::from_utf8_lossy(bytes)
        );
        assert!(matches!(
            write_record(vault.path(), &good),
            Err(QrStoreError::Corrupt { .. })
        ));
        assert_eq!(
            read_file(&path),
            bytes,
            "nested unknown-field record must stay untouched"
        );
    }
}

#[test]
fn record_huge_input_is_bounded_and_rejected() {
    let vault = temp_dir("qr-record-huge");
    let sha = invented_sha('f');
    let path = record_path(vault.path(), &sha);
    let good = understand("plain text").record(&sha, "QR Codes/Other/sample.png");

    let nested = format!("{}1{}", "[".repeat(20_000), "]".repeat(20_000));
    assert!(nested.len() as u64 <= MAX_QR_RECORD_BYTES);
    write_file(&path, nested.as_bytes());
    assert!(matches!(
        read_record(vault.path(), &sha),
        Err(QrStoreError::Corrupt { .. })
    ));
    assert!(matches!(
        write_record(vault.path(), &good),
        Err(QrStoreError::Corrupt { .. })
    ));
    assert_eq!(read_file(&path), nested.as_bytes());
    fs::remove_file(&path).expect("remove nested record");

    let mut huge_label = good.clone();
    huge_label.person_label = Some("A".repeat(MAX_QR_RECORD_BYTES as usize));
    assert!(matches!(
        write_record(vault.path(), &huge_label),
        Err(QrStoreError::InvalidField { .. })
    ));

    let mut huge_details = good.clone();
    huge_details.masked_details = vec!["detail".to_string(); 1_000];
    assert!(matches!(
        write_record(vault.path(), &huge_details),
        Err(QrStoreError::InvalidField { .. })
    ));

    let mut huge_path = good.clone();
    huge_path.last_known_rel_path = format!(
        "QR Codes/Other/{}.png",
        "a".repeat(MAX_QR_RECORD_BYTES as usize)
    );
    assert!(matches!(
        write_record(vault.path(), &huge_path),
        Err(QrStoreError::TooLarge { .. })
    ));
    assert!(!path.exists(), "failed huge writes must not leave a record");
}

#[test]
fn record_broken_utf8_is_rejected_and_untouched() {
    let vault = temp_dir("qr-record-broken-utf8");
    let sha = invented_sha('1');
    let path = record_path(vault.path(), &sha);
    let good = understand("plain text").record(&sha, "QR Codes/Other/sample.png");

    let mut broken = format!(
        r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"QR Codes/Other/sample.png","kind":"other","person_label":""#
    )
    .into_bytes();
    broken.extend_from_slice(&[0xff, 0xfe, 0xc3, 0x28]);
    broken.extend_from_slice(
        br#"","app_label":null,"masked_details":[],"marks":{"fixed_amount":null,"looks_single_use":false,"expiry":null}}"#,
    );
    assert!(broken.len() as u64 <= MAX_QR_RECORD_BYTES);
    write_file(&path, &broken);
    assert!(matches!(
        read_record(vault.path(), &sha),
        Err(QrStoreError::Corrupt { .. })
    ));
    assert!(matches!(
        write_record(vault.path(), &good),
        Err(QrStoreError::Corrupt { .. })
    ));
    assert_eq!(read_file(&path), broken);

    let raw = [0xff, 0x00, b'{', b'}'];
    write_file(&path, &raw);
    assert!(matches!(
        read_record(vault.path(), &sha),
        Err(QrStoreError::Corrupt { .. })
    ));
}

#[test]
fn record_link_in_place_is_refused_for_read_and_write() {
    let vault = temp_dir("qr-record-link-place");
    let sha = invented_sha('2');
    let path = record_path(vault.path(), &sha);
    let outside = temp_dir("qr-record-link-target");
    let target = outside.path().join("target.json");
    let good = understand("plain text").record(&sha, "QR Codes/Other/sample.png");
    write_record(vault.path(), &good).expect("record writes");
    fs::remove_file(&path).expect("remove record");
    write_file(&target, b"{\"sentinel\":true}");
    if make_file_symlink(&target, &path).is_ok() {
        assert!(matches!(
            read_record(vault.path(), &sha),
            Err(QrStoreError::Link { .. })
        ));
        assert!(matches!(
            write_record(vault.path(), &good),
            Err(QrStoreError::Link { .. })
        ));
        assert_eq!(read_file(&target), b"{\"sentinel\":true}");
        assert_eq!(read_file(&path), b"{\"sentinel\":true}");
    }
}

#[test]
fn record_rejects_repeated_json_fields() {
    let vault = temp_dir("qr-record-repeated");
    let sha = invented_sha('c');
    let path = record_path(vault.path(), &sha);
    let good = understand("plain text").record(&sha, "QR Codes/Other/sample.png");

    let top = format!(
        r#"{{"version":1,"version":1,"sha256":"{sha}","last_known_rel_path":"QR Codes/Other/sample.png","kind":"other","person_label":null,"app_label":null,"masked_details":[],"marks":{{"fixed_amount":null,"looks_single_use":false,"expiry":null}}}}"#
    );
    let nested = format!(
        r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"QR Codes/Other/sample.png","kind":"other","person_label":null,"app_label":null,"masked_details":[],"marks":{{"fixed_amount":null,"looks_single_use":false,"looks_single_use":true,"expiry":null}}}}"#
    );
    let fixed = format!(
        r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"QR Codes/Other/sample.png","kind":"other","person_label":null,"app_label":null,"masked_details":[],"marks":{{"fixed_amount":{{"amount":"1.00","amount":"2.00","currency":null}},"looks_single_use":false,"expiry":null}}}}"#
    );
    for bytes in [top.as_bytes(), nested.as_bytes(), fixed.as_bytes()] {
        write_file(&path, bytes);
        assert!(
            matches!(
                read_record(vault.path(), &sha),
                Err(QrStoreError::Corrupt { .. })
            ),
            "repeated field was accepted: {}",
            String::from_utf8_lossy(bytes)
        );
        assert!(matches!(
            write_record(vault.path(), &good),
            Err(QrStoreError::Corrupt { .. })
        ));
        assert_eq!(
            read_file(&path),
            bytes,
            "repeated-field record must stay untouched"
        );
    }
}

#[test]
fn record_reading_checks_hash_size_links_and_errors() {
    let vault = temp_dir("qr-record-errors");
    let sha = invented_sha('a');
    let path = record_path(vault.path(), &sha);

    assert!(matches!(
        read_record(vault.path(), "../escape"),
        Err(QrStoreError::InvalidHash)
    ));
    assert!(matches!(
        read_record(vault.path(), &sha.to_uppercase()),
        Err(QrStoreError::InvalidHash)
    ));
    assert!(matches!(
        write_record(
            vault.path(),
            &understand("plain text").record("../escape", "QR Codes/Other/x.png")
        ),
        Err(QrStoreError::InvalidHash)
    ));

    let got = understand(valid_payment());
    let record = got.record(&sha, "QR Codes/Payment/sample.png");
    ligpit_lib::qr::write_record(vault.path(), &record).expect("record writes");
    let mut other = record.clone();
    other.sha256 = invented_sha('b');
    let mismatched = serde_json::to_vec_pretty(&other).expect("json");
    write_file(&path, &mismatched);
    assert!(matches!(
        read_record(vault.path(), &sha),
        Err(QrStoreError::HashMismatch { .. })
    ));

    fs::remove_file(&path).expect("remove record");
    write_file(&path, &vec![b' '; MAX_QR_RECORD_BYTES as usize + 1]);
    assert!(matches!(
        read_record(vault.path(), &sha),
        Err(QrStoreError::TooLarge { .. })
    ));
    assert!(matches!(
        write_record(vault.path(), &record),
        Err(QrStoreError::TooLarge { .. })
    ));
    // The oversized file certainly blocks a safe replace, so restore cleanly.
    fs::remove_file(&path).expect("remove oversized");

    let outside = temp_dir("qr-record-outside");
    let link_dir = vault.path().join(".ligpit").join("qr");
    if link_dir.exists() {
        fs::remove_dir_all(&link_dir).expect("remove qr dir");
    }
    if make_dir_link(outside.path(), &link_dir).is_ok() {
        assert!(matches!(
            read_record(vault.path(), &sha),
            Err(QrStoreError::Link { .. })
        ));
        assert!(matches!(
            write_record(vault.path(), &record),
            Err(QrStoreError::Link { .. })
        ));
    }

    let vault2 = temp_dir("qr-record-file-link");
    ligpit_lib::qr::write_record(vault2.path(), &record).expect("record writes");
    let real_path = record_path(vault2.path(), &sha);
    let target = outside.path().join("target.json");
    write_file(&target, b"{}");
    fs::remove_file(&real_path).expect("remove record");
    if make_file_symlink(&target, &real_path).is_ok() {
        assert!(matches!(
            read_record(vault2.path(), &sha),
            Err(QrStoreError::Link { .. })
        ));
    }
}

#[test]
fn secrets_never_appear_in_any_saved_output() {
    let vault = temp_dir("qr-all-secrets");
    let wifi_secret = "INVENTED-WIFI-PASSWORD-5533";
    let otp_secret = "INVENTEDOTPSECRET9911";
    let account = "INVENTED-ACCOUNT-STRING-7788";

    let wifi = understand(format!("WIFI:S:Sample Home;T:WPA;P:{wifi_secret};;"));
    let wifi_record = wifi.record(invented_sha('1'), "QR Codes/Wi-Fi/sample.png");
    ligpit_lib::qr::write_record(vault.path(), &wifi_record).expect("wifi record writes");
    assert_no_secret(wifi_secret, &wifi, &wifi_record, vault.path());

    let signin = understand(format!(
        "otpauth://totp/Sample:demo-person-9001?secret={otp_secret}&issuer=Sample"
    ));
    let signin_record = signin.record(invented_sha('2'), "QR Codes/Sign-in code/sample.png");
    ligpit_lib::qr::write_record(vault.path(), &signin_record).expect("signin record writes");
    assert_no_secret(otp_secret, &signin, &signin_record, vault.path());

    let mut body = String::new();
    append_object(&mut body, "00", "01");
    append_object(&mut body, "02", account);
    append_object(&mut body, "52", "5999");
    append_object(&mut body, "53", "608");
    append_object(&mut body, "58", "PH");
    append_object(&mut body, "59", "Ate Joy");
    append_object(&mut body, "60", "Quezon City");
    let payment = understand(sign_body(&body));
    let payment_record = payment.record(invented_sha('3'), "QR Codes/Payment/sample.png");
    ligpit_lib::qr::write_record(vault.path(), &payment_record).expect("payment record writes");
    assert_no_secret(account, &payment, &payment_record, vault.path());
    assert_eq!(
        payment_record
            .masked_details
            .iter()
            .filter(|line| line.starts_with("account ending "))
            .cloned()
            .collect::<Vec<_>>(),
        vec!["account ending 7788"]
    );

    // A damaged record containing a secret in an unexpected position still
    // produces an error that does not print the secret value.
    let damaged = json!({
        "version": 1,
        "sha256": invented_sha('4'),
        "last_known_rel_path": "QR Codes/Other/x.png",
        "kind": "other",
        "person_label": null,
        "app_label": null,
        "masked_details": [],
        "marks": {"fixed_amount": null, "looks_single_use": false, "expiry": null},
        "unexpected": wifi_secret,
    });
    let damaged_path = record_path(vault.path(), &invented_sha('4'));
    write_file(
        &damaged_path,
        serde_json::to_string(&damaged).expect("json").as_bytes(),
    );
    let error = read_record(vault.path(), &invented_sha('4')).expect_err("damaged is rejected");
    assert!(!format!("{error:?}").contains(wifi_secret));
    assert!(!error.to_string().contains(wifi_secret));
}

// ---------------------------------------------------------------------------
// Hostile input
// ---------------------------------------------------------------------------

#[test]
fn hostile_input_is_bounded_and_never_panics() {
    let cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![0xff, 0xfe, 0x80],
        b"WIFI:S:Sample;P:secret\xff;;".to_vec(),
        vec![b'A'; MAX_PAYLOAD_BYTES * 20],
        b"\x00\x01\x02\x03\x04".to_vec(),
        "text\u{200B}\u{200C}\u{202E}\u{FEFF}text"
            .as_bytes()
            .to_vec(),
        format!("WIFI:{}", "S:Sample;".repeat(5000)).into_bytes(),
        format!("BEGIN:VCARD\n{}END:VCARD", "FN:A\n".repeat(4000)).into_bytes(),
        format!("BEGIN:TICKET\n{}END:TICKET", "NAME:A\n".repeat(4000)).into_bytes(),
        format!("0002{}", "99".repeat(2000)).into_bytes(),
        format!("https://{}", "a.".repeat(30000)).into_bytes(),
        format!("otpauth://totp/Sample?{}", "x=1&".repeat(10000)).into_bytes(),
        // Nested templates in a merchant template and additional data.
        {
            let mut body = String::new();
            append_object(&mut body, "00", "01");
            append_object(&mut body, "26", &tlv("00", "COM.EXAMPLE"));
            append_object(&mut body, "52", "5999");
            append_object(&mut body, "53", "608");
            append_object(&mut body, "58", "PH");
            append_object(&mut body, "62", &tlv("62", &tlv("01", "INVENTED")));
            sign_body(&body).into_bytes()
        },
        // Wrong lengths for a TLV.
        b"0002016304".to_vec(),
        b"00020199".to_vec(),
        b"0002012602A".to_vec(),
        b"00020126XX".to_vec(),
    ];

    for payload in &cases {
        let started = Instant::now();
        let result = std::panic::catch_unwind(|| understand(payload));
        assert!(result.is_ok(), "understand must never panic");
        let got = result.expect("no panic");
        assert!(got.needs_kind_choice || got.kind != QrKind::Other);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "hostile payload took too long: {:?}",
            started.elapsed()
        );
    }

    // A payload just under the cap with millions of repeated characters must
    // still finish in bounded time and memory.
    let repeated = format!("A{}", "1".repeat(MAX_PAYLOAD_BYTES - 1));
    let started = Instant::now();
    let got = understand(&repeated);
    assert_eq!(got.kind, QrKind::Other);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(
        understand(vec![7u8; MAX_PAYLOAD_BYTES * 100]).kind,
        QrKind::Other
    );

    // A valid payment with nested template data still parses without reading
    // past its bounds.
    let mut nested_body = String::new();
    append_object(&mut nested_body, "00", "01");
    append_object(&mut nested_body, "26", &tlv("00", "COM.EXAMPLE"));
    append_object(&mut nested_body, "52", "5999");
    append_object(&mut nested_body, "53", "608");
    append_object(&mut nested_body, "58", "PH");
    append_object(&mut nested_body, "62", &tlv("01", "REF-INVENTED"));
    let nested = understand(sign_body(&nested_body));
    assert_eq!(nested.kind, QrKind::Payment);
    assert!(nested.payment.is_some());
}

#[test]
fn all_eight_kinds_are_reachable() {
    let kinds = [
        understand(valid_payment()).kind,
        understand("WIFI:T:WPA;S:Sample Home;P:pw;;").kind,
        understand("https://example.test/").kind,
        understand("BEGIN:VCARD\nFN:Sample Person\nEND:VCARD").kind,
        understand(boarding_pass("ABC123", "INVENTED/PERSON", "YUL", "FRA", "")).kind,
        understand("BEGIN:VEVENT\nSUMMARY:Sample Gathering\nEND:VEVENT").kind,
        understand("otpauth://totp/Sample?secret=INVENTED4242").kind,
        understand("plain text").kind,
    ];
    assert_eq!(
        kinds,
        [
            QrKind::Payment,
            QrKind::Wifi,
            QrKind::Link,
            QrKind::Contact,
            QrKind::TicketOrPass,
            QrKind::Event,
            QrKind::SignInCode,
            QrKind::Other,
        ]
    );
    assert_eq!(QrKind::ALL.len(), 8);
}

// Keep PaymentSummary and other public result types covered in compile checks.
#[test]
fn public_result_types_are_plain_and_constructible() {
    let marks = Marks {
        fixed_amount: Some(FixedAmount {
            amount: "1.00".to_string(),
            currency: Some("PHP".to_string()),
        }),
        looks_single_use: false,
        expiry: None,
    };
    let summary = PaymentSummary {
        name: Some("Ate Joy".to_string()),
        city: Some("Manila".to_string()),
        country: Some("PH".to_string()),
        currency: Some("608".to_string()),
        fixed_amount: marks.fixed_amount.clone(),
        masked_accounts: vec!["account ending 4242".to_string()],
    };
    assert_eq!(summary.name.as_deref(), Some("Ate Joy"));
    let record = QrRecord {
        version: QR_RECORD_VERSION,
        sha256: invented_sha('9'),
        last_known_rel_path: "QR Codes/Payment/sample.png".to_string(),
        kind: QrKind::Payment,
        person_label: Some("Ate Joy".to_string()),
        app_label: None,
        masked_details: vec!["country: PH".to_string()],
        marks,
        contains_sign_in_code: Some(false),
    };
    assert_eq!(record.kind.as_str(), "payment");
}

// ---------------------------------------------------------------------------
// Review-driven safety and compatibility tests
// ---------------------------------------------------------------------------

#[test]
fn links_refuse_backslash_and_ambiguous_host_forms() {
    for payload in [
        "https://evil.example\\@good.example/",
        "https://evil.example\\good.example/",
        "https://example%2eevil.test/",
        "https://example%2Eevil.test/",
        "https://example\u{3002}test/",
        "https://example\u{ff0e}test/",
        "https://evil.example\u{ff0f}good.example/",
        "https:///host",
        "https:////host",
        "https://2130706433/",
        "https://0x7f000001/",
        "https://127.1/",
        "https://0177.0.0.1/",
        "https://0x7f.0.0.1/",
        "https://257.1.1.1/",
    ] {
        assert_other(payload.as_bytes());
    }
    let canonical = understand("https://192.0.2.1/path");
    assert_eq!(canonical.kind, QrKind::Link);
    assert_eq!(canonical.link.as_ref().expect("link").host, "192.0.2.1");
}

#[test]
fn labels_never_use_unmasked_accounts_or_numbers() {
    let email = "sample.person@example.test";
    let otp = understand(format!("otpauth://totp/{email}?secret=INVENTEDOTP4242"));
    assert_eq!(otp.kind, QrKind::SignInCode);
    assert_eq!(otp.person_label, None);
    assert!(otp.masked_details.iter().all(|line| !line.contains(email)));
    assert!(!format!("{otp:?}").contains(email));
    let otp_record = otp.record(invented_sha('a'), "QR Codes/Sign-in code/sample.png");
    let otp_json = serde_json::to_string(&otp_record).expect("record JSON");
    assert!(!otp_json.contains(email));
    assert!(!otp.suggested_file_name("png").contains("sample"));

    let phone = "+10000001234";
    let issuer_phone = understand(format!(
        "otpauth://totp/Sample:{phone}?secret=INVENTEDOTP4242&issuer={phone}"
    ));
    assert_eq!(issuer_phone.kind, QrKind::SignInCode);
    assert!(!format!("{issuer_phone:?}").contains(phone));
    assert!(issuer_phone
        .masked_details
        .iter()
        .all(|line| !line.contains(phone)));

    let mut body = String::new();
    append_object(&mut body, "00", "01");
    append_object(&mut body, "02", "ACCT-INVENTED-9001");
    append_object(&mut body, "52", "5999");
    append_object(&mut body, "53", "608");
    append_object(&mut body, "58", "PH");
    append_object(&mut body, "59", "Ate Joy +10000001234");
    append_object(&mut body, "60", "Quezon City");
    let payment = understand(sign_body(&body));
    assert_eq!(payment.kind, QrKind::Payment);
    let label = payment.person_label.as_deref().expect("payment label");
    assert!(
        !label.contains(phone),
        "payment label leaked phone: {label}"
    );
    assert_eq!(label, "Ate Joy");
    assert_eq!(payment.suggested_file_name("png"), "Ate-Joy_QR.png");
    assert_eq!(
        payment.payment.as_ref().expect("summary").name.as_deref(),
        Some(label)
    );
    let record = payment.record(invented_sha('b'), "QR Codes/Payment/sample.png");
    let json = serde_json::to_string(&record).expect("record JSON");
    assert!(!json.contains(phone));
    assert!(!format!("{payment:?}").contains(phone));
    assert!(!payment.suggested_file_name("png").contains("1000000"));

    let card = "4111111111111111";
    let mut card_body = String::new();
    append_object(&mut card_body, "00", "01");
    append_object(&mut card_body, "02", "ACCT-INVENTED-9001");
    append_object(&mut card_body, "52", "5999");
    append_object(&mut card_body, "53", "608");
    append_object(&mut card_body, "58", "PH");
    append_object(&mut card_body, "59", "Ate 4111111111111111");
    append_object(&mut card_body, "60", "Quezon City");
    let card_payment = understand(sign_body(&card_body));
    assert_eq!(card_payment.kind, QrKind::Payment);
    assert!(!format!("{card_payment:?}").contains(card));
    assert_eq!(card_payment.person_label.as_deref(), Some("Ate"));

    let contact = understand("BEGIN:VCARD\nFN:Sample Person +10000001234\nEND:VCARD");
    assert_eq!(contact.kind, QrKind::Contact);
    assert!(!format!("{contact:?}").contains(phone));
    assert_eq!(contact.person_label.as_deref(), Some("Sample Person"));
}

#[test]
fn wifi_security_shows_known_words_and_accepts_missing_t_and_long_keys() {
    let leak = "actual-password-in-T";
    let got = understand(format!("WIFI:S:Sample;T:{leak};P:other-secret;;"));
    assert_eq!(got.kind, QrKind::Wifi);
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "security: other"));
    assert!(!format!("{got:?}").contains(leak));
    assert!(got.masked_details.iter().all(|line| !line.contains(leak)));

    for (t, expected) in [
        ("WPA", "WPA"),
        ("wpa2", "WPA2"),
        ("WPA3", "WPA3"),
        ("WEP", "WEP"),
        ("nopass", "none"),
        ("none", "none"),
        ("SAE", "WPA3"),
        ("some-secret", "other"),
    ] {
        let payload = format!("WIFI:S:Sample;T:{t};P:invented-pw;;");
        let got = understand(payload);
        assert_eq!(got.kind, QrKind::Wifi, "T={t}");
        let expected_line = format!("security: {expected}");
        assert!(
            got.masked_details.iter().any(|line| line == &expected_line),
            "T={t} details={:?}",
            got.masked_details
        );
    }

    let open = understand("WIFI:S:Sample Open;;");
    assert_eq!(open.kind, QrKind::Wifi);
    assert_eq!(open.person_label.as_deref(), Some("Sample Open"));
    assert!(open
        .masked_details
        .iter()
        .any(|line| line == "security: none"));

    let no_semicolon = understand("WIFI:T:WPA;S:Sample;P:secret-no-semicolon");
    assert_eq!(no_semicolon.kind, QrKind::Wifi);
    assert!(no_semicolon
        .masked_details
        .iter()
        .any(|line| line == "security: WPA"));
    assert!(!format!("{no_semicolon:?}").contains("secret-no-semicolon"));

    let open_no_semicolon = understand("WIFI:S:Sample Open");
    assert_eq!(open_no_semicolon.kind, QrKind::Wifi);
    assert!(open_no_semicolon
        .masked_details
        .iter()
        .any(|line| line == "security: none"));

    let company = understand(
        "WIFI:T:WPA2;S:Company Net;P:company-secret;E:secret-identity;A:anon-id;I:user-id;PH2:MSCHAPV2;R:1;;",
    );
    assert_eq!(company.kind, QrKind::Wifi);
    assert!(company
        .masked_details
        .iter()
        .any(|line| line == "security: WPA2"));
    let company_debug = format!("{company:?}");
    for secret in ["company-secret", "secret-identity", "anon-id", "user-id"] {
        assert!(!company_debug.contains(secret));
    }
}

#[test]
fn free_text_keeps_only_host_when_it_contains_a_web_address() {
    let secret = "url-path-secret-88";
    let event = understand(format!(
        "BEGIN:VEVENT\nSUMMARY:Sample Gathering\nLOCATION:Join https://meet.example.test/room/7?pwd={secret}\nEND:VEVENT"
    ));
    assert_eq!(event.kind, QrKind::Event);
    let debug = format!("{event:?}");
    assert!(debug.contains("meet.example.test"));
    for forbidden in [secret, "/room/7", "pwd="] {
        assert!(!debug.contains(forbidden), "event leaked {forbidden}");
    }
    assert!(event
        .masked_details
        .iter()
        .any(|line| line == "location: Join meet.example.test"));

    let contact = understand(format!(
        "BEGIN:VCARD\nFN:Sample Person\nORG:Sample Org https://portal.example.test/org?token={secret}\nEND:VCARD"
    ));
    assert_eq!(contact.kind, QrKind::Contact);
    let contact_debug = format!("{contact:?}");
    assert!(contact_debug.contains("portal.example.test"));
    assert!(!contact_debug.contains(secret));
    assert!(!contact_debug.contains("/org"));

    let mut body = String::new();
    append_object(&mut body, "00", "01");
    append_object(&mut body, "02", "ACCT-INVENTED-9001");
    append_object(&mut body, "52", "5999");
    append_object(&mut body, "53", "608");
    append_object(&mut body, "58", "PH");
    append_object(&mut body, "59", "Ate https://x.test/p");
    append_object(&mut body, "60", "Quezon City");
    let payment = understand(sign_body(&body));
    assert_eq!(payment.kind, QrKind::Payment);
    assert_eq!(payment.person_label.as_deref(), Some("Ate x.test"));
}

#[test]
fn debug_hides_link_path_and_query() {
    let payload = "https://example.test/private/join?token=SECRET-TOKEN-99#frag";
    let got = understand(payload);
    assert_eq!(got.kind, QrKind::Link);
    let link = got.link.as_ref().expect("link");
    assert_eq!(link.address, payload);
    let debug_understanding = format!("{got:?}");
    let debug_link = format!("{link:?}");
    for debug in [&debug_understanding, &debug_link] {
        assert!(debug.contains("example.test"));
        for forbidden in ["private", "join", "token", "SECRET-TOKEN-99", "frag"] {
            assert!(
                !debug.contains(forbidden),
                "Debug leaked {forbidden}: {debug}"
            );
        }
    }

    let with_user = understand("https://inventedname:SECRETPW@example.test/private");
    let debug = format!("{with_user:?}");
    assert!(debug.contains("example.test"));
    assert!(!debug.contains("SECRETPW"));
    assert!(!debug.contains("inventedname"));
}

#[test]
fn otpauth_migration_is_signin_code_without_details() {
    let secret = "INVENTEDMIGRATIONSECRET99";
    let payload = format!("otpauth-migration://offline?data={secret}");
    let got = understand(&payload);
    assert_eq!(got.kind, QrKind::SignInCode);
    assert!(!got.needs_kind_choice);
    assert_eq!(got.person_label, None);
    assert_eq!(got.app_label, None);
    assert!(got.masked_details.is_empty());
    assert_eq!(got.marks, Marks::default());
    assert!(got.link.is_none());
    assert!(got.payment.is_none());
    assert!(!format!("{got:?}").contains(secret));
    assert!(!got.suggested_file_name("png").contains(secret));
    let record = got.record(invented_sha('c'), "QR Codes/Sign-in code/migration.png");
    let vault = temp_dir("qr-migration");
    write_record(vault.path(), &record).expect("record writes");
    assert_no_secret(secret, &got, &record, vault.path());
}

#[test]
fn payment_accepts_language_and_unreserved_templates() {
    let language = format!(
        "{}{}{}",
        tlv("00", "en"),
        tlv("01", "Ate Joy Local"),
        tlv("02", "Lungsod")
    );
    let unreserved = format!(
        "{}{}",
        tlv("00", "com.example.extra"),
        tlv("01", "ignored-unreserved")
    );
    let mut body = String::new();
    append_object(&mut body, "00", "01");
    append_object(&mut body, "01", "11");
    append_object(&mut body, "02", "ACCT-INVENTED-9001");
    append_object(
        &mut body,
        "26",
        &nested_template("com.example.pay", &tlv("01", "ACCT-OTHER-4242")),
    );
    append_object(&mut body, "52", "5999");
    append_object(&mut body, "53", "608");
    append_object(&mut body, "58", "PH");
    append_object(&mut body, "59", "Ate Joy");
    append_object(&mut body, "60", "Quezon City");
    append_object(&mut body, "64", &language);
    append_object(&mut body, "80", &unreserved);
    append_object(&mut body, "91", &unreserved);
    append_object(&mut body, "99", &unreserved);
    let got = understand(sign_body(&body));
    assert_eq!(got.kind, QrKind::Payment);
    assert_eq!(got.person_label.as_deref(), Some("Ate Joy"));
    assert_eq!(
        got.payment.as_ref().expect("summary").currency.as_deref(),
        Some("PHP")
    );
    let debug = format!("{got:?}");
    for ignored in [
        "Ate Joy Local",
        "Lungsod",
        "com.example.extra",
        "ignored-unreserved",
        "ACCT-OTHER-4242",
    ] {
        assert!(
            !debug.contains(ignored),
            "payment leaked ignored text {ignored}"
        );
    }
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "account ending 9001"));
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "account hidden"));

    let make_invalid = |id: &str, value: &str| {
        let mut body = String::new();
        append_object(&mut body, "00", "01");
        append_object(&mut body, "02", "ACCT-INVENTED-9001");
        append_object(&mut body, "52", "5999");
        append_object(&mut body, "53", "608");
        append_object(&mut body, "58", "PH");
        append_object(&mut body, id, value);
        sign_body(&body)
    };
    let invalid_values = [
        ("64", tlv("01", "Missing Language")),
        ("64", tlv("00", "en")),
        ("64", format!("{}{}", tlv("00", "eng"), tlv("01", "Alt"))),
        (
            "64",
            format!(
                "{}{}{}",
                tlv("00", "en"),
                tlv("01", "Alt"),
                tlv("03", "rfu")
            ),
        ),
        ("64", "0099".to_string()),
        ("80", tlv("01", "missing guid")),
        ("80", "0099".to_string()),
        (
            "80",
            format!(
                "{}{}",
                tlv("00", "com.example.one"),
                tlv("00", "com.example.two")
            ),
        ),
        ("80", tlv("00", &"a".repeat(33))),
        ("65", "rfu".to_string()),
    ];
    for (id, value) in invalid_values {
        assert_other(make_invalid(id, &value).as_bytes());
    }

    let mut missing_guid = String::new();
    append_object(&mut missing_guid, "00", "01");
    append_object(&mut missing_guid, "02", "ACCT-INVENTED-9001");
    append_object(&mut missing_guid, "26", &tlv("01", "UNKNOWN-ACCOUNT"));
    append_object(&mut missing_guid, "52", "5999");
    append_object(&mut missing_guid, "53", "608");
    append_object(&mut missing_guid, "58", "PH");
    assert_other(sign_body(&missing_guid).as_bytes());

    let mut duplicate_guid = String::new();
    append_object(&mut duplicate_guid, "00", "01");
    append_object(&mut duplicate_guid, "02", "ACCT-INVENTED-9001");
    append_object(
        &mut duplicate_guid,
        "26",
        &nested_template(
            "com.example.one",
            &format!("{}{}", tlv("00", "com.example.two"), tlv("01", "x")),
        ),
    );
    append_object(&mut duplicate_guid, "52", "5999");
    append_object(&mut duplicate_guid, "53", "608");
    append_object(&mut duplicate_guid, "58", "PH");
    assert_other(sign_body(&duplicate_guid).as_bytes());
}

#[test]
fn payment_accepts_three_decimals_and_trailing_point_but_not_zero() {
    let make = |amount: &str, currency: &str| {
        let mut body = String::new();
        append_object(&mut body, "00", "01");
        append_object(&mut body, "02", "ACCT-INVENTED-9001");
        append_object(&mut body, "52", "5999");
        append_object(&mut body, "53", currency);
        append_object(&mut body, "54", amount);
        append_object(&mut body, "58", "PH");
        sign_body(&body)
    };
    let kwd = understand(make("12.345", "414"));
    assert_eq!(kwd.kind, QrKind::Payment);
    assert_eq!(
        kwd.marks.fixed_amount,
        Some(FixedAmount {
            amount: "12.345".to_string(),
            currency: Some("KWD".to_string()),
        })
    );
    let trailing = understand(make("98.", "392"));
    assert_eq!(trailing.kind, QrKind::Payment);
    assert_eq!(
        trailing.marks.fixed_amount,
        Some(FixedAmount {
            amount: "98.".to_string(),
            currency: Some("JPY".to_string()),
        })
    );
    for bad in ["0", "0.00", "0.", "12.3456", "98,73", "3 705", ".5"] {
        assert_other(make(bad, "608").as_bytes());
    }
}

#[test]
fn payment_masks_nested_template_account_only_when_known() {
    let secret = "ACCOUNT-SECRET-0000";
    let template = nested_template(
        "com.example.pay",
        &format!("{}{}", tlv("01", "UNRELATED-FIELD"), tlv("02", secret)),
    );
    let mut body = String::new();
    append_object(&mut body, "00", "01");
    append_object(&mut body, "26", &template);
    append_object(&mut body, "52", "5999");
    append_object(&mut body, "53", "608");
    append_object(&mut body, "58", "PH");
    append_object(&mut body, "59", "Ate Joy");
    append_object(&mut body, "60", "Quezon City");
    let got = understand(sign_body(&body));
    assert_eq!(got.kind, QrKind::Payment);
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "account hidden"));
    assert!(got
        .masked_details
        .iter()
        .all(|line| !line.starts_with("account ending")));
    assert!(got.masked_details.iter().all(|line| !line.contains("0000")));
    let debug = format!("{got:?}");
    assert!(!debug.contains(secret));
    let record = got.record(invented_sha('d'), "QR Codes/Payment/sample.png");
    assert!(!serde_json::to_string(&record)
        .expect("record JSON")
        .contains(secret));

    let mut primitive_body = String::new();
    append_object(&mut primitive_body, "00", "01");
    append_object(&mut primitive_body, "02", "ACCT-INVENTED-4321");
    append_object(&mut primitive_body, "52", "5999");
    append_object(&mut primitive_body, "53", "608");
    append_object(&mut primitive_body, "58", "PH");
    let primitive = understand(sign_body(&primitive_body));
    assert_eq!(primitive.kind, QrKind::Payment);
    assert!(primitive
        .masked_details
        .iter()
        .any(|line| line == "account ending 4321"));
    assert!(!format!("{primitive:?}").contains("ACCT-INVENTED-4321"));
}

#[test]
fn currency_numbers_show_iso_codes_and_unknown_numbers_stay_hidden() {
    let make = |currency: &str| {
        let mut body = String::new();
        append_object(&mut body, "00", "01");
        append_object(&mut body, "02", "ACCT-INVENTED-9001");
        append_object(&mut body, "52", "5999");
        append_object(&mut body, "53", currency);
        append_object(&mut body, "54", "25.00");
        append_object(&mut body, "58", "PH");
        sign_body(&body)
    };
    for (number, alpha) in [
        ("608", "PHP"),
        ("840", "USD"),
        ("414", "KWD"),
        ("978", "EUR"),
        ("392", "JPY"),
    ] {
        let got = understand(make(number));
        assert_eq!(got.kind, QrKind::Payment, "currency {number}");
        let payment = got.payment.as_ref().expect("summary");
        assert_eq!(payment.currency.as_deref(), Some(alpha));
        assert!(got
            .masked_details
            .iter()
            .any(|line| line == &format!("currency: {alpha}")));
        assert!(!got
            .masked_details
            .iter()
            .any(|line| line == &format!("currency: {number}")));
        assert_eq!(
            got.marks
                .fixed_amount
                .as_ref()
                .expect("amount")
                .currency
                .as_deref(),
            Some(alpha)
        );
    }

    let unknown = understand(make("999"));
    assert_eq!(unknown.kind, QrKind::Payment);
    let payment = unknown.payment.as_ref().expect("summary");
    assert_eq!(payment.currency, None);
    assert!(unknown
        .masked_details
        .iter()
        .all(|line| !line.starts_with("currency:")));
    assert_eq!(
        unknown
            .marks
            .fixed_amount
            .as_ref()
            .expect("amount")
            .currency,
        None
    );
    assert!(!format!("{unknown:?}").contains("999"));
}

#[test]
fn vcard_and_calendar_unfold_unescape_and_skip_alarm_fields() {
    let vcard = "BEGIN:VCARD\nFN:Sample \n Person\nN:Dela Cruz;Juan;;;\nORG:Sample\\, Org\\; Branch\nTEL:+10000001234\nEND:VCARD";
    let got = understand(vcard);
    assert_eq!(got.kind, QrKind::Contact);
    assert_eq!(got.person_label.as_deref(), Some("Sample Person"));
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "org: Sample, Org; Branch"));
    assert!(got
        .masked_details
        .iter()
        .any(|line| line == "phone ending 1234"));

    let no_fn = understand("BEGIN:VCARD\nN:Dela Cruz;Juan;;;\nEND:VCARD");
    assert_eq!(no_fn.kind, QrKind::Contact);
    assert_eq!(no_fn.person_label.as_deref(), Some("Juan Dela Cruz"));

    let escaped = understand("BEGIN:VCARD\nFN:Sample\\nPerson\\, Jr\nEND:VCARD");
    assert_eq!(escaped.kind, QrKind::Contact);
    assert_eq!(escaped.person_label.as_deref(), Some("Sample Person, Jr"));

    let mut calendar = String::new();
    calendar.push_str("BEGIN:VCALENDAR\nBEGIN:VEVENT\n");
    calendar.push_str("SUMMARY:Sample \n Gathering\n");
    calendar.push_str("DESCRIPTION:Line\\nTwo\n");
    for index in 0..40 {
        calendar.push_str(&format!("X-TEST-{index}:value\n"));
    }
    calendar.push_str(
        "BEGIN:VALARM\nACTION:DISPLAY\nSUMMARY:Alarm Must Not Show\nTRIGGER:-PT10M\nEND:VALARM\n",
    );
    calendar.push_str("LOCATION:Sample Hall\\, Room\\; 2\n");
    calendar.push_str("DTSTART:2027-02-01T10:00:00Z\n");
    calendar.push_str("DTEND:2027-02-01T11:00:00Z\n");
    calendar.push_str("END:VEVENT\nEND:VCALENDAR");
    let event = understand(&calendar);
    assert_eq!(event.kind, QrKind::Event);
    assert_eq!(event.person_label.as_deref(), Some("Sample Gathering"));
    assert!(event
        .masked_details
        .iter()
        .any(|line| line == "location: Sample Hall, Room; 2"));
    assert_eq!(event.marks.expiry.as_deref(), Some("2027-02-01T11:00:00Z"));
    assert!(!format!("{event:?}").contains("Alarm Must Not Show"));
    assert!(!event
        .masked_details
        .iter()
        .any(|line| line.contains("Alarm Must Not Show")));

    assert_other(b"BEGIN:VEVENT\nSUMMARY:Sample\nBEGIN:VALARM\nSUMMARY:Alarm\nEND:VEVENT");
}

#[test]
fn every_understanding_can_be_saved_and_label_limits_agree() {
    let emoji = "\u{1F600}".repeat(80);
    let contact = understand(format!("BEGIN:VCARD\nFN:{emoji}\nEND:VCARD"));
    assert_eq!(contact.kind, QrKind::Contact);
    assert_eq!(contact.person_label.as_deref(), Some(emoji.as_str()));
    assert_eq!(contact.person_label.as_ref().expect("label").len(), 320);
    let vault = temp_dir("qr-label-bytes");
    let contact_record = contact.record(invented_sha('8'), "QR Codes/Contact/emoji.png");
    write_record(vault.path(), &contact_record).expect("80 emoji label must save");
    let read = read_record(vault.path(), &contact_record.sha256)
        .expect("read")
        .expect("record");
    assert_eq!(read, contact_record);

    let event = understand(format!(
        "BEGIN:VEVENT\nSUMMARY:{emoji}\nLOCATION:{emoji}\nEND:VEVENT"
    ));
    assert_eq!(event.kind, QrKind::Event);
    let event_record = event.record(invented_sha('9'), "QR Codes/Event/emoji.png");
    write_record(vault.path(), &event_record).expect("event emoji details must save");
    assert_eq!(
        read_record(vault.path(), &event_record.sha256)
            .expect("read")
            .expect("record"),
        event_record
    );
}

#[test]
fn record_path_uses_existing_path_rule_for_joiners_and_long_paths() {
    let vault = temp_dir("qr-path-rule");
    let got = understand("plain text");
    let joiner_path =
        "QR Codes/Other/family-\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}.png";
    assert!(ligpit_lib::metadata::is_valid_rel_path(joiner_path));
    let sha = invented_sha('5');
    let record = got.record(&sha, joiner_path);
    write_record(vault.path(), &record).expect("joiner path must save");
    assert_eq!(
        read_record(vault.path(), &sha)
            .expect("read")
            .expect("record"),
        record
    );

    let long_path = format!(
        "QR Codes/Other/{}file.png",
        ("a".repeat(120) + "/").repeat(10)
    );
    assert!(long_path.len() > 1024);
    assert!(ligpit_lib::metadata::is_valid_rel_path(&long_path));
    let sha2 = invented_sha('4');
    let long_record = got.record(&sha2, &long_path);
    write_record(vault.path(), &long_record).expect("long path must save");
    assert_eq!(
        read_record(vault.path(), &sha2)
            .expect("read")
            .expect("record"),
        long_record
    );
}

fn next_random(state: &mut u64) -> u64 {
    let mut value = *state;
    value ^= value << 13;
    value ^= value >> 7;
    value ^= value << 17;
    *state = value;
    value
}

fn random_index(state: &mut u64, limit: usize) -> usize {
    (next_random(state) as usize) % limit
}

fn fixture_with_secret(kind: QrKind, secret: &str) -> Vec<u8> {
    match kind {
        QrKind::Payment => {
            let mut body = String::new();
            append_object(&mut body, "00", "01");
            append_object(&mut body, "01", "12");
            append_object(
                &mut body,
                "02",
                &format!("{secret}-PRIMITIVE-4242"),
            );
            append_object(
                &mut body,
                "26",
                &nested_template(
                    "com.example.pay",
                    &format!("{}{}", tlv("01", &format!("{secret}-UNRELATED")), tlv("04", "ACCOUNT-SECRET-0000")),
                ),
            );
            append_object(&mut body, "52", "5999");
            append_object(&mut body, "53", "608");
            append_object(&mut body, "54", "12.345");
            append_object(&mut body, "58", "PH");
            append_object(&mut body, "59", "Ate Joy");
            append_object(&mut body, "60", "Quezon City");
            sign_body(&body).into_bytes()
        }
        QrKind::Wifi => format!(
            "WIFI:T:WPA;S:Sample Home;P:{secret}-wifi-password;H:false;;"
        )
        .into_bytes(),
        QrKind::Link => format!(
            "https://example.test/join/{secret}?token={secret}#{secret}"
        )
        .into_bytes(),
        QrKind::Contact => format!(
            "BEGIN:VCARD\nFN:Sample Person\nTEL:+10000001234\nEMAIL:{secret}@example.test\nEND:VCARD"
        )
        .into_bytes(),
        QrKind::TicketOrPass => {
            boarding_pass(
                &format!("{secret} "),
                &format!("{secret}/PERSON"),
                "YUL",
                "FRA",
                &section_b("1234567890"),
            )
            .into_bytes()
        }
        QrKind::Event => format!(
            "BEGIN:VEVENT\nSUMMARY:Sample Gathering\nLOCATION:Sample Hall\nDESCRIPTION:Private note {secret}\nEND:VEVENT"
        )
        .into_bytes(),
        QrKind::SignInCode => format!(
            "otpauth://totp/Sample:demo?secret={secret}-otp&issuer=Sample"
        )
        .into_bytes(),
        QrKind::Other => format!("plain text {secret}").into_bytes(),
    }
}

fn damaged_payload(base: &[u8], state: &mut u64) -> Vec<u8> {
    let mode = random_index(state, 8);
    let mut bytes = base.to_vec();
    match mode {
        0 => {}
        1 => {
            let keep = random_index(state, bytes.len().max(1));
            bytes.truncate(keep);
        }
        2 => {
            if !bytes.is_empty() {
                let index = random_index(state, bytes.len());
                bytes[index] = 0xff;
            }
        }
        3 => {
            if !bytes.is_empty() {
                let index = random_index(state, bytes.len());
                let replacement =
                    [0u8, b'\\', b'\n', b'%', b'@', b'.', b';'][random_index(state, 7)];
                bytes[index] = replacement;
            }
        }
        4 => {
            bytes.extend_from_slice(b" damaged;T:other;");
        }
        5 => {
            if bytes.len() > 4 {
                let start = random_index(state, bytes.len() - 2);
                let count = 1 + random_index(state, (bytes.len() - start).min(8));
                bytes.drain(start..start + count);
            }
        }
        6 => {
            let index = random_index(state, bytes.len() + 1);
            let insert = [0u8, b'\t', b' ', b';', b':', b'M', 0xE2];
            let byte = insert[random_index(state, insert.len())];
            bytes.insert(index, byte);
        }
        _ => {
            bytes.extend_from_slice(" damaged \u{200B}text ".as_bytes());
        }
    }
    bytes
}

#[test]
fn random_and_damaged_payloads_keep_secret_and_always_save() {
    let secret = "SX7Q9K";
    let mut state = 0x5EED_1234_5678_9ABCu64;
    let vault = temp_dir("qr-fuzz");
    let mut seen_kinds = std::collections::BTreeSet::new();
    let mut secret_payloads = 0usize;

    for index in 0..480usize {
        let kind = QrKind::ALL[index % QrKind::ALL.len()];
        let base = fixture_with_secret(kind, secret);
        let payload = if index < QrKind::ALL.len() * 8 {
            base.clone()
        } else {
            damaged_payload(&base, &mut state)
        };
        if payload
            .windows(secret.len())
            .any(|window| window == secret.as_bytes())
        {
            secret_payloads += 1;
        }

        let result = std::panic::catch_unwind(|| understand(&payload));
        assert!(result.is_ok(), "panic on payload index {index}");
        let got = result.expect("no panic");
        seen_kinds.insert(got.kind);

        let debug = format!("{got:?}");
        let file_name = got.suggested_file_name("png");
        let sha = format!("{:064x}", index + 1);
        let rel_path = format!("QR Codes/Other/fuzz-{index}.png");
        let record = got.record(&sha, &rel_path);
        let record_json = serde_json::to_string(&record).expect("record JSON");
        let record_debug = format!("{record:?}");
        for output in [&debug, &file_name, &record_json, &record_debug] {
            assert!(
                !output.contains(secret),
                "secret leaked for index {index} kind {} in {output:?}",
                got.kind
            );
        }
        // A LinkPreview deliberately carries the full address so a person
        // can see it before opening; Debug, the file name and the saved record
        // never contain its path, query or secret.
        write_record(vault.path(), &record).expect("every result record must write");
        let read = read_record(vault.path(), &sha)
            .expect("record must read")
            .expect("record must exist");
        assert_eq!(read, record, "record roundtrip failed for index {index}");
        let saved = read_file(&record_path(vault.path(), &sha));
        assert!(!String::from_utf8_lossy(&saved).contains(secret));
    }

    assert!(
        secret_payloads >= 240,
        "many damaged payloads should still carry the known secret, got {secret_payloads}"
    );
    assert_eq!(
        seen_kinds.len(),
        QrKind::ALL.len(),
        "random test should reach every kind: {seen_kinds:?}"
    );
    assert!(!record_file_contains(vault.path(), secret));
}

#[test]
fn wifi_quoted_network_name_strips_one_matching_pair() {
    let quoted = understand(r#"WIFI:S:"Home";T:WPA;P:pw;;"#);
    assert_eq!(quoted.kind, QrKind::Wifi);
    assert_eq!(quoted.person_label.as_deref(), Some("Home"));

    let inner = understand(r#"WIFI:S:"Home "Net"";T:WPA;P:pw;;"#);
    assert_eq!(inner.kind, QrKind::Wifi);
    assert_eq!(inner.person_label.as_deref(), Some("Home \"Net\""));

    let partial = understand(r#"WIFI:S:Home "Net";T:WPA;P:pw;;"#);
    assert_eq!(partial.kind, QrKind::Wifi);
    assert_eq!(partial.person_label.as_deref(), Some("Home \"Net\""));

    let unmatched = understand(r#"WIFI:S:"Kitchen;T:WPA;P:pw;;"#);
    assert_eq!(unmatched.kind, QrKind::Wifi);
    assert_eq!(unmatched.person_label.as_deref(), Some("\"Kitchen"));

    let sae = understand("WIFI:S:Home;T:SAE;P:pw;;");
    assert_eq!(sae.kind, QrKind::Wifi);
    assert!(sae
        .masked_details
        .iter()
        .any(|line| line == "security: WPA3"));
}

#[test]
fn payloads_trim_outer_whitespace_but_links_refuse_inside_whitespace() {
    for payload in [
        "https://shop.example/a\n",
        "  https://shop.example/a  \r\n",
        "\thttps://shop.example/a\t",
    ] {
        let got = understand(payload);
        assert_eq!(got.kind, QrKind::Link, "payload {payload:?}");
        let link = got.link.as_ref().expect("link");
        assert_eq!(link.address, "https://shop.example/a");
        assert_eq!(link.host, "shop.example");
    }
    assert_other(b"https://shop.example/a b");
    assert_other(b"https://shop.example/a\nb");

    let payment = valid_payment();
    assert_eq!(understand(format!("{payment}\n")).kind, QrKind::Payment);
    assert_eq!(
        understand("WIFI:S:Sample;T:WPA;P:pw;; \n").kind,
        QrKind::Wifi
    );
}

#[test]
fn six_digit_passcodes_are_masked_from_event_and_contact_text() {
    let passcode = "482913";
    let event = understand(format!(
        "BEGIN:VEVENT\nSUMMARY:Sample Gathering passcode {passcode}\nLOCATION:Sample Hall PIN {passcode}\nEND:VEVENT"
    ));
    assert_eq!(event.kind, QrKind::Event);
    assert_eq!(
        event.person_label.as_deref(),
        Some("Sample Gathering passcode")
    );
    assert!(event
        .masked_details
        .iter()
        .any(|line| line == "location: Sample Hall PIN"));
    assert!(!format!("{event:?}").contains(passcode));
    let event_record = event.record(invented_sha('c'), "QR Codes/Event/sample.png");
    assert!(!serde_json::to_string(&event_record)
        .expect("record JSON")
        .contains(passcode));

    let contact = understand(format!(
        "BEGIN:VCARD\nFN:Sample Person {passcode}\nORG:Sample Org {passcode}\nEND:VCARD"
    ));
    assert_eq!(contact.kind, QrKind::Contact);
    assert_eq!(contact.person_label.as_deref(), Some("Sample Person"));
    assert!(!format!("{contact:?}").contains(passcode));
    assert!(contact
        .masked_details
        .iter()
        .all(|line| !line.contains(passcode)));
    let contact_record = contact.record(invented_sha('d'), "QR Codes/Contact/sample.png");
    assert!(!serde_json::to_string(&contact_record)
        .expect("record JSON")
        .contains(passcode));

    let short = understand("BEGIN:VEVENT\nSUMMARY:Table 42\nEND:VEVENT");
    assert_eq!(short.person_label.as_deref(), Some("Table 42"));
}

#[test]
fn invisible_unicode_characters_are_removed_from_names_and_refused_in_links() {
    let hidden = [
        '\u{115F}',
        '\u{1160}',
        '\u{3164}',
        '\u{FFA0}',
        '\u{E0000}',
        '\u{E0001}',
        '\u{E0041}',
        '\u{E007F}',
    ];
    for ch in hidden {
        for address in [
            format!("https://example.test/sample{ch}path"),
            format!("https://exa{ch}mple.test/"),
        ] {
            assert_other(address.as_bytes());
        }
    }

    let event = understand("BEGIN:VEVENT\nSUMMARY:Sample\u{3164} Gathering\u{E0041}\nEND:VEVENT");
    assert_eq!(event.kind, QrKind::Event);
    assert_eq!(event.person_label.as_deref(), Some("Sample Gathering"));
    assert!(!format!("{event:?}").contains('\u{3164}'));
    assert!(!format!("{event:?}").contains('\u{E0041}'));
    let record = event.record(invented_sha('a'), "QR Codes/Event/sample.png");
    let json = serde_json::to_string(&record).expect("record JSON");
    assert!(!json.contains('\u{3164}'));
    assert!(!json.contains('\u{E0041}'));

    assert_other("BEGIN:VEVENT\nSUMMARY:\u{3164}\u{E0041}\nEND:VEVENT".as_bytes());
    let contact = understand("BEGIN:VCARD\nFN:Sample\u{E0041} Person\nEND:VCARD");
    assert_eq!(contact.kind, QrKind::Contact);
    assert_eq!(contact.person_label.as_deref(), Some("Sample Person"));
    assert_other("BEGIN:VCARD\nFN:\u{3164}\nEND:VCARD".as_bytes());

    let wifi = understand("WIFI:S:Sample\u{FFA0}Net;T:WPA;P:pw;;");
    assert_eq!(wifi.kind, QrKind::Wifi);
    assert_eq!(wifi.person_label.as_deref(), Some("SampleNet"));
    assert_eq!(
        suggested_file_name(Some("Ate\u{E0041} Joy"), None, "png"),
        "Ate-Joy_QR.png"
    );

    let vault = temp_dir("qr-hidden-record");
    let mut bad = understand("plain text").record(invented_sha('b'), "QR Codes/Other/sample.png");
    bad.person_label = Some("bad\u{E0041}label".to_string());
    assert!(matches!(
        write_record(vault.path(), &bad),
        Err(QrStoreError::InvalidField { .. })
    ));
}

#[test]
fn mecard_given_family_name_reads_given_then_family() {
    let got = understand("MECARD:N:Reyes,Ana;TEL:+10000001234;;");
    assert_eq!(got.kind, QrKind::Contact);
    assert_eq!(got.person_label.as_deref(), Some("Ana Reyes"));

    let spaced = understand("MECARD:N:Reyes, Ana;ORG:Sample;;");
    assert_eq!(spaced.kind, QrKind::Contact);
    assert_eq!(spaced.person_label.as_deref(), Some("Ana Reyes"));
}

#[test]
fn masked_numbers_do_not_become_labels() {
    let make = |name: &str| {
        let mut body = String::new();
        append_object(&mut body, "00", "01");
        append_object(&mut body, "02", "ACCT-INVENTED-9001");
        append_object(&mut body, "52", "5999");
        append_object(&mut body, "53", "608");
        append_object(&mut body, "58", "PH");
        append_object(&mut body, "59", name);
        append_object(&mut body, "60", "Quezon City");
        understand(sign_body(&body))
    };

    let named = make("JOY 0917 123 4567");
    assert_eq!(named.kind, QrKind::Payment);
    assert_eq!(named.person_label.as_deref(), Some("JOY"));
    assert_eq!(
        named.payment.as_ref().expect("summary").name.as_deref(),
        Some("JOY")
    );
    assert_eq!(named.suggested_file_name("png"), "JOY_QR.png");
    let named_debug = format!("{named:?}");
    assert!(!named_debug.contains("JOY ending"));
    assert!(!named_debug.contains("4567"));

    let only_number = make("0917 123 4567");
    assert_eq!(only_number.kind, QrKind::Payment);
    assert_eq!(only_number.person_label, None);
    assert_eq!(only_number.payment.as_ref().expect("summary").name, None);
    assert_eq!(only_number.suggested_file_name("png"), "QR.png");
    let record = only_number.record(invented_sha('6'), "QR Codes/Payment/sample.png");
    let json = serde_json::to_string(&record).expect("record JSON");
    assert!(!json.contains("4567"));
    assert!(!json.contains("JOY"));
    assert_eq!(record.person_label, None);

    for masked_only in ["ending 4567", "Ending-4567", "ending: 4567"] {
        let masked = make(masked_only);
        assert_eq!(masked.kind, QrKind::Payment);
        assert_eq!(masked.person_label, None, "label {masked_only}");
        assert_eq!(masked.suggested_file_name("png"), "QR.png");
    }
}

#[test]
fn secret_sign_matches_case_spaces_and_linebreaks() {
    use ligpit_lib::qr::mentions_secret_sign;

    for text in [
        "otpauth://totp/Sample:demo?secret=1",
        "Authenticator setup",
        "two-factor login",
        "Two Factor login",
        "2FA code",
        "One-time code below",
        "one time\ncode below",
        "Setup\nKey: 1234",
        "SECRET KEY: 1234",
        "Account recovery codes",
        "Recovery Code: 1234",
        "Backup Codes",
        "Wi-Fi password: x",
        "WiFi password: x",
        "Wi Fi\nPassword: x",
        "Password: x",
        "Passphrase: x",
    ] {
        assert!(mentions_secret_sign(text), "expected a sign in {text:?}");
    }
    for text in [
        "Sample Hardware receipt number 8842",
        "Total paid 42.10 thanks for shopping",
        "Invoice 4242 thanks",
        "A safe ordinary bill with no sign",
        "Diagnosis: recovery after surgery",
        "Firmware recovery for factory faults.",
        "Keep the registered mobile number updated for one-time passwords. Report a lost card at the nearest service center.",
    ] {
        assert!(!mentions_secret_sign(text), "unexpected sign in {text:?}");
    }
}

#[test]
fn sign_in_secret_sign_ignores_password_only_signs() {
    use ligpit_lib::qr::mentions_sign_in_secret_sign;

    for text in [
        "otpauth://totp/Sample:demo?secret=1",
        "Authenticator setup",
        "two-factor login",
        "Two Factor login",
        "2FA code",
        "One-time code below",
        "one time\ncode below",
        "Setup\nKey: 1234",
        "SECRET KEY: 1234",
        "Account recovery codes",
        "Recovery Code: 1234",
        "Backup Codes",
    ] {
        assert!(
            mentions_sign_in_secret_sign(text),
            "expected a sign-in sign in {text:?}"
        );
    }
    for text in [
        "Wi-Fi password: x",
        "WiFi password: x",
        "Wi Fi\nPassword: x",
        "Password: x",
        "Passphrase: x",
        "Sample Hardware receipt number 8842",
        "Total paid 42.10 thanks for shopping",
        "Invoice 4242 thanks",
        "Diagnosis: recovery after surgery",
        "Firmware recovery for factory faults.",
    ] {
        assert!(
            !mentions_sign_in_secret_sign(text),
            "unexpected sign-in sign in {text:?}"
        );
    }
}
