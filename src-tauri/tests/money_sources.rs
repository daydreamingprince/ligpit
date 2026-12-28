//! The content-addressed record of which papers a made PDF came from.
//! All fixtures are invented.

use ligpit_lib::metadata::testing as meta_testing;
use ligpit_lib::money_sources::{
    self, SourceError, SourceRecord, MAX_SOURCE_RECORD_BYTES, SOURCE_RECORD_VERSION,
};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tempfile::TempDir;

static TEST_LOCK: Mutex<()> = Mutex::new(());

struct ReplaceHookGuard;

impl Drop for ReplaceHookGuard {
    fn drop(&mut self) {
        meta_testing::clear_replace_hook();
    }
}

fn temp(name: &str) -> (TempDir, PathBuf) {
    let temp = tempfile::Builder::new()
        .prefix(&format!("ligpit-money-sources-{name}-"))
        .tempdir()
        .expect("temp dir");
    let vault = temp.path().join("Vault");
    fs::create_dir_all(&vault).expect("vault folder");
    (temp, vault)
}

fn sha(tag: u8) -> String {
    format!("{tag:02x}").repeat(32)
}

fn write_raw(vault: &Path, made: &str, bytes: &[u8]) {
    let path = money_sources::record_path(vault, made);
    fs::create_dir_all(path.parent().unwrap()).expect("record folder");
    fs::write(path, bytes).expect("raw record");
}

fn json_for(made: &str, sources: &[String], version: u32) -> Vec<u8> {
    serde_json::to_vec_pretty(&serde_json::json!({
        "version": version,
        "sha256": made,
        "sources": sources,
    }))
    .expect("json")
}

#[test]
fn write_stores_sorted_direct_and_transitive_sources_and_read_accepts_any_order() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_temp, vault) = temp("transitive");
    let original = sha(1);
    let copy_one = sha(2);
    let other = sha(3);
    let copy_two = sha(4);

    money_sources::write(&vault, &copy_one, std::slice::from_ref(&original))
        .expect("first source record");
    money_sources::write(
        &vault,
        &copy_two,
        &[copy_one.clone(), other.clone(), copy_one.clone()],
    )
    .expect("copy of copy source record");

    let stored: serde_json::Value =
        serde_json::from_slice(&fs::read(money_sources::record_path(&vault, &copy_two)).unwrap())
            .unwrap();
    assert_eq!(stored["version"], 1);
    assert_eq!(stored["sha256"], copy_two);
    let mut want = vec![original.clone(), copy_one.clone(), other.clone()];
    want.sort();
    let got: Vec<String> = stored["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        got, want,
        "the record holds direct and transitive sources once"
    );
    assert_eq!(got, {
        let mut sorted = got.clone();
        sorted.sort();
        sorted
    });

    let record = money_sources::read(&vault, &copy_two)
        .expect("read")
        .expect("record");
    assert_eq!(record.version, SOURCE_RECORD_VERSION);
    assert_eq!(record.sha256, copy_two);
    assert_eq!(record.sources, got);

    // Source order in the file does not matter, but repeats, invalid hashes
    // and a paper listing itself do.
    let mut reversed = record.sources.clone();
    reversed.reverse();
    write_raw(&vault, &copy_two, &json_for(&copy_two, &reversed, 1));
    assert_eq!(
        money_sources::read(&vault, &copy_two)
            .expect("read reversed")
            .expect("record")
            .sources,
        reversed
    );
    let bad_cases = [
        vec![original.clone(), original.clone()],
        vec![sha(9), "not-a-hash".to_string()],
        vec![copy_two.clone()],
        Vec::new(),
    ];
    for sources in bad_cases {
        write_raw(&vault, &copy_two, &json_for(&copy_two, &sources, 1));
        assert!(
            matches!(
                money_sources::read(&vault, &copy_two),
                Err(SourceError::Corrupt { .. })
            ),
            "sources {sources:?} should be corrupt"
        );
    }
}

#[test]
fn a_cycle_between_saved_records_ends_and_lists_each_source_once() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_temp, vault) = temp("cycle");
    let a = sha(10);
    let b = sha(11);
    let made = sha(12);
    write_raw(&vault, &a, &json_for(&a, std::slice::from_ref(&b), 1));
    write_raw(&vault, &b, &json_for(&b, std::slice::from_ref(&a), 1));

    money_sources::write(&vault, &made, std::slice::from_ref(&a)).expect("cycle does not hang");
    let record = money_sources::read(&vault, &made)
        .expect("read")
        .expect("record");
    let mut want = vec![a, b];
    want.sort();
    assert_eq!(record.sources, want);
}

#[test]
fn write_rejects_bad_hashes_empty_sources_and_limits_size() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_temp, vault) = temp("validation");
    let made = sha(20);
    let source = sha(21);
    assert!(matches!(
        money_sources::write(&vault, &made, &[]),
        Err(SourceError::InvalidField { .. })
    ));
    assert!(matches!(
        money_sources::write(&vault, &made, std::slice::from_ref(&made)),
        Err(SourceError::InvalidField { .. })
    ));
    assert!(matches!(
        money_sources::write(&vault, &made, &["bad".to_string()]),
        Err(SourceError::InvalidHash)
    ));
    assert!(matches!(
        money_sources::write(&vault, "bad", std::slice::from_ref(&source)),
        Err(SourceError::InvalidHash)
    ));
    assert!(!money_sources::record_path(&vault, &made).exists());

    // A long list of valid sources that does not fit the fixed limit is
    // refused without leaving a partial record.
    let many: Vec<String> = (0..1200u32)
        .map(|n| format!("{}{:08x}", "ab".repeat(28), n))
        .collect();
    assert!(matches!(
        money_sources::write(&vault, &made, &many),
        Err(SourceError::TooLarge { .. })
    ));
    assert!(!money_sources::record_path(&vault, &made).exists());

    let too_big = vec![b' '; MAX_SOURCE_RECORD_BYTES as usize + 1];
    write_raw(&vault, &made, &too_big);
    assert!(matches!(
        money_sources::read(&vault, &made),
        Err(SourceError::TooLarge { .. })
    ));
}

#[test]
fn damaged_newer_unknown_and_mismatched_records_are_reported_not_used() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_temp, vault) = temp("errors");
    let made = sha(30);
    let source = sha(31);
    assert!(money_sources::read(&vault, &made)
        .expect("missing is none")
        .is_none());
    assert!(matches!(
        money_sources::read(&vault, "bad"),
        Err(SourceError::InvalidHash)
    ));

    let cases: Vec<(&str, Vec<u8>, u8)> = vec![
        ("broken json", b"{".to_vec(), 1),
        (
            "unknown field",
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "sha256": made,
                "sources": [source],
                "extra": true,
            }))
            .unwrap(),
            1,
        ),
        (
            "repeated key",
            format!(
                "{{\"version\":1,\"version\":1,\"sha256\":\"{made}\",\"sources\":[\"{source}\"]}}"
            )
            .into_bytes(),
            1,
        ),
        (
            "wrong file name hash",
            json_for(&sha(32), std::slice::from_ref(&source), 1),
            2,
        ),
        (
            "newer version",
            json_for(&made, std::slice::from_ref(&source), 2),
            3,
        ),
    ];
    for (label, bytes, kind) in cases {
        write_raw(&vault, &made, &bytes);
        let error = money_sources::read(&vault, &made).expect_err(label);
        let expected = match kind {
            1 => matches!(error, SourceError::Corrupt { .. }),
            2 => matches!(error, SourceError::HashMismatch { .. }),
            _ => matches!(error, SourceError::UnsupportedVersion { version: 2, .. }),
        };
        assert!(expected, "{label}: unexpected error {error:?}");
    }
}

#[test]
fn links_and_non_files_are_refused_even_when_reading() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_temp, vault) = temp("links");
    let made = sha(40);
    let source = sha(41);
    let outside = vault.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(vault.join(".ligpit")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, vault.join(".ligpit/money-sources")).unwrap();
    #[cfg(not(unix))]
    {
        let _ = &outside;
    }
    #[cfg(unix)]
    {
        assert!(matches!(
            money_sources::read(&vault, &made),
            Err(SourceError::Link { .. })
        ));
        assert!(matches!(
            money_sources::write(&vault, &made, std::slice::from_ref(&source)),
            Err(SourceError::Link { .. })
        ));
    }
    let _ = (made, source);
}

#[test]
fn remove_only_drops_valid_records_and_trash_take_restore_a_round_trip_keeps_damaged_bytes() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_temp, vault) = temp("trash");
    let made = sha(50);
    let source = sha(51);
    money_sources::write(&vault, &made, std::slice::from_ref(&source)).expect("write");
    let path = money_sources::record_path(&vault, &made);
    let written = fs::read(&path).unwrap();

    let taken = money_sources::take_for_trash(&vault, &made)
        .expect("take")
        .expect("bytes");
    assert_eq!(taken, written);
    assert!(!path.exists());
    money_sources::restore_trashed_bytes(&vault, &made, &taken).expect("restore");
    assert_eq!(fs::read(&path).unwrap(), written);
    let record: SourceRecord = money_sources::read(&vault, &made)
        .expect("read")
        .expect("record");
    assert_eq!(record.sources, vec![source.clone()]);

    assert!(money_sources::remove(&vault, &made).expect("remove"));
    assert!(!path.exists());
    assert!(!money_sources::remove(&vault, &made).expect("remove again"));

    // Damaged and newer records are not removed as valid records, but Trash
    // takes and restores their exact bytes.
    for bytes in [
        b"{".to_vec(),
        json_for(&made, std::slice::from_ref(&source), 7),
    ] {
        write_raw(&vault, &made, &bytes);
        assert!(money_sources::remove(&vault, &made).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let taken = money_sources::take_for_trash(&vault, &made)
            .expect("take damaged")
            .expect("bytes");
        assert_eq!(taken, bytes);
        assert!(!path.exists());
        money_sources::restore_trashed_bytes(&vault, &made, &taken).expect("restore damaged");
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn a_failed_replace_keeps_the_old_record_and_leaves_no_partial_new_one() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_temp, vault) = temp("replace");
    let made = sha(60);
    let old = sha(61);
    let new = sha(62);
    money_sources::write(&vault, &made, std::slice::from_ref(&old)).expect("old record");
    let path = money_sources::record_path(&vault, &made);
    let before = fs::read(&path).unwrap();
    {
        let target = path.clone();
        let _hook = ReplaceHookGuard;
        meta_testing::set_replace_hook(move |candidate| {
            (candidate == target).then(|| io::Error::new(io::ErrorKind::PermissionDenied, "busy"))
        });
        assert!(matches!(
            money_sources::write(&vault, &made, &[new]),
            Err(SourceError::Write { .. })
        ));
    }
    assert_eq!(fs::read(&path).unwrap(), before);

    let missing = sha(63);
    {
        let target = money_sources::record_path(&vault, &missing);
        let _hook = ReplaceHookGuard;
        meta_testing::set_replace_hook(move |candidate| {
            (candidate == target).then(|| io::Error::other("invented busy"))
        });
        assert!(matches!(
            money_sources::write(&vault, &missing, &[old]),
            Err(SourceError::Write { .. })
        ));
    }
    assert!(!money_sources::record_path(&vault, &missing).exists());
}
