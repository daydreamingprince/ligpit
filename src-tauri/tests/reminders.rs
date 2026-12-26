mod common;

use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone, Timelike, Utc};
use common::{temp_dir, write_file};
use ligpit_lib::db::Db;
use ligpit_lib::fsops;
use ligpit_lib::metadata;
use ligpit_lib::reminders::{Notice, Notifier, ReminderError, Reminders, TickReport};
use ligpit_lib::vault;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

struct Fixture {
    _temp: tempfile::TempDir,
    vault: PathBuf,
    app_data: PathBuf,
}

fn new_fixture(prefix: &str) -> Fixture {
    let temp = temp_dir(prefix);
    let vault = temp.path().join("Vault");
    let app_data = temp.path().join("app-data");
    fs::create_dir_all(&app_data).expect("app data should be created");
    vault::create_vault(&vault).expect("vault should be created");
    Fixture {
        _temp: temp,
        vault,
        app_data,
    }
}

fn date(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).expect("test date should be valid")
}

/// Builds a local date and time with its UTC offset, for example 09:00 at
/// UTC+08:00. The offset is part of the input so tests never read the OS zone.
fn local(
    offset_hours: i32,
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
) -> DateTime<FixedOffset> {
    let offset = FixedOffset::east_opt(offset_hours * 3600).expect("offset");
    offset
        .with_ymd_and_hms(year, month, day, hour, minute, 0)
        .single()
        .expect("local time")
}

/// Builds the local reading of a UTC instant with the supplied offset.
fn from_utc(
    offset_hours: i32,
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
) -> DateTime<FixedOffset> {
    let offset = FixedOffset::east_opt(offset_hours * 3600).expect("offset");
    Utc.with_ymd_and_hms(year, month, day, hour, minute, 0)
        .single()
        .expect("utc time")
        .with_timezone(&offset)
}

fn add_paper(fixture: &Fixture, rel_path: &str, bytes: &[u8]) -> String {
    let path = fixture.vault.join(rel_path);
    write_file(&path, bytes);
    fsops::sha256_file(&path).expect("hash")
}

fn metadata_of(fixture: &Fixture, hash: &str) -> metadata::Metadata {
    metadata::read_metadata(&fixture.vault, hash)
        .expect("metadata read")
        .expect("metadata exists")
}

fn set_names(fixture: &Fixture, hash: &str, store: Option<&str>, item: Option<&str>) {
    let mut record = metadata_of(fixture, hash);
    record.store = store.map(str::to_string);
    record.item = item.map(str::to_string);
    metadata::write_metadata(&fixture.vault, &record).expect("write names");
}

#[derive(Default)]
struct RecordingNotifier {
    notices: Vec<Notice>,
}

impl Notifier for RecordingNotifier {
    fn notify(&mut self, notice: &Notice) -> bool {
        self.notices.push(notice.clone());
        true
    }
}

#[test]
fn coming_up_window_includes_day_30_and_excludes_day_31() {
    let fixture = new_fixture("ligpit-reminders-window");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let today = date(2027, 3, 1);

    let day_30 = add_paper(&fixture, "Bills/2027/day30.pdf", b"day 30 paper");
    let day_31 = add_paper(&fixture, "Bills/2027/day31.pdf", b"day 31 paper");
    book.set_reminder(&day_30, date(2027, 3, 31), Some("Due on day 30"))
        .expect("set day 30");
    book.set_reminder(&day_31, date(2027, 4, 1), Some("Due on day 31"))
        .expect("set day 31");

    let rows = book.coming_up(today).expect("coming up");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, day_30);
    assert_eq!(rows[0].due_date, date(2027, 3, 31));
}

#[test]
fn coming_up_orders_overdue_first_then_due_date() {
    let fixture = new_fixture("ligpit-reminders-order");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let today = date(2026, 3, 14);

    let later = add_paper(&fixture, "Bills/2026/later.pdf", b"later paper");
    let overdue_old = add_paper(&fixture, "Bills/2026/old.pdf", b"old overdue paper");
    let today_hash = add_paper(&fixture, "Bills/2026/today.pdf", b"today paper");
    let overdue_recent = add_paper(&fixture, "Bills/2026/recent.pdf", b"recent overdue paper");
    let hidden = add_paper(&fixture, "Bills/2026/hidden.pdf", b"hidden paper");

    book.set_reminder(&later, date(2026, 3, 20), None)
        .expect("set later");
    book.set_reminder(&overdue_old, date(2026, 3, 1), None)
        .expect("set old");
    book.set_reminder(&today_hash, today, None)
        .expect("set today");
    book.set_reminder(&overdue_recent, date(2026, 3, 10), None)
        .expect("set recent");
    book.set_reminder(&hidden, date(2026, 3, 15), None)
        .expect("set hidden");
    book.snooze_reminder(&hidden, today, date(2026, 3, 18))
        .expect("snooze hidden");

    let rows = book.coming_up(today).expect("coming up");
    let hashes: Vec<&str> = rows.iter().map(|row| row.sha256.as_str()).collect();
    assert_eq!(
        hashes,
        vec![
            overdue_old.as_str(),
            overdue_recent.as_str(),
            today_hash.as_str(),
            later.as_str()
        ]
    );
    assert_eq!(rows[0].title, "old.pdf");
    assert_eq!(rows[0].shelf.as_deref(), Some("Bills"));
}

#[test]
fn coming_up_handles_29_february_in_a_leap_year() {
    let fixture = new_fixture("ligpit-reminders-leap-window");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let today = date(2028, 2, 1);

    let leap_day = add_paper(&fixture, "IDs/2028/leap.pdf", b"leap day paper");
    let day_30 = add_paper(&fixture, "IDs/2028/day30.pdf", b"leap day 30 paper");
    let day_31 = add_paper(&fixture, "IDs/2028/day31.pdf", b"leap day 31 paper");
    book.set_reminder(&leap_day, date(2028, 2, 29), None)
        .expect("set leap day");
    book.set_reminder(&day_30, date(2028, 3, 2), None)
        .expect("set day 30");
    book.set_reminder(&day_31, date(2028, 3, 3), None)
        .expect("set day 31");

    let rows = book.coming_up(today).expect("coming up");
    let hashes: Vec<&str> = rows.iter().map(|row| row.sha256.as_str()).collect();
    assert_eq!(hashes, vec![leap_day.as_str(), day_30.as_str()]);
}

#[test]
fn snooze_hides_until_date_then_reappears_and_undo_restores() {
    let fixture = new_fixture("ligpit-reminders-snooze");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let hash = add_paper(&fixture, "Warranties/2026/warranty.pdf", b"warranty paper");

    book.set_reminder(&hash, date(2026, 3, 14), Some("Keep the receipt"))
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 16))
        .expect("snooze");

    let meta = metadata_of(&fixture, &hash);
    assert_eq!(meta.state, "snoozed");
    assert_eq!(meta.due_date.as_deref(), Some("2026-03-14"));
    assert_eq!(meta.snoozed_until.as_deref(), Some("2026-03-16"));
    assert_eq!(meta.reminder_note.as_deref(), Some("Keep the receipt"));

    assert!(book.coming_up(date(2026, 3, 14)).expect("list").is_empty());
    assert!(book.coming_up(date(2026, 3, 15)).expect("list").is_empty());
    assert_eq!(book.coming_up(date(2026, 3, 16)).expect("list").len(), 1);

    book.undo_snooze(&hash).expect("undo snooze");
    let meta = metadata_of(&fixture, &hash);
    assert_eq!(meta.state, "pending");
    assert_eq!(meta.snoozed_until, None);
    assert_eq!(meta.due_date.as_deref(), Some("2026-03-14"));
    assert_eq!(meta.reminder_note.as_deref(), Some("Keep the receipt"));
    assert!(matches!(
        book.undo_snooze(&hash),
        Err(ReminderError::NothingToUndo)
    ));
    assert_eq!(book.coming_up(date(2026, 3, 14)).expect("list").len(), 1);
}

#[test]
fn snooze_undo_restores_the_earlier_snooze_date() {
    let fixture = new_fixture("ligpit-reminders-resnooze");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let hash = add_paper(&fixture, "Bills/2026/resnooze.pdf", b"resnooze paper");

    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 16))
        .expect("first snooze");
    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 18))
        .expect("second snooze");
    assert_eq!(
        metadata_of(&fixture, &hash).snoozed_until.as_deref(),
        Some("2026-03-18")
    );

    book.undo_snooze(&hash).expect("undo second snooze");
    let meta = metadata_of(&fixture, &hash);
    assert_eq!(meta.state, "snoozed");
    assert_eq!(meta.snoozed_until.as_deref(), Some("2026-03-16"));
}

#[test]
fn snooze_reminder_refuses_today_or_a_past_date() {
    let fixture = new_fixture("ligpit-reminders-snooze-past");
    let hash = add_paper(&fixture, "Bills/2026/snooze-past.pdf", b"snooze past paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 20), None)
        .expect("set reminder");
    let today = date(2026, 3, 14);

    assert!(matches!(
        book.snooze_reminder(&hash, today, today),
        Err(ReminderError::InvalidSnoozeDate)
    ));
    assert!(matches!(
        book.snooze_reminder(&hash, today, date(2026, 3, 13)),
        Err(ReminderError::InvalidSnoozeDate)
    ));
    let unchanged = metadata_of(&fixture, &hash);
    assert_eq!(unchanged.state, "pending");
    assert_eq!(unchanged.snoozed_until, None);

    book.snooze_reminder(&hash, today, date(2026, 3, 15))
        .expect("snooze tomorrow");
    let changed = metadata_of(&fixture, &hash);
    assert_eq!(changed.state, "snoozed");
    assert_eq!(changed.snoozed_until.as_deref(), Some("2026-03-15"));
}

#[test]
fn snooze_ending_before_due_date_announces_once_with_future_date() {
    let fixture = new_fixture("ligpit-reminders-snooze-before-due");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let hash = add_paper(&fixture, "Bills/2026/year-end.pdf", b"year end bill paper");
    book.set_reminder(&hash, date(2026, 12, 30), Some("Pay before the year ends"))
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2026, 12, 25), date(2026, 12, 26))
        .expect("snooze before due date");

    let mut notifier = RecordingNotifier::default();
    let report = book
        .tick(local(0, 2026, 12, 26, 10, 0), &mut notifier)
        .expect("snooze ends before due date");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(notifier.notices[0].body, "year-end.pdf is due 30 Dec.");
    assert!(!notifier.notices[0].items[0].overdue);
    assert_eq!(
        book.tick(local(0, 2026, 12, 26, 10, 5), &mut notifier)
            .expect("snooze notice once"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 12, 30, 9, 0), &mut notifier)
            .expect("on the day still comes after a snooze notice"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 2);
    assert_eq!(notifier.notices[1].body, "year-end.pdf is due today.");
    assert_eq!(
        book.tick(local(0, 2026, 12, 30, 9, 5), &mut notifier)
            .expect("on the day once"),
        TickReport::default()
    );
}

#[test]
fn done_hides_keeps_history_and_undo_restores() {
    let fixture = new_fixture("ligpit-reminders-done");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let hash = add_paper(&fixture, "Bills/2026/done.pdf", b"done paper");

    book.set_reminder(&hash, date(2026, 3, 14), Some("Paid"))
        .expect("set reminder");
    book.done_reminder(&hash).expect("done");

    let meta = metadata_of(&fixture, &hash);
    assert_eq!(meta.state, "done");
    assert_eq!(meta.due_date.as_deref(), Some("2026-03-14"));
    assert_eq!(meta.reminder_note.as_deref(), Some("Paid"));
    assert!(book.coming_up(date(2026, 3, 14)).expect("list").is_empty());

    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    fresh.undo_done(&hash).expect("undo done after restart");
    let meta = metadata_of(&fixture, &hash);
    assert_eq!(meta.state, "pending");
    assert_eq!(meta.due_date.as_deref(), Some("2026-03-14"));
    assert_eq!(meta.reminder_note.as_deref(), Some("Paid"));
    assert_eq!(fresh.coming_up(date(2026, 3, 14)).expect("list").len(), 1);
    assert!(matches!(
        fresh.undo_done(&hash),
        Err(ReminderError::NothingToUndo)
    ));
}

#[test]
fn undo_done_restores_a_snoozed_reminder_as_snoozed() {
    let fixture = new_fixture("ligpit-reminders-done-snoozed");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let hash = add_paper(
        &fixture,
        "Bills/2026/snoozed-done.pdf",
        b"snoozed done paper",
    );

    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 20))
        .expect("snooze");
    book.done_reminder(&hash).expect("done");

    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    fresh.undo_done(&hash).expect("undo done");
    let meta = metadata_of(&fixture, &hash);
    assert_eq!(meta.state, "snoozed");
    assert_eq!(meta.snoozed_until.as_deref(), Some("2026-03-20"));
}

#[test]
fn set_reminder_replaces_values_and_clears_old_snooze_and_undo() {
    let fixture = new_fixture("ligpit-reminders-set");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let hash = add_paper(&fixture, "IDs/2026/id.pdf", b"id paper");

    book.set_reminder(&hash, date(2026, 3, 14), Some("First"))
        .expect("first set");
    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 20))
        .expect("snooze");
    book.set_reminder(&hash, date(2026, 4, 1), Some("  Second  "))
        .expect("second set");

    let meta = metadata_of(&fixture, &hash);
    assert_eq!(meta.state, "pending");
    assert_eq!(meta.due_date.as_deref(), Some("2026-04-01"));
    assert_eq!(meta.reminder_note.as_deref(), Some("Second"));
    assert_eq!(meta.snoozed_until, None);
    assert!(matches!(
        book.undo_snooze(&hash),
        Err(ReminderError::NothingToUndo)
    ));
}

#[test]
fn reminders_live_in_metadata_and_survive_deleting_the_index() {
    let fixture = new_fixture("ligpit-reminders-index");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let hash = add_paper(
        &fixture,
        "Bills/2027/2027-03-14_power.pdf",
        b"power bill paper",
    );

    book.set_reminder(&hash, date(2027, 3, 31), Some("Pay before lunch"))
        .expect("set reminder");

    let raw: serde_json::Value = serde_json::from_slice(
        &fs::read(metadata::metadata_path(&fixture.vault, &hash)).expect("metadata json"),
    )
    .expect("valid json");
    assert_eq!(raw["due_date"], "2027-03-31");
    assert_eq!(raw["reminder_note"], "Pay before lunch");
    assert_eq!(raw["state"], "pending");
    assert_eq!(raw["snoozed_until"], serde_json::Value::Null);

    let db = Db::open(&fixture.app_data).expect("open index");
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild index");
    assert_eq!(report.reminders, 1);
    let rows = db.reminders().expect("index reminders");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, hash);
    assert_eq!(rows[0].due_date, "2027-03-31");
    assert_eq!(rows[0].note.as_deref(), Some("Pay before lunch"));
    assert_eq!(rows[0].state, "pending");
    assert_eq!(rows[0].snoozed_until, None);

    let index_path = db.path().to_path_buf();
    drop(db);
    fs::remove_file(&index_path).expect("delete index");
    let _ = fs::remove_file(format!("{}-wal", index_path.display()));
    let _ = fs::remove_file(format!("{}-shm", index_path.display()));
    assert!(!index_path.exists());

    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let rows = fresh.coming_up(date(2027, 3, 1)).expect("coming up");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, hash);
    fresh
        .snooze_reminder(&hash, date(2027, 3, 10), date(2027, 3, 20))
        .expect("snooze after index delete");
    assert_eq!(
        metadata_of(&fixture, &hash).snoozed_until.as_deref(),
        Some("2027-03-20")
    );
}

#[test]
fn deleted_paper_disappears_and_is_never_announced() {
    let fixture = new_fixture("ligpit-reminders-deleted");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let rel = "Warranties/2026/removed.pdf";
    let hash = add_paper(&fixture, rel, b"deleted warranty paper");
    book.set_reminder(&hash, date(2026, 3, 14), Some("Check it"))
        .expect("set reminder");

    fs::remove_file(fixture.vault.join(rel)).expect("delete paper");
    assert!(book.coming_up(date(2026, 3, 14)).expect("list").is_empty());

    let mut notifier = RecordingNotifier::default();
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("tick");
    assert_eq!(report, TickReport::default());
    assert!(notifier.notices.is_empty());

    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let report = fresh
        .tick(local(0, 2026, 3, 14, 10, 0), &mut notifier)
        .expect("fresh tick");
    assert_eq!(report, TickReport::default());
    assert!(notifier.notices.is_empty());
    assert!(metadata::read_metadata(&fixture.vault, &hash)
        .expect("metadata read")
        .is_some());
}

#[test]
fn renamed_paper_is_still_announced_when_the_index_has_the_new_path() {
    let fixture = new_fixture("ligpit-reminders-renamed");
    let old_rel = "Bills/2026/old-name.pdf";
    let new_rel = "Bills/2026/new-name.pdf";
    let hash = add_paper(&fixture, old_rel, b"renamed paper bytes");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), Some("Renamed reminder"))
        .expect("set reminder");

    let db = Db::open(&fixture.app_data).expect("open index");
    vault::rebuild_index(&fixture.vault, &db).expect("index old path");
    fs::rename(fixture.vault.join(old_rel), fixture.vault.join(new_rel)).expect("rename paper");
    let mut row = db
        .files()
        .expect("list rows")
        .into_iter()
        .find(|row| row.sha256 == hash)
        .expect("old row");
    row.vault_rel_path = new_rel.to_string();
    assert!(db.update_filed_row(row.id, &row).expect("update row path"));
    assert_eq!(
        metadata_of(&fixture, &hash).last_known_rel_path.as_str(),
        old_rel,
        "metadata keeps the old path until a scan or edit updates it"
    );

    let mut indexed =
        Reminders::with_app_data_and_papers(&fixture.vault, &fixture.app_data, Arc::new(db));
    let rows = indexed.coming_up(date(2026, 3, 14)).expect("coming up");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, hash);
    assert_eq!(rows[0].path, new_rel);

    let mut notifier = RecordingNotifier::default();
    let report = indexed
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("tick renamed paper");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(notifier.notices[0].body, "new-name.pdf is due today.");
}

#[test]
fn deleted_paper_with_reused_name_is_silent_when_the_index_says_another_paper() {
    let fixture = new_fixture("ligpit-reminders-reused-name");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let rel = "Bills/2026/reused-name.pdf";
    let old_hash = add_paper(&fixture, rel, b"deleted paper bytes");
    book.set_reminder(&old_hash, date(2026, 3, 14), Some("Deleted reminder"))
        .expect("set old reminder");

    fs::remove_file(fixture.vault.join(rel)).expect("delete old paper");
    let new_hash = add_paper(&fixture, rel, b"different paper bytes");
    let mut new_record = metadata::Metadata::new(&new_hash, rel);
    new_record.store = Some("New Shop".to_string());
    metadata::write_metadata(&fixture.vault, &new_record).expect("write new metadata");

    let db = Db::open(&fixture.app_data).expect("open index");
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild index");
    let mut indexed =
        Reminders::with_app_data_and_papers(&fixture.vault, &fixture.app_data, Arc::new(db));

    assert!(indexed
        .coming_up(date(2026, 3, 14))
        .expect("list")
        .is_empty());
    let mut notifier = RecordingNotifier::default();
    let report = indexed
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("tick");
    assert_eq!(report, TickReport::default());
    assert!(notifier.notices.is_empty());
    assert!(metadata::read_metadata(&fixture.vault, &old_hash)
        .expect("read old metadata")
        .is_some());
}

#[test]
fn identical_bytes_share_one_reminder_and_one_notice() {
    let fixture = new_fixture("ligpit-reminders-identical");
    due_day_only(&fixture);
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let bytes = b"same invented warranty bytes";
    let first = add_paper(&fixture, "Warranties/2026/copy-one.pdf", bytes);
    let second = add_paper(&fixture, "Important/2026/copy-two.pdf", bytes);
    assert_eq!(first, second);

    book.set_reminder(&first, date(2026, 3, 14), Some("Shared"))
        .expect("set shared reminder");
    let rows = book.coming_up(date(2026, 3, 14)).expect("list");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, first);
    let chosen = rows[0].path.clone();

    let mut notifier = RecordingNotifier::default();
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("tick");
    assert_eq!(report.notices, 1);
    assert_eq!(report.reminders, 1);
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(notifier.notices[0].items.len(), 1);

    fs::remove_file(fixture.vault.join(&chosen)).expect("remove one copy");
    vault::scan_vault(&fixture.vault).expect("normal scan updates the recorded path");
    let rows = book.coming_up(date(2026, 3, 14)).expect("list");
    assert_eq!(rows.len(), 1);
    assert_ne!(rows[0].path, chosen);
    assert_eq!(rows[0].sha256, first);

    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("already announced before restart"),
        TickReport::default()
    );
    fresh
        .set_reminder(&first, date(2026, 3, 15), Some("Shared"))
        .expect("new due date");
    let report = fresh
        .tick(local(0, 2026, 3, 15, 9, 0), &mut notifier)
        .expect("fresh tick");
    assert_eq!(report.notices, 1);
    assert_eq!(notifier.notices.len(), 1);
}

struct ToggleNotifier {
    allow: bool,
    attempts: usize,
    notices: Vec<Notice>,
}

impl ToggleNotifier {
    fn new(allow: bool) -> Self {
        Self {
            allow,
            attempts: 0,
            notices: Vec::new(),
        }
    }
}

impl Notifier for ToggleNotifier {
    fn notify(&mut self, notice: &Notice) -> bool {
        self.attempts += 1;
        if self.allow {
            self.notices.push(notice.clone());
            true
        } else {
            false
        }
    }
}

#[test]
fn refused_notification_is_retried_once_allowed_and_not_repeated_after() {
    let fixture = new_fixture("ligpit-reminders-refused");
    let hash = add_paper(&fixture, "Bills/2026/refused.pdf", b"refused notice paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), Some("Pay today"))
        .expect("set reminder");

    let mut notifier = ToggleNotifier::new(false);
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("refused tick");
    assert_eq!(report, TickReport::default());
    assert_eq!(notifier.attempts, 1);
    assert!(notifier.notices.is_empty());

    notifier.allow = true;
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
        .expect("allowed tick");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.attempts, 2);
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(notifier.notices[0].body, "refused.pdf is due today.");

    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 10), &mut notifier)
            .expect("later tick"),
        TickReport::default()
    );
    assert_eq!(notifier.attempts, 2);
    assert_eq!(notifier.notices.len(), 1);

    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 14, 10, 0), &mut notifier)
            .expect("restart tick"),
        TickReport::default()
    );
    assert_eq!(notifier.attempts, 2);
    assert_eq!(notifier.notices.len(), 1);
}

#[test]
fn notice_fires_once_at_09_00_local_and_catch_up_fires_once_on_start() {
    let fixture = new_fixture("ligpit-reminders-notice-time");
    due_day_only(&fixture);
    let hash = add_paper(&fixture, "Bills/2026/rent-bill.pdf", b"rent bill paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), Some("Rent"))
        .expect("set reminder");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 8, 59), &mut notifier)
            .expect("before nine"),
        TickReport::default()
    );
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("at nine");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(notifier.notices[0].title, "Coming up in Ligpit");
    assert_eq!(notifier.notices[0].body, "rent-bill.pdf is due today.");
    assert_eq!(notifier.notices[0].items.len(), 1);
    assert_eq!(notifier.notices[0].items[0].sha256, hash);

    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("later same day"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 23, 59), &mut notifier)
            .expect("late same day"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 9, 0), &mut notifier)
            .expect("next day"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);

    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let mut fresh_notifier = RecordingNotifier::default();
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 14, 10, 0), &mut fresh_notifier)
            .expect("restart after announcement"),
        TickReport::default()
    );
    assert!(fresh_notifier.notices.is_empty());

    let caught = new_fixture("ligpit-reminders-notice-catchup");
    due_day_only(&caught);
    let hash = add_paper(&caught, "Bills/2026/catch-up.pdf", b"catch up paper");
    let mut catch_book = Reminders::with_app_data(&caught.vault, &caught.app_data);
    catch_book
        .set_reminder(&hash, date(2026, 3, 14), Some("Rent"))
        .expect("set catch up reminder");
    let mut catch_notifier = RecordingNotifier::default();
    assert_eq!(
        catch_book
            .tick(local(0, 2026, 3, 14, 10, 0), &mut catch_notifier)
            .expect("catch up"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(catch_notifier.notices.len(), 1);
    assert_eq!(catch_notifier.notices[0].body, "catch-up.pdf is due today.");
    assert_eq!(
        catch_book
            .tick(local(0, 2026, 3, 14, 10, 5), &mut catch_notifier)
            .expect("catch up once"),
        TickReport::default()
    );
    assert_eq!(catch_notifier.notices.len(), 1);
}

#[test]
fn two_papers_due_the_same_day_each_get_one_notice_while_running() {
    let fixture = new_fixture("ligpit-reminders-two-notices");
    due_day_only(&fixture);
    let first = add_paper(&fixture, "Bills/2026/first.pdf", b"first same day paper");
    let second = add_paper(&fixture, "Bills/2026/second.pdf", b"second same day paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&first, date(2026, 3, 14), None)
        .expect("set first");
    book.set_reminder(&second, date(2026, 3, 14), None)
        .expect("set second");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 8, 59), &mut notifier)
            .expect("before nine"),
        TickReport::default()
    );
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("at nine");
    assert_eq!(
        report,
        TickReport {
            notices: 2,
            reminders: 2
        }
    );
    assert_eq!(notifier.notices.len(), 2);
    assert!(notifier
        .notices
        .iter()
        .all(|notice| notice.items.len() == 1));
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 1), &mut notifier)
            .expect("after nine"),
        TickReport::default()
    );
}

#[test]
fn catch_up_fires_when_started_before_nine_or_after_due_date() {
    let fixture = new_fixture("ligpit-reminders-catch-up");
    due_day_only(&fixture);
    let hash = add_paper(&fixture, "IDs/2026/passport.pdf", b"passport paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(8, 2026, 3, 14, 8, 0), &mut notifier)
            .expect("early start"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(8, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("on time"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );

    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let mut repeated_notifier = RecordingNotifier::default();
    assert_eq!(
        fresh
            .tick(local(8, 2026, 3, 15, 0, 0), &mut repeated_notifier)
            .expect("restart after announcement"),
        TickReport::default()
    );
    assert!(repeated_notifier.notices.is_empty());

    let late = add_paper(
        &fixture,
        "IDs/2026/passport-late.pdf",
        b"late passport paper",
    );
    fresh
        .set_reminder(&late, date(2026, 3, 14), None)
        .expect("set late reminder");
    let mut overdue_notifier = RecordingNotifier::default();
    let report = fresh
        .tick(local(8, 2026, 3, 15, 0, 0), &mut overdue_notifier)
        .expect("midnight catch up");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        overdue_notifier.notices[0].body,
        "passport-late.pdf was due 14 Mar."
    );
    assert!(overdue_notifier.notices[0].items[0].overdue);
}

#[test]
fn local_midnight_uses_the_supplied_time_zone() {
    let fixture = new_fixture("ligpit-reminders-midnight");
    due_day_only(&fixture);
    let hash = add_paper(&fixture, "Bills/2026/midnight.pdf", b"midnight paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");

    let mut notifier = RecordingNotifier::default();
    // Local 23:59 on 13 March at UTC+08:00, even though UTC is still 13 March.
    assert_eq!(
        book.tick(from_utc(8, 2026, 3, 13, 15, 59), &mut notifier)
            .expect("before local midnight"),
        TickReport::default()
    );
    // Local 00:00 on 14 March is still before 09:00.
    assert_eq!(
        book.tick(from_utc(8, 2026, 3, 13, 16, 0), &mut notifier)
            .expect("local midnight"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(from_utc(8, 2026, 3, 14, 0, 59), &mut notifier)
            .expect("08:59 local"),
        TickReport::default()
    );
    let report = book
        .tick(from_utc(8, 2026, 3, 14, 1, 0), &mut notifier)
        .expect("09:00 local");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
}

#[test]
fn clock_changes_keep_the_notice_at_09_00_local() {
    // US spring forward on 8 March 2026: UTC-05:00 becomes UTC-04:00 at 07:00 UTC.
    let fixture = new_fixture("ligpit-reminders-spring");
    due_day_only(&fixture);
    let hash = add_paper(&fixture, "Bills/2026/spring.pdf", b"spring paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 8), None)
        .expect("set spring reminder");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(from_utc(-5, 2026, 3, 8, 6, 59), &mut notifier)
            .expect("before change"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(from_utc(-4, 2026, 3, 8, 12, 59), &mut notifier)
            .expect("08:59 after change"),
        TickReport::default()
    );
    let report = book
        .tick(from_utc(-4, 2026, 3, 8, 13, 0), &mut notifier)
        .expect("09:00 after change");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );

    // US fall back on 1 November 2026: UTC-04:00 becomes UTC-05:00 at 06:00 UTC.
    let fall = new_fixture("ligpit-reminders-fall");
    due_day_only(&fall);
    let hash = add_paper(&fall, "Bills/2026/fall.pdf", b"fall paper");
    let mut book = Reminders::with_app_data(&fall.vault, &fall.app_data);
    book.set_reminder(&hash, date(2026, 11, 1), None)
        .expect("set fall reminder");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(from_utc(-4, 2026, 11, 1, 5, 59), &mut notifier)
            .expect("before change"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(from_utc(-5, 2026, 11, 1, 13, 0), &mut notifier)
            .expect("08:00 after change"),
        TickReport::default()
    );
    let report = book
        .tick(from_utc(-5, 2026, 11, 1, 14, 0), &mut notifier)
        .expect("09:00 after change");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
}

#[test]
fn laptop_waking_after_a_week_sends_one_summary_not_a_burst() {
    let fixture = new_fixture("ligpit-reminders-wake");
    due_day_only(&fixture);
    let first = add_paper(&fixture, "Bills/2026/one.pdf", b"one paper");
    let second = add_paper(&fixture, "Bills/2026/two.pdf", b"two paper");
    let third = add_paper(&fixture, "Bills/2026/three.pdf", b"three paper");
    let fourth = add_paper(&fixture, "Bills/2026/four.pdf", b"four paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&first, date(2026, 3, 1), None)
        .expect("set first");
    book.set_reminder(&second, date(2026, 3, 3), None)
        .expect("set second");
    book.set_reminder(&third, date(2026, 3, 5), None)
        .expect("set third");
    book.set_reminder(&fourth, date(2026, 3, 8), None)
        .expect("set fourth");

    let mut notifier = RecordingNotifier::default();
    let report = book
        .tick(local(0, 2026, 3, 1, 10, 0), &mut notifier)
        .expect("morning before sleep");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    notifier.notices.clear();

    // The laptop slept for a week and wakes on 8 March at 11:00.
    let report = book
        .tick(local(0, 2026, 3, 8, 11, 0), &mut notifier)
        .expect("after week");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 3
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    let notice = &notifier.notices[0];
    assert_eq!(notice.items.len(), 3);
    assert!(notice.body.contains("3 reminders"), "body: {}", notice.body);
    let titles: Vec<&str> = notice
        .items
        .iter()
        .map(|item| item.title.as_str())
        .collect();
    assert_eq!(titles, vec!["two.pdf", "three.pdf", "four.pdf"]);

    assert_eq!(
        book.tick(local(0, 2026, 3, 8, 11, 5), &mut notifier)
            .expect("later same morning"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);

    // A restart on the same morning does not repeat what was already sent.
    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let mut fresh_notifier = RecordingNotifier::default();
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 8, 11, 0), &mut fresh_notifier)
            .expect("restart after week"),
        TickReport::default()
    );
    assert!(fresh_notifier.notices.is_empty());

    // A fresh launch after a week sums up everything missed at once too.
    let second = new_fixture("ligpit-reminders-wake-fresh");
    due_day_only(&second);
    let one = add_paper(&second, "Bills/2026/one.pdf", b"fresh one paper");
    let two = add_paper(&second, "Bills/2026/two.pdf", b"fresh two paper");
    let three = add_paper(&second, "Bills/2026/three.pdf", b"fresh three paper");
    let four = add_paper(&second, "Bills/2026/four.pdf", b"fresh four paper");
    let mut fresh = Reminders::with_app_data(&second.vault, &second.app_data);
    fresh
        .set_reminder(&one, date(2026, 3, 1), None)
        .expect("one");
    fresh
        .set_reminder(&two, date(2026, 3, 3), None)
        .expect("two");
    fresh
        .set_reminder(&three, date(2026, 3, 5), None)
        .expect("three");
    fresh
        .set_reminder(&four, date(2026, 3, 8), None)
        .expect("four");
    let mut fresh_notifier = RecordingNotifier::default();
    let report = fresh
        .tick(local(0, 2026, 3, 8, 11, 0), &mut fresh_notifier)
        .expect("fresh launch after week");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 4
        }
    );
    assert_eq!(fresh_notifier.notices.len(), 1);
    assert!(fresh_notifier.notices[0].body.contains("4 reminders"));
}

#[test]
fn travel_across_time_zones_does_not_repeat_or_fire_early() {
    let fixture = new_fixture("ligpit-reminders-travel");
    due_day_only(&fixture);
    let hash = add_paper(&fixture, "Warranties/2026/travel.pdf", b"travel paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");

    let mut notifier = RecordingNotifier::default();
    // 09:00 in Tokyo on 14 March (UTC+09:00).
    let report = book
        .tick(from_utc(9, 2026, 3, 14, 0, 0), &mut notifier)
        .expect("tokyo nine");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);

    // The same instant read in Los Angeles (UTC-07:00) is 10:00 on 13 March.
    assert_eq!(
        book.tick(from_utc(-7, 2026, 3, 14, 0, 0), &mut notifier)
            .expect("travel west"),
        TickReport::default()
    );
    // Later, local 09:00 on 14 March in Los Angeles must not send it again.
    assert_eq!(
        book.tick(from_utc(-7, 2026, 3, 14, 16, 0), &mut notifier)
            .expect("los angeles nine"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);

    // Starting before 09:00 in Tokyo, then crossing to Los Angeles, must not
    // fire early and still fires once at local 09:00 on the due date.
    let before = new_fixture("ligpit-reminders-travel-before");
    due_day_only(&before);
    let hash = add_paper(
        &before,
        "Warranties/2026/travel-two.pdf",
        b"travel two paper",
    );
    let mut book = Reminders::with_app_data(&before.vault, &before.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(from_utc(9, 2026, 3, 13, 20, 0), &mut notifier)
            .expect("tokyo early"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(from_utc(-7, 2026, 3, 13, 20, 0), &mut notifier)
            .expect("los angeles earlier date"),
        TickReport::default()
    );
    let report = book
        .tick(from_utc(-7, 2026, 3, 14, 16, 0), &mut notifier)
        .expect("los angeles nine");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
}

#[test]
fn future_saved_origin_is_replaced_once_in_the_notice_mark_not_the_record() {
    let fixture = new_fixture("ligpit-reminders-future-saved-origin");
    let hash = add_paper(
        &fixture,
        "Bills/2026/future-saved.pdf",
        b"future saved origin paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder_at(&hash, date(2026, 3, 14), None, local(0, 2027, 3, 1, 9, 0))
        .expect("set reminder with a clock a year ahead");
    let metadata_file = metadata::metadata_path(&fixture.vault, &hash);
    let before = fs::read(&metadata_file).expect("metadata before ticks");
    let saved: serde_json::Value = serde_json::from_slice(&before).expect("metadata json");
    assert_eq!(
        saved["reminderOriginUs"].as_i64(),
        Some(local(0, 2027, 3, 1, 9, 0).timestamp_micros())
    );

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 1, 9, 0), &mut notifier)
            .expect("corrected clock tick"),
        TickReport::default()
    );
    assert_eq!(
        fs::read(&metadata_file).expect("metadata after correction"),
        before,
        "the paper record must keep its saved origin"
    );
    let saved_mark: serde_json::Value =
        serde_json::from_slice(&fs::read(notice_ledger_path(&fixture)).expect("ledger"))
            .expect("ledger json");
    let folder = saved_mark["folders"]
        .as_object()
        .expect("folders")
        .values()
        .next()
        .expect("folder");
    let mark = &folder["announced"][hash.as_str()];
    assert_eq!(
        mark["undo_origin_us"].as_i64(),
        Some(local(0, 2026, 3, 1, 9, 0).timestamp_micros()),
        "the notice mark should carry the corrected start time: {mark}"
    );

    assert_eq!(
        book.tick(local(0, 2026, 3, 11, 9, 0), &mut notifier)
            .expect("three-day lead"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("due-day lead"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("no repeat"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 2);
    assert_eq!(
        fs::read(&metadata_file).expect("metadata after notices"),
        before,
        "notices and their corrected start time must not touch the paper record"
    );
}

#[test]
fn future_fallback_origin_is_replaced_once_in_the_notice_mark() {
    let fixture = new_fixture("ligpit-reminders-future-fallback-origin");
    let hash = add_paper(
        &fixture,
        "Bills/2026/future-fallback.pdf",
        b"future fallback origin paper",
    );
    let mut record = metadata::Metadata::new(&hash, "Bills/2026/future-fallback.pdf");
    record.state = "pending".to_string();
    record.due_date = Some("2026-03-14".to_string());
    metadata::write_metadata(&fixture.vault, &record).expect("write fallback metadata");
    let metadata_file = metadata::metadata_path(&fixture.vault, &hash);
    let before = fs::read(&metadata_file).expect("metadata before ticks");

    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 2, 1, 9, 0), &mut notifier)
            .expect("first observation creates fallback origin"),
        TickReport::default()
    );
    let ledger_path = notice_ledger_path(&fixture);
    let mut ledger: serde_json::Value =
        serde_json::from_slice(&fs::read(&ledger_path).expect("ledger")).expect("ledger json");
    let mark = ledger["folders"]
        .as_object_mut()
        .expect("folders")
        .values_mut()
        .next()
        .expect("folder")["announced"]
        .as_object_mut()
        .expect("announced")
        .get_mut(hash.as_str())
        .expect("mark");
    mark["fallback_origin_us"] = serde_json::json!(local(0, 2027, 3, 1, 9, 0).timestamp_micros());
    fs::write(
        &ledger_path,
        serde_json::to_vec(&ledger).expect("ledger bytes"),
    )
    .expect("write future fallback mark");

    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 1, 9, 0), &mut notifier)
            .expect("corrected clock tick"),
        TickReport::default()
    );
    assert_eq!(
        fs::read(&metadata_file).expect("metadata after correction"),
        before,
        "a fallback correction stays out of the paper record"
    );
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 11, 9, 0), &mut notifier)
            .expect("three-day lead"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("due-day lead"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 2);
    assert_eq!(
        fs::read(&metadata_file).expect("metadata after notices"),
        before,
        "no tick may add a saved origin to the paper record"
    );
}

#[test]
fn future_undo_origin_is_replaced_once_in_the_notice_mark() {
    let fixture = new_fixture("ligpit-reminders-future-undo-origin");
    let hash = add_paper(
        &fixture,
        "Bills/2026/future-undo.pdf",
        b"future undo origin paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder_at(&hash, date(2026, 3, 14), None, local(0, 2026, 2, 1, 9, 0))
        .expect("set reminder");
    book.done_reminder(&hash).expect("done");

    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    fresh
        .undo_done_at(&hash, local(0, 2027, 3, 1, 9, 0))
        .expect("undo with a clock a year ahead");
    let metadata_file = metadata::metadata_path(&fixture.vault, &hash);
    let before = fs::read(&metadata_file).expect("metadata after undo");
    let ledger_path = notice_ledger_path(&fixture);
    let ledger: serde_json::Value =
        serde_json::from_slice(&fs::read(&ledger_path).expect("ledger")).expect("ledger json");
    let mark = &ledger["folders"]
        .as_object()
        .expect("folders")
        .values()
        .next()
        .expect("folder")["announced"][hash.as_str()];
    assert_eq!(
        mark["undo_origin_us"].as_i64(),
        Some(local(0, 2027, 3, 1, 9, 0).timestamp_micros()),
        "undo should save its clock in the notice mark: {mark}"
    );

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 1, 9, 0), &mut notifier)
            .expect("corrected clock tick"),
        TickReport::default()
    );
    assert_eq!(
        fs::read(&metadata_file).expect("metadata after correction"),
        before,
        "the paper record must stay as Undo restored it"
    );
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 11, 9, 0), &mut notifier)
            .expect("three-day lead"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("due-day lead"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 2);
    assert_eq!(
        fs::read(&metadata_file).expect("metadata after notices"),
        before
    );
}

#[test]
fn a_wrong_clock_a_year_ahead_does_not_use_up_the_reminder() {
    let fixture = new_fixture("ligpit-reminders-wrong-clock");
    let hash = add_paper(&fixture, "Bills/2026/wrong-clock.pdf", b"wrong clock paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();

    let ahead = book
        .tick(local(0, 2027, 3, 14, 9, 0), &mut notifier)
        .expect("wrong clock ahead tick");
    assert_eq!(
        ahead,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);

    let corrected = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("corrected clock due date");
    assert_eq!(
        corrected,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 2);
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("corrected clock once"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 2);
}

#[test]
fn clock_set_backwards_does_not_repeat_a_notice() {
    let fixture = new_fixture("ligpit-reminders-backwards");
    due_day_only(&fixture);
    let first = add_paper(&fixture, "Bills/2026/back-one.pdf", b"back one paper");
    let second = add_paper(&fixture, "Bills/2026/back-two.pdf", b"back two paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&first, date(2026, 3, 14), None)
        .expect("set first");
    book.set_reminder(&second, date(2026, 3, 15), None)
        .expect("set second");

    let mut notifier = RecordingNotifier::default();
    book.tick(local(0, 2026, 3, 14, 9, 1), &mut notifier)
        .expect("first notice");
    assert_eq!(notifier.notices.len(), 1);

    // The clock is set back to 07:00 on the same day.
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 7, 0), &mut notifier)
            .expect("after clock set back"),
        TickReport::default()
    );
    // Passing 09:00 again on the same day must not repeat the notice.
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("second nine"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 9, 0), &mut notifier)
            .expect("next due date"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 2);
    assert_eq!(notifier.notices[1].items[0].sha256, second);
}

#[test]
fn snoozed_reminder_is_not_announced_until_snooze_ends() {
    let fixture = new_fixture("ligpit-reminders-snooze-notice");
    let hash = add_paper(&fixture, "Bills/2026/snoozed.pdf", b"snoozed notice paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 16))
        .expect("snooze");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("due day while snoozed"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 9, 0), &mut notifier)
            .expect("still snoozed"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 16, 0, 0), &mut notifier)
            .expect("snooze day before nine"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 16, 8, 59), &mut notifier)
            .expect("snooze day at 08:59"),
        TickReport::default()
    );
    let report = book
        .tick(local(0, 2026, 3, 16, 9, 0), &mut notifier)
        .expect("snooze ended");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices[0].body, "snoozed.pdf was due 14 Mar.");
    assert_eq!(
        book.tick(local(0, 2026, 3, 16, 9, 5), &mut notifier)
            .expect("once only"),
        TickReport::default()
    );

    // Snoozing after the due notice was delivered sends one notice when it ends.
    let after = new_fixture("ligpit-reminders-snooze-after");
    let hash = add_paper(&after, "Bills/2026/after.pdf", b"after notice paper");
    let mut book = Reminders::with_app_data(&after.vault, &after.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("due notice");
    assert_eq!(notifier.notices.len(), 1);
    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 16))
        .expect("snooze after notice");
    assert_eq!(
        book.tick(local(0, 2026, 3, 16, 9, 0), &mut notifier)
            .expect("snooze end notice"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 2);
    assert_eq!(notifier.notices[1].body, "after.pdf was due 14 Mar.");
    assert_eq!(
        book.tick(local(0, 2026, 3, 16, 9, 5), &mut notifier)
            .expect("once after snooze"),
        TickReport::default()
    );
    assert_eq!(
        Reminders::with_app_data(&after.vault, &after.app_data)
            .tick(local(0, 2026, 3, 16, 10, 0), &mut notifier)
            .expect("restart after snooze notice"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 2);
}

#[test]
fn undo_snooze_after_the_end_notice_does_not_repeat_the_due_notice() {
    let fixture = new_fixture("ligpit-reminders-undo-snooze-notice");
    let hash = add_paper(&fixture, "Bills/2026/undo-snooze.pdf", b"undo snooze paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 16))
        .expect("snooze");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 16, 9, 0), &mut notifier)
            .expect("snooze end notice"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    book.undo_snooze(&hash).expect("undo snooze");
    assert_eq!(
        book.tick(local(0, 2026, 3, 16, 9, 5), &mut notifier)
            .expect("no repeat after undo snooze"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(metadata_of(&fixture, &hash).state, "pending");
}

#[test]
fn leap_day_reminder_is_announced_on_29_february() {
    let fixture = new_fixture("ligpit-reminders-leap-notice");
    due_day_only(&fixture);
    let hash = add_paper(&fixture, "IDs/2028/leap-id.pdf", b"leap id paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2028, 2, 29), None)
        .expect("set leap reminder");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(8, 2028, 2, 28, 23, 59), &mut notifier)
            .expect("night before"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(8, 2028, 2, 29, 8, 59), &mut notifier)
            .expect("before nine"),
        TickReport::default()
    );
    let report = book
        .tick(local(8, 2028, 2, 29, 9, 0), &mut notifier)
        .expect("leap day nine");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices[0].body, "leap-id.pdf is due today.");
    assert_eq!(
        book.tick(local(8, 2028, 3, 1, 9, 0), &mut notifier)
            .expect("next day"),
        TickReport::default()
    );
}

#[test]
fn snooze_across_29_february_reappears_on_leap_day() {
    let fixture = new_fixture("ligpit-reminders-leap-snooze");
    let hash = add_paper(&fixture, "Bills/2028/feb.pdf", b"february bill paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2028, 2, 28), None)
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2028, 2, 28), date(2028, 2, 29))
        .expect("snooze to leap day");

    assert!(book.coming_up(date(2028, 2, 28)).expect("list").is_empty());
    assert_eq!(book.coming_up(date(2028, 2, 29)).expect("list").len(), 1);
}

#[test]
fn editing_a_note_does_not_announce_again_but_changing_the_date_does() {
    let fixture = new_fixture("ligpit-reminders-note-edit");
    let hash = add_paper(&fixture, "Bills/2026/note-edit.pdf", b"note edit paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), Some("First note"))
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("first due notice");
    assert_eq!(notifier.notices.len(), 1);

    book.set_reminder(&hash, date(2026, 3, 14), Some("Changed note"))
        .expect("edit note");
    assert_eq!(
        metadata_of(&fixture, &hash).reminder_note.as_deref(),
        Some("Changed note")
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("note edit is silent"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);

    book.set_reminder(&hash, date(2026, 3, 20), Some("Changed note"))
        .expect("change date");
    let report = book
        .tick(local(0, 2026, 3, 20, 9, 0), &mut notifier)
        .expect("changed date announces");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 2);
    assert_eq!(notifier.notices[1].body, "note-edit.pdf is due today.");
    assert_eq!(
        book.tick(local(0, 2026, 3, 20, 9, 5), &mut notifier)
            .expect("changed date once"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 2);
}

#[test]
fn changing_a_reminder_date_starts_a_new_notice_cycle() {
    let fixture = new_fixture("ligpit-reminders-same-date");
    let hash = add_paper(&fixture, "Bills/2026/moved.pdf", b"moved date paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("first due");
    assert_eq!(notifier.notices.len(), 1);

    // Setting the same date again keeps the note edit silent.
    book.set_reminder(&hash, date(2026, 3, 14), Some("New note"))
        .expect("set same date");
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("same date again"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 6), &mut notifier)
            .expect("once after same date"),
        TickReport::default()
    );

    // A new due date and a move back to an earlier date each get one notice.
    book.set_reminder(&hash, date(2026, 3, 20), Some("New note"))
        .expect("move later");
    book.tick(local(0, 2026, 3, 20, 9, 0), &mut notifier)
        .expect("new due");
    book.set_reminder(&hash, date(2026, 3, 14), Some("New note"))
        .expect("move back");
    assert_eq!(
        book.tick(local(0, 2026, 3, 21, 9, 0), &mut notifier)
            .expect("old due again"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 21, 9, 1), &mut notifier)
            .expect("once after move back"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 3);
}

#[test]
fn done_and_undo_keeps_a_restored_passed_lead_silent() {
    let fixture = new_fixture("ligpit-reminders-done-undo-notice");
    let hash = add_paper(&fixture, "Bills/2026/done-undo.pdf", b"done undo paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("due notice");
    assert_eq!(notifier.notices.len(), 1);

    book.done_reminder(&hash).expect("done");
    book.undo_done(&hash).expect("undo done");
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("restored lead already passed stays silent"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 6), &mut notifier)
            .expect("still silent"),
        TickReport::default()
    );
    assert_eq!(
        Reminders::with_app_data(&fixture.vault, &fixture.app_data)
            .tick(local(0, 2026, 3, 14, 10, 0), &mut notifier)
            .expect("restart after undo done stays silent"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);
}

#[test]
fn restarts_announce_an_overdue_paper_once_and_keep_older_records_unchanged() {
    let fixture = new_fixture("ligpit-reminders-restarts");
    let hash = add_paper(&fixture, "Bills/2026/overdue.pdf", b"overdue paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 13), Some("Overdue note"))
        .expect("set overdue reminder");

    let mut notifier = RecordingNotifier::default();
    let report = book
        .tick(local(0, 2026, 3, 14, 10, 0), &mut notifier)
        .expect("first start");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);

    let raw_metadata: serde_json::Value = serde_json::from_slice(
        &fs::read(metadata::metadata_path(&fixture.vault, &hash)).expect("metadata json"),
    )
    .expect("valid metadata json");
    let mut keys: Vec<&str> = raw_metadata
        .as_object()
        .expect("metadata object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "date",
            "due_date",
            "item",
            "last_known_rel_path",
            "reminderOriginUs",
            "reminder_note",
            "sha256",
            "snoozed_until",
            "state",
            "store",
            "version"
        ]
    );
    let ledger = fixture.app_data.join("reminders-notices.json");
    assert!(ledger.exists());
    let scan = vault::scan_vault(&fixture.vault).expect("normal scan ignores the notice ledger");
    assert!(scan.issues.is_empty(), "issues: {:?}", scan.issues);

    let db = Db::open(&fixture.app_data).expect("open index");
    let report = vault::rebuild_index(&fixture.vault, &db).expect("rebuild");
    assert_eq!(report.reminders, 1);
    let index_path = db.path().to_path_buf();
    drop(db);
    fs::remove_file(&index_path).expect("delete index");
    let _ = fs::remove_file(format!("{}-wal", index_path.display()));
    let _ = fs::remove_file(format!("{}-shm", index_path.display()));

    for start in 2..=5 {
        let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
        let mut fresh_notifier = RecordingNotifier::default();
        let report = fresh
            .tick(local(0, 2026, 3, 14, 10, 0), &mut fresh_notifier)
            .expect("later start");
        assert_eq!(report, TickReport::default(), "start {start}");
        assert!(fresh_notifier.notices.is_empty(), "start {start}");
    }
    let mut tomorrow = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let mut tomorrow_notifier = RecordingNotifier::default();
    assert_eq!(
        tomorrow
            .tick(local(0, 2026, 3, 15, 10, 0), &mut tomorrow_notifier)
            .expect("next day start"),
        TickReport::default()
    );
    assert!(tomorrow_notifier.notices.is_empty());
}

#[test]
fn missing_paper_cannot_be_given_a_reminder() {
    let fixture = new_fixture("ligpit-reminders-missing");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let missing = "a".repeat(64);
    assert!(matches!(
        book.set_reminder(&missing, date(2026, 3, 14), None),
        Err(ReminderError::PaperNotFound)
    ));
    assert!(matches!(
        book.done_reminder(&missing),
        Err(ReminderError::NoReminder)
    ));
    assert!(matches!(
        book.snooze_reminder(&missing, date(2026, 3, 13), date(2026, 3, 14)),
        Err(ReminderError::NoReminder)
    ));
}

#[test]
fn overdue_date_from_an_earlier_year_shows_the_year() {
    let fixture = new_fixture("ligpit-reminders-old-year");
    let hash = add_paper(&fixture, "Bills/2025/old.pdf", b"old year paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2025, 1, 3), Some("Old year reminder"))
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("old year tick");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(notifier.notices[0].body, "old.pdf was due 3 Jan 2025.");
}

#[test]
fn notice_title_uses_safe_saved_store_and_item() {
    let fixture = new_fixture("ligpit-reminders-title");
    due_day_only(&fixture);
    let both = add_paper(&fixture, "Bills/2026/water.pdf", b"water paper");
    let store_only = add_paper(&fixture, "Bills/2026/store.pdf", b"store only paper");
    let item_only = add_paper(&fixture, "Bills/2026/item.pdf", b"item only paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&both, date(2026, 3, 14), None)
        .expect("both");
    book.set_reminder(&store_only, date(2026, 3, 15), None)
        .expect("store");
    book.set_reminder(&item_only, date(2026, 3, 16), None)
        .expect("item");
    set_names(
        &fixture,
        &both,
        Some("Meridian\u{202e} Water"),
        Some("Water\u{0007}Bill"),
    );
    set_names(&fixture, &store_only, Some("Meridian\u{202e} Water"), None);
    set_names(&fixture, &item_only, None, Some("Water\u{0007}Bill"));

    let rows = book.coming_up(date(2026, 3, 14)).expect("list");
    assert_eq!(rows[0].title, "Water Bill, Meridian Water");
    assert_eq!(rows[1].title, "Meridian Water");
    assert_eq!(rows[2].title, "Water Bill");
    assert!(!rows[0].title.chars().any(char::is_control));
    assert!(!rows[0].title.contains('\u{202e}'));

    let mut notifier = RecordingNotifier::default();
    book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("both notice");
    assert_eq!(
        notifier.notices[0].body,
        "Water Bill, Meridian Water is due today."
    );
    notifier.notices.clear();
    book.tick(local(0, 2026, 3, 15, 9, 0), &mut notifier)
        .expect("store notice");
    assert_eq!(notifier.notices[0].body, "Meridian Water is due today.");
    notifier.notices.clear();
    book.tick(local(0, 2026, 3, 16, 9, 0), &mut notifier)
        .expect("item notice");
    assert_eq!(notifier.notices[0].body, "Water Bill is due today.");
    for notice in &notifier.notices {
        assert!(!notice.body.chars().any(char::is_control));
        assert!(!notice.body.contains('\u{202e}'));
    }
}

#[test]
fn damaged_deleted_and_unopenable_papers_do_not_stop_other_notices() {
    let fixture = new_fixture("ligpit-reminders-damaged");
    let good = add_paper(&fixture, "Bills/2026/good.pdf", b"good paper");
    let deleted = add_paper(&fixture, "Bills/2026/deleted.pdf", b"deleted paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&good, date(2026, 3, 14), None)
        .expect("set good");
    book.set_reminder(&deleted, date(2026, 3, 14), None)
        .expect("set deleted");
    fs::remove_file(fixture.vault.join("Bills/2026/deleted.pdf")).expect("delete paper");

    let damaged_hash = "b".repeat(64);
    fs::write(
        metadata::metadata_path(&fixture.vault, &damaged_hash),
        b"not valid json",
    )
    .expect("write damaged metadata");

    let directory_hash = "c".repeat(64);
    fs::create_dir_all(fixture.vault.join("Bills/2026/folder-paper.pdf"))
        .expect("make directory in paper place");
    let directory_body = serde_json::json!({
        "version": 1,
        "sha256": directory_hash,
        "last_known_rel_path": "Bills/2026/folder-paper.pdf",
        "store": null,
        "item": null,
        "date": null,
        "due_date": "2026-03-14",
        "reminder_note": null,
        "state": "pending",
        "snoozed_until": null
    });
    fs::write(
        metadata::metadata_path(&fixture.vault, &directory_hash),
        serde_json::to_vec(&directory_body).expect("json"),
    )
    .expect("write directory metadata");

    let mut notifier = RecordingNotifier::default();
    vault::testing::reset_hash_calls();
    vault::testing::reset_scan_calls();
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("tick with damaged papers");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(notifier.notices[0].body, "good.pdf is due today.");
    assert_eq!(vault::testing::hash_calls(), 0);
    assert_eq!(vault::testing::scan_calls(), 0);
}

#[test]
fn three_papers_due_the_same_day_give_one_summary_while_running() {
    let fixture = new_fixture("ligpit-reminders-three-summary");
    due_day_only(&fixture);
    let first = add_paper(&fixture, "Bills/2026/one.pdf", b"summary one paper");
    let second = add_paper(&fixture, "Bills/2026/two.pdf", b"summary two paper");
    let third = add_paper(&fixture, "Bills/2026/three.pdf", b"summary three paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&first, date(2026, 3, 14), None)
        .expect("one");
    book.set_reminder(&second, date(2026, 3, 14), None)
        .expect("two");
    book.set_reminder(&third, date(2026, 3, 14), None)
        .expect("three");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 8, 59), &mut notifier)
            .expect("before nine"),
        TickReport::default()
    );
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("at nine");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 3
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(notifier.notices[0].items.len(), 3);
    assert!(notifier.notices[0].body.contains("3 reminders"));
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 1), &mut notifier)
            .expect("once only"),
        TickReport::default()
    );
}

#[test]
fn a_late_timer_is_not_a_long_break_but_a_long_break_summarizes() {
    let fixture = new_fixture("ligpit-reminders-late-timer");
    due_day_only(&fixture);
    let first = add_paper(&fixture, "Bills/2026/first.pdf", b"late first paper");
    let second = add_paper(&fixture, "Bills/2026/second.pdf", b"late second paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&first, date(2026, 3, 14), None)
        .expect("first");
    book.set_reminder(&second, date(2026, 3, 14), None)
        .expect("second");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 8, 55), &mut notifier)
            .expect("early tick"),
        TickReport::default()
    );
    // Ten minutes late is still a normal timer tick: one notice per paper.
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
        .expect("late tick");
    assert_eq!(
        report,
        TickReport {
            notices: 2,
            reminders: 2
        }
    );
    assert_eq!(notifier.notices.len(), 2);
    assert!(notifier
        .notices
        .iter()
        .all(|notice| notice.items.len() == 1));

    let second_fixture = new_fixture("ligpit-reminders-long-break");
    due_day_only(&second_fixture);
    let one = add_paper(&second_fixture, "Bills/2026/one.pdf", b"break one paper");
    let two = add_paper(&second_fixture, "Bills/2026/two.pdf", b"break two paper");
    let mut broken = Reminders::with_app_data(&second_fixture.vault, &second_fixture.app_data);
    broken
        .set_reminder(&one, date(2026, 3, 14), None)
        .expect("one");
    broken
        .set_reminder(&two, date(2026, 3, 14), None)
        .expect("two");
    let mut break_notifier = RecordingNotifier::default();
    assert_eq!(
        broken
            .tick(local(0, 2026, 3, 14, 8, 0), &mut break_notifier)
            .expect("before break"),
        TickReport::default()
    );
    let report = broken
        .tick(local(0, 2026, 3, 14, 9, 20), &mut break_notifier)
        .expect("after long break");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 2
        }
    );
    assert_eq!(break_notifier.notices.len(), 1);
    assert!(break_notifier.notices[0].body.contains("2 reminders"));
}

#[test]
fn marks_of_deleted_papers_are_pruned_from_the_notice_ledger() {
    let fixture = new_fixture("ligpit-reminders-prune");
    let first = add_paper(&fixture, "Bills/2026/first.pdf", b"first prune paper");
    let second = add_paper(&fixture, "Bills/2026/second.pdf", b"second prune paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&first, date(2026, 3, 14), None)
        .expect("set first");
    book.set_reminder(&second, date(2026, 3, 14), None)
        .expect("set second");
    let mut notifier = RecordingNotifier::default();
    book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("announce both");
    assert_eq!(notifier.notices.len(), 2);

    let ledger_path = fixture.app_data.join("reminders-notices.json");
    let before: serde_json::Value =
        serde_json::from_slice(&fs::read(&ledger_path).expect("ledger read")).expect("ledger json");
    assert_eq!(folder_announced(&before).len(), 2);

    fs::remove_file(fixture.vault.join("Bills/2026/first.pdf")).expect("delete first paper");
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("prune tick"),
        TickReport::default()
    );
    let after: serde_json::Value =
        serde_json::from_slice(&fs::read(&ledger_path).expect("ledger read")).expect("ledger json");
    let announced = folder_announced(&after);
    assert_eq!(announced.len(), 1);
    assert!(announced.contains_key(&second));
    assert!(!announced.contains_key(&first));
}

#[test]
fn thirty_thousand_marks_do_not_repeat_the_summary() {
    let fixture = new_fixture("ligpit-reminders-ledger-size");
    let hash = add_paper(
        &fixture,
        "Bills/2026/large-ledger.pdf",
        b"large ledger paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), Some("Already announced"))
        .expect("set reminder");

    let mut announced = serde_json::Map::new();
    for index in 0..29_999u64 {
        let stale = format!("{:064x}", index + 1);
        announced.insert(
            stale,
            serde_json::json!({
                "due_date": "2026-03-01",
                "due_announced": true,
                "snooze_announced": "2026-02-20"
            }),
        );
    }
    announced.insert(
        hash.clone(),
        serde_json::json!({
            "due_date": "2026-03-14",
            "due_announced": true
        }),
    );
    let bytes = serde_json::to_vec_pretty(&serde_json::json!({
        "version": 1,
        "announced": announced
    }))
    .expect("serialize ledger");
    assert!(
        bytes.len() > 4 * 1024 * 1024,
        "fixture ledger must exceed the old 4 MiB cap, got {} bytes",
        bytes.len()
    );
    fs::create_dir_all(&fixture.app_data).expect("app data");
    write_file(&fixture.app_data.join("reminders-notices.json"), &bytes);

    let mut notifier = RecordingNotifier::default();
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("large ledger tick");
    assert_eq!(report, TickReport::default());
    assert!(notifier.notices.is_empty());

    let after: serde_json::Value = serde_json::from_slice(
        &fs::read(fixture.app_data.join("reminders-notices.json")).expect("ledger read"),
    )
    .expect("ledger json");
    let announced = folder_announced(&after);
    assert_eq!(announced.len(), 1);
    assert!(announced.contains_key(&hash));
}

#[test]
fn index_candidates_avoid_reading_unrelated_metadata() {
    let fixture = new_fixture("ligpit-reminders-index-candidates");
    fs::create_dir_all(fixture.vault.join(".ligpit/metadata")).expect("metadata dir");
    let mut hashes = Vec::new();
    for index in 0..500u32 {
        let rel = format!("Bills/2026/indexed-{index:04}.pdf");
        let bytes = format!("indexed candidate paper {index}");
        let hash = add_paper(&fixture, &rel, bytes.as_bytes());
        let mut record = metadata::Metadata::new(&hash, &rel);
        record.state = "pending".to_string();
        record.due_date = Some(
            if index == 0 {
                "2026-03-14"
            } else {
                "2030-01-01"
            }
            .to_string(),
        );
        metadata::write_metadata(&fixture.vault, &record).expect("write metadata");
        hashes.push(hash);
    }

    let db = Db::open(&fixture.app_data).expect("open index");
    vault::rebuild_index(&fixture.vault, &db).expect("rebuild index");
    let mut book =
        Reminders::with_app_data_and_papers(&fixture.vault, &fixture.app_data, Arc::new(db));

    metadata::testing::reset_reads();
    let mut notifier = RecordingNotifier::default();
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("indexed tick");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(notifier.notices[0].items[0].sha256, hashes[0]);
    assert_eq!(
        metadata::testing::read_count(),
        1,
        "tick should only read metadata for index candidates"
    );

    metadata::testing::reset_reads();
    let rows = book
        .coming_up(date(2026, 3, 14))
        .expect("indexed coming up");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, hashes[0]);
    assert_eq!(
        metadata::testing::read_count(),
        1,
        "coming_up should only read metadata for index candidates"
    );
}

#[test]
fn tick_with_5000_records_skips_bad_ones_without_opening_papers() {
    let fixture = new_fixture("ligpit-reminders-many");
    let metadata_dir = fixture.vault.join(".ligpit").join("metadata");
    let paper_dir = fixture.vault.join("Bills").join("2026");
    fs::create_dir_all(&metadata_dir).expect("metadata dir");
    fs::create_dir_all(&paper_dir).expect("paper dir");

    let mut existing_papers = Vec::new();
    for index in 0..5000u32 {
        let hash = format!("{:064x}", index + 1);
        let rel_path = format!("Bills/2026/paper-{index:04}.pdf");
        let metadata_path = metadata_dir.join(format!("{hash}.json"));
        if index < 200 {
            let body = serde_json::json!({
                "version": 1,
                "sha256": hash,
                "last_known_rel_path": rel_path,
                "store": null,
                "item": null,
                "date": null,
                "due_date": "2026-03-14",
                "reminder_note": null,
                "state": "pending",
                "snoozed_until": null
            });
            fs::write(
                metadata_path,
                serde_json::to_vec(&body).expect("deleted metadata json"),
            )
            .expect("deleted metadata");
            continue;
        }
        if index < 203 {
            fs::write(metadata_path, b"damaged json").expect("damaged metadata");
            continue;
        }
        let paper_path = fixture.vault.join(&rel_path);
        fs::write(&paper_path, b"x").expect("paper file");
        existing_papers.push(paper_path);
        let due_date = if index == 203 {
            "2026-03-14"
        } else {
            "2030-01-01"
        };
        let body = serde_json::json!({
            "version": 1,
            "sha256": hash,
            "last_known_rel_path": rel_path,
            "store": null,
            "item": null,
            "date": null,
            "due_date": due_date,
            "reminder_note": null,
            "state": "pending",
            "snoozed_until": null
        });
        fs::write(
            metadata_path,
            serde_json::to_vec(&body).expect("valid metadata json"),
        )
        .expect("valid metadata");
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for paper in &existing_papers {
            fs::set_permissions(paper, fs::Permissions::from_mode(0o000))
                .expect("make paper unreadable");
        }
    }

    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let mut notifier = RecordingNotifier::default();
    vault::testing::reset_hash_calls();
    vault::testing::reset_scan_calls();
    metadata::testing::reset_reads();
    let started = Instant::now();
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("tick with many records");
    let elapsed = started.elapsed();
    eprintln!(
        "tick with 5000 records took {:?}; hash calls {}, scan calls {}, metadata reads {}",
        elapsed,
        vault::testing::hash_calls(),
        vault::testing::scan_calls(),
        metadata::testing::read_count()
    );
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(notifier.notices[0].body, "paper-0203.pdf is due today.");
    assert_eq!(vault::testing::hash_calls(), 0);
    assert_eq!(vault::testing::scan_calls(), 0);
    assert_eq!(metadata::testing::read_count(), 5000);
    assert!(elapsed < common::WAIT_TIMEOUT, "tick took {elapsed:?}");
}

#[test]
fn reminders_are_saved_only_in_the_paper_record() {
    let fixture = new_fixture("ligpit-reminders-paths");
    let hash = add_paper(&fixture, "Bills/2026/path.pdf", b"path paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 20))
        .expect("snooze");
    book.done_reminder(&hash).expect("done");

    let path = metadata::metadata_path(&fixture.vault, &hash);
    assert!(path.starts_with(&fixture.vault));
    assert!(path.exists());
    assert_eq!(
        common::entry_names(&fixture.vault.join(".ligpit").join("metadata")),
        vec![format!("{hash}.json")]
    );
    assert_eq!(
        common::entry_names(&fixture.vault.join(".ligpit")),
        vec!["metadata".to_string(), "ocr".to_string()]
    );
}

fn folder_announced(value: &serde_json::Value) -> &serde_json::Map<String, serde_json::Value> {
    let folders = value["folders"].as_object().expect("folders");
    let folder = folders.values().next().expect("one folder");
    folder["announced"].as_object().expect("announced")
}

fn due_day_only(fixture: &Fixture) {
    fs::create_dir_all(&fixture.app_data).expect("app data");
    write_file(
        &fixture.app_data.join("reminder-settings.json"),
        br#"{"version":1,"notices":true,"times":{"bills":[{"days":0}],"warranties":[{"days":0}],"ids":[{"days":0}],"passports":[{"days":0}],"medical":[{"days":0}],"important":[{"days":0}]}}"#,
    );
}

fn notice_ledger_path(fixture: &Fixture) -> PathBuf {
    fixture.app_data.join("reminders-notices.json")
}

fn is_set_aside_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("reminders-notices.json.corrupt-") else {
        return false;
    };
    let bytes = rest.as_bytes();
    bytes.len() == 25
        && bytes[..16]
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        && bytes[16] == b'-'
        && bytes[17..]
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn set_aside_names(fixture: &Fixture) -> Vec<String> {
    common::entry_names(&fixture.app_data)
        .into_iter()
        .filter(|name| {
            is_set_aside_name(name)
                && fs::symlink_metadata(fixture.app_data.join(name))
                    .map(|meta| meta.file_type().is_file())
                    .unwrap_or(false)
        })
        .collect()
}

#[test]
fn damaged_ledger_is_set_aside_and_the_notice_is_not_repeated() {
    let fixture = new_fixture("ligpit-reminders-damaged-ledger");
    let hash = add_paper(
        &fixture,
        "Bills/2026/damaged-ledger.pdf",
        b"damaged ledger paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let ledger = notice_ledger_path(&fixture);
    let damaged = b"{ this is not a reminder ledger".to_vec();
    fs::write(&ledger, &damaged).expect("write damaged ledger");

    let mut notifier = RecordingNotifier::default();
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("damaged ledger tick");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    let aside = set_aside_names(&fixture);
    assert_eq!(aside.len(), 1, "set-aside files: {aside:?}");
    assert_eq!(
        fs::read(fixture.app_data.join(&aside[0])).expect("read set-aside"),
        damaged
    );
    assert!(ledger.is_file(), "a fresh ledger should be written");

    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("next tick"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);

    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let mut fresh_notifier = RecordingNotifier::default();
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 14, 10, 0), &mut fresh_notifier)
            .expect("tick after restart"),
        TickReport::default()
    );
    assert!(fresh_notifier.notices.is_empty());
}

#[test]
fn too_large_ledger_is_set_aside_and_the_notice_is_not_repeated() {
    let fixture = new_fixture("ligpit-reminders-large-ledger-file");
    let hash = add_paper(
        &fixture,
        "Bills/2026/large-ledger-file.pdf",
        b"large ledger file paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let ledger = notice_ledger_path(&fixture);
    let too_large = 32u64 * 1024 * 1024 + 1;
    let file = fs::File::create(&ledger).expect("create too large ledger");
    file.set_len(too_large).expect("size too large ledger");
    drop(file);

    let mut notifier = RecordingNotifier::default();
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("too large ledger tick");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    let aside = set_aside_names(&fixture);
    assert_eq!(aside.len(), 1, "set-aside files: {aside:?}");
    let moved = fixture.app_data.join(&aside[0]);
    assert_eq!(
        fs::symlink_metadata(&moved)
            .expect("set-aside metadata")
            .len(),
        too_large
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("next tick"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);
}

#[cfg(unix)]
#[test]
fn damaged_ledger_that_cannot_be_moved_aside_still_shows_notices_from_memory() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = new_fixture("ligpit-reminders-unmovable-ledger");
    let hash = add_paper(
        &fixture,
        "Bills/2026/unmovable-ledger.pdf",
        b"unmovable ledger paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), Some("Keep this note"))
        .expect("set reminder");
    let ledger = notice_ledger_path(&fixture);
    let damaged = b"damaged ledger that cannot move".to_vec();
    fs::write(&ledger, &damaged).expect("write damaged ledger");
    let ligpit = fixture.app_data.clone();
    let original = fs::metadata(&ligpit)
        .expect("ligpit metadata")
        .permissions();
    fs::set_permissions(&ligpit, fs::Permissions::from_mode(0o555)).expect("lock ligpit folder");

    let mut notifier = RecordingNotifier::default();
    let first = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("first unmovable tick");
    let second = book
        .tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
        .expect("second unmovable tick");
    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 16))
        .expect("snooze with unmovable ledger");
    let snoozed = metadata_of(&fixture, &hash);
    book.undo_snooze(&hash)
        .expect("undo snooze with unmovable ledger");
    let restored = metadata_of(&fixture, &hash);
    let names_while_locked = common::entry_names(&ligpit);
    let bytes_while_locked = fs::read(&ledger).expect("damaged ledger still readable");
    fs::set_permissions(&ligpit, original).expect("restore ligpit folder");

    assert_eq!(
        first,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(second, TickReport::default());
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(snoozed.state, "snoozed");
    assert_eq!(snoozed.snoozed_until.as_deref(), Some("2026-03-16"));
    assert_eq!(snoozed.due_date.as_deref(), Some("2026-03-14"));
    assert_eq!(snoozed.reminder_note.as_deref(), Some("Keep this note"));
    assert_eq!(restored.state, "pending");
    assert_eq!(restored.snoozed_until, None);
    assert_eq!(restored.due_date.as_deref(), Some("2026-03-14"));
    assert_eq!(restored.reminder_note.as_deref(), Some("Keep this note"));
    assert_eq!(bytes_while_locked, damaged);
    assert!(
        !names_while_locked
            .iter()
            .any(|name| is_set_aside_name(name)),
        "nothing should be set aside: {names_while_locked:?}"
    );
}

#[cfg(unix)]
#[test]
fn ledger_that_cannot_be_saved_still_shows_notices_from_memory() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = new_fixture("ligpit-reminders-unsaveable-ledger");
    let hash = add_paper(
        &fixture,
        "Bills/2026/unsaveable-ledger.pdf",
        b"unsaveable ledger paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let ledger = notice_ledger_path(&fixture);
    let ligpit = fixture.app_data.clone();
    let original = fs::metadata(&ligpit)
        .expect("ligpit metadata")
        .permissions();
    fs::set_permissions(&ligpit, fs::Permissions::from_mode(0o555)).expect("lock ligpit folder");

    let mut notifier = RecordingNotifier::default();
    let first = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("first unsaveable tick");
    let second = book
        .tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
        .expect("second unsaveable tick");
    let ledger_missing_while_locked = fs::symlink_metadata(&ledger).is_err();
    fs::set_permissions(&ligpit, original).expect("restore ligpit folder");

    assert_eq!(
        first,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(second, TickReport::default());
    assert_eq!(notifier.notices.len(), 1);
    assert!(ledger_missing_while_locked);

    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 10), &mut notifier)
            .expect("tick after save works again"),
        TickReport::default()
    );
    assert!(
        ledger.is_file(),
        "memory marks should be saved when possible"
    );
    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let mut fresh_notifier = RecordingNotifier::default();
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 14, 10, 0), &mut fresh_notifier)
            .expect("fresh tick after save"),
        TickReport::default()
    );
    assert!(fresh_notifier.notices.is_empty());
}

#[cfg(unix)]
#[test]
fn valid_ledger_that_cannot_be_saved_keeps_new_marks_in_memory_and_joins_later() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = new_fixture("ligpit-reminders-readonly-valid-ledger");
    due_day_only(&fixture);
    let first = add_paper(
        &fixture,
        "Bills/2026/readonly-first.pdf",
        b"readonly first paper",
    );
    let second = add_paper(
        &fixture,
        "Bills/2026/readonly-second.pdf",
        b"readonly second paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&first, date(2026, 3, 14), None)
        .expect("set first");
    book.set_reminder(&second, date(2026, 3, 15), None)
        .expect("set second");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("first readable tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    let ledger = notice_ledger_path(&fixture);
    let saved = fs::read(&ledger).expect("saved ledger");
    let ligpit = fixture.app_data.clone();
    let original = fs::metadata(&ligpit)
        .expect("ligpit metadata")
        .permissions();
    fs::set_permissions(&ligpit, fs::Permissions::from_mode(0o555)).expect("lock ligpit folder");

    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 9, 0), &mut notifier)
            .expect("unsaveable valid ledger tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 9, 5), &mut notifier)
            .expect("unsaveable valid ledger later tick"),
        TickReport::default()
    );
    let names_while_locked = common::entry_names(&ligpit);
    fs::set_permissions(&ligpit, original).expect("restore ligpit folder");

    assert_eq!(notifier.notices.len(), 2);
    assert_eq!(
        fs::read(&ledger).expect("ledger unchanged while locked"),
        saved
    );
    assert!(
        !names_while_locked
            .iter()
            .any(|name| name.starts_with(".ligpit-tmp-")),
        "temporary files left behind: {names_while_locked:?}"
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 9, 10), &mut notifier)
            .expect("tick when saving works again"),
        TickReport::default()
    );
    let joined: serde_json::Value =
        serde_json::from_slice(&fs::read(&ledger).expect("joined ledger read"))
            .expect("joined ledger json");
    let announced = folder_announced(&joined);
    assert!(announced.contains_key(&first));
    assert!(announced.contains_key(&second));
    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let mut fresh_notifier = RecordingNotifier::default();
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 15, 10, 0), &mut fresh_notifier)
            .expect("fresh tick after joined save"),
        TickReport::default()
    );
    assert!(fresh_notifier.notices.is_empty());
}

#[test]
fn newer_ledger_is_left_unchanged_and_session_marks_still_prevent_repeats() {
    let fixture = new_fixture("ligpit-reminders-newer-ledger");
    let hash = add_paper(
        &fixture,
        "Bills/2026/newer-ledger.pdf",
        b"newer ledger paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let ledger = notice_ledger_path(&fixture);
    let newer =
        br#"{"version": 3, "folders": {"new": {"notices_started": true, "announced": {}}}}"#
            .to_vec();
    fs::write(&ledger, &newer).expect("write newer ledger");

    let mut notifier = RecordingNotifier::default();
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("newer ledger tick");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("newer ledger next tick"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(fs::read(&ledger).expect("read newer ledger"), newer);
    assert!(set_aside_names(&fixture).is_empty());
}

#[test]
fn folder_in_ledger_place_is_left_unchanged_and_snooze_still_works() {
    let fixture = new_fixture("ligpit-reminders-folder-ledger");
    let hash = add_paper(
        &fixture,
        "Bills/2026/folder-ledger.pdf",
        b"folder ledger paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), Some("Folder note"))
        .expect("set reminder");
    let ledger = notice_ledger_path(&fixture);
    fs::create_dir_all(&ledger).expect("make folder in ledger place");
    let sentinel = ledger.join("keep.txt");
    fs::write(&sentinel, b"folder contents").expect("write folder sentinel");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("folder ledger tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("folder ledger next tick"),
        TickReport::default()
    );
    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 16))
        .expect("snooze with folder ledger");
    let snoozed = metadata_of(&fixture, &hash);
    book.undo_snooze(&hash)
        .expect("undo snooze with folder ledger");
    let restored = metadata_of(&fixture, &hash);
    assert_eq!(notifier.notices.len(), 1);
    assert!(ledger.is_dir(), "folder must still be in place");
    assert_eq!(
        fs::read(&sentinel).expect("read folder sentinel"),
        b"folder contents"
    );
    assert_eq!(common::entry_names(&ledger), vec!["keep.txt".to_string()]);
    assert_eq!(snoozed.state, "snoozed");
    assert_eq!(snoozed.snoozed_until.as_deref(), Some("2026-03-16"));
    assert_eq!(restored.state, "pending");
    assert_eq!(restored.snoozed_until, None);
    assert!(!fixture
        .vault
        .join(".ligpit")
        .join("reminders-notices.json")
        .is_file());
    assert!(set_aside_names(&fixture).is_empty());
}

#[test]
fn link_in_ledger_place_is_not_followed_or_changed() {
    let fixture = new_fixture("ligpit-reminders-linked-ledger");
    let hash = add_paper(
        &fixture,
        "Bills/2026/linked-ledger.pdf",
        b"linked ledger paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let ledger = notice_ledger_path(&fixture);
    let target = fixture
        .vault
        .parent()
        .expect("temp parent")
        .join("ledger-link-target");
    fs::create_dir_all(&target).expect("target folder");
    fs::write(target.join("keep.txt"), b"target contents").expect("target sentinel");
    common::make_dir_link(&target, &ledger).expect("make link in ledger place");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("linked ledger tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("linked ledger next tick"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(
        fsops::entry_kind_no_follow(&ledger).expect("ledger kind"),
        Some(fsops::EntryKind::Link)
    );
    assert_eq!(
        fs::read(target.join("keep.txt")).expect("target sentinel read"),
        b"target contents"
    );
    assert_eq!(common::entry_names(&target), vec!["keep.txt".to_string()]);
    assert!(set_aside_names(&fixture).is_empty());
}

#[cfg(unix)]
#[test]
fn link_to_a_ledger_file_is_not_read_or_written_through() {
    let fixture = new_fixture("ligpit-reminders-linked-ledger-file");
    let hash = add_paper(
        &fixture,
        "Bills/2026/linked-ledger-file.pdf",
        b"linked ledger file paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let ledger = notice_ledger_path(&fixture);
    let target = fixture
        .vault
        .parent()
        .expect("temp parent")
        .join("real-notice-ledger.json");
    let marked = serde_json::to_vec(&serde_json::json!({
        "version": 1,
        "announced": {
            hash.clone(): {
                "due_date": "2026-03-14",
                "due_announced": true
            }
        }
    }))
    .expect("marked ledger json");
    fs::write(&target, &marked).expect("write target ledger");
    common::make_file_symlink(&target, &ledger).expect("make file link in ledger place");

    let mut notifier = RecordingNotifier::default();
    let report = book
        .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
        .expect("linked file ledger tick");
    assert_eq!(
        report,
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        fsops::entry_kind_no_follow(&ledger).expect("ledger kind"),
        Some(fsops::EntryKind::Link)
    );
    assert_eq!(fs::read(&target).expect("target ledger unchanged"), marked);
    assert!(set_aside_names(&fixture).is_empty());
}

#[cfg(unix)]
#[test]
fn unreadable_ledger_uses_memory_and_later_joins_both_marks() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = new_fixture("ligpit-reminders-unreadable-ledger");
    due_day_only(&fixture);
    let first = add_paper(&fixture, "Bills/2026/first-mark.pdf", b"first mark paper");
    let second = add_paper(&fixture, "Bills/2026/second-mark.pdf", b"second mark paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&first, date(2026, 3, 14), None)
        .expect("set first");
    book.set_reminder(&second, date(2026, 3, 15), Some("Second note"))
        .expect("set second");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("first day tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    let ledger = notice_ledger_path(&fixture);
    let saved = fs::read(&ledger).expect("saved ledger");
    let original = fs::metadata(&ledger)
        .expect("ledger metadata")
        .permissions();
    fs::set_permissions(&ledger, fs::Permissions::from_mode(0o000)).expect("lock ledger file");

    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 9, 0), &mut notifier)
            .expect("unreadable ledger tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 9, 5), &mut notifier)
            .expect("unreadable ledger later tick"),
        TickReport::default()
    );
    book.snooze_reminder(&first, date(2026, 3, 15), date(2026, 3, 17))
        .expect("snooze with unreadable ledger");
    let snoozed = metadata_of(&fixture, &first);
    book.undo_snooze(&first)
        .expect("undo snooze with unreadable ledger");
    let restored = metadata_of(&fixture, &first);
    fs::set_permissions(&ledger, original).expect("restore ledger permissions");

    assert_eq!(notifier.notices.len(), 2);
    assert_eq!(snoozed.state, "snoozed");
    assert_eq!(snoozed.snoozed_until.as_deref(), Some("2026-03-17"));
    assert_eq!(restored.state, "pending");
    assert_eq!(restored.snoozed_until, None);
    assert_eq!(
        fs::read(&ledger).expect("ledger after restore"),
        saved,
        "unreadable ledger must not change on disk"
    );

    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 9, 10), &mut notifier)
            .expect("joined ledger tick"),
        TickReport::default()
    );
    let joined: serde_json::Value =
        serde_json::from_slice(&fs::read(&ledger).expect("joined ledger read"))
            .expect("joined ledger json");
    let announced = folder_announced(&joined);
    assert!(announced.contains_key(&first));
    assert!(announced.contains_key(&second));
    let mut fresh = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let mut fresh_notifier = RecordingNotifier::default();
    assert_eq!(
        fresh
            .tick(local(0, 2026, 3, 15, 10, 0), &mut fresh_notifier)
            .expect("fresh tick after join"),
        TickReport::default()
    );
    assert!(fresh_notifier.notices.is_empty());
}

#[test]
fn repeated_ledger_damage_keeps_only_the_newest_three_set_aside_files() {
    let fixture = new_fixture("ligpit-reminders-set-aside-cap");
    let hash = add_paper(&fixture, "Bills/2026/set-aside.pdf", b"set aside paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let ledger = notice_ledger_path(&fixture);
    let ligpit = fixture.app_data.clone();
    fs::create_dir_all(&ligpit).expect("app data");
    let untouched = [
        (
            "reminders-notices.json.corrupt-manual",
            b"manual copy".as_slice(),
        ),
        (
            "reminders-notices.json.corrupt-0000000000000000-zzzzzzzz",
            b"bad nonce".as_slice(),
        ),
        (
            "reminders-notices.json.corrupt-0000000000000000-1234567",
            b"short nonce".as_slice(),
        ),
        ("other-notices.txt", b"unrelated file".as_slice()),
    ];
    for (name, bytes) in untouched {
        fs::write(ligpit.join(name), bytes).expect("write untouched file");
    }
    let untouched_folder = ligpit.join("reminders-notices.json.corrupt-0000000000000000-11111111");
    fs::create_dir_all(&untouched_folder).expect("make lookalike folder");
    fs::write(untouched_folder.join("keep.txt"), b"keep folder").expect("folder sentinel");

    let mut notifier = RecordingNotifier::default();
    let mut damaged_content = Vec::new();
    for index in 0..5u32 {
        let bytes = format!("damaged ledger {index}").into_bytes();
        fs::write(&ledger, &bytes).expect("write damaged ledger");
        let _ = book
            .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("damaged ledger tick");
        damaged_content.push(bytes);
    }

    let aside = set_aside_names(&fixture);
    assert_eq!(aside.len(), 3, "set-aside files: {aside:?}");
    let mut kept: Vec<Vec<u8>> = aside
        .iter()
        .map(|name| fs::read(ligpit.join(name)).expect("read set-aside file"))
        .collect();
    kept.sort();
    let mut expected: Vec<Vec<u8>> = damaged_content[2..].to_vec();
    expected.sort();
    assert_eq!(kept, expected);
    for (name, bytes) in untouched {
        assert_eq!(
            fs::read(ligpit.join(name)).expect("untouched file read"),
            bytes,
            "untouched file changed: {name}"
        );
    }
    assert!(untouched_folder.join("keep.txt").is_file());
}

#[test]
fn clear_notice_mark_recovers_a_damaged_ledger_for_reminder_edits() {
    let fixture = new_fixture("ligpit-reminders-clear-mark-damaged");
    let hash = add_paper(&fixture, "Bills/2026/clear-mark.pdf", b"clear mark paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let ledger = notice_ledger_path(&fixture);
    let first_damage = b"first damaged ledger".to_vec();
    fs::write(&ledger, &first_damage).expect("write first damaged ledger");
    book.set_reminder(&hash, date(2026, 3, 22), Some("Moved date"))
        .expect("move reminder over damaged ledger");
    let aside_after_set = set_aside_names(&fixture);
    assert_eq!(aside_after_set.len(), 1);
    assert_eq!(
        fs::read(fixture.app_data.join(&aside_after_set[0])).expect("first set-aside read"),
        first_damage
    );

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 19, 9, 0), &mut notifier)
            .expect("moved reminder three day lead tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 19, 9, 5), &mut notifier)
            .expect("moved reminder once"),
        TickReport::default()
    );

    let second_damage = b"second damaged ledger".to_vec();
    fs::write(&ledger, &second_damage).expect("write second damaged ledger");
    book.done_reminder(&hash)
        .expect("done reminder over damaged ledger");
    assert_eq!(metadata_of(&fixture, &hash).state, "done");
    let aside_after_done = set_aside_names(&fixture);
    assert_eq!(aside_after_done.len(), 2);
    assert!(aside_after_done.iter().any(|name| {
        fs::read(fixture.app_data.join(name)).expect("set-aside read") == second_damage
    }));

    book.undo_done(&hash)
        .expect("undo done over recovered ledger");
    assert_eq!(metadata_of(&fixture, &hash).state, "pending");
    assert_eq!(
        book.tick(local(0, 2026, 3, 22, 9, 10), &mut notifier)
            .expect("undo done keeps the passed lead silent"),
        TickReport::default()
    );
}

#[test]
fn snooze_and_undo_work_with_a_damaged_ledger() {
    let fixture = new_fixture("ligpit-reminders-snooze-damaged");
    let hash = add_paper(
        &fixture,
        "Bills/2026/snooze-damaged.pdf",
        b"snooze damaged paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), Some("Keep this note"))
        .expect("set reminder");
    let ledger = notice_ledger_path(&fixture);
    let damaged = b"damaged before snooze".to_vec();
    fs::write(&ledger, &damaged).expect("write damaged ledger");

    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 16))
        .expect("snooze over damaged ledger");
    let snoozed = metadata_of(&fixture, &hash);
    assert_eq!(snoozed.state, "snoozed");
    assert_eq!(snoozed.snoozed_until.as_deref(), Some("2026-03-16"));
    assert_eq!(snoozed.due_date.as_deref(), Some("2026-03-14"));
    assert_eq!(snoozed.reminder_note.as_deref(), Some("Keep this note"));
    let aside = set_aside_names(&fixture);
    assert_eq!(aside.len(), 1);
    assert_eq!(
        fs::read(fixture.app_data.join(&aside[0])).expect("set-aside read"),
        damaged
    );
    book.undo_snooze(&hash)
        .expect("undo snooze over recovered ledger");
    let restored = metadata_of(&fixture, &hash);
    assert_eq!(restored.state, "pending");
    assert_eq!(restored.snoozed_until, None);
    assert_eq!(restored.due_date.as_deref(), Some("2026-03-14"));
    assert_eq!(restored.reminder_note.as_deref(), Some("Keep this note"));
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("due tick after undo"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("once after undo"),
        TickReport::default()
    );
}

#[test]
fn snooze_and_undo_keep_working_with_a_newer_ledger() {
    let fixture = new_fixture("ligpit-reminders-snooze-newer");
    let hash = add_paper(
        &fixture,
        "Bills/2026/snooze-newer.pdf",
        b"snooze newer paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), Some("Keep this note"))
        .expect("set reminder");
    let ledger = notice_ledger_path(&fixture);
    let newer = br#"{"version": 3, "folders": {}}"#.to_vec();
    fs::write(&ledger, &newer).expect("write newer ledger");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("due tick with newer ledger"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 16))
        .expect("snooze with newer ledger");
    assert_eq!(metadata_of(&fixture, &hash).state, "snoozed");
    book.undo_snooze(&hash)
        .expect("undo snooze with newer ledger");
    let restored = metadata_of(&fixture, &hash);
    assert_eq!(restored.state, "pending");
    assert_eq!(restored.snoozed_until, None);
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("no repeat after undo"),
        TickReport::default()
    );

    book.snooze_reminder(&hash, date(2026, 3, 14), date(2026, 3, 18))
        .expect("second snooze with newer ledger");
    assert_eq!(
        book.tick(local(0, 2026, 3, 18, 9, 0), &mut notifier)
            .expect("snooze end with newer ledger"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    book.undo_snooze(&hash)
        .expect("undo second snooze with newer ledger");
    assert_eq!(metadata_of(&fixture, &hash).state, "pending");
    assert_eq!(
        book.tick(local(0, 2026, 3, 18, 9, 5), &mut notifier)
            .expect("no repeat after second undo"),
        TickReport::default()
    );
    assert_eq!(fs::read(&ledger).expect("newer ledger read"), newer);
    assert!(set_aside_names(&fixture).is_empty());
}

#[test]
fn sixty_day_walks_across_both_daylight_saving_changes_keep_each_notice_once_at_nine() {
    for (prefix, change_utc, before, after, start, end, due_dates) in [
        (
            "ligpit-reminders-walk-spring",
            Utc.with_ymd_and_hms(2026, 3, 8, 7, 0, 0)
                .single()
                .expect("spring instant"),
            -5,
            -4,
            Utc.with_ymd_and_hms(2026, 1, 15, 0, 0, 0)
                .single()
                .expect("start"),
            Utc.with_ymd_and_hms(2026, 3, 16, 0, 0, 0)
                .single()
                .expect("end"),
            [date(2026, 3, 7), date(2026, 3, 10)],
        ),
        (
            "ligpit-reminders-walk-fall",
            Utc.with_ymd_and_hms(2026, 11, 1, 6, 0, 0)
                .single()
                .expect("fall instant"),
            -4,
            -5,
            Utc.with_ymd_and_hms(2026, 9, 15, 0, 0, 0)
                .single()
                .expect("start"),
            Utc.with_ymd_and_hms(2026, 11, 14, 0, 0, 0)
                .single()
                .expect("end"),
            [date(2026, 10, 31), date(2026, 11, 2)],
        ),
    ] {
        let fixture = new_fixture(prefix);
        due_day_only(&fixture);
        let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
        for (index, due) in due_dates.iter().enumerate() {
            let hash = add_paper(
                &fixture,
                &format!("Bills/2026/walk-{index}.pdf"),
                format!("{prefix} paper {index}").as_bytes(),
            );
            book.set_reminder(&hash, *due, None).expect("set reminder");
        }
        let mut notifier = RecordingNotifier::default();
        let mut sent: Vec<(NaiveDate, u32, u32)> = Vec::new();
        let before_offset = FixedOffset::east_opt(before * 3600).expect("offset");
        let after_offset = FixedOffset::east_opt(after * 3600).expect("offset");
        let mut now = start;
        while now <= end {
            let offset = if now < change_utc {
                before_offset
            } else {
                after_offset
            };
            let local_now = now.with_timezone(&offset);
            let report = book.tick(local_now, &mut notifier).expect("tick");
            for _ in 0..report.notices {
                sent.push((local_now.date_naive(), local_now.hour(), local_now.minute()));
            }
            now += chrono::Duration::hours(1);
        }
        assert_eq!(
            sent.len(),
            due_dates.len(),
            "{prefix}: each reminder comes once: {sent:?}"
        );
        for (date, hour, minute) in &sent {
            assert_eq!(
                (*hour, *minute),
                (9, 0),
                "{prefix}: notice at 09:00 local: {sent:?}"
            );
            assert!(
                due_dates.contains(date),
                "{prefix}: notice on its local day: {sent:?}"
            );
        }
        sent.sort_by_key(|(date, _, _)| *date);
        let mut expected = due_dates.to_vec();
        expected.sort();
        assert_eq!(
            sent.iter().map(|(date, _, _)| *date).collect::<Vec<_>>(),
            expected
        );
        let count = notifier.notices.len();
        assert_eq!(count, due_dates.len(), "{prefix}: no flood: {count}");
        let last = *sent.last().expect("last notice");
        let after_offset = FixedOffset::east_opt(after * 3600).expect("offset");
        let last_local = after_offset
            .from_local_datetime(
                &last
                    .0
                    .and_hms_opt(last.1, last.2, 0)
                    .expect("last local time"),
            )
            .single()
            .expect("last local");
        assert_eq!(
            book.tick(last_local, &mut notifier).expect("repeat tick"),
            TickReport::default()
        );
        assert_eq!(notifier.notices.len(), count, "{prefix}: no repeat");
    }
}

#[cfg(unix)]
#[test]
fn read_only_vault_does_not_stop_the_notice_or_change_the_record() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = new_fixture("ligpit-reminders-readonly-vault");
    due_day_only(&fixture);
    let hash = add_paper(
        &fixture,
        "Bills/2026/readonly-vault.pdf",
        b"readonly vault paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), Some("Keep this"))
        .expect("set reminder");
    let record_path = metadata::metadata_path(&fixture.vault, &hash);
    let before = fs::read(&record_path).expect("record before");
    let root = fixture.vault.clone();
    let original = fs::metadata(&root).expect("root metadata").permissions();
    let mut readonly = original.clone();
    readonly.set_mode(0o555);
    fs::set_permissions(&root, readonly).expect("make vault read-only");
    if fs::write(root.join("probe"), b"x").is_ok() {
        let _ = fs::remove_file(root.join("probe"));
        fs::set_permissions(&root, original).expect("restore root");
        eprintln!("skipping read-only vault assertion under a privileged user");
        return;
    }
    let mut notifier = RecordingNotifier::default();
    let first = book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier);
    let second = book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier);
    fs::set_permissions(&root, original).expect("restore root");
    assert_eq!(
        first.expect("tick on read-only vault"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        second.expect("later tick on read-only vault"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(
        fs::read(&record_path).expect("record after"),
        before,
        "a read-only folder must not change or lose the reminder record"
    );
}

#[test]
fn clock_moved_back_before_due_date_then_forward_announces_once() {
    let fixture = new_fixture("ligpit-reminders-clock-back-before-due");
    let hash = add_paper(&fixture, "Bills/2026/clock-back.pdf", b"clock back paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("due tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 13, 10, 0), &mut notifier)
            .expect("clock moved back"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("clock forward again"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);
}

#[test]
fn clock_moved_forward_past_due_then_corrected_announces_on_time() {
    let fixture = new_fixture("ligpit-reminders-clock-ahead-same-day");
    let hash = add_paper(&fixture, "Bills/2026/clock-ahead.pdf", b"clock ahead paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 16, 9, 0), &mut notifier)
            .expect("wrong clock ahead tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("corrected due tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("corrected later tick"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 2);
}

#[test]
fn daylight_saving_change_does_not_skip_a_snooze_end_notice() {
    let fixture = new_fixture("ligpit-reminders-dst-snooze");
    let hash = add_paper(&fixture, "Bills/2026/dst-snooze.pdf", b"dst snooze paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 7), None)
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2026, 3, 7), date(2026, 3, 8))
        .expect("snooze across spring forward");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(from_utc(-5, 2026, 3, 8, 13, 59), &mut notifier)
            .expect("before nine after spring forward"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(from_utc(-4, 2026, 3, 8, 13, 0), &mut notifier)
            .expect("nine after spring forward"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
}

#[test]
fn time_zone_change_on_a_trip_announces_after_local_nine() {
    let fixture = new_fixture("ligpit-reminders-trip-date-line");
    due_day_only(&fixture);
    let hash = add_paper(&fixture, "Bills/2026/trip.pdf", b"trip paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    // 10:00 on 13 March in Los Angeles (UTC-7).
    assert_eq!(
        book.tick(from_utc(-7, 2026, 3, 13, 17, 0), &mut notifier)
            .expect("los angeles before due"),
        TickReport::default()
    );
    // Same UTC day later, now 03:00 on 14 March in Tokyo (UTC+9).
    assert_eq!(
        book.tick(from_utc(9, 2026, 3, 13, 18, 0), &mut notifier)
            .expect("tokyo before nine"),
        TickReport::default()
    );
    // 09:00 on 14 March in Tokyo.
    assert_eq!(
        book.tick(from_utc(9, 2026, 3, 14, 0, 0), &mut notifier)
            .expect("tokyo nine"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
}

#[test]
fn sleeping_through_nine_on_the_due_date_announces_on_wake() {
    let fixture = new_fixture("ligpit-reminders-sleep-past-nine");
    due_day_only(&fixture);
    let hash = add_paper(&fixture, "Bills/2026/sleep.pdf", b"sleep paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 8, 0), &mut notifier)
            .expect("before sleep"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 14, 30), &mut notifier)
            .expect("wake after nine"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices[0].body, "sleep.pdf is due today.");
}

#[test]
fn opening_after_midnight_announces_a_reminder_due_yesterday() {
    let fixture = new_fixture("ligpit-reminders-open-after-midnight");
    let hash = add_paper(
        &fixture,
        "Bills/2026/after-midnight.pdf",
        b"after midnight paper",
    );
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 0, 1), &mut notifier)
            .expect("open after midnight"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(
        notifier.notices[0].body,
        "after-midnight.pdf was due 14 Mar."
    );
}

#[test]
fn snooze_end_on_29_february_is_announced() {
    let fixture = new_fixture("ligpit-reminders-leap-snooze-tick");
    let hash = add_paper(&fixture, "Bills/2028/leap-tick.pdf", b"leap tick paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2028, 2, 28), None)
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2028, 2, 28), date(2028, 2, 29))
        .expect("snooze to leap day");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(8, 2028, 2, 29, 8, 59), &mut notifier)
            .expect("before nine on leap day"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(8, 2028, 2, 29, 9, 0), &mut notifier)
            .expect("nine on leap day"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices[0].body, "leap-tick.pdf was due 28 Feb.");
}

#[test]
fn reminder_due_years_back_is_announced_with_the_year() {
    let fixture = new_fixture("ligpit-reminders-years-back");
    let hash = add_paper(&fixture, "Bills/2019/old.pdf", b"years back paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2019, 2, 28), Some("Very old"))
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("years back tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices[0].body, "old.pdf was due 28 Feb 2019.");
}

#[test]
fn paper_moved_between_drawers_is_announced_after_scan() {
    let fixture = new_fixture("ligpit-reminders-moved-drawer");
    let old_rel = "Inbox/moved-paper.pdf";
    let new_rel = "Bills/2026/moved-paper.pdf";
    let hash = add_paper(&fixture, old_rel, b"moved between drawers paper");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    fs::create_dir_all(fixture.vault.join("Bills/2026")).expect("create Bills drawer");
    fs::rename(fixture.vault.join(old_rel), fixture.vault.join(new_rel))
        .expect("move paper to another drawer");
    vault::scan_vault(&fixture.vault).expect("scan updates recorded path");
    let rows = book.coming_up(date(2026, 3, 14)).expect("coming up");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, new_rel);
    assert_eq!(rows[0].shelf.as_deref(), Some("Bills"));
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("moved drawer tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices[0].body, "moved-paper.pdf is due today.");
}

#[test]
fn two_copies_of_one_paper_give_one_notice_and_survive_removing_one() {
    let fixture = new_fixture("ligpit-reminders-two-copies");
    let bytes = b"two copies unique invented bytes";
    let first = add_paper(&fixture, "Medical/2026/copy-a.pdf", bytes);
    let second = add_paper(&fixture, "Important/2026/copy-b.pdf", bytes);
    assert_eq!(first, second);
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    book.set_reminder(&first, date(2026, 3, 14), None)
        .expect("set reminder");
    let db = Db::open(&fixture.app_data).expect("open index");
    vault::rebuild_index(&fixture.vault, &db).expect("build index with two copies");
    let mut indexed =
        Reminders::with_app_data_and_papers(&fixture.vault, &fixture.app_data, Arc::new(db));
    let rows = indexed.coming_up(date(2026, 3, 14)).expect("coming up");
    assert_eq!(rows.len(), 1);
    let chosen = rows[0].path.clone();
    fs::remove_file(fixture.vault.join(&chosen)).expect("remove one copy");
    vault::scan_vault(&fixture.vault).expect("scan updates path");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        indexed
            .tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("two copies tick"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(notifier.notices[0].items.len(), 1);
    assert_eq!(notifier.notices[0].items[0].sha256, first);
}

#[test]
fn snooze_ending_before_a_lead_keeps_later_leads_and_on_the_day() {
    let fixture = new_fixture("ligpit-reminders-snooze-keeps-leads");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let hash = add_paper(
        &fixture,
        "Bills/2026/snooze-keeps.pdf",
        b"snooze keeps leads paper",
    );
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2026, 3, 8), date(2026, 3, 9))
        .expect("snooze");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 9, 9, 0), &mut notifier)
            .expect("snooze ends before the three day lead"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert!(
        !notifier.notices[0].body.contains("3 days before"),
        "{}",
        notifier.notices[0].body
    );

    assert_eq!(
        book.tick(local(0, 2026, 3, 11, 9, 0), &mut notifier)
            .expect("three day lead still arrives"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices[1].body, "snooze-keeps.pdf is due 14 Mar.");
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("on the day still arrives"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert!(
        notifier.notices[2].body.contains("is due today"),
        "{}",
        notifier.notices[2].body
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("no repeat"),
        TickReport::default()
    );
}

#[test]
fn snooze_ending_the_same_morning_as_a_lead_gives_one_notice_and_keeps_on_the_day() {
    let fixture = new_fixture("ligpit-reminders-snooze-same-morning");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let hash = add_paper(
        &fixture,
        "Bills/2026/snooze-same-morning.pdf",
        b"snooze same morning paper",
    );
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2026, 3, 9), date(2026, 3, 11))
        .expect("snooze to the three day lead morning");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 11, 9, 0), &mut notifier)
            .expect("snooze and three day lead share one morning"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(
        book.tick(local(0, 2026, 3, 11, 9, 5), &mut notifier)
            .expect("one notice only"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("on the day still comes"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert!(
        notifier.notices[1].body.contains("is due today"),
        "{}",
        notifier.notices[1].body
    );
}

#[test]
fn snoozing_past_the_due_date_gives_one_notice_when_the_snooze_ends() {
    let fixture = new_fixture("ligpit-reminders-snooze-past-due");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let hash = add_paper(
        &fixture,
        "Bills/2026/snooze-past-due.pdf",
        b"snooze past due paper",
    );
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    book.snooze_reminder(&hash, date(2026, 3, 12), date(2026, 3, 20))
        .expect("snooze past due");

    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("due day is hidden by snooze"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 20, 8, 59), &mut notifier)
            .expect("before nine on snooze end"),
        TickReport::default()
    );
    assert_eq!(
        book.tick(local(0, 2026, 3, 20, 9, 0), &mut notifier)
            .expect("one notice when snooze ends"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(
        book.tick(local(0, 2026, 3, 20, 9, 5), &mut notifier)
            .expect("no repeat after snooze ends"),
        TickReport::default()
    );
}

#[test]
fn undo_done_restores_a_reminder_whose_lead_already_passed_silently() {
    let fixture = new_fixture("ligpit-reminders-undo-done-silent");
    let mut book = Reminders::with_app_data(&fixture.vault, &fixture.app_data);
    let hash = add_paper(
        &fixture,
        "Bills/2026/undo-done-silent.pdf",
        b"undo done silent paper",
    );
    book.set_reminder(&hash, date(2026, 3, 14), None)
        .expect("set reminder");
    let mut notifier = RecordingNotifier::default();
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 0), &mut notifier)
            .expect("due day notice"),
        TickReport {
            notices: 1,
            reminders: 1
        }
    );
    book.done_reminder(&hash).expect("done");
    book.undo_done(&hash).expect("undo done");
    assert_eq!(
        book.tick(local(0, 2026, 3, 14, 9, 5), &mut notifier)
            .expect("restored after the lead moment stays silent"),
        TickReport::default()
    );
    assert_eq!(notifier.notices.len(), 1);
    assert_eq!(
        book.tick(local(0, 2026, 3, 15, 9, 0), &mut notifier)
            .expect("still silent next day"),
        TickReport::default()
    );
}
