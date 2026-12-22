mod common;

use common::{sorted_tree, temp_dir, write_file};
use ligpit_lib::sync::{detect_synced_root, SyncKind};
use std::fs;
use std::path::Path;

#[test]
fn detects_icloud_drive_paths() {
    let temp = temp_dir("ligpit-sync-icloud");
    let cloud_docs = temp
        .path()
        .join("Library")
        .join("Mobile Documents")
        .join("com~apple~CloudDocs")
        .join("Documents");
    fs::create_dir_all(&cloud_docs).expect("icloud fixture should be created");
    assert_eq!(detect_synced_root(&cloud_docs), Some(SyncKind::ICloudDrive));

    let fake = temp
        .path()
        .join("iCloud Drive")
        .join("Inbox")
        .join("nested");
    assert_eq!(detect_synced_root(&fake), Some(SyncKind::ICloudDrive));

    let windows_style = temp.path().join("iCloudDrive").join("Ligpit Vault");
    assert_eq!(
        detect_synced_root(&windows_style),
        Some(SyncKind::ICloudDrive)
    );
}

#[test]
fn detects_google_drive_paths() {
    let temp = temp_dir("ligpit-sync-google");
    let drive = temp.path().join("Google Drive").join("My Drive");
    fs::create_dir_all(&drive).expect("google drive fixture should be created");
    assert_eq!(detect_synced_root(&drive), Some(SyncKind::GoogleDrive));

    let cloud_storage = temp
        .path()
        .join("Library")
        .join("CloudStorage")
        .join("GoogleDrive-person@example.com")
        .join("My Drive");
    fs::create_dir_all(&cloud_storage).expect("cloud storage fixture should be created");
    assert_eq!(
        detect_synced_root(&cloud_storage),
        Some(SyncKind::GoogleDrive)
    );
}

#[test]
fn detects_onedrive_paths() {
    let temp = temp_dir("ligpit-sync-onedrive");
    let personal = temp.path().join("OneDrive - Personal").join("Documents");
    fs::create_dir_all(&personal).expect("onedrive fixture should be created");
    assert_eq!(detect_synced_root(&personal), Some(SyncKind::OneDrive));

    let plain = temp.path().join("OneDrive").join("Vault").join("Inbox");
    assert_eq!(detect_synced_root(&plain), Some(SyncKind::OneDrive));
}

#[test]
fn detects_syncthing_by_marker_without_writing() {
    let temp = temp_dir("ligpit-sync-syncthing");
    let share = temp.path().join("shared-folder");
    let inbox = share.join("Ligpit Vault").join("Inbox");
    fs::create_dir_all(&inbox).expect("syncthing fixture should be created");
    fs::create_dir_all(share.join(".stfolder")).expect("marker should be created");
    let before = sorted_tree(temp.path());

    assert_eq!(detect_synced_root(&inbox), Some(SyncKind::Syncthing));
    assert_eq!(detect_synced_root(&share), Some(SyncKind::Syncthing));
    assert_eq!(
        detect_synced_root(&share.join(".stfolder").join("missing")),
        Some(SyncKind::Syncthing)
    );

    let after = sorted_tree(temp.path());
    assert_eq!(before, after, "detection must not create or change files");
}

#[test]
fn ordinary_local_folders_return_none_and_detection_never_writes() {
    let temp = temp_dir("ligpit-sync-local");
    let vault = temp.path().join("Documents").join("Ligpit Vault");
    let receipt = vault.join("Receipts").join("2026").join("receipt.pdf");
    write_file(&receipt, b"synthetic receipt");
    let before = sorted_tree(temp.path());

    assert_eq!(detect_synced_root(&vault), None);
    assert_eq!(detect_synced_root(&receipt), None);
    assert_eq!(
        detect_synced_root(temp.path().join("does-not-exist").join("file").as_path()),
        None
    );

    let after = sorted_tree(temp.path());
    assert_eq!(before, after, "detection must not create files");
    assert!(!temp.path().join("does-not-exist").exists());
}

#[test]
fn fake_relative_paths_are_classified_without_creating_them() {
    assert_eq!(
        detect_synced_root(Path::new("fake/iCloud Drive/Inbox")),
        Some(SyncKind::ICloudDrive)
    );
    assert_eq!(
        detect_synced_root(Path::new("fake/Google Drive/My Drive")),
        Some(SyncKind::GoogleDrive)
    );
    assert_eq!(
        detect_synced_root(Path::new("fake/OneDrive - Personal/Inbox")),
        Some(SyncKind::OneDrive)
    );
}

#[test]
fn sync_kind_serializes_with_the_planned_names() {
    let cases = [
        (SyncKind::ICloudDrive, "\"iCloudDrive\""),
        (SyncKind::GoogleDrive, "\"GoogleDrive\""),
        (SyncKind::OneDrive, "\"OneDrive\""),
        (SyncKind::Syncthing, "\"Syncthing\""),
    ];
    for (kind, expected) in cases {
        let json = serde_json::to_string(&kind).expect("sync kind should serialize");
        assert_eq!(json, expected);
    }
}

#[test]
fn ordinary_documents_folder_is_not_guessed_as_icloud() {
    let temp = temp_dir("ligpit-sync-docs");
    let vault = temp.path().join("Documents").join("Ligpit Vault");
    fs::create_dir_all(&vault).expect("documents fixture should be created");
    let before = sorted_tree(temp.path());

    assert_eq!(detect_synced_root(&vault), None);

    assert_eq!(sorted_tree(temp.path()), before);
}
