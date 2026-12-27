//! An id that left the index is never given to another paper, so an Undo that
//! still remembers it cannot land on the wrong row.

use ligpit_lib::db::Db;
use ligpit_lib::vault::{create_vault, reconcile_index};
use std::fs;

#[test]
fn a_rescan_does_not_give_a_removed_id_to_another_paper() {
    let temp = tempfile::tempdir().expect("temp");
    let vault = temp.path().join("Vault");
    create_vault(&vault).expect("vault");
    let db = Db::open_at(temp.path().join("index.sqlite3")).expect("db");

    fs::write(vault.join("Inbox/first.pdf"), b"invented first paper").expect("first");
    reconcile_index(&vault, &db).expect("first scan");
    let removed_id = db.files().expect("rows")[0].id;

    fs::remove_file(vault.join("Inbox/first.pdf")).expect("remove");
    assert!(db.remove_file_row(removed_id).expect("remove row"));
    fs::write(vault.join("Inbox/second.pdf"), b"invented second paper").expect("second");
    reconcile_index(&vault, &db).expect("second scan");

    let rows = db.files().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_ne!(rows[0].id, removed_id);
}
