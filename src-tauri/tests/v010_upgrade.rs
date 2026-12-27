//! Opening a 0.1.0 folder, with 0.1.0's own index, changes no paper and no
//! saved detail.

mod common;

use common::temp_dir;
use image::DynamicImage;
use ligpit_lib::commands::{AppState, VaultState};
use ligpit_lib::money;
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(120);
const SHELVES: [&str; 6] = [
    "Receipts",
    "Warranties",
    "Bills",
    "IDs",
    "Medical",
    "Important",
];

struct QuietEngine;

impl OcrEngine for QuietEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: String::new(),
            lines: Vec::new(),
            engine: "quiet".to_string(),
            duration_ms: 0,
        })
    }
}

fn decode(text: &str) -> Vec<u8> {
    let (mut bits, mut have, mut out) = (0u32, 0u32, Vec::new());
    for byte in text.bytes().take_while(|byte| *byte != b'=') {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        bits = (bits << 6) | u32::from(value);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    out
}

fn unpack(into: &Path) {
    let stored: BTreeMap<String, String> =
        serde_json::from_str(include_str!("fixtures/v010-upgrade/folder.json")).expect("fixture");
    for (rel, text) in stored {
        let path = into.join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, decode(&text)).expect("file");
    }
    let settings = into.join("app-data/settings.json");
    let vault = serde_json::to_string(&into.join("Vault").to_string_lossy()).expect("path");
    let text = fs::read_to_string(&settings).expect("settings");
    fs::write(&settings, text.replace("\"@VAULT@\"", &vault)).expect("settings");
}

fn files_under(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).expect("list") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let rel = path.strip_prefix(root).expect("inside");
                let rel = rel.to_string_lossy().replace('\\', "/");
                found.insert(rel, fs::read(&path).expect("read"));
            }
        }
    }
    found
}

fn open(app_data: &Path) -> AppState {
    let state = AppState::new(app_data, Arc::new(QuietEngine));
    assert_eq!(state.vault_status().state, VaultState::Ready);
    assert!(state.wait_until_ocr_idle(WAIT));
    assert!(state.wait_until_money_idle(WAIT));
    state
}

/// The words of a reading, without the header lines a newer Ligpit adds to.
fn words(record: &[u8]) -> String {
    let text = String::from_utf8_lossy(record);
    text.split_once("\n\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default()
}

/// Every paper and saved record 0.1.0 left is still there, byte for byte.
/// A reading may gain header lines, and keeps every word.
fn nothing_changed(vault: &Path, before: &BTreeMap<String, Vec<u8>>) {
    let now = files_under(vault);
    for (rel, bytes) in before {
        if rel.starts_with(".ligpit/ocr/") {
            assert_eq!(now.get(rel).map(|b| words(b)), Some(words(bytes)), "{rel}");
        } else {
            assert_eq!(now.get(rel), Some(bytes), "{rel} changed or is gone");
        }
    }
    let papers = |map: &BTreeMap<String, Vec<u8>>| {
        map.keys()
            .filter(|rel| !rel.starts_with(".ligpit/"))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(papers(&now), papers(before), "a paper appeared");
}

/// What the drawers and the desk show, one line for each paper.
fn shown(state: &AppState) -> Vec<String> {
    let mut rows = state.list_inbox().expect("inbox");
    for shelf in SHELVES {
        rows.extend(state.list_shelf(shelf).expect("drawer"));
    }
    let mut lines: Vec<String> = rows
        .iter()
        .map(|row| {
            format!(
                "{}|{:?}|{:?}|{}",
                row.path, row.date, row.store, row.rotated_deg
            )
        })
        .collect();
    lines.sort();
    lines
}

fn amounts(vault: &Path) -> Vec<String> {
    let mut lines: Vec<String> = money::list(vault)
        .expect("amounts")
        .records
        .iter()
        .map(|record| {
            format!(
                "{}|{:?}|{:?}",
                record.last_known_rel_path, record.total_minor, record.currency
            )
        })
        .collect();
    lines.sort();
    lines
}

fn reminders(state: &AppState) -> Vec<String> {
    let mut lines: Vec<String> = state
        .list_reminders("2026-12-27")
        .expect("reminders")
        .iter()
        .map(|row| format!("{}|{}|{:?}", row.path, row.due_date, row.note))
        .collect();
    lines.sort();
    lines
}

#[test]
fn a_folder_and_index_from_010_open_with_nothing_changed() {
    let temp = temp_dir("ligpit-v010-upgrade");
    unpack(temp.path());
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    let before = files_under(&vault);
    let papers = before
        .keys()
        .filter(|rel| !rel.starts_with(".ligpit/"))
        .count();
    assert_eq!(papers, 35);

    let state = open(&app_data);
    nothing_changed(&vault, &before);
    let rows = shown(&state);
    assert_eq!(rows.len(), papers);
    let money = amounts(&vault);
    let due = reminders(&state);
    let read: Vec<&String> = money
        .iter()
        .filter(|line| !line.contains("|None|"))
        .collect();
    assert_eq!(read.len(), 8, "{money:#?}");
    for (paper, total) in [
        ("electricity", "250000"),
        ("water", "64000"),
        ("kettle", "110000"),
    ] {
        assert!(
            read.iter()
                .any(|line| line.contains(paper) && line.contains(total)),
            "{paper}"
        );
    }
    assert_eq!(due.len(), 10, "{due:#?}");
    // The record cut short by hand is reported, and left where it is.
    assert_eq!(state.vault_status().recovery.len(), 1);
    for word in ["pineapple", "tangerine", "kettle", "grocer"] {
        let answer = state.search(word).expect("search");
        assert!(
            format!("{answer:?}").contains(".png"),
            "{word} finds nothing"
        );
    }
    // The picture with a code stays a paper in Inbox until the person moves it.
    assert_eq!(state.qr_list().expect("codes").len(), 0);

    // Undo does not outlive the app that filed the paper: it refuses and moves nothing.
    let filed = state.list_shelf("Receipts").expect("receipts")[0].id;
    let refused = state.undo_filing(filed).expect_err("nothing to undo");
    assert_eq!(refused.code, "undoUnavailable");
    nothing_changed(&vault, &before);

    state.rebuild_index().expect("rebuild");
    assert!(state.wait_until_ocr_idle(WAIT));
    assert!(state.wait_until_money_idle(WAIT));
    nothing_changed(&vault, &before);
    assert_eq!(shown(&state), rows);
    assert_eq!(amounts(&vault), money);
    assert_eq!(reminders(&state), due);
    drop(state);

    let state = open(&app_data);
    nothing_changed(&vault, &before);
    assert_eq!(shown(&state), rows);
    assert_eq!(amounts(&vault), money);
    assert_eq!(reminders(&state), due);

    let settings: serde_json::Value =
        serde_json::from_slice(&fs::read(app_data.join("settings.json")).expect("settings"))
            .expect("settings");
    assert_eq!(settings["mute"], true);
    assert_eq!(settings["text_size"], 150);
    assert_eq!(settings["future_setting"], "kept");
}
