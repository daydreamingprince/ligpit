//! Tests for saved money records under `Vault/.ligpit/money`.
//!
//! All papers, messages, numbers and names below are invented in test code.
//! Nothing touches the network or the owner's folders.

mod common;

use common::{make_dir_link, make_file_symlink, read_file, sorted_tree, temp_dir, write_file};
use ligpit_lib::amounts::{AmountReading, MoneyDirection as CoreDirection};
use ligpit_lib::metadata;
use ligpit_lib::money::{
    carry_over, list, money_dir, read, record_path, recover_left_behind, remove, set_currency,
    set_saved_currency, write, DocKind, MoneyDirection, MoneyRecord, MoneySource, MoneyStoreError,
    MAX_MONEY_RECORD_BYTES, MONEY_RECORD_VERSION,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn invented_sha(index: u64) -> String {
    let part = format!("{index:016x}");
    part.repeat(4)
}

fn sample_record(index: u64, rel_path: &str) -> MoneyRecord {
    let mut record = MoneyRecord::new(
        invented_sha(index),
        rel_path,
        DocKind::Receipt,
        MoneySource::Typed,
    );
    record.total_minor = Some("124000".to_string());
    record.places = 2;
    record.currency = Some("PHP".to_string());
    record.money_direction = Some(MoneyDirection::Out);
    record
}

fn record_bytes(record: &MoneyRecord) -> Vec<u8> {
    let mut bytes = serde_json::to_vec_pretty(record).expect("record json");
    bytes.push(b'\n');
    bytes
}

fn keys_of(value: &Value) -> Vec<String> {
    value
        .as_object()
        .expect("JSON object")
        .keys()
        .cloned()
        .collect()
}

fn snapshot_without_money(vault: &Path) -> BTreeMap<String, Vec<u8>> {
    let money = money_dir(vault);
    let mut snapshot = BTreeMap::new();
    for path in sorted_tree(vault) {
        if path.starts_with(&money) || path.is_dir() {
            continue;
        }
        let rel = path
            .strip_prefix(vault)
            .expect("under vault")
            .to_string_lossy()
            .replace('\\', "/");
        snapshot.insert(rel, read_file(&path));
    }
    snapshot
}

fn add_paper_and_metadata(vault: &Path, index: u64, rel_path: &str) {
    let path = vault.join(rel_path);
    write_file(&path, format!("invented paper {index}\n").as_bytes());
    let sha = invented_sha(index);
    let mut meta = metadata::Metadata::new(sha, rel_path);
    meta.store = Some(format!("Shop {index}"));
    meta.item = Some("Receipt".to_string());
    metadata::write_metadata(vault, &meta).expect("metadata writes");
}

fn seed_moved_metadata(vault: &Path, sha256: &str, rel_path: &str) {
    let mut meta = metadata::Metadata::new(sha256, rel_path);
    meta.store = Some("Moved shop".to_string());
    meta.item = Some("Receipt".to_string());
    metadata::write_metadata(vault, &meta).expect("moved metadata writes");
}

#[test]
fn record_roundtrip_uses_vault_money_path_and_fields() {
    let vault = temp_dir("money-record-roundtrip");
    let mut record = sample_record(1, "Receipts/2026/invented.png");
    record.kind_type = Some("bill".to_string());
    record.amount_needs_check = false;
    let sha = record.sha256.clone();
    assert_eq!(
        money_dir(vault.path()),
        vault.path().join(".ligpit").join("money")
    );
    assert_eq!(
        record_path(vault.path(), &sha),
        vault
            .path()
            .join(".ligpit")
            .join("money")
            .join(format!("{sha}.json"))
    );

    write(vault.path(), &record).expect("record writes");
    let path = record_path(vault.path(), &sha);
    assert!(path.is_file());
    let got = read(vault.path(), &sha)
        .expect("record reads")
        .expect("record exists");
    assert_eq!(got, record);

    let value: Value = serde_json::from_slice(&read_file(&path)).expect("valid JSON");
    assert_eq!(value["version"], MONEY_RECORD_VERSION);
    assert_eq!(value["sha256"], sha);
    assert_eq!(value["last_known_rel_path"], "Receipts/2026/invented.png");
    assert_eq!(value["doc_kind"], "receipt");
    assert_eq!(value["type"], "bill");
    assert_eq!(value["total_minor"], "124000");
    assert_eq!(value["places"], 2);
    assert_eq!(value["currency"], "PHP");
    assert_eq!(value["money_direction"], "out");
    assert_eq!(value["amount_needs_check"], false);
    assert_eq!(value["source"], "typed");
    assert_eq!(
        keys_of(&value),
        vec![
            "amount_needs_check",
            "currency",
            "doc_kind",
            "last_known_rel_path",
            "money_direction",
            "places",
            "sha256",
            "source",
            "total_minor",
            "type",
            "version",
        ]
    );

    let mut nulls = record.clone();
    nulls.kind_type = None;
    nulls.total_minor = None;
    nulls.currency = None;
    nulls.money_direction = None;
    nulls.sha256 = invented_sha(2);
    write(vault.path(), &nulls).expect("null record writes");
    let value: Value =
        serde_json::from_slice(&read_file(&record_path(vault.path(), &nulls.sha256)))
            .expect("valid JSON");
    assert_eq!(value["total_minor"], Value::Null);
    assert_eq!(value["currency"], Value::Null);
    assert_eq!(value["money_direction"], Value::Null);
    assert!(value.get("type").is_none(), "missing type is left out");
    let got = read(vault.path(), &nulls.sha256)
        .expect("record reads")
        .expect("record exists");
    assert_eq!(got, nulls);
    let entries: Vec<String> = fs::read_dir(money_dir(vault.path()))
        .expect("money dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(entries.len(), 2, "no temporary files left behind");

    record.total_minor = Some("9900".to_string());
    write(vault.path(), &record).expect("record replaces");
    let updated = read(vault.path(), &sha)
        .expect("record reads")
        .expect("record exists");
    assert_eq!(updated.total_minor.as_deref(), Some("9900"));
}

#[test]
fn record_keeps_unknown_fields_on_rewrite_and_rejects_repeated_keys() {
    let vault = temp_dir("money-record-extra");
    let sha = invented_sha(3);
    let path = record_path(vault.path(), &sha);
    let with_extra = format!(
        r#"{{
  "version": 1,
  "sha256": "{sha}",
  "last_known_rel_path": "Receipts/2026/a.png",
  "doc_kind": "bill",
  "type": null,
  "total_minor": "5000",
  "places": 2,
  "currency": "PHP",
  "money_direction": "notPayment",
  "amount_needs_check": true,
  "source": "read",
  "future_field": {{"nested": [1, 2, {{"ok": true}}]}},
  "future_text": "kept"
}}"#
    );
    write_file(&path, with_extra.as_bytes());
    let mut record = read(vault.path(), &sha)
        .expect("record reads")
        .expect("record exists");
    assert_eq!(record.money_direction, Some(MoneyDirection::NotPayment));
    assert_eq!(
        record.extra.get("future_field"),
        Some(&json!({"nested": [1, 2, {"ok": true}]}))
    );
    record.total_minor = Some("6000".to_string());
    write(vault.path(), &record).expect("record rewrites");
    let value: Value = serde_json::from_slice(&read_file(&path)).expect("valid JSON");
    assert_eq!(
        value["future_field"],
        json!({"nested": [1, 2, {"ok": true}]})
    );
    assert_eq!(value["future_text"], "kept");
    assert_eq!(value["total_minor"], "6000");
    let again = read(vault.path(), &sha)
        .expect("record reads")
        .expect("record exists");
    assert_eq!(again, record);

    let repeated_top = format!(
        r#"{{"version":1,"version":1,"sha256":"{sha}","last_known_rel_path":"Receipts/2026/a.png","doc_kind":"receipt","total_minor":"1","places":2,"currency":"PHP","money_direction":"out","amount_needs_check":false,"source":"typed"}}"#
    );
    let repeated_nested = format!(
        r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"Receipts/2026/a.png","doc_kind":"receipt","total_minor":"1","places":2,"currency":"PHP","money_direction":"out","amount_needs_check":false,"source":"typed","future":{{"a":1,"a":2}}}}"#
    );
    let good = sample_record(3, "Receipts/2026/a.png");
    for bytes in [repeated_top.as_bytes(), repeated_nested.as_bytes()] {
        write_file(&path, bytes);
        assert!(matches!(
            read(vault.path(), &sha),
            Err(MoneyStoreError::Corrupt { .. })
        ));
        assert!(matches!(
            write(vault.path(), &good),
            Err(MoneyStoreError::Corrupt { .. })
        ));
        assert_eq!(
            read_file(&path),
            bytes,
            "repeated-key record stays untouched"
        );
    }
}

#[test]
fn record_strictly_rejects_damaged_and_newer_files_and_leaves_them_untouched() {
    let vault = temp_dir("money-record-strict");
    let dir = money_dir(vault.path());
    fs::create_dir_all(&dir).expect("money dir");
    let sha = invented_sha(10);
    let path = record_path(vault.path(), &sha);
    let good = sample_record(10, "Receipts/2026/a.png");

    write_file(&path, b"{not json");
    assert!(matches!(
        read(vault.path(), &sha),
        Err(MoneyStoreError::Corrupt { .. })
    ));
    assert!(matches!(
        write(vault.path(), &good),
        Err(MoneyStoreError::Corrupt { .. })
    ));
    assert_eq!(read_file(&path), b"{not json");

    let missing_places = json!({
        "version": 1,
        "sha256": sha,
        "last_known_rel_path": "Receipts/2026/a.png",
        "doc_kind": "receipt",
        "total_minor": "100",
        "currency": "PHP",
        "money_direction": "out",
        "amount_needs_check": false,
        "source": "typed",
    });
    write_file(
        &path,
        serde_json::to_string(&missing_places).unwrap().as_bytes(),
    );
    assert!(matches!(
        read(vault.path(), &sha),
        Err(MoneyStoreError::Corrupt { .. })
    ));

    let unknown_kind = json!({
        "version": 1,
        "sha256": sha,
        "last_known_rel_path": "Receipts/2026/a.png",
        "doc_kind": "mystery",
        "total_minor": "100",
        "places": 2,
        "currency": "PHP",
        "money_direction": "out",
        "amount_needs_check": false,
        "source": "typed",
    });
    write_file(
        &path,
        serde_json::to_string(&unknown_kind).unwrap().as_bytes(),
    );
    assert!(matches!(
        read(vault.path(), &sha),
        Err(MoneyStoreError::Corrupt { .. })
    ));

    let newer = json!({
        "version": 2,
        "sha256": sha,
        "last_known_rel_path": "Receipts/2026/a.png",
        "doc_kind": "receipt",
        "total_minor": "100",
        "places": 2,
        "currency": "PHP",
        "money_direction": "out",
        "amount_needs_check": false,
        "source": "typed",
        "new_field": true,
    });
    let newer_bytes = serde_json::to_vec_pretty(&newer).unwrap();
    write_file(&path, &newer_bytes);
    match read(vault.path(), &sha) {
        Err(MoneyStoreError::UnsupportedVersion { version, .. }) => assert_eq!(version, 2),
        other => panic!("expected unsupported version, got {other:?}"),
    }
    match write(vault.path(), &good) {
        Err(MoneyStoreError::UnsupportedVersion { version, .. }) => assert_eq!(version, 2),
        other => panic!("expected unsupported version on write, got {other:?}"),
    }
    assert_eq!(read_file(&path), newer_bytes, "newer record untouched");

    write_file(&path, b"{broken");
    assert!(write(vault.path(), &good).is_err());
    assert_eq!(read_file(&path), b"{broken");

    // Invalid fields are refused before saving and after reading.
    for mutate in [
        |r: &mut MoneyRecord| r.last_known_rel_path = "../outside.png".to_string(),
        |r: &mut MoneyRecord| r.last_known_rel_path = ".ligpit/money/a.png".to_string(),
        |r: &mut MoneyRecord| r.total_minor = Some("12.50".to_string()),
        |r: &mut MoneyRecord| r.total_minor = Some("007".to_string()),
        |r: &mut MoneyRecord| r.total_minor = Some("999999999999999999999999999".to_string()),
        |r: &mut MoneyRecord| r.total_minor = Some("-0".to_string()),
        |r: &mut MoneyRecord| r.places = 9,
        |r: &mut MoneyRecord| r.currency = Some("php".to_string()),
        |r: &mut MoneyRecord| r.currency = Some("ZZZ".to_string()),
        |r: &mut MoneyRecord| r.currency = Some("USD".to_string()),
        |r: &mut MoneyRecord| r.kind_type = Some(String::new()),
        |r: &mut MoneyRecord| r.kind_type = Some("x".repeat(9000)),
        |r: &mut MoneyRecord| r.version = 2,
    ] {
        let mut bad = good.clone();
        mutate(&mut bad);
        assert!(
            write(vault.path(), &bad).is_err(),
            "bad record was saved: {bad:?}"
        );
        assert_eq!(
            read_file(&path),
            b"{broken",
            "failed writes leave the file alone"
        );
    }

    // A stored record with invalid fields is corrupt.
    let mut bad_path = good.clone();
    bad_path.last_known_rel_path = "../outside.png".to_string();
    bad_path.source = MoneySource::Read;
    let mut bytes = serde_json::to_vec_pretty(&bad_path).unwrap();
    bytes.push(b'\n');
    write_file(&path, &bytes);
    assert!(matches!(
        read(vault.path(), &sha),
        Err(MoneyStoreError::InvalidPath { .. })
    ));
    assert!(matches!(
        write(vault.path(), &good),
        Err(MoneyStoreError::InvalidPath { .. })
    ));
    assert_eq!(read_file(&path), bytes);
    fs::remove_file(&path).expect("remove invalid record");

    // A newer currency's places must match unless the amount is marked.
    let mut mismatch = good.clone();
    mismatch.currency = Some("JPY".to_string());
    mismatch.places = 2;
    assert!(matches!(
        write(vault.path(), &mismatch),
        Err(MoneyStoreError::InvalidField {
            field: "places",
            ..
        })
    ));
    mismatch.amount_needs_check = true;
    write(vault.path(), &mismatch).expect("marked mismatch writes");
    assert!(
        read(vault.path(), &sha)
            .unwrap()
            .unwrap()
            .amount_needs_check
    );

    // Hash mismatch and bad hash names.
    let other = sample_record(11, "Receipts/2026/a.png");
    let wrong_hash = other.clone();
    write_file(&path, &record_bytes(&wrong_hash));
    assert!(matches!(
        read(vault.path(), &sha),
        Err(MoneyStoreError::HashMismatch { .. })
    ));
    fs::remove_file(&path).expect("remove record");
    assert!(matches!(
        read(vault.path(), "../escape"),
        Err(MoneyStoreError::InvalidHash)
    ));
    assert!(matches!(
        read(vault.path(), &sha.to_uppercase()),
        Err(MoneyStoreError::InvalidHash)
    ));
    assert!(matches!(
        write(vault.path(), &sample_record(12, "../escape.png")),
        Err(MoneyStoreError::InvalidPath { .. })
    ));

    // Oversize record on disk and on write.
    write_file(&path, &vec![b' '; MAX_MONEY_RECORD_BYTES as usize + 1]);
    assert!(matches!(
        read(vault.path(), &sha),
        Err(MoneyStoreError::TooLarge { .. })
    ));
    assert!(matches!(
        write(vault.path(), &good),
        Err(MoneyStoreError::TooLarge { .. })
    ));
    assert_eq!(read_file(&path).len(), MAX_MONEY_RECORD_BYTES as usize + 1);
    fs::remove_file(&path).expect("remove oversized");

    let mut huge = good.clone();
    huge.kind_type = Some("A".repeat(MAX_MONEY_RECORD_BYTES as usize));
    assert!(matches!(
        write(vault.path(), &huge),
        Err(MoneyStoreError::InvalidField { .. })
    ));
    assert!(!path.exists(), "failed huge write leaves no record");

    let mut huge_extra = good.clone();
    huge_extra.extra.insert(
        "future_blob".to_string(),
        Value::String("B".repeat(MAX_MONEY_RECORD_BYTES as usize)),
    );
    assert!(matches!(
        write(vault.path(), &huge_extra),
        Err(MoneyStoreError::TooLarge { .. })
    ));
    assert!(!path.exists(), "failed huge extra write leaves no record");

    // Broken UTF-8 is corruption, never a partial record.
    let mut broken = format!(
        r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"Receipts/2026/a.png","doc_kind":"receipt","total_minor":"1","places":2,"currency":"PHP","money_direction":"out","amount_needs_check":false,"source":"typed","type":""#
    )
    .into_bytes();
    broken.extend_from_slice(&[0xff, 0xfe, 0xc3, 0x28]);
    broken.extend_from_slice(br#""}"#);
    write_file(&path, &broken);
    assert!(matches!(
        read(vault.path(), &sha),
        Err(MoneyStoreError::Corrupt { .. })
    ));
    assert_eq!(read_file(&path), broken);
}

#[test]
fn record_errors_never_repeat_values_from_a_changed_record() {
    let secret = "INVENTED-SECRET-9911";
    let vault = temp_dir("money-record-error-secret");
    let sha = invented_sha(20);
    let path = record_path(vault.path(), &sha);
    let good = sample_record(20, "Receipts/2026/a.png");
    let changed = [
        format!(
            r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"Receipts/2026/a.png","doc_kind":"{secret}","total_minor":"1","places":2,"currency":"PHP","money_direction":"out","amount_needs_check":false,"source":"typed"}}"#
        ),
        format!(
            r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"Receipts/2026/a.png","doc_kind":"receipt","type":"{secret}","total_minor":"1","places":2,"currency":"{secret}","money_direction":"out","amount_needs_check":false,"source":"typed"}}"#
        ),
        format!(
            r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"Receipts/2026/a.png","doc_kind":"receipt","total_minor":"{secret}","places":2,"currency":"PHP","money_direction":"out","amount_needs_check":false,"source":"typed"}}"#
        ),
        format!(
            r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"Receipts/2026/a.png","doc_kind":"receipt","total_minor":"1","places":2,"currency":"PHP","money_direction":"{secret}","amount_needs_check":false,"source":"typed"}}"#
        ),
        format!(
            r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"Receipts/2026/a.png","doc_kind":"receipt","total_minor":"1","places":2,"currency":"PHP","money_direction":"out","amount_needs_check":false,"source":"{secret}"}}"#
        ),
        format!(
            r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"../{secret}","doc_kind":"receipt","total_minor":"1","places":2,"currency":"PHP","money_direction":"out","amount_needs_check":false,"source":"typed"}}"#
        ),
        format!(
            r#"{{"version":1,"sha256":"{sha}","last_known_rel_path":"Receipts/2026/a.png","doc_kind":"receipt","type":"{padding}","total_minor":"1","places":2,"currency":"PHP","money_direction":"out","amount_needs_check":false,"source":"typed"}}"#,
            padding = secret.repeat(900)
        ),
    ];
    for bytes in changed {
        write_file(&path, bytes.as_bytes());
        let read_error = read(vault.path(), &sha).expect_err("changed record rejected");
        for shown in [format!("{read_error:?}"), read_error.to_string()] {
            assert!(
                !shown.contains(secret),
                "record read error leaked a changed value: {shown}"
            );
        }
        let write_error = write(vault.path(), &good).expect_err("write refuses changed record");
        for shown in [format!("{write_error:?}"), write_error.to_string()] {
            assert!(
                !shown.contains(secret),
                "record write error leaked a changed value: {shown}"
            );
        }
        assert_eq!(read_file(&path), bytes.as_bytes());
    }
}

#[test]
fn record_refuses_links_for_read_write_list_and_remove() {
    let vault = temp_dir("money-record-links");
    let outside = temp_dir("money-record-link-target");
    let target = outside.path().join("target.json");
    write_file(&target, b"{\"sentinel\":true}");
    let sha = invented_sha(30);
    let good = sample_record(30, "Receipts/2026/a.png");

    let dir = money_dir(vault.path());
    fs::create_dir_all(&dir).expect("money dir");
    let path = record_path(vault.path(), &sha);
    if make_file_symlink(&target, &path).is_ok() {
        assert!(matches!(
            read(vault.path(), &sha),
            Err(MoneyStoreError::Link { .. })
        ));
        assert!(matches!(
            write(vault.path(), &good),
            Err(MoneyStoreError::Link { .. })
        ));
        assert!(matches!(
            remove(vault.path(), &sha),
            Err(MoneyStoreError::Link { .. })
        ));
        assert_eq!(read_file(&target), b"{\"sentinel\":true}");
        assert_eq!(read_file(&path), b"{\"sentinel\":true}");
        fs::remove_file(&path).expect("remove link");
    }

    // A money folder that is a link is refused, never followed.
    fs::remove_dir(&dir).expect("remove empty money dir");
    let linked_outside = temp_dir("money-record-linked-dir");
    let linked_path = linked_outside.path().join(format!("{sha}.json"));
    write_file(&linked_path, &record_bytes(&good));
    if make_dir_link(linked_outside.path(), &dir).is_ok() {
        assert!(matches!(
            read(vault.path(), &sha),
            Err(MoneyStoreError::Link { .. })
        ));
        assert!(matches!(
            write(vault.path(), &good),
            Err(MoneyStoreError::Link { .. })
        ));
        assert!(matches!(
            list(vault.path()),
            Err(MoneyStoreError::Link { .. })
        ));
        assert!(matches!(
            remove(vault.path(), &sha),
            Err(MoneyStoreError::Link { .. })
        ));
        assert_eq!(read_file(&linked_path), record_bytes(&good));
        let _ = fs::remove_dir(&dir).or_else(|_| fs::remove_file(&dir));
    }
}

#[test]
fn list_lists_valid_records_and_ignores_damaged_newer_and_conflict_copies() {
    let vault = temp_dir("money-record-list");
    let dir = money_dir(vault.path());
    let first = sample_record(40, "Receipts/2026/a.png");
    let second = sample_record(41, "Receipts/2026/b.png");
    let third = sample_record(42, "Bills/2026/c.png");
    for record in [&third, &first, &second] {
        write(vault.path(), record).expect("record writes");
    }

    let damaged_sha = invented_sha(43);
    let damaged_path = record_path(vault.path(), &damaged_sha);
    write_file(&damaged_path, b"{damaged");

    let newer_sha = invented_sha(44);
    let newer_path = record_path(vault.path(), &newer_sha);
    let mut newer = sample_record(44, "Receipts/2026/d.png");
    newer.version = 2;
    newer.extra.insert("future".to_string(), json!(true));
    let newer_bytes = record_bytes(&newer);
    write_file(&newer_path, &newer_bytes);

    let mut copy = sample_record(40, "Receipts/2026/a.png");
    copy.total_minor = Some("999".to_string());
    copy.source = MoneySource::Read;
    let copy_bytes = record_bytes(&copy);
    let conflict_names = [
        format!("{} (conflicted copy).json", first.sha256),
        format!("{} - copy.json", first.sha256),
        format!("{}.json.sync-conflict-20260101-120000-ABCDEF", first.sha256),
    ];
    for name in &conflict_names {
        write_file(&dir.join(name), &copy_bytes);
    }
    let notes = [
        dir.join(format!("{}.json", invented_sha(45))),
        dir.join("notes.txt"),
        dir.join(".hidden.json"),
    ];
    // notes[0] is a damaged but valid hash name; the others are not records.
    write_file(&notes[0], b"not json");
    write_file(&notes[1], b"plain text");
    write_file(&notes[2], &record_bytes(&copy));

    let got = list(vault.path()).expect("records list");
    let shas: Vec<String> = got.iter().map(|record| record.sha256.clone()).collect();
    assert_eq!(
        shas,
        vec![
            first.sha256.clone(),
            second.sha256.clone(),
            third.sha256.clone()
        ]
    );
    assert_eq!(got[0], first);
    assert_eq!(got[1], second);
    assert_eq!(got[2], third);

    assert_eq!(read_file(&damaged_path), b"{damaged");
    assert_eq!(read_file(&newer_path), newer_bytes);
    for name in &conflict_names {
        assert_eq!(read_file(&dir.join(name)), copy_bytes);
    }
    assert_eq!(read_file(&notes[0]), b"not json");
    assert_eq!(read_file(&notes[1]), b"plain text");
    assert_eq!(read_file(&notes[2]), record_bytes(&copy));

    // A missing vault or missing money folder lists nothing.
    let empty = temp_dir("money-record-list-empty");
    assert!(list(empty.path()).expect("empty list").is_empty());
    fs::create_dir_all(empty.path().join(".ligpit")).expect(".ligpit");
    assert!(list(empty.path()).expect("empty list").is_empty());
}

#[test]
fn remove_deletes_only_valid_records_and_keeps_damaged_newer_and_conflict_copies() {
    let vault = temp_dir("money-record-remove");
    let dir = money_dir(vault.path());
    let good = sample_record(50, "Receipts/2026/a.png");
    write(vault.path(), &good).expect("record writes");
    let path = record_path(vault.path(), &good.sha256);

    let mut copy = good.clone();
    copy.total_minor = Some("1".to_string());
    let copy_bytes = record_bytes(&copy);
    let conflict = dir.join(format!("{} (conflicted copy).json", good.sha256));
    let sync_conflict = dir.join(format!(
        "{}.json.sync-conflict-20260101-120000-ABCDEF",
        good.sha256
    ));
    write_file(&conflict, &copy_bytes);
    write_file(&sync_conflict, &copy_bytes);

    assert!(remove(vault.path(), &good.sha256).expect("remove"));
    assert!(!path.exists());
    assert!(!remove(vault.path(), &good.sha256).expect("second remove"));
    assert_eq!(read_file(&conflict), copy_bytes);
    assert_eq!(read_file(&sync_conflict), copy_bytes);
    assert_eq!(read(vault.path(), &good.sha256).unwrap(), None);

    let damaged_sha = invented_sha(51);
    let damaged_path = record_path(vault.path(), &damaged_sha);
    write_file(&damaged_path, b"{damaged");
    assert!(matches!(
        remove(vault.path(), &damaged_sha),
        Err(MoneyStoreError::Corrupt { .. })
    ));
    assert_eq!(read_file(&damaged_path), b"{damaged");

    let newer_sha = invented_sha(52);
    let newer_path = record_path(vault.path(), &newer_sha);
    let newer_bytes = format!(
        r#"{{"version":2,"sha256":"{newer_sha}","last_known_rel_path":"Receipts/2026/b.png","doc_kind":"receipt","total_minor":"1","places":2,"currency":"PHP","money_direction":"out","amount_needs_check":false,"source":"typed"}}"#
    );
    write_file(&newer_path, newer_bytes.as_bytes());
    match remove(vault.path(), &newer_sha) {
        Err(MoneyStoreError::UnsupportedVersion { version, .. }) => assert_eq!(version, 2),
        other => panic!("expected unsupported version, got {other:?}"),
    }
    assert_eq!(read_file(&newer_path), newer_bytes.as_bytes());

    assert!(matches!(
        remove(vault.path(), "../escape"),
        Err(MoneyStoreError::InvalidHash)
    ));
    assert!(!remove(vault.path(), &invented_sha(53)).expect("missing remove"));

    // With only a conflict copy left, remove touches nothing.
    let only_conflict_sha = invented_sha(54);
    let only_conflict = dir.join(format!("{only_conflict_sha} (conflicted copy).json"));
    write_file(
        &only_conflict,
        &record_bytes(&sample_record(54, "Receipts/2026/c.png")),
    );
    assert!(!remove(vault.path(), &only_conflict_sha).expect("missing canonical"));
    assert!(only_conflict.exists());
}

fn reading(
    total_minor: Option<i64>,
    currency: Option<&str>,
    direction: Option<CoreDirection>,
    amount_needs_check: bool,
    currency_is_guess: bool,
) -> AmountReading {
    AmountReading {
        total_minor,
        currency: currency.map(ToString::to_string),
        money_direction: direction,
        amount_needs_check,
        currency_is_guess,
        reason: "invented",
    }
}

#[test]
fn reading_to_record_never_stores_a_guessed_currency_and_keeps_check_marks() {
    let guessed = reading(
        Some(1500),
        Some("PHP"),
        Some(CoreDirection::Out),
        false,
        true,
    );
    let record = MoneyRecord::from_reading(
        invented_sha(60),
        "Receipts/2026/guessed.png",
        DocKind::Receipt,
        &guessed,
    );
    assert_eq!(record.version, MONEY_RECORD_VERSION);
    assert_eq!(record.total_minor.as_deref(), Some("1500"));
    assert_eq!(record.currency, None, "a guessed currency is never stored");
    assert_eq!(record.places, 2, "scale still follows the guessed currency");
    assert_eq!(record.money_direction, Some(MoneyDirection::Out));
    assert!(!record.amount_needs_check);
    assert_eq!(record.source, MoneySource::Read);

    let guessed_yen = reading(Some(1500), Some("JPY"), Some(CoreDirection::In), true, true);
    let record = MoneyRecord::from_reading(
        invented_sha(61),
        "Receipts/2026/yen.png",
        DocKind::Receipt,
        &guessed_yen,
    );
    assert_eq!(record.currency, None);
    assert_eq!(record.places, 2, "unknown currency is kept in hundredths");
    assert_eq!(record.total_minor.as_deref(), Some("150000"));
    assert_eq!(record.money_direction, Some(MoneyDirection::In));
    assert!(record.amount_needs_check, "doubtful marks are kept");

    let known = reading(
        Some(1234),
        Some("USD"),
        Some(CoreDirection::NotPayment),
        true,
        false,
    );
    let backfill = MoneyRecord::from_backfill(
        invented_sha(62),
        "Receipts/2026/known.png",
        DocKind::Receipt,
        &known,
    );
    assert_eq!(backfill.currency.as_deref(), Some("USD"));
    assert_eq!(backfill.places, 2);
    assert_eq!(backfill.total_minor.as_deref(), Some("1234"));
    assert_eq!(backfill.money_direction, Some(MoneyDirection::NotPayment));
    assert!(backfill.amount_needs_check);
    assert_eq!(backfill.source, MoneySource::Backfill);

    let unknown = reading(None, None, None, true, false);
    let none_record = MoneyRecord::from_backfill(
        invented_sha(63),
        "Receipts/2026/none.png",
        DocKind::Other,
        &unknown,
    );
    assert_eq!(none_record.total_minor, None);
    assert_eq!(none_record.currency, None);
    assert_eq!(none_record.places, 2);
    assert_eq!(none_record.money_direction, None);
    assert!(none_record.amount_needs_check);
    assert_eq!(none_record.source, MoneySource::Backfill);

    assert_eq!(
        MoneyDirection::from(CoreDirection::Out),
        MoneyDirection::Out
    );
    assert_eq!(MoneyDirection::from(CoreDirection::In), MoneyDirection::In);
    assert_eq!(
        MoneyDirection::from(CoreDirection::NotPayment),
        MoneyDirection::NotPayment
    );
    assert_eq!(
        CoreDirection::from(MoneyDirection::NotPayment),
        CoreDirection::NotPayment
    );
    assert_eq!(
        DocKind::from(ligpit_lib::amounts::DocumentKind::PaymentScreenshot),
        DocKind::PaymentScreenshot
    );
    assert_eq!(
        ligpit_lib::amounts::DocumentKind::from(DocKind::PaymentScreenshot),
        ligpit_lib::amounts::DocumentKind::PaymentScreenshot
    );

    // A read/backfill record with no guessed currency round-trips through disk.
    let vault = temp_dir("money-reading-roundtrip");
    let mut stored = record.clone();
    stored.sha256 = invented_sha(64);
    stored.currency = Some("KWD".to_string());
    stored.places = 3;
    stored.source = MoneySource::Backfill;
    write(vault.path(), &stored).expect("record writes");
    assert_eq!(read(vault.path(), &stored.sha256).unwrap(), Some(stored));
}

#[test]
fn read_and_backfill_never_replace_a_typed_record() {
    let vault = temp_dir("money-typed-protection");
    let sha = invented_sha(70);
    let typed = sample_record(70, "Receipts/2026/typed.png");
    write(vault.path(), &typed).expect("typed record writes");
    let path = record_path(vault.path(), &sha);
    let typed_bytes = read_file(&path);

    let from_read = MoneyRecord::from_reading(
        &sha,
        "Receipts/2026/typed.png",
        DocKind::Receipt,
        &reading(
            Some(999),
            Some("PHP"),
            Some(CoreDirection::Out),
            true,
            false,
        ),
    );
    let from_backfill = MoneyRecord::from_backfill(
        &sha,
        "Receipts/2026/typed.png",
        DocKind::Receipt,
        &reading(
            Some(777),
            Some("PHP"),
            Some(CoreDirection::In),
            false,
            false,
        ),
    );
    for newcomer in [&from_read, &from_backfill] {
        match write(vault.path(), newcomer) {
            Err(MoneyStoreError::WouldReplaceTyped) => {}
            other => panic!("expected typed protection, got {other:?}"),
        }
        assert_eq!(read_file(&path), typed_bytes);
        assert_eq!(read(vault.path(), &sha).unwrap(), Some(typed.clone()));
    }

    // A typed record can replace itself, and read/backfill records can replace
    // each other when no typed record exists.
    let mut typed_update = typed.clone();
    typed_update.total_minor = Some("5000".to_string());
    write(vault.path(), &typed_update).expect("typed update writes");
    assert_eq!(read(vault.path(), &sha).unwrap().unwrap(), typed_update);

    let read_sha = invented_sha(71);
    let mut read_record = from_read.clone();
    read_record.sha256 = read_sha.clone();
    write(vault.path(), &read_record).expect("read record writes");
    let mut backfill_record = from_backfill.clone();
    backfill_record.sha256 = read_sha.clone();
    write(vault.path(), &backfill_record).expect("backfill may replace read");
    assert_eq!(
        read(vault.path(), &read_sha).unwrap().unwrap().source,
        MoneySource::Backfill
    );
    write(vault.path(), &read_record).expect("read may replace backfill");
    assert_eq!(
        read(vault.path(), &read_sha).unwrap().unwrap().source,
        MoneySource::Read
    );

    // A typed record still wins over read even after a backfill was saved.
    let mut typed_over_read = read_record.clone();
    typed_over_read.source = MoneySource::Typed;
    typed_over_read.total_minor = Some("42".to_string());
    write(vault.path(), &typed_over_read).expect("typed replaces read");
    assert!(matches!(
        write(vault.path(), &backfill_record),
        Err(MoneyStoreError::WouldReplaceTyped)
    ));
    assert_eq!(
        read(vault.path(), &read_sha)
            .unwrap()
            .unwrap()
            .total_minor
            .as_deref(),
        Some("42")
    );
}

fn money_record(total: &str, places: u8, currency: Option<&str>, needs_check: bool) -> MoneyRecord {
    let mut record = sample_record(80, "Receipts/2026/money.png");
    record.total_minor = Some(total.to_string());
    record.places = places;
    record.currency = currency.map(ToString::to_string);
    record.amount_needs_check = needs_check;
    record
}

#[test]
fn set_currency_rescales_exactly_for_zero_two_and_three_decimal_currencies() {
    let mut record = money_record("198000", 2, Some("PHP"), false);
    set_currency(&mut record, Some("JPY")).expect("PHP to JPY");
    assert_eq!(record.total_minor.as_deref(), Some("1980"));
    assert_eq!(record.places, 0);
    assert_eq!(record.currency.as_deref(), Some("JPY"));
    assert!(!record.amount_needs_check);
    set_currency(&mut record, Some("PHP")).expect("JPY to PHP");
    assert_eq!(record.total_minor.as_deref(), Some("198000"));
    assert_eq!(record.places, 2);
    assert_eq!(record.currency.as_deref(), Some("PHP"));

    set_currency(&mut record, Some("KWD")).expect("PHP to KWD");
    assert_eq!(record.total_minor.as_deref(), Some("1980000"));
    assert_eq!(record.places, 3);
    assert_eq!(record.currency.as_deref(), Some("KWD"));
    set_currency(&mut record, Some("PHP")).expect("KWD to PHP");
    assert_eq!(record.total_minor.as_deref(), Some("198000"));
    assert_eq!(record.places, 2);

    let mut record = money_record("1234", 2, Some("USD"), false);
    set_currency(&mut record, Some("KWD")).expect("USD to KWD");
    assert_eq!(record.total_minor.as_deref(), Some("12340"));
    assert_eq!(record.places, 3);
    set_currency(&mut record, Some("USD")).expect("KWD to USD");
    assert_eq!(record.total_minor.as_deref(), Some("1234"));
    assert_eq!(record.places, 2);

    let mut record = money_record("5", 0, Some("JPY"), false);
    set_currency(&mut record, Some("USD")).expect("JPY to USD");
    assert_eq!(record.total_minor.as_deref(), Some("500"));
    assert_eq!(record.places, 2);
    set_currency(&mut record, Some("KWD")).expect("USD to KWD");
    assert_eq!(record.total_minor.as_deref(), Some("5000"));
    assert_eq!(record.places, 3);
    set_currency(&mut record, Some("JPY")).expect("KWD to JPY");
    assert_eq!(record.total_minor.as_deref(), Some("5"));
    assert_eq!(record.places, 0);

    // No currency means hundredths when there is no number, and None can be
    // chosen as a target for rescaling too.
    let mut no_number = money_record("100", 2, Some("PHP"), false);
    no_number.total_minor = None;
    set_currency(&mut no_number, Some("KWD")).expect("no number KWD");
    assert_eq!(no_number.total_minor, None);
    assert_eq!(no_number.places, 3);
    assert_eq!(no_number.currency.as_deref(), Some("KWD"));
    set_currency(&mut no_number, None).expect("no number None");
    assert_eq!(no_number.places, 2);
    assert_eq!(no_number.currency, None);

    let mut with_number = money_record("1200", 2, Some("PHP"), true);
    set_currency(&mut with_number, Some("JPY")).expect("PHP to JPY marked");
    assert_eq!(with_number.total_minor.as_deref(), Some("12"));
    assert_eq!(with_number.places, 0);
    assert_eq!(with_number.currency.as_deref(), Some("JPY"));
    assert!(with_number.amount_needs_check, "check mark stays");

    let mut none_target = money_record("1200", 2, Some("PHP"), false);
    set_currency(&mut none_target, None).expect("PHP to None");
    assert_eq!(none_target.total_minor.as_deref(), Some("1200"));
    assert_eq!(none_target.places, 2);
    assert_eq!(none_target.currency, None);
    set_currency(&mut none_target, Some("JPY")).expect("None to JPY");
    assert_eq!(none_target.total_minor.as_deref(), Some("12"));
    assert_eq!(none_target.places, 0);

    // Lowercase input is normalised; unknown or malformed codes are refused.
    let mut lower = money_record("100", 2, Some("PHP"), false);
    set_currency(&mut lower, Some("jpy")).expect("lowercase code");
    assert_eq!(lower.currency.as_deref(), Some("JPY"));
    assert_eq!(lower.total_minor.as_deref(), Some("1"));
    for bad in ["", "ZZ", "ZZZ", "us", "US1", "philippine"] {
        let mut unchanged = lower.clone();
        assert!(
            matches!(
                set_currency(&mut unchanged, Some(bad)),
                Err(MoneyStoreError::InvalidCurrency)
            ),
            "accepted bad currency {bad:?}"
        );
        assert_eq!(
            unchanged, lower,
            "failed currency change leaves the record alone"
        );
    }
}

#[test]
fn set_currency_keeps_old_number_and_marks_lossy_rescale() {
    let mut lossy = money_record("123456", 2, Some("PHP"), false);
    set_currency(&mut lossy, Some("JPY")).expect("lossy PHP to JPY");
    assert_eq!(
        lossy.total_minor.as_deref(),
        Some("123456"),
        "old number kept"
    );
    assert_eq!(lossy.places, 2, "old scale kept with old number");
    assert_eq!(lossy.currency.as_deref(), Some("JPY"));
    assert!(lossy.amount_needs_check, "lossy change is marked");

    let vault = temp_dir("money-lossy-save");
    lossy.sha256 = invented_sha(81);
    write(vault.path(), &lossy).expect("marked lossy record writes");
    assert_eq!(
        read(vault.path(), &lossy.sha256).unwrap(),
        Some(lossy.clone())
    );

    let mut lossy_kwd = money_record("1005", 3, Some("KWD"), false);
    set_currency(&mut lossy_kwd, Some("USD")).expect("lossy KWD to USD");
    assert_eq!(lossy_kwd.total_minor.as_deref(), Some("1005"));
    assert_eq!(lossy_kwd.places, 3);
    assert_eq!(lossy_kwd.currency.as_deref(), Some("USD"));
    assert!(lossy_kwd.amount_needs_check);

    let mut lossy_to_none = money_record("1005", 3, Some("KWD"), false);
    set_currency(&mut lossy_to_none, None).expect("lossy KWD to None");
    assert_eq!(lossy_to_none.total_minor.as_deref(), Some("1005"));
    assert_eq!(lossy_to_none.places, 3);
    assert_eq!(lossy_to_none.currency, None);
    assert!(lossy_to_none.amount_needs_check);

    let mut exact = money_record("120000", 2, Some("PHP"), false);
    set_currency(&mut exact, Some("JPY")).expect("exact PHP to JPY");
    assert_eq!(exact.total_minor.as_deref(), Some("1200"));
    assert_eq!(exact.places, 0);
    assert_eq!(exact.currency.as_deref(), Some("JPY"));
    assert!(!exact.amount_needs_check);

    // A doubtful amount keeps its mark even through exact changes.
    let mut doubtful = money_record("120000", 2, Some("PHP"), true);
    set_currency(&mut doubtful, Some("JPY")).expect("doubtful exact");
    assert_eq!(doubtful.total_minor.as_deref(), Some("1200"));
    assert_eq!(doubtful.places, 0);
    assert!(doubtful.amount_needs_check);

    // Once marked lossy, changing back to the old currency keeps both the old
    // scale and the check mark rather than guessing a new number.
    let mut back = lossy.clone();
    set_currency(&mut back, Some("PHP")).expect("lossy back to PHP");
    assert_eq!(back.total_minor.as_deref(), Some("123456"));
    assert_eq!(back.places, 2);
    assert_eq!(back.currency.as_deref(), Some("PHP"));
    assert!(back.amount_needs_check);
}

#[test]
fn set_currency_refuses_overflow_without_changing_the_record_or_file() {
    let vault = temp_dir("money-overflow");
    let sha = invented_sha(82);
    let mut record = money_record(&i64::MAX.to_string(), 0, Some("JPY"), false);
    record.sha256 = sha.clone();
    write(vault.path(), &record).expect("record writes");
    let path = record_path(vault.path(), &sha);
    let before = read_file(&path);
    let before_record = record.clone();

    assert!(matches!(
        set_currency(&mut record, Some("USD")),
        Err(MoneyStoreError::Overflow)
    ));
    assert_eq!(
        record, before_record,
        "overflow leaves the record unchanged"
    );
    assert!(matches!(
        set_saved_currency(vault.path(), &sha, Some("USD")),
        Err(MoneyStoreError::Overflow)
    ));
    assert_eq!(
        read_file(&path),
        before,
        "overflow leaves the file byte-identical"
    );

    let mut min_record = money_record(&i64::MIN.to_string(), 0, Some("JPY"), false);
    min_record.sha256 = invented_sha(83);
    write(vault.path(), &min_record).expect("min record writes");
    let min_before = read_file(&record_path(vault.path(), &min_record.sha256));
    assert!(matches!(
        set_currency(&mut min_record, Some("KWD")),
        Err(MoneyStoreError::Overflow)
    ));
    let min_text = i64::MIN.to_string();
    assert_eq!(min_record.total_minor.as_deref(), Some(min_text.as_str()));
    assert_eq!(min_record.places, 0);
    assert!(matches!(
        set_saved_currency(vault.path(), &min_record.sha256, Some("KWD")),
        Err(MoneyStoreError::Overflow)
    ));
    assert_eq!(
        read_file(&record_path(vault.path(), &min_record.sha256)),
        min_before
    );

    let mut near = money_record("922337203685477581", 2, Some("USD"), false);
    // One more than i64::MAX / 10 cannot move to 3 places without overflow.
    assert!(matches!(
        set_currency(&mut near, Some("KWD")),
        Err(MoneyStoreError::Overflow)
    ));
    assert_eq!(near.total_minor.as_deref(), Some("922337203685477581"));
    // Moving down in scale is safe when exact.
    let mut safe = money_record("92233720368547700", 2, Some("USD"), false);
    set_currency(&mut safe, Some("JPY")).expect("safe downscale");
    assert_eq!(safe.total_minor.as_deref(), Some("922337203685477"));
    assert_eq!(safe.places, 0);

    // Bad saved places never causes a huge power or overflow.
    let mut bad_places = money_record("100", 255, None, false);
    assert!(matches!(
        set_currency(&mut bad_places, Some("USD")),
        Err(MoneyStoreError::InvalidField {
            field: "places",
            ..
        })
    ));
    assert_eq!(bad_places.total_minor.as_deref(), Some("100"));
    assert_eq!(bad_places.places, 255);

    // Missing record is left absent.
    let missing = invented_sha(84);
    assert!(set_saved_currency(vault.path(), &missing, Some("USD"))
        .expect("missing saved currency")
        .is_none());
    assert!(!record_path(vault.path(), &missing).exists());
}

#[test]
fn set_saved_currency_marks_a_chosen_currency_as_typed_and_none_keeps_source() {
    let vault = temp_dir("money-set-saved");
    let mut record = sample_record(85, "Receipts/2026/a.png");
    record.total_minor = Some("198000".to_string());
    record.places = 2;
    record.currency = Some("PHP".to_string());
    record.source = MoneySource::Backfill;
    write(vault.path(), &record).expect("record writes");
    let path = record_path(vault.path(), &record.sha256);
    let updated = set_saved_currency(vault.path(), &record.sha256, Some("JPY"))
        .expect("set saved currency")
        .expect("record exists");
    assert_eq!(updated.total_minor.as_deref(), Some("1980"));
    assert_eq!(updated.places, 0);
    assert_eq!(updated.currency.as_deref(), Some("JPY"));
    assert_eq!(
        updated.source,
        MoneySource::Typed,
        "choosing a currency is a typed answer"
    );
    assert_eq!(read(vault.path(), &record.sha256).unwrap(), Some(updated));
    assert_eq!(
        serde_json::from_slice::<Value>(&read_file(&path)).unwrap()["total_minor"],
        "1980"
    );

    // A previously read record becomes typed when the person picks for it.
    let mut read_record = sample_record(87, "Receipts/2026/read.png");
    read_record.total_minor = Some("150000".to_string());
    read_record.places = 2;
    read_record.currency = None;
    read_record.source = MoneySource::Read;
    write(vault.path(), &read_record).expect("read record writes");
    let updated = set_saved_currency(vault.path(), &read_record.sha256, Some("JPY"))
        .expect("set read currency")
        .expect("record exists");
    assert_eq!(updated.currency.as_deref(), Some("JPY"));
    assert_eq!(updated.total_minor.as_deref(), Some("1500"));
    assert_eq!(updated.places, 0);
    assert_eq!(updated.source, MoneySource::Typed);
    // A later read/backfill write is refused once typed.
    let mut reread = MoneyRecord::from_backfill(
        read_record.sha256.clone(),
        "Receipts/2026/read.png",
        DocKind::Receipt,
        &reading(
            Some(999),
            Some("USD"),
            Some(CoreDirection::Out),
            false,
            false,
        ),
    );
    reread.source = MoneySource::Backfill;
    assert!(matches!(
        write(vault.path(), &reread),
        Err(MoneyStoreError::WouldReplaceTyped)
    ));
    assert_eq!(
        read(vault.path(), &read_record.sha256).unwrap(),
        Some(updated)
    );

    // Choosing None is not a typed choice: the source stays as it was.
    let mut none_read = sample_record(88, "Receipts/2026/none.png");
    none_read.total_minor = Some("1200".to_string());
    none_read.places = 2;
    none_read.currency = Some("PHP".to_string());
    none_read.source = MoneySource::Read;
    write(vault.path(), &none_read).expect("none read writes");
    let updated = set_saved_currency(vault.path(), &none_read.sha256, None)
        .expect("clear read currency")
        .expect("record exists");
    assert_eq!(updated.currency, None);
    assert_eq!(updated.source, MoneySource::Read);
    let mut none_backfill = sample_record(89, "Receipts/2026/none-backfill.png");
    none_backfill.currency = None;
    none_backfill.source = MoneySource::Backfill;
    write(vault.path(), &none_backfill).expect("none backfill writes");
    let before = read_file(&record_path(vault.path(), &none_backfill.sha256));
    let updated = set_saved_currency(vault.path(), &none_backfill.sha256, None)
        .expect("choose nothing for backfill")
        .expect("record exists");
    assert_eq!(updated.source, MoneySource::Backfill);
    assert_eq!(
        read_file(&record_path(vault.path(), &none_backfill.sha256)),
        before,
        "choosing nothing leaves the saved record alone"
    );

    // Typed stays typed; lossy stays marked and still saves.
    record.sha256 = invented_sha(86);
    record.source = MoneySource::Typed;
    record.total_minor = Some("123456".to_string());
    record.places = 2;
    record.currency = Some("PHP".to_string());
    write(vault.path(), &record).expect("typed record writes");
    let updated = set_saved_currency(vault.path(), &record.sha256, Some("JPY"))
        .expect("lossy saved currency")
        .expect("record exists");
    assert_eq!(updated.total_minor.as_deref(), Some("123456"));
    assert_eq!(updated.places, 2);
    assert_eq!(updated.currency.as_deref(), Some("JPY"));
    assert!(updated.amount_needs_check);
    assert_eq!(updated.source, MoneySource::Typed);
    assert_eq!(read(vault.path(), &record.sha256).unwrap(), Some(updated));
}

#[test]
fn set_currency_marks_typed_only_when_a_currency_is_chosen() {
    let mut record = money_record("1200", 2, Some("PHP"), false);
    record.source = MoneySource::Read;
    set_currency(&mut record, None).expect("clear currency");
    assert_eq!(record.source, MoneySource::Read);
    set_currency(&mut record, Some("USD")).expect("choose currency");
    assert_eq!(record.source, MoneySource::Typed);
    let mut bad = record.clone();
    assert!(set_currency(&mut bad, Some("ZZZ")).is_err());
    assert_eq!(bad.source, MoneySource::Typed);
}

#[test]
fn carry_over_copies_a_typed_record_and_keeps_the_old_one() {
    let vault = temp_dir("money-carry-over");
    let old_sha = invented_sha(90);
    let mut old = sample_record(90, "Receipts/2026/original.png");
    old.kind_type = Some("bill".to_string());
    old.extra
        .insert("future".to_string(), json!({"kept": [1, 2, 3]}));
    write(vault.path(), &old).expect("old record writes");
    let old_path = record_path(vault.path(), &old_sha);
    let old_bytes = read_file(&old_path);

    let new_sha = invented_sha(91);
    let new_rel = "Receipts/2026/moved.png";
    let copied = carry_over(vault.path(), &old_sha, &new_sha, new_rel)
        .expect("typed record carries over")
        .expect("typed record copied");
    assert_eq!(copied.sha256, new_sha);
    assert_eq!(copied.last_known_rel_path, new_rel);
    assert_eq!(copied.doc_kind, old.doc_kind);
    assert_eq!(copied.kind_type, old.kind_type);
    assert_eq!(copied.total_minor, old.total_minor);
    assert_eq!(copied.places, old.places);
    assert_eq!(copied.currency, old.currency);
    assert_eq!(copied.money_direction, old.money_direction);
    assert_eq!(copied.amount_needs_check, old.amount_needs_check);
    assert_eq!(copied.source, MoneySource::Typed);
    assert_eq!(copied.extra, old.extra);
    assert_eq!(read(vault.path(), &new_sha).unwrap(), Some(copied.clone()));
    assert_eq!(read(vault.path(), &old_sha).unwrap(), Some(old.clone()));
    assert_eq!(
        read_file(&old_path),
        old_bytes,
        "old record kept byte-for-byte"
    );

    // Calling again targets an existing typed record: both are kept untouched.
    let new_bytes = read_file(&record_path(vault.path(), &new_sha));
    assert_eq!(
        carry_over(vault.path(), &old_sha, &new_sha, new_rel).expect("second carry over"),
        None
    );
    assert_eq!(read_file(&record_path(vault.path(), &new_sha)), new_bytes);
    assert_eq!(read_file(&old_path), old_bytes);

    // Same hash path update keeps source and fields.
    let same_path = "Receipts/2026/renamed.png";
    let renamed = carry_over(vault.path(), &new_sha, &new_sha, same_path)
        .expect("same hash rename")
        .expect("record updated");
    assert_eq!(renamed.last_known_rel_path, same_path);
    assert_eq!(renamed.sha256, new_sha);
    assert_eq!(read(vault.path(), &new_sha).unwrap(), Some(renamed));
}

#[test]
fn carry_over_leaves_read_and_backfill_records_to_be_worked_out_again() {
    let vault = temp_dir("money-carry-over-read");
    let old = MoneyRecord::from_reading(
        invented_sha(95),
        "Receipts/2026/read.png",
        DocKind::Receipt,
        &reading(
            Some(500),
            Some("PHP"),
            Some(CoreDirection::Out),
            true,
            false,
        ),
    );
    write(vault.path(), &old).expect("read record writes");
    let read_sha = old.sha256.clone();
    let read_bytes = read_file(&record_path(vault.path(), &read_sha));
    let new_sha = invented_sha(96);
    assert_eq!(
        carry_over(
            vault.path(),
            &read_sha,
            &new_sha,
            "Receipts/2026/new-read.png"
        )
        .expect("read carry over"),
        None
    );
    assert!(!record_path(vault.path(), &new_sha).exists());
    assert_eq!(read_file(&record_path(vault.path(), &read_sha)), read_bytes);
    assert_eq!(read(vault.path(), &read_sha).unwrap(), Some(old));

    let backfill = MoneyRecord::from_backfill(
        invented_sha(97),
        "Receipts/2026/backfill.png",
        DocKind::Bill,
        &reading(
            Some(700),
            Some("USD"),
            Some(CoreDirection::In),
            false,
            false,
        ),
    );
    write(vault.path(), &backfill).expect("backfill record writes");
    let backfill_sha = backfill.sha256.clone();
    let backfill_bytes = read_file(&record_path(vault.path(), &backfill_sha));
    let new_sha2 = invented_sha(98);
    assert_eq!(
        carry_over(
            vault.path(),
            &backfill_sha,
            &new_sha2,
            "Receipts/2026/new-backfill.png"
        )
        .expect("backfill carry over"),
        None
    );
    assert!(!record_path(vault.path(), &new_sha2).exists());
    assert_eq!(
        read_file(&record_path(vault.path(), &backfill_sha)),
        backfill_bytes
    );

    // Missing old record is simply nothing to copy.
    assert_eq!(
        carry_over(
            vault.path(),
            &invented_sha(99),
            &invented_sha(100),
            "Receipts/2026/missing.png"
        )
        .expect("missing old"),
        None
    );
    assert!(!record_path(vault.path(), &invented_sha(100)).exists());
}

#[test]
fn carry_over_protects_typed_targets_and_never_changes_damaged_files() {
    let vault = temp_dir("money-carry-over-guards");
    let old_sha = invented_sha(101);
    let old = sample_record(101, "Receipts/2026/old.png");
    write(vault.path(), &old).expect("old typed writes");
    let old_path = record_path(vault.path(), &old_sha);
    let old_bytes = read_file(&old_path);

    // Existing typed at the new hash wins; both stay untouched.
    let target_sha = invented_sha(102);
    let mut existing_typed = sample_record(102, "Receipts/2026/target.png");
    existing_typed.total_minor = Some("999".to_string());
    write(vault.path(), &existing_typed).expect("target typed writes");
    let target_path = record_path(vault.path(), &target_sha);
    let target_bytes = read_file(&target_path);
    assert_eq!(
        carry_over(
            vault.path(),
            &old_sha,
            &target_sha,
            "Receipts/2026/target.png"
        )
        .expect("typed target"),
        None
    );
    assert_eq!(read_file(&target_path), target_bytes);
    assert_eq!(read_file(&old_path), old_bytes);

    // Existing read/backfill at the new hash is replaced by the typed copy.
    let read_sha = invented_sha(103);
    let read_record = MoneyRecord::from_reading(
        &read_sha,
        "Receipts/2026/read-target.png",
        DocKind::Receipt,
        &reading(
            Some(111),
            Some("PHP"),
            Some(CoreDirection::Out),
            false,
            false,
        ),
    );
    write(vault.path(), &read_record).expect("target read writes");
    let copied = carry_over(
        vault.path(),
        &old_sha,
        &read_sha,
        "Receipts/2026/read-target.png",
    )
    .expect("typed over read")
    .expect("copied");
    assert_eq!(copied.source, MoneySource::Typed);
    assert_eq!(copied.total_minor.as_deref(), Some("124000"));
    assert_eq!(read(vault.path(), &read_sha).unwrap(), Some(copied));
    assert_eq!(read_file(&old_path), old_bytes);

    // A damaged or newer target refuses and stays byte-identical.
    let corrupt_sha = invented_sha(104);
    let corrupt_path = record_path(vault.path(), &corrupt_sha);
    write_file(&corrupt_path, b"{ribbled");
    assert!(matches!(
        carry_over(
            vault.path(),
            &old_sha,
            &corrupt_sha,
            "Receipts/2026/corrupt.png"
        ),
        Err(MoneyStoreError::Corrupt { .. })
    ));
    assert_eq!(read_file(&corrupt_path), b"{ribbled");
    assert_eq!(read_file(&old_path), old_bytes);

    let newer_sha = invented_sha(105);
    let newer_path = record_path(vault.path(), &newer_sha);
    let newer_bytes = br#"{"version":2,"sha256":"105","future":true}"#;
    write_file(&newer_path, newer_bytes);
    assert!(matches!(
        carry_over(
            vault.path(),
            &old_sha,
            &newer_sha,
            "Receipts/2026/newer.png"
        ),
        Err(MoneyStoreError::UnsupportedVersion { version: 2, .. })
    ));
    assert_eq!(read_file(&newer_path), newer_bytes);
    assert_eq!(read_file(&old_path), old_bytes);

    // A damaged or newer old record refuses and creates no new file.
    let bad_old_sha = invented_sha(106);
    let bad_old_path = record_path(vault.path(), &bad_old_sha);
    write_file(&bad_old_path, b"not-json");
    let fresh_sha = invented_sha(107);
    assert!(matches!(
        carry_over(
            vault.path(),
            &bad_old_sha,
            &fresh_sha,
            "Receipts/2026/fresh.png"
        ),
        Err(MoneyStoreError::Corrupt { .. })
    ));
    assert_eq!(read_file(&bad_old_path), b"not-json");
    assert!(!record_path(vault.path(), &fresh_sha).exists());

    // Invalid inputs are refused before touching anything.
    assert!(matches!(
        carry_over(vault.path(), "../bad", &fresh_sha, "Receipts/2026/a.png"),
        Err(MoneyStoreError::InvalidHash)
    ));
    assert!(matches!(
        carry_over(vault.path(), &old_sha, "not-a-hash", "Receipts/2026/a.png"),
        Err(MoneyStoreError::InvalidHash)
    ));
    assert!(matches!(
        carry_over(vault.path(), &old_sha, &fresh_sha, "../escape.png"),
        Err(MoneyStoreError::InvalidPath { .. })
    ));
    assert!(!record_path(vault.path(), &fresh_sha).exists());
}

#[test]
fn sync_conflict_copies_are_ignored_by_read_write_and_recovery_and_never_removed() {
    let vault = temp_dir("money-sync-conflict");
    let dir = money_dir(vault.path());
    fs::create_dir_all(&dir).expect("money dir");
    let old_sha = invented_sha(110);
    let mut conflict_value = sample_record(110, "Receipts/2026/a.png");
    conflict_value.total_minor = Some("111".to_string());
    conflict_value.source = MoneySource::Typed;
    let conflict_bytes = record_bytes(&conflict_value);
    let copy_names = [
        format!("{old_sha} (conflicted copy).json"),
        format!("{old_sha} - copy.json"),
        format!("{old_sha}.json.sync-conflict-20260101-120000-ABCDEF"),
    ];
    for name in &copy_names {
        write_file(&dir.join(name), &conflict_bytes);
    }

    // Only a conflict copy exists: it is not read, not recovered and not removed.
    assert_eq!(read(vault.path(), &old_sha).expect("read canonical"), None);
    let new_sha = invented_sha(111);
    let recovered = recover_left_behind(vault.path(), &[(&new_sha, "Receipts/2026/a.png")])
        .expect("recover conflict-only");
    assert!(recovered.is_empty());
    assert!(!record_path(vault.path(), &new_sha).exists());
    assert!(!remove(vault.path(), &old_sha).expect("remove conflict-only"));
    for name in &copy_names {
        assert_eq!(read_file(&dir.join(name)), conflict_bytes);
    }

    // Writing the canonical record never merges or alters the copies.
    let mut canonical = sample_record(110, "Receipts/2026/a.png");
    canonical.total_minor = Some("222".to_string());
    write(vault.path(), &canonical).expect("canonical writes");
    assert_eq!(
        read(vault.path(), &old_sha).unwrap(),
        Some(canonical.clone())
    );
    let listed = list(vault.path()).expect("list");
    assert_eq!(listed.as_slice(), &[canonical.clone()]);
    for name in &copy_names {
        assert_eq!(read_file(&dir.join(name)), conflict_bytes);
    }

    // Removing the canonical record keeps every conflict copy untouched.
    assert!(remove(vault.path(), &old_sha).expect("remove canonical"));
    assert!(!record_path(vault.path(), &old_sha).exists());
    for name in &copy_names {
        assert_eq!(read_file(&dir.join(name)), conflict_bytes);
    }

    // A conflict copy claiming the same path is not a recovery owner either.
    let orphan_sha = invented_sha(112);
    let new_sha2 = invented_sha(113);
    let mut orphan_conflict = sample_record(112, "Receipts/2026/b.png");
    orphan_conflict.source = MoneySource::Typed;
    let orphan_conflict_path = dir.join(format!("{orphan_sha} (conflicted copy).json"));
    let orphan_conflict_bytes = record_bytes(&orphan_conflict);
    write_file(&orphan_conflict_path, &orphan_conflict_bytes);
    let recovered = recover_left_behind(vault.path(), &[(&new_sha2, "Receipts/2026/b.png")])
        .expect("recover ignores conflict copy");
    assert!(recovered.is_empty());
    assert!(!record_path(vault.path(), &new_sha2).exists());
    assert_eq!(read_file(&orphan_conflict_path), orphan_conflict_bytes);
}

#[test]
fn recover_left_behind_finds_a_unique_typed_record_for_a_moved_paper() {
    let vault = temp_dir("money-recover");
    let old_sha = invented_sha(120);
    let new_sha = invented_sha(121);
    let rel_path = "Receipts/2026/moved.png";
    let mut old = sample_record(120, rel_path);
    old.kind_type = Some("bill".to_string());
    old.extra
        .insert("future".to_string(), json!({"kept": true}));
    write(vault.path(), &old).expect("orphan writes");
    let old_path = record_path(vault.path(), &old_sha);
    let old_bytes = read_file(&old_path);

    seed_moved_metadata(vault.path(), &new_sha, rel_path);
    let recovered =
        recover_left_behind(vault.path(), &[(&new_sha, rel_path)]).expect("recovery runs");
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].sha256, new_sha);
    assert_eq!(recovered[0].last_known_rel_path, rel_path);
    assert_eq!(recovered[0].source, MoneySource::Typed);
    assert!(
        recovered[0].amount_needs_check,
        "a recovered amount must be checked"
    );
    assert_eq!(recovered[0].total_minor, old.total_minor);
    assert_eq!(recovered[0].kind_type, old.kind_type);
    assert_eq!(recovered[0].extra, old.extra);
    assert_eq!(
        read(vault.path(), &new_sha).unwrap(),
        Some(recovered[0].clone())
    );
    assert_eq!(read(vault.path(), &old_sha).unwrap(), Some(old.clone()));
    assert_eq!(read_file(&old_path), old_bytes, "orphan record kept");

    // Running again finds the new record already in place; nothing changes.
    let new_bytes = read_file(&record_path(vault.path(), &new_sha));
    let again =
        recover_left_behind(vault.path(), &[(&new_sha, rel_path)]).expect("second recovery");
    assert!(again.is_empty());
    assert_eq!(read_file(&record_path(vault.path(), &new_sha)), new_bytes);
    assert_eq!(read_file(&old_path), old_bytes);
}

#[test]
fn recover_left_behind_requires_moved_metadata_and_marks_amount_to_check() {
    let vault = temp_dir("money-recover-metadata");
    let old_sha = invented_sha(150);
    let new_sha = invented_sha(151);
    let rel_path = "Receipts/2026/same-name.png";
    let old = sample_record(150, rel_path);
    write(vault.path(), &old).expect("orphan writes");
    let old_bytes = read_file(&record_path(vault.path(), &old_sha));

    // No metadata for the new hash: the old paper was deleted and a new one
    // took its name, so nothing is carried over.
    let recovered = recover_left_behind(vault.path(), &[(&new_sha, rel_path)])
        .expect("missing new metadata recovery");
    assert!(recovered.is_empty());
    assert!(!record_path(vault.path(), &new_sha).exists());
    assert_eq!(read_file(&record_path(vault.path(), &old_sha)), old_bytes);

    // New metadata exists, but the old paper's metadata is still left behind:
    // the cases cannot be told apart safely, so nothing is guessed.
    seed_moved_metadata(vault.path(), &new_sha, rel_path);
    let mut old_metadata = metadata::Metadata::new(old_sha.clone(), rel_path);
    old_metadata.store = Some("Old deleted shop".to_string());
    metadata::write_metadata(vault.path(), &old_metadata).expect("old metadata writes");
    let recovered = recover_left_behind(vault.path(), &[(&new_sha, rel_path)])
        .expect("old metadata left recovery");
    assert!(recovered.is_empty());
    assert!(!record_path(vault.path(), &new_sha).exists());
    assert_eq!(read_file(&record_path(vault.path(), &old_sha)), old_bytes);

    // Another metadata record still claims the same path: not ours to give.
    metadata::remove_metadata(vault.path(), &old_sha).expect("old metadata removed");
    let other_sha = invented_sha(152);
    let mut other_metadata = metadata::Metadata::new(&other_sha, rel_path);
    other_metadata.store = Some("Another shop".to_string());
    metadata::write_metadata(vault.path(), &other_metadata).expect("other metadata writes");
    let recovered =
        recover_left_behind(vault.path(), &[(&new_sha, rel_path)]).expect("other owner recovery");
    assert!(recovered.is_empty());
    assert!(!record_path(vault.path(), &new_sha).exists());

    // Only when the old metadata is gone, the new one is at the path, and no
    // other record claims it does the typed amount follow and get marked.
    metadata::remove_metadata(vault.path(), &other_sha).expect("other metadata removed");
    let recovered =
        recover_left_behind(vault.path(), &[(&new_sha, rel_path)]).expect("clean moved recovery");
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].sha256, new_sha);
    assert_eq!(recovered[0].last_known_rel_path, rel_path);
    assert_eq!(recovered[0].source, MoneySource::Typed);
    assert!(recovered[0].amount_needs_check);
    assert_eq!(recovered[0].total_minor, old.total_minor);
    assert_eq!(read_file(&record_path(vault.path(), &old_sha)), old_bytes);

    // A metadata record for the new hash with only its path still counts as
    // "one exists for the new hash"; the old one is gone and no one else claims it.
    let minimal_vault = temp_dir("money-recover-minimal");
    write(minimal_vault.path(), &old).expect("orphan writes");
    let minimal_new_sha = invented_sha(153);
    metadata::write_metadata(
        minimal_vault.path(),
        &metadata::Metadata::new(&minimal_new_sha, rel_path),
    )
    .expect("minimal new metadata writes");
    let recovered = recover_left_behind(minimal_vault.path(), &[(&minimal_new_sha, rel_path)])
        .expect("minimal metadata recovery");
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].sha256, minimal_new_sha);
    assert!(recovered[0].amount_needs_check);

    // A metadata record for another hash that cannot be read safely might
    // still own the path, so metadata cannot tell the cases apart: skip.
    let damaged_vault = temp_dir("money-recover-damaged-other");
    write(damaged_vault.path(), &old).expect("orphan writes");
    let damaged_new_sha = invented_sha(154);
    seed_moved_metadata(damaged_vault.path(), &damaged_new_sha, rel_path);
    let unknown_owner_sha = invented_sha(155);
    write_file(
        &metadata::metadata_path(damaged_vault.path(), &unknown_owner_sha),
        b"{damaged",
    );
    let recovered = recover_left_behind(damaged_vault.path(), &[(&damaged_new_sha, rel_path)])
        .expect("damaged other owner recovery");
    assert!(recovered.is_empty());
    assert!(!record_path(damaged_vault.path(), &damaged_new_sha).exists());
}

#[test]
fn recover_left_behind_never_guesses_between_two_owners_and_keeps_others() {
    let vault = temp_dir("money-recover-ambiguous");
    let rel_path = "Receipts/2026/shared.png";
    let new_sha = invented_sha(130);
    let old_a = sample_record(131, rel_path);
    write(vault.path(), &old_a).expect("orphan A writes");
    let old_b_sha = invented_sha(132);
    let mut old_b = sample_record(132, rel_path);
    old_b.total_minor = Some("555".to_string());
    write(vault.path(), &old_b).expect("orphan B writes");
    let a_bytes = read_file(&record_path(vault.path(), &old_a.sha256));
    let b_bytes = read_file(&record_path(vault.path(), &old_b_sha));

    // Two orphan records name the same paper path: no guess, no new file.
    let recovered = recover_left_behind(vault.path(), &[(&new_sha, rel_path)])
        .expect("ambiguous recovery runs");
    assert!(recovered.is_empty());
    assert!(!record_path(vault.path(), &new_sha).exists());
    assert_eq!(
        read_file(&record_path(vault.path(), &old_a.sha256)),
        a_bytes
    );
    assert_eq!(read_file(&record_path(vault.path(), &old_b_sha)), b_bytes);

    // A unique orphan whose hash is still held by a paper elsewhere is left
    // alone, as is a record whose path matches no present paper.
    let held_sha = invented_sha(133);
    let held_orphan = sample_record(133, "Receipts/2026/elsewhere.png");
    write(vault.path(), &held_orphan).expect("held orphan writes");
    let held_bytes = read_file(&record_path(vault.path(), &held_sha));
    let other_new = invented_sha(134);
    let recovered = recover_left_behind(
        vault.path(),
        &[
            (&held_sha, "Archive/2026/elsewhere.png"),
            (&other_new, "Receipts/2026/elsewhere.png"),
        ],
    )
    .expect("held recovery runs");
    assert!(recovered.is_empty());
    assert!(!record_path(vault.path(), &other_new).exists());
    assert_eq!(read_file(&record_path(vault.path(), &held_sha)), held_bytes);

    let unmatched_orphan = sample_record(135, "Receipts/2026/unmatched.png");
    write(vault.path(), &unmatched_orphan).expect("unmatched writes");
    let unmatched_bytes = read_file(&record_path(vault.path(), &unmatched_orphan.sha256));
    let recovered = recover_left_behind(
        vault.path(),
        &[(&invented_sha(136), "Receipts/2026/somewhere-else.png")],
    )
    .expect("unmatched recovery runs");
    assert!(recovered.is_empty());
    assert_eq!(
        read_file(&record_path(vault.path(), &unmatched_orphan.sha256)),
        unmatched_bytes
    );

    // Two different present papers at the same path never guess.
    let unique_orphan = sample_record(137, "Receipts/2026/two-present.png");
    write(vault.path(), &unique_orphan).expect("unique writes");
    let u_bytes = read_file(&record_path(vault.path(), &unique_orphan.sha256));
    let present_a = invented_sha(138);
    let present_b = invented_sha(139);
    let recovered = recover_left_behind(
        vault.path(),
        &[
            (&present_a, "Receipts/2026/two-present.png"),
            (&present_b, "Receipts/2026/two-present.png"),
        ],
    )
    .expect("two present recovery runs");
    assert!(recovered.is_empty());
    assert!(!record_path(vault.path(), &present_a).exists());
    assert!(!record_path(vault.path(), &present_b).exists());
    assert_eq!(
        read_file(&record_path(vault.path(), &unique_orphan.sha256)),
        u_bytes
    );
}

#[test]
fn recover_left_behind_skips_damaged_newer_and_read_records_without_stopping() {
    let vault = temp_dir("money-recover-mixed");
    let dir = money_dir(vault.path());
    let new_sha = invented_sha(140);
    let rel_path = "Receipts/2026/good.png";
    let old_good = sample_record(141, rel_path);
    write(vault.path(), &old_good).expect("good orphan writes");
    let old_good_bytes = read_file(&record_path(vault.path(), &old_good.sha256));

    // A damaged file, a newer file and a read-source orphan do not stop the
    // unique typed orphan from being copied, and stay untouched.
    let damaged_sha = invented_sha(142);
    let damaged_path = record_path(vault.path(), &damaged_sha);
    write_file(&damaged_path, b"{damaged");
    let newer_sha = invented_sha(143);
    let newer_path = record_path(vault.path(), &newer_sha);
    let newer_bytes = br#"{"version":2,"sha256":"143","future":true}"#;
    write_file(&newer_path, newer_bytes);
    let read_orphan = MoneyRecord::from_reading(
        invented_sha(144),
        "Receipts/2026/read-orphan.png",
        DocKind::Receipt,
        &reading(
            Some(321),
            Some("PHP"),
            Some(CoreDirection::Out),
            false,
            false,
        ),
    );
    write(vault.path(), &read_orphan).expect("read orphan writes");
    let read_bytes = read_file(&record_path(vault.path(), &read_orphan.sha256));

    seed_moved_metadata(vault.path(), &new_sha, rel_path);
    let recovered =
        recover_left_behind(vault.path(), &[(&new_sha, rel_path)]).expect("mixed recovery runs");
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].sha256, new_sha);
    assert_eq!(recovered[0].source, MoneySource::Typed);
    assert!(recovered[0].amount_needs_check);
    assert_eq!(
        read_file(&record_path(vault.path(), &old_good.sha256)),
        old_good_bytes
    );
    assert_eq!(read_file(&damaged_path), b"{damaged");
    assert_eq!(read_file(&newer_path), newer_bytes);
    assert_eq!(
        read_file(&record_path(vault.path(), &read_orphan.sha256)),
        read_bytes
    );
    assert!(dir.join(format!("{damaged_sha}.json")).exists());

    // A read/backfill orphan alone is not copied.
    let only_read_new = invented_sha(145);
    let read_only_rel = "Receipts/2026/read-only.png";
    let read_only = MoneyRecord::from_backfill(
        invented_sha(146),
        read_only_rel,
        DocKind::Bill,
        &reading(Some(654), Some("USD"), Some(CoreDirection::In), true, false),
    );
    write(vault.path(), &read_only).expect("backfill orphan writes");
    let read_only_bytes = read_file(&record_path(vault.path(), &read_only.sha256));
    let recovered = recover_left_behind(vault.path(), &[(&only_read_new, read_only_rel)])
        .expect("read-only recovery runs");
    assert!(recovered.is_empty());
    assert!(!record_path(vault.path(), &only_read_new).exists());
    assert_eq!(
        read_file(&record_path(vault.path(), &read_only.sha256)),
        read_only_bytes
    );

    // A target that already has a typed record stays as it is; old is kept.
    let protected_new = invented_sha(147);
    let protected_rel = "Receipts/2026/protected.png";
    let protected_old = sample_record(148, protected_rel);
    write(vault.path(), &protected_old).expect("protected orphan writes");
    let protected_old_bytes = read_file(&record_path(vault.path(), &protected_old.sha256));
    let mut existing = sample_record(147, protected_rel);
    existing.total_minor = Some("777".to_string());
    write(vault.path(), &existing).expect("existing typed writes");
    let existing_bytes = read_file(&record_path(vault.path(), &protected_new));
    let recovered = recover_left_behind(vault.path(), &[(&protected_new, protected_rel)])
        .expect("protected recovery runs");
    assert!(recovered.is_empty());
    assert_eq!(
        read_file(&record_path(vault.path(), &protected_new)),
        existing_bytes
    );
    assert_eq!(
        read_file(&record_path(vault.path(), &protected_old.sha256)),
        protected_old_bytes
    );
}

struct Random(u64);

impl Random {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    fn next_u64(&mut self) -> u64 {
        let mut state = self.0;
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        self.0 = state;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, limit: u64) -> u64 {
        self.next_u64() % limit
    }

    fn yes(&mut self) -> bool {
        self.next_u64() & 1 == 1
    }

    fn sha(&mut self) -> String {
        let mut sha = String::with_capacity(64);
        for _ in 0..4 {
            sha.push_str(&format!("{:016x}", self.next_u64()));
        }
        sha
    }
}

fn random_record(rng: &mut Random, index: u64) -> MoneyRecord {
    let doc_kinds = [
        DocKind::Receipt,
        DocKind::Bill,
        DocKind::Invoice,
        DocKind::PaymentScreenshot,
        DocKind::Payslip,
        DocKind::Refund,
        DocKind::Quotation,
        DocKind::Other,
    ];
    let currencies: [Option<&str>; 8] = [
        None,
        Some("PHP"),
        Some("USD"),
        Some("EUR"),
        Some("JPY"),
        Some("KRW"),
        Some("KWD"),
        Some("BHD"),
    ];
    let directions = [
        None,
        Some(MoneyDirection::Out),
        Some(MoneyDirection::In),
        Some(MoneyDirection::NotPayment),
    ];
    let sources = [MoneySource::Read, MoneySource::Typed, MoneySource::Backfill];
    let mut record = MoneyRecord::new(
        format!("{index:016x}{}", rng.sha()),
        format!("Folder{}/Sub/invented-{index}.png", rng.below(7)),
        doc_kinds[rng.below(doc_kinds.len() as u64) as usize],
        sources[rng.below(sources.len() as u64) as usize],
    );
    record.sha256.truncate(64);
    if rng.yes() {
        record.kind_type = Some(format!("invented-type-{}", rng.below(100)));
    }
    let currency = currencies[rng.below(currencies.len() as u64) as usize];
    record.currency = currency.map(ToString::to_string);
    record.places = currency
        .and_then(ligpit_lib::amounts::decimal_places)
        .unwrap_or_else(|| rng.below(5) as u8);
    record.money_direction = directions[rng.below(directions.len() as u64) as usize];
    record.amount_needs_check = rng.yes();
    if rng.yes() {
        let magnitude = (rng.next_u64() % 100_000_000_000_000) as i64;
        let total = if rng.yes() && magnitude != 0 {
            -magnitude
        } else {
            magnitude
        };
        record.total_minor = Some(total.to_string());
    }
    if rng.below(3) == 0 {
        record.extra.insert(
            "future_field".to_string(),
            json!({
                "n": rng.below(1000),
                "ok": rng.yes(),
                "list": [rng.below(9), "invented"],
            }),
        );
    }
    record
}

#[test]
fn random_records_roundtrip_through_write_read_list_and_remove() {
    let vault = temp_dir("money-random-records");
    let mut rng = Random::new(11);
    let mut records = Vec::new();
    for index in 0..60u64 {
        let record = random_record(&mut rng, index);
        write(vault.path(), &record).expect("random record writes");
        let got = read(vault.path(), &record.sha256)
            .expect("random record reads")
            .expect("random record exists");
        assert_eq!(got, record, "random record roundtrip {index}");
        let path = record_path(vault.path(), &record.sha256);
        let first_bytes = read_file(&path);
        write(vault.path(), &record).expect("random record rewrites");
        assert_eq!(
            read_file(&path),
            first_bytes,
            "same record saves the same bytes {index}"
        );
        records.push(record);
    }
    let mut listed = list(vault.path()).expect("random list");
    let mut expected = records.clone();
    listed.sort_by(|left, right| left.sha256.cmp(&right.sha256));
    expected.sort_by(|left, right| left.sha256.cmp(&right.sha256));
    assert_eq!(listed, expected);

    for record in records.iter().step_by(2) {
        assert!(remove(vault.path(), &record.sha256).expect("random remove"));
        assert_eq!(read(vault.path(), &record.sha256).unwrap(), None);
    }
    let mut remaining: Vec<MoneyRecord> = records.iter().skip(1).step_by(2).cloned().collect();
    remaining.sort_by(|left, right| left.sha256.cmp(&right.sha256));
    assert_eq!(list(vault.path()).expect("remaining list"), remaining);
}

#[test]
fn random_currency_changes_keep_value_or_mark_loss_and_never_overflow() {
    let pairs: [(&str, u8); 7] = [
        ("JPY", 0),
        ("KRW", 0),
        ("USD", 2),
        ("PHP", 2),
        ("EUR", 2),
        ("KWD", 3),
        ("BHD", 3),
    ];
    let mut rng = Random::new(22);
    for iteration in 0..120 {
        let (start_code, start_places) = pairs[rng.below(pairs.len() as u64) as usize];
        let (target_code, target_places) = pairs[rng.below(pairs.len() as u64) as usize];
        let magnitude = (rng.next_u64() % 2_000_000_000_000) as i64;
        let value = if rng.yes() && magnitude != 0 {
            -magnitude
        } else {
            magnitude
        };
        let original_check = rng.yes();
        let mut record = money_record(
            &value.to_string(),
            start_places,
            Some(start_code),
            original_check,
        );
        let diff = i64::from(target_places.abs_diff(start_places));
        let factor = 10i64.pow(diff as u32);
        let (expected_total, expected_places, expected_currency, expected_check) =
            if target_places > start_places {
                (
                    value
                        .checked_mul(factor)
                        .expect("random test stays in range"),
                    target_places,
                    target_code,
                    original_check,
                )
            } else if target_places < start_places {
                if value % factor != 0 {
                    (value, start_places, target_code, true)
                } else {
                    (value / factor, target_places, target_code, original_check)
                }
            } else {
                (value, target_places, target_code, original_check)
            };
        set_currency(&mut record, Some(target_code)).expect("random currency change");
        let expected_total_text = expected_total.to_string();
        assert_eq!(
            record.total_minor.as_deref(),
            Some(expected_total_text.as_str()),
            "iteration {iteration}"
        );
        assert_eq!(record.places, expected_places, "iteration {iteration}");
        assert_eq!(
            record.currency.as_deref(),
            Some(expected_currency),
            "iteration {iteration}"
        );
        assert_eq!(
            record.amount_needs_check, expected_check,
            "iteration {iteration}"
        );

        // Going back to the starting currency returns the exact original value
        // when no digits were lost; after a loss the old number is kept and marked.
        set_currency(&mut record, Some(start_code)).expect("random return currency");
        let original_text = value.to_string();
        assert_eq!(
            record.total_minor.as_deref(),
            Some(original_text.as_str()),
            "iteration {iteration}"
        );
        assert_eq!(record.places, start_places, "iteration {iteration}");
        assert_eq!(
            record.currency.as_deref(),
            Some(start_code),
            "iteration {iteration}"
        );
        if expected_check != original_check || (target_places < start_places && value % factor != 0)
        {
            assert!(record.amount_needs_check, "iteration {iteration}");
        } else {
            assert_eq!(
                record.amount_needs_check, original_check,
                "iteration {iteration}"
            );
        }
    }

    // Full-range random values never panic and either convert exactly or
    // refuse with overflow while leaving the record unchanged.
    for iteration in 0..150 {
        let places = rng.below(5) as u8;
        let value = rng.next_u64() as i64;
        let target = match rng.below(8) {
            0 => None,
            1 => Some("JPY"),
            2 => Some("KRW"),
            3 => Some("USD"),
            4 => Some("PHP"),
            5 => Some("EUR"),
            6 => Some("KWD"),
            _ => Some("BHD"),
        };
        let mut record = money_record(&value.to_string(), places, Some("USD"), rng.yes());
        if record.currency.as_deref() == Some("USD") && places != 2 && !record.amount_needs_check {
            record.amount_needs_check = true;
        }
        let before = record.clone();
        let target_places = target
            .and_then(ligpit_lib::amounts::decimal_places)
            .unwrap_or(2);
        let diff = i64::from(target_places.abs_diff(places));
        let factor = 10i64.pow(diff as u32);
        let overflow = if target_places > places {
            value.checked_mul(factor).is_none()
        } else {
            false
        };
        match set_currency(&mut record, target) {
            Ok(()) => {
                assert!(
                    !overflow,
                    "overflow slipped through at iteration {iteration}"
                );
                assert!(record.places <= 4);
                assert!(record.total_minor.is_some());
            }
            Err(MoneyStoreError::Overflow) => {
                assert!(overflow, "unexpected overflow at iteration {iteration}");
                assert_eq!(
                    record, before,
                    "overflow changes nothing at iteration {iteration}"
                );
            }
            Err(other) => panic!("unexpected currency error: {other:?}"),
        }
    }
}

#[test]
fn random_carry_over_copies_typed_records_and_skips_worked_out_ones() {
    let vault = temp_dir("money-random-carry");
    let mut rng = Random::new(33);
    for iteration in 0..45u64 {
        let old = random_record(&mut rng, 10_000 + iteration);
        let old_source = old.source;
        write(vault.path(), &old).expect("random carry old writes");
        let old_path = record_path(vault.path(), &old.sha256);
        let old_bytes = read_file(&old_path);
        let new_sha = rng.sha();
        let new_rel = format!("Moved/invented-{iteration}.png");
        let got =
            carry_over(vault.path(), &old.sha256, &new_sha, &new_rel).expect("random carry over");
        assert_eq!(
            read_file(&old_path),
            old_bytes,
            "old bytes kept {iteration}"
        );
        if old_source == MoneySource::Typed {
            let copied = got.expect("typed copied");
            assert_eq!(copied.sha256, new_sha);
            assert_eq!(copied.last_known_rel_path, new_rel);
            assert_eq!(copied.doc_kind, old.doc_kind);
            assert_eq!(copied.kind_type, old.kind_type);
            assert_eq!(copied.total_minor, old.total_minor);
            assert_eq!(copied.places, old.places);
            assert_eq!(copied.currency, old.currency);
            assert_eq!(copied.money_direction, old.money_direction);
            assert_eq!(copied.amount_needs_check, old.amount_needs_check);
            assert_eq!(copied.extra, old.extra);
            assert_eq!(copied.source, MoneySource::Typed);
            let new_path = record_path(vault.path(), &new_sha);
            let new_bytes = read_file(&new_path);
            assert_eq!(read(vault.path(), &new_sha).unwrap(), Some(copied));
            assert_eq!(
                carry_over(vault.path(), &old.sha256, &new_sha, &new_rel).unwrap(),
                None
            );
            assert_eq!(read_file(&new_path), new_bytes);
            assert_eq!(read_file(&old_path), old_bytes);
        } else {
            assert_eq!(got, None, "read/backfill not copied {iteration}");
            assert!(!record_path(vault.path(), &new_sha).exists());
            assert_eq!(read(vault.path(), &old.sha256).unwrap(), Some(old));
        }
    }
}

#[test]
fn random_recovery_copies_only_a_unique_typed_orphan() {
    let mut rng = Random::new(44);
    for iteration in 0..28u64 {
        let vault = temp_dir("money-random-recover");
        let path = format!("Random/invented-{iteration}.png");
        let old_sha = rng.sha();
        let new_sha = rng.sha();
        match iteration % 4 {
            0 => {
                let mut record = random_record(&mut rng, 20_000 + iteration);
                record.sha256 = old_sha.clone();
                record.last_known_rel_path = path.clone();
                record.source = MoneySource::Typed;
                write(vault.path(), &record).expect("unique orphan writes");
                seed_moved_metadata(vault.path(), &new_sha, &path);
                let old_bytes = read_file(&record_path(vault.path(), &old_sha));
                let recovered = recover_left_behind(vault.path(), &[(&new_sha, path.as_str())])
                    .expect("unique recovery");
                assert_eq!(recovered.len(), 1, "iteration {iteration}");
                assert_eq!(recovered[0].sha256, new_sha);
                assert_eq!(recovered[0].last_known_rel_path, path);
                assert_eq!(recovered[0].source, MoneySource::Typed);
                assert!(recovered[0].amount_needs_check);
                assert_eq!(recovered[0].total_minor, record.total_minor);
                assert_eq!(recovered[0].kind_type, record.kind_type);
                assert_eq!(recovered[0].extra, record.extra);
                assert_eq!(read_file(&record_path(vault.path(), &old_sha)), old_bytes);
            }
            1 => {
                let mut record = random_record(&mut rng, 20_000 + iteration);
                record.sha256 = old_sha.clone();
                record.last_known_rel_path = path.clone();
                record.source = if rng.yes() {
                    MoneySource::Read
                } else {
                    MoneySource::Backfill
                };
                write(vault.path(), &record).expect("read orphan writes");
                let old_bytes = read_file(&record_path(vault.path(), &old_sha));
                let recovered = recover_left_behind(vault.path(), &[(&new_sha, path.as_str())])
                    .expect("read recovery");
                assert!(recovered.is_empty(), "iteration {iteration}");
                assert!(!record_path(vault.path(), &new_sha).exists());
                assert_eq!(read_file(&record_path(vault.path(), &old_sha)), old_bytes);
            }
            2 => {
                let mut record_a = random_record(&mut rng, 20_000 + iteration);
                record_a.sha256 = old_sha.clone();
                record_a.last_known_rel_path = path.clone();
                record_a.source = MoneySource::Typed;
                let old_b_sha = rng.sha();
                let mut record_b = random_record(&mut rng, 30_000 + iteration);
                record_b.sha256 = old_b_sha.clone();
                record_b.last_known_rel_path = path.clone();
                record_b.source = MoneySource::Typed;
                write(vault.path(), &record_a).expect("ambiguous A writes");
                write(vault.path(), &record_b).expect("ambiguous B writes");
                let a_bytes = read_file(&record_path(vault.path(), &old_sha));
                let b_bytes = read_file(&record_path(vault.path(), &old_b_sha));
                let recovered = recover_left_behind(vault.path(), &[(&new_sha, path.as_str())])
                    .expect("ambiguous recovery");
                assert!(recovered.is_empty(), "iteration {iteration}");
                assert!(!record_path(vault.path(), &new_sha).exists());
                assert_eq!(read_file(&record_path(vault.path(), &old_sha)), a_bytes);
                assert_eq!(read_file(&record_path(vault.path(), &old_b_sha)), b_bytes);
            }
            _ => {
                let mut record = random_record(&mut rng, 20_000 + iteration);
                record.sha256 = old_sha.clone();
                record.last_known_rel_path = path.clone();
                record.source = MoneySource::Typed;
                write(vault.path(), &record).expect("held orphan writes");
                let old_bytes = read_file(&record_path(vault.path(), &old_sha));
                let other_path = format!("Elsewhere/invented-{iteration}.png");
                let recovered = recover_left_behind(
                    vault.path(),
                    &[(&old_sha, other_path.as_str()), (&new_sha, path.as_str())],
                )
                .expect("held recovery");
                assert!(recovered.is_empty(), "iteration {iteration}");
                assert!(!record_path(vault.path(), &new_sha).exists());
                assert_eq!(read_file(&record_path(vault.path(), &old_sha)), old_bytes);
            }
        }
    }
}

#[test]
fn papers_and_metadata_are_byte_identical_after_all_store_operations() {
    let vault = temp_dir("money-papers-metadata-unchanged");
    add_paper_and_metadata(vault.path(), 200, "Receipts/2026/paper-a.png");
    add_paper_and_metadata(vault.path(), 201, "Bills/2026/paper-b.png");
    add_paper_and_metadata(vault.path(), 202, "Inbox/paper-c.png");
    // An extra metadata record and a sync conflict copy of it also stay intact.
    let conflict_meta = vault
        .path()
        .join(".ligpit")
        .join("metadata")
        .join(format!("{} (conflicted copy).json", invented_sha(201)));
    write_file(&conflict_meta, b"invented metadata conflict bytes\n");

    let money = money_dir(vault.path());
    let paths_without_money = |vault: &Path| -> Vec<PathBuf> {
        sorted_tree(vault)
            .into_iter()
            .filter(|path| !path.starts_with(&money))
            .collect()
    };
    let before_paths = paths_without_money(vault.path());
    let before = snapshot_without_money(vault.path());
    assert!(!before.is_empty());

    // A typed record, changed currency, carried-over copy and recovery.
    let typed_sha = invented_sha(210);
    let mut typed = sample_record(210, "Receipts/2026/paper-a.png");
    typed.total_minor = Some("198000".to_string());
    write(vault.path(), &typed).expect("typed writes");
    assert!(read(vault.path(), &typed_sha).unwrap().is_some());
    set_saved_currency(vault.path(), &typed_sha, Some("JPY")).expect("currency change");
    let carried = carry_over(
        vault.path(),
        &typed_sha,
        &invented_sha(211),
        "Receipts/2026/paper-a.png",
    )
    .expect("carry over")
    .expect("typed carried");
    assert_eq!(carried.sha256, invented_sha(211));
    let read_record = MoneyRecord::from_reading(
        invented_sha(212),
        "Bills/2026/paper-b.png",
        DocKind::Bill,
        &reading(
            Some(4500),
            Some("USD"),
            Some(CoreDirection::Out),
            true,
            true,
        ),
    );
    write(vault.path(), &read_record).expect("read record writes");
    let orphan_sha = invented_sha(213);
    let mut orphan = sample_record(213, "Inbox/paper-c.png");
    orphan.total_minor = Some("1200".to_string());
    write(vault.path(), &orphan).expect("orphan writes");
    let papers = [
        (invented_sha(200), "Receipts/2026/paper-a.png"),
        (invented_sha(201), "Bills/2026/paper-b.png"),
        (invented_sha(202), "Inbox/paper-c.png"),
    ];
    let papers_refs: Vec<(&str, &str)> = papers
        .iter()
        .map(|(sha, path)| (sha.as_str(), *path))
        .collect();
    let recovered = recover_left_behind(vault.path(), &papers_refs).expect("recovery");
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].sha256, invented_sha(202));
    assert!(recovered[0].amount_needs_check);
    let listed = list(vault.path()).expect("list");
    assert!(!listed.is_empty());

    // Damaged, newer and conflict copies are read/list/removed around but never changed.
    let dir = money_dir(vault.path());
    let damaged_sha = invented_sha(214);
    let damaged = record_path(vault.path(), &damaged_sha);
    write_file(&damaged, b"{damaged");
    let newer_sha = invented_sha(215);
    let newer = record_path(vault.path(), &newer_sha);
    write_file(&newer, br#"{"version":2,"sha256":"215","future":true}"#);
    let conflict = dir.join(format!("{typed_sha} (conflicted copy).json"));
    write_file(&conflict, b"invented conflict bytes\n");
    assert!(read(vault.path(), &damaged_sha).is_err());
    assert!(remove(vault.path(), &damaged_sha).is_err());
    assert!(read(vault.path(), &newer_sha).is_err());
    assert!(remove(vault.path(), &newer_sha).is_err());
    assert!(!remove(vault.path(), &invented_sha(216)).unwrap());
    assert_eq!(read_file(&damaged), b"{damaged");
    assert_eq!(
        read_file(&newer),
        br#"{"version":2,"sha256":"215","future":true}"#
    );
    assert_eq!(read_file(&conflict), b"invented conflict bytes\n");

    // Removing a valid record only touches its own money file.
    assert!(remove(vault.path(), &orphan_sha).expect("remove orphan record"));
    assert!(!record_path(vault.path(), &orphan_sha).exists());
    assert!(record_path(vault.path(), &typed_sha).exists());

    let after_paths = paths_without_money(vault.path());
    let after = snapshot_without_money(vault.path());
    assert_eq!(
        after_paths, before_paths,
        "no path outside .ligpit/money was added or removed"
    );
    assert_eq!(
        after, before,
        "papers and metadata records are byte-for-byte identical"
    );
}

#[test]
fn unknown_currency_records_are_hundredths_with_checked_conversion_and_exact_yen() {
    let guessed_kwd = reading(
        Some(12345),
        Some("KWD"),
        Some(CoreDirection::Out),
        false,
        true,
    );
    let lossy = MoneyRecord::from_reading(
        invented_sha(71),
        "Receipts/2026/lossy.png",
        DocKind::Receipt,
        &guessed_kwd,
    );
    assert_eq!(lossy.currency, None);
    assert_eq!(lossy.places, 2);
    assert_eq!(lossy.total_minor.as_deref(), Some("1234"));
    assert!(lossy.amount_needs_check, "dropped third decimal is marked");

    let huge = reading(
        Some(i64::MAX),
        Some("JPY"),
        Some(CoreDirection::Out),
        false,
        true,
    );
    let too_large = MoneyRecord::from_reading(
        invented_sha(72),
        "Receipts/2026/huge.png",
        DocKind::Receipt,
        &huge,
    );
    assert_eq!(too_large.currency, None);
    assert_eq!(too_large.places, 2);
    assert_eq!(
        too_large.total_minor, None,
        "too large never keeps a wrong number"
    );
    assert!(too_large.amount_needs_check);

    let backfill = MoneyRecord::from_backfill(
        invented_sha(73),
        "Receipts/2026/backfill.png",
        DocKind::Receipt,
        &reading(
            Some(1500),
            Some("JPY"),
            Some(CoreDirection::In),
            false,
            true,
        ),
    );
    assert_eq!(backfill.places, 2);
    assert_eq!(backfill.total_minor.as_deref(), Some("150000"));
    assert_eq!(backfill.currency, None);

    let mut unknown = MoneyRecord::from_reading(
        invented_sha(74),
        "Receipts/2026/yen.png",
        DocKind::Receipt,
        &reading(Some(98000), None, Some(CoreDirection::Out), false, false),
    );
    assert_eq!(unknown.places, 2);
    assert_eq!(unknown.total_minor.as_deref(), Some("98000"));
    set_currency(&mut unknown, Some("JPY")).expect("yen");
    assert_eq!(unknown.total_minor.as_deref(), Some("980"));
    assert_eq!(unknown.places, 0);
    assert_eq!(unknown.currency.as_deref(), Some("JPY"));
    assert!(!unknown.amount_needs_check);
}

#[test]
fn reading_normalises_known_currency_and_drops_unknown_non_guess() {
    let lowercase = reading(
        Some(1500),
        Some(" jpy "),
        Some(CoreDirection::Out),
        false,
        false,
    );
    let record = MoneyRecord::from_reading(
        invented_sha(67),
        "Receipts/2026/lower.png",
        DocKind::Receipt,
        &lowercase,
    );
    assert_eq!(record.currency.as_deref(), Some("JPY"));
    assert_eq!(record.places, 0);
    assert_eq!(record.total_minor.as_deref(), Some("1500"));

    let unknown = reading(
        Some(1500),
        Some("ZZZ"),
        Some(CoreDirection::Out),
        false,
        false,
    );
    let record = MoneyRecord::from_reading(
        invented_sha(68),
        "Receipts/2026/unknown.png",
        DocKind::Receipt,
        &unknown,
    );
    assert_eq!(record.currency, None);
    assert_eq!(record.places, 2);

    let vault = temp_dir("money-reading-normalised");
    write(vault.path(), &record).expect("normalised record writes");
    assert_eq!(read(vault.path(), &record.sha256).unwrap(), Some(record));
}

#[test]
fn record_extra_cannot_repeat_a_named_field() {
    let vault = temp_dir("money-extra-collision");
    let mut record = sample_record(69, "Receipts/2026/extra.png");
    record
        .extra
        .insert("source".to_string(), Value::String("typed".to_string()));
    assert!(matches!(
        write(vault.path(), &record),
        Err(MoneyStoreError::InvalidField { field: "extra", .. })
    ));
    assert!(!record_path(vault.path(), &record.sha256).exists());
}
