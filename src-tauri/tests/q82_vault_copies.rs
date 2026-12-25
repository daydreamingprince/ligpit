//! A moved paper with identical copies in two places keeps one money record,
//! and every copy shows the amount through Remove and Undo. Fixtures are invented.

mod common;

use common::{read_file, sorted_tree, temp_dir, write_file, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
use ligpit_lib::commands::{AppState, VaultState};
use ligpit_lib::fsops;
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::money::{self, DocKind, MoneyDirection, MoneyRecord, MoneySource};
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::trash::{Trash, TrashError};
use ligpit_lib::vault;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct QuietEngine;

impl OcrEngine for QuietEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: String::new(),
            lines: Vec::new(),
            engine: "q82".to_string(),
            duration_ms: 0,
        })
    }
}

struct FakeTrash {
    root: PathBuf,
}

impl FakeTrash {
    fn new(root: PathBuf) -> Arc<Self> {
        fs::create_dir_all(&root).expect("fake Trash folder");
        Arc::new(Self { root })
    }
}

impl Trash for FakeTrash {
    fn can_trash(&self, _path: &Path) -> bool {
        true
    }

    fn trash(&self, path: &Path) -> Result<Option<PathBuf>, TrashError> {
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or(TrashError::Unavailable)?;
        let mut number = 1usize;
        loop {
            let candidate = if number == 1 {
                self.root.join(name)
            } else {
                self.root.join(format!("{number}-{name}"))
            };
            if fs::symlink_metadata(&candidate).is_err() {
                fs::rename(path, &candidate).map_err(|_| TrashError::Failed)?;
                return Ok(Some(candidate));
            }
            number += 1;
        }
    }
}

fn synthetic_png(seed: u8) -> Vec<u8> {
    let image = RgbImage::from_fn(16, 16, |x, y| {
        Rgb([
            seed,
            seed.wrapping_add((x * 3) as u8),
            seed.wrapping_add((y * 5) as u8),
        ])
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("PNG encodes");
    cursor.into_inner()
}

fn shown_money(state: &AppState, id: i64, expected_total: &str, expected_currency: Option<&str>) {
    let described = state.describe_files(&[id]).expect("describe paper");
    let view = described
        .first()
        .and_then(|item| item.suggestion.as_ref())
        .expect("suggestion for paper");
    let money = view.money.as_ref().expect("the copy still shows an amount");
    assert_eq!(money.total_minor.as_deref(), Some(expected_total));
    assert_eq!(money.currency.as_deref(), expected_currency);
}

#[test]
fn copies_in_two_places_follow_the_money_path_and_keep_the_amount_through_remove_and_undo() {
    let temp = temp_dir("ligpit-q82-vault-copies");
    let root = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    let trash = FakeTrash::new(temp.path().join("TestTrash"));
    vault::create_vault(&root).expect("vault");
    let bytes = synthetic_png(82);
    let copy_a = "Receipts/2026/invented-copy.png";
    let copy_b = "Warranties/2026/invented-copy.png";
    write_file(&root.join(copy_a), &bytes);
    write_file(&root.join(copy_b), &bytes);
    let sha = fsops::sha256_file(&root.join(copy_a)).expect("hash");
    let stale_path = "Bills/2024/invented-old-name.png";
    let mut metadata = Metadata::new(&sha, stale_path);
    metadata.store = Some("Corner Shop".to_string());
    metadata.item = Some("Invented Kettle".to_string());
    metadata.date = Some("2026-08-08".to_string());
    metadata::write_metadata(&root, &metadata).expect("metadata");
    let mut money = MoneyRecord::new(&sha, stale_path, DocKind::Receipt, MoneySource::Typed);
    money.total_minor = Some("125000".to_string());
    money.places = 2;
    money.currency = Some("PHP".to_string());
    money.money_direction = Some(MoneyDirection::Out);
    money.amount_needs_check = false;
    money::write(&root, &money).expect("money");

    let trash_dyn: Arc<dyn Trash> = trash.clone();
    let state = Arc::new(AppState::new_with_trash(
        &app_data,
        Arc::new(QuietEngine),
        trash_dyn,
    ));
    state.vault_use_existing(&root).expect("vault opens");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    let _ = state.wait_until_money_idle(std::time::Duration::from_secs(5));
    assert!(state.wait_until_ocr_idle(WAIT_TIMEOUT));

    let updated_metadata = metadata::read_metadata(&root, &sha)
        .expect("metadata reads")
        .expect("metadata exists");
    let updated_money = money::read(&root, &sha)
        .expect("money reads")
        .expect("money exists");
    let existing = [copy_a, copy_b];
    assert!(existing.contains(&updated_metadata.last_known_rel_path.as_str()));
    assert!(
        existing.contains(&updated_money.last_known_rel_path.as_str()),
        "the money record path stayed at the removed old place: {}",
        updated_money.last_known_rel_path
    );
    assert_eq!(
        updated_money.last_known_rel_path, updated_metadata.last_known_rel_path,
        "the money record follows the same copy as the metadata"
    );
    assert_eq!(updated_money.total_minor.as_deref(), Some("125000"));
    assert_eq!(updated_money.currency.as_deref(), Some("PHP"));

    let receipts = state
        .list_shelf("Receipts")
        .expect("Receipts shelf")
        .into_iter()
        .find(|row| row.sha256 == sha)
        .expect("Receipts copy");
    let warranties = state
        .list_shelf("Warranties")
        .expect("Warranties shelf")
        .into_iter()
        .find(|row| row.sha256 == sha)
        .expect("Warranties copy");
    shown_money(&state, receipts.id, "125000", Some("PHP"));
    shown_money(&state, warranties.id, "125000", Some("PHP"));

    // Remove one copy while the other stays: the shared amount stays on the
    // copy that is still there, and Undo brings the removed copy back with it.
    state.remove_file(receipts.id).expect("remove one copy");
    assert!(money::read(&root, &sha).expect("money reads").is_some());
    shown_money(&state, warranties.id, "125000", Some("PHP"));
    state
        .restore_removed(receipts.id)
        .expect("undo remove one copy");
    let receipts = state
        .list_shelf("Receipts")
        .expect("Receipts shelf")
        .into_iter()
        .find(|row| row.sha256 == sha)
        .expect("Receipts copy after undo");
    shown_money(&state, receipts.id, "125000", Some("PHP"));
    shown_money(&state, warranties.id, "125000", Some("PHP"));

    // Remove both copies, then Undo them back: the amount comes back with the
    // last copy and stays when the other copy is restored after it.
    state
        .remove_file(receipts.id)
        .expect("remove Receipts copy");
    state.remove_file(warranties.id).expect("remove last copy");
    assert!(money::read(&root, &sha).expect("money reads").is_none());
    state
        .restore_removed(warranties.id)
        .expect("restore last copy");
    let warranties = state
        .list_shelf("Warranties")
        .expect("Warranties shelf")
        .into_iter()
        .find(|row| row.sha256 == sha)
        .expect("Warranties copy restored");
    shown_money(&state, warranties.id, "125000", Some("PHP"));
    state
        .restore_removed(receipts.id)
        .expect("restore the other copy");
    let receipts = state
        .list_shelf("Receipts")
        .expect("Receipts shelf")
        .into_iter()
        .find(|row| row.sha256 == sha)
        .expect("Receipts copy restored");
    shown_money(&state, receipts.id, "125000", Some("PHP"));
    shown_money(&state, warranties.id, "125000", Some("PHP"));
    let kept_money = money::read(&root, &sha)
        .expect("money reads")
        .expect("shared money record still exists");
    assert_eq!(kept_money.total_minor.as_deref(), Some("125000"));
    assert_eq!(kept_money.currency.as_deref(), Some("PHP"));
    assert!(existing.contains(&kept_money.last_known_rel_path.as_str()));
    assert_eq!(read_file(&root.join(copy_a)), bytes);
    assert_eq!(read_file(&root.join(copy_b)), bytes);
    assert!(sorted_tree(&root)
        .iter()
        .all(|path| !path.ends_with(".tmp")));
}
