//! Fixed-seed randomized checks of every day-to-day command the window uses.
//!
//! Each seed keeps a small Vault, adds made-up PNG papers, files, moves,
//! renames, turns, rereads, undoes, rebuilds, restarts and switches Vaults,
//! mixes in outside edits to the folder and a few debug-only failure points,
//! and compares the app's lists, search, files and metadata with a simple
//! model after every step.

mod common;

use common::{temp_dir, WAIT_TIMEOUT};
use image::{DynamicImage, Rgb, RgbImage};
#[cfg(debug_assertions)]
use ligpit_lib::commands::testing as commands_testing;
use ligpit_lib::commands::{AppState, CommandError, FileEdits, FileView, OcrState, VaultState};
#[cfg(debug_assertions)]
use ligpit_lib::fsops::testing as fsops_testing;
use ligpit_lib::intake::ImportStatus;
use ligpit_lib::metadata::{self, Metadata};
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const ENGINE_TEXT: &str = "RANDOMDAYS ENGINE TOKEN 7777";
const SEARCH_TOKEN: &str = "RANDOMDAYS";
const SHELVES: [&str; 6] = [
    "Receipts",
    "Warranties",
    "Bills",
    "IDs",
    "Medical",
    "Important",
];

struct FixedEngine;

impl OcrEngine for FixedEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: ENGINE_TEXT.to_string(),
            lines: vec![OcrLine {
                text: ENGINE_TEXT.to_string(),
                bbox: None,
                confidence: Some(0.9),
            }],
            engine: "mock".to_string(),
            duration_ms: 1,
        })
    }
}

fn png_bytes(serial: u32) -> Vec<u8> {
    let image = RgbImage::from_fn(16, 16, |x, y| {
        let r = (serial & 0xff) as u8;
        let g = ((serial >> 8) & 0xff) as u8;
        let b = ((serial >> 16) & 0xff) as u8;
        Rgb([
            r.wrapping_add((x * 3) as u8),
            g.wrapping_add((y * 5) as u8),
            b.wrapping_add(((x + y) * 7) as u8),
        ])
    });
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("synthetic PNG encodes");
    cursor.into_inner()
}

fn norm(path: &str) -> String {
    path.replace('\\', "/")
}

fn rel_abs(root: &Path, rel: &str) -> PathBuf {
    norm(rel)
        .split('/')
        .filter(|part| !part.is_empty())
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    fs::write(path, bytes).map_err(|error| format!("write {}: {error}", path.display()))
}

fn command<T>(result: Result<T, CommandError>, what: &str) -> Result<T, String> {
    result.map_err(|error| format!("{what}: code={} message={}", error.code, error.message))
}

fn walk_entries(
    root: &Path,
    prefix: &str,
    files: &mut BTreeMap<String, Vec<u8>>,
    dirs: &mut Vec<String>,
) -> Result<(), String> {
    let dir = if prefix.is_empty() {
        root.to_path_buf()
    } else {
        rel_abs(root, prefix)
    };
    let mut entries: Vec<_> = fs::read_dir(&dir)
        .map_err(|error| format!("read dir {}: {error}", dir.display()))?
        .map(|entry| {
            entry
                .map(|entry| entry.file_name())
                .map_err(|error| format!("dir entry: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    entries.sort();
    for name in entries {
        let name_text = name.to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name_text.clone()
        } else {
            format!("{prefix}/{name_text}")
        };
        let path = dir.join(&name);
        let meta = fs::symlink_metadata(&path)
            .map_err(|error| format!("stat {}: {error}", path.display()))?;
        if meta.file_type().is_dir() {
            dirs.push(norm(&rel));
            walk_entries(root, &rel, files, dirs)?;
        } else if meta.file_type().is_file() {
            let bytes =
                fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
            files.insert(norm(&rel), bytes);
        } else {
            return Err(format!("unexpected non-file entry {}", path.display()));
        }
    }
    Ok(())
}

type TreeSnapshot = (BTreeMap<String, Vec<u8>>, Vec<String>);

fn snapshot_tree(root: &Path) -> Result<TreeSnapshot, String> {
    let mut files = BTreeMap::new();
    let mut dirs = Vec::new();
    if !root.exists() {
        return Ok((files, dirs));
    }
    walk_entries(root, "", &mut files, &mut dirs)?;
    Ok((files, dirs))
}

fn vault_snapshot(root: &Path) -> Result<String, String> {
    let (files, dirs) = snapshot_tree(root)?;
    let mut text = String::new();
    for dir in dirs {
        text.push_str(&format!("D {dir}\n"));
    }
    for (rel, bytes) in files {
        text.push_str(&format!("F {rel} {}", sha256_bytes(&bytes)));
        text.push('\n');
    }
    Ok(text)
}

fn sha256_bytes(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn real_sha256(bytes: &[u8]) -> String {
    sha256_bytes(bytes)
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct Details {
    date: Option<String>,
    store: Option<String>,
    item: Option<String>,
    due_date: Option<String>,
    reminder_note: Option<String>,
}

impl Details {
    fn from_metadata(meta: &Metadata) -> Self {
        Self {
            date: meta.date.clone(),
            store: meta.store.clone(),
            item: meta.item.clone(),
            due_date: meta.due_date.clone(),
            reminder_note: meta.reminder_note.clone(),
        }
    }
}

#[derive(Clone, Debug)]
struct Content {
    bytes: Vec<u8>,
    details: Option<Details>,
    rotation: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Occurrence {
    path: String,
    sha: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PriorState {
    path: String,
    sha: String,
    details: Option<Details>,
    shelf: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RowSnap {
    id: i64,
    path: String,
    sha: String,
    shelf: Option<String>,
    year: Option<i32>,
    date: Option<String>,
    store: Option<String>,
    item: Option<String>,
    due_date: Option<String>,
    reminder_note: Option<String>,
    state: Option<String>,
    snoozed_until: Option<String>,
    rotated_deg: i32,
}

#[derive(Default, Debug)]
struct Model {
    contents: HashMap<String, Content>,
    occurrences: BTreeMap<String, Occurrence>,
    seen_paths: HashMap<String, HashSet<String>>,
}

impl Model {
    fn add_occurrence(
        &mut self,
        path: &str,
        sha: &str,
        bytes: Vec<u8>,
        details: Option<Details>,
        rotation: i32,
    ) -> Result<(), String> {
        let path = norm(path);
        if self.occurrences.contains_key(&path) {
            return Err(format!("model already has path {path}"));
        }
        if let Some(content) = self.contents.get_mut(sha) {
            if content.bytes != bytes {
                return Err(format!("model bytes differ for {sha}"));
            }
        } else {
            self.contents.insert(
                sha.to_string(),
                Content {
                    bytes,
                    details,
                    rotation,
                },
            );
        }
        self.seen_paths
            .entry(sha.to_string())
            .or_default()
            .insert(path.clone());
        self.occurrences.insert(
            path.clone(),
            Occurrence {
                path,
                sha: sha.to_string(),
            },
        );
        Ok(())
    }

    fn has_path(&self, path: &str) -> bool {
        self.occurrences.contains_key(&norm(path))
    }

    fn paths(&self) -> Vec<String> {
        self.occurrences.keys().cloned().collect()
    }

    fn move_path(&mut self, old_path: &str, new_path: &str) -> Result<(), String> {
        let old_path = norm(old_path);
        let new_path = norm(new_path);
        let Some(mut occurrence) = self.occurrences.remove(&old_path) else {
            return Err(format!("model move missing old path {old_path}"));
        };
        if self.occurrences.contains_key(&new_path) {
            return Err(format!("model move collision at {new_path}"));
        }
        occurrence.path = new_path.clone();
        self.seen_paths
            .entry(occurrence.sha.clone())
            .or_default()
            .insert(new_path.clone());
        self.occurrences.insert(new_path, occurrence);
        Ok(())
    }

    fn remove_occurrence(&mut self, path: &str) -> Result<Occurrence, String> {
        let path = norm(path);
        let Some(occurrence) = self.occurrences.remove(&path) else {
            return Err(format!("model remove missing path {path}"));
        };
        let still_used = self
            .occurrences
            .values()
            .any(|other| other.sha == occurrence.sha);
        if !still_used {
            self.contents.remove(&occurrence.sha);
        }
        Ok(occurrence)
    }

    fn set_details(&mut self, sha: &str, details: Option<Details>) -> Result<(), String> {
        let Some(content) = self.contents.get_mut(sha) else {
            return Err(format!("model missing content {sha}"));
        };
        content.details = details;
        Ok(())
    }

    fn set_rotation(&mut self, sha: &str, rotation: i32) -> Result<(), String> {
        let Some(content) = self.contents.get_mut(sha) else {
            return Err(format!("model missing content {sha}"));
        };
        content.rotation = rotation.rem_euclid(360);
        Ok(())
    }

    fn content_for_path(&self, path: &str) -> Result<(&Occurrence, &Content), String> {
        let key = norm(path);
        let occurrence = self
            .occurrences
            .get(&key)
            .ok_or_else(|| format!("model missing path {key}"))?;
        let content = self
            .contents
            .get(&occurrence.sha)
            .ok_or_else(|| format!("model missing content {}", occurrence.sha))?;
        Ok((occurrence, content))
    }
}

struct Rng {
    state: u32,
}

impl Rng {
    fn new(seed: u32) -> Self {
        Self {
            state: seed.wrapping_mul(1_103_515_245).wrapping_add(12_345),
        }
    }

    fn next(&mut self) -> u32 {
        self.state = self.state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        self.state
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() as usize) % limit.max(1)
    }

    fn bool(&mut self) -> bool {
        self.next() & 1 == 0
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for index in (1..items.len()).rev() {
            let swap = self.below(index + 1);
            items.swap(index, swap);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    ImportNew,
    ImportDuplicate,
    ImportSameName,
    ImportSimilarNames,
    ImportEmptyOdd,
    File,
    ChangeDrawer,
    ChangeDate,
    Rename,
    Turn,
    ReadAgain,
    Undo,
    UndoAgain,
    Rebuild,
    CloseOpen,
    SwitchVault,
    ExternalRename,
    ExternalMove,
    ExternalDelete,
    ExternalCopy,
    ExternalReplace,
    DeleteMetadata,
    FaultMoveFail,
    FaultImportInsert,
    FaultMoveMetadata,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Action::ImportNew => "add a new paper",
            Action::ImportDuplicate => "add a duplicate of the same paper",
            Action::ImportSameName => "add two papers with one name",
            Action::ImportSimilarNames => "add names differing only by capitals and accents",
            Action::ImportEmptyOdd => "add empty and odd files",
            Action::File => "file a paper with typed details",
            Action::ChangeDrawer => "change the drawer",
            Action::ChangeDate => "change the date",
            Action::Rename => "rename a filed paper",
            Action::Turn => "turn a paper",
            Action::ReadAgain => "read a paper again",
            Action::Undo => "undo the latest filing or move",
            Action::UndoAgain => "undo again",
            Action::Rebuild => "rebuild the index",
            Action::CloseOpen => "close and open Ligpit",
            Action::SwitchVault => "switch Vault and back",
            Action::ExternalRename => "rename a file in the folder",
            Action::ExternalMove => "move a file in the folder",
            Action::ExternalDelete => "delete a file in the folder",
            Action::ExternalCopy => "copy a file in the folder",
            Action::ExternalReplace => "edit or replace a file in the folder",
            Action::DeleteMetadata => "delete one metadata record",
            Action::FaultMoveFail => "move fails before publish",
            Action::FaultImportInsert => "import index insert fails after copy",
            Action::FaultMoveMetadata => "move metadata write fails after move",
        }
    }
}

struct Harness {
    seed: u32,
    temp: tempfile::TempDir,
    app_data: PathBuf,
    vault: PathBuf,
    vault2: PathBuf,
    sources: PathBuf,
    sentinel: PathBuf,
    engine: Arc<dyn OcrEngine + Send + Sync>,
    state: Option<Arc<AppState>>,
    model: Model,
    rng: Rng,
    next_serial: u32,
    log: Vec<String>,
    expected_undo: HashMap<i64, PriorState>,
    history: HashMap<String, Vec<PriorState>>,
    source_files: Vec<(PathBuf, Vec<u8>)>,
    vault2_created: bool,
    last_undo: Option<(i64, bool)>,
}

impl Harness {
    fn new(seed: u32) -> Result<Self, String> {
        let temp = temp_dir(&format!("ligpit-random-days-{seed}"));
        let app_data = temp.path().join("app-data");
        let vault = temp.path().join("Vault");
        let vault2 = temp.path().join("Vault2");
        let sources = temp.path().join("sources");
        let sentinel = temp.path().join("sentinel");
        fs::create_dir_all(&sources).map_err(|error| format!("create sources: {error}"))?;
        fs::create_dir_all(&app_data).map_err(|error| format!("create app data: {error}"))?;
        fs::create_dir_all(&sentinel).map_err(|error| format!("create sentinel: {error}"))?;
        let engine: Arc<dyn OcrEngine + Send + Sync> = Arc::new(FixedEngine);
        let state = Arc::new(AppState::new(&app_data, Arc::clone(&engine)));
        command(state.vault_choose(&vault), "choose vault")?;
        let status = state.vault_status();
        if status.state != VaultState::Ready {
            return Err(format!(
                "vault not ready after choose: {:?} {:?}",
                status.state, status.code
            ));
        }
        Ok(Self {
            seed,
            temp,
            app_data,
            vault,
            vault2,
            sources,
            sentinel,
            engine,
            state: Some(state),
            model: Model::default(),
            rng: Rng::new(seed.max(1)),
            next_serial: 1,
            log: Vec::new(),
            expected_undo: HashMap::new(),
            history: HashMap::new(),
            source_files: Vec::new(),
            vault2_created: false,
            last_undo: None,
        })
    }

    fn app(&self) -> Arc<AppState> {
        Arc::clone(self.state.as_ref().expect("state"))
    }

    fn next_serial(&mut self) -> u32 {
        let serial = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1);
        serial
    }

    fn wait_idle(&self) -> Result<(), String> {
        if !self.app().wait_until_ocr_idle(WAIT_TIMEOUT) {
            return Err("OCR did not become idle".to_string());
        }
        if !self.app().wait_until_money_idle(WAIT_TIMEOUT) {
            return Err("money work did not become idle".to_string());
        }
        Ok(())
    }

    fn restart(&mut self) -> Result<(), String> {
        self.log.push("    closing Ligpit".to_string());
        self.state = None;
        self.log.push("    opening Ligpit".to_string());
        let state = Arc::new(AppState::new(&self.app_data, Arc::clone(&self.engine)));
        self.state = Some(state);
        let status = self.app().vault_status();
        if status.state != VaultState::Ready {
            return Err(format!(
                "vault not ready after restart: {:?} {:?}",
                status.state, status.code
            ));
        }
        self.expected_undo.clear();
        self.last_undo = None;
        self.wait_idle()
    }

    fn refresh_after_external(&mut self) -> Result<(), String> {
        if self.rng.bool() {
            self.log
                .push("    refreshing by rebuilding the index".to_string());
            command(self.app().rebuild_index(), "rebuild after external action")?;
            self.expected_undo.clear();
            self.last_undo = None;
        } else {
            self.log
                .push("    refreshing by closing and opening Ligpit".to_string());
            self.restart()?;
        }
        self.wait_idle()
    }

    fn rows(&self) -> Result<Vec<FileView>, String> {
        let app = self.app();
        let mut rows = command(app.list_inbox(), "list_inbox")?;
        for shelf in SHELVES {
            rows.extend(command(app.list_shelf(shelf), "list_shelf")?);
        }
        rows.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(rows)
    }

    fn row_for_path(&self, path: &str) -> Result<FileView, String> {
        let wanted = norm(path);
        self.rows()?
            .into_iter()
            .find(|row| metadata::same_rel_path(&row.path, &wanted))
            .ok_or_else(|| format!("no row for path {wanted}"))
    }

    fn rows_snapshot(&self) -> Result<Vec<RowSnap>, String> {
        let mut snap: Vec<RowSnap> = self
            .rows()?
            .into_iter()
            .map(|row| RowSnap {
                id: row.id,
                path: norm(&row.path),
                sha: row.sha256,
                shelf: row.shelf,
                year: row.year,
                date: row.date,
                store: row.store,
                item: row.item,
                due_date: row.due_date,
                reminder_note: row.reminder_note,
                state: row.state,
                snoozed_until: row.snoozed_until,
                rotated_deg: row.rotated_deg,
            })
            .collect();
        snap.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(snap)
    }

    fn add_source(&mut self, rel: &str, bytes: Vec<u8>) -> Result<PathBuf, String> {
        let path = self.sources.join(rel);
        write_bytes(&path, &bytes)?;
        self.source_files.push((path.clone(), bytes));
        Ok(path)
    }

    fn import_sources(
        &mut self,
        paths: &[PathBuf],
    ) -> Result<Vec<ligpit_lib::intake::ImportedFile>, String> {
        let text: Vec<String> = paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        command(self.app().import_paths(text), "import_paths")
    }

    fn add_imported(
        &mut self,
        imported: &ligpit_lib::intake::ImportedFile,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        let path = imported
            .path
            .clone()
            .ok_or_else(|| format!("imported result has no path: {imported:?}"))?;
        let sha = imported
            .sha256
            .clone()
            .ok_or_else(|| format!("imported result has no sha: {imported:?}"))?;
        let expected_sha = real_sha256(&bytes);
        if sha != expected_sha {
            return Err(format!("imported sha {sha} != {expected_sha}"));
        }
        if imported.bytes != Some(bytes.len() as u64) {
            return Err(format!(
                "imported bytes {:?} != {}",
                imported.bytes,
                bytes.len()
            ));
        }
        if imported.id.is_none() {
            return Err(format!("imported result has no id: {imported:?}"));
        }
        self.model.add_occurrence(&path, &sha, bytes, None, 0)?;
        self.log
            .push(format!("    imported {path} sha={}", short_sha(&sha)));
        Ok(())
    }

    fn ensure_inbox(&mut self) -> Result<String, String> {
        let candidates: Vec<String> = self
            .model
            .paths()
            .into_iter()
            .filter(|path| path.starts_with("Inbox/"))
            .collect();
        if candidates.is_empty() {
            self.act_import_new()?;
            return self.ensure_inbox();
        }
        let pick = self.rng.below(candidates.len());
        Ok(candidates[pick].clone())
    }

    fn ensure_filed(&mut self) -> Result<String, String> {
        let candidates: Vec<String> = self
            .model
            .paths()
            .into_iter()
            .filter(|path| {
                path.split('/')
                    .next()
                    .is_some_and(|first| SHELVES.contains(&first))
            })
            .collect();
        if candidates.is_empty() {
            self.act_file()?;
            return self.ensure_filed();
        }
        let pick = self.rng.below(candidates.len());
        Ok(candidates[pick].clone())
    }

    fn any_path(&mut self) -> Result<String, String> {
        let paths = self.model.paths();
        if paths.is_empty() {
            self.act_import_new()?;
            return self.any_path();
        }
        let pick = self.rng.below(paths.len());
        Ok(paths[pick].clone())
    }

    fn random_date(&mut self) -> String {
        let years = [2024, 2025, 2026, 2027];
        let year = years[self.rng.below(years.len())];
        let month = 1 + self.rng.below(12);
        let day = 1 + self.rng.below(28);
        format!("{year:04}-{month:02}-{day:02}")
    }

    fn act_import_new(&mut self) -> Result<(), String> {
        let serial = self.next_serial();
        let bytes = png_bytes(serial);
        let source = self.add_source(&format!("new-{serial:04}.png"), bytes.clone())?;
        let results = self.import_sources(&[source])?;
        if results.len() != 1 {
            return Err(format!("import_new expected 1 result, got {results:?}"));
        }
        let imported = &results[0];
        if imported.status != ImportStatus::Imported {
            return Err(format!("import_new expected Imported, got {imported:?}"));
        }
        self.add_imported(imported, bytes)?;
        self.wait_idle()
    }

    fn act_import_duplicate(&mut self) -> Result<(), String> {
        let paths = self.model.paths();
        if paths.is_empty() {
            return self.act_import_new();
        }
        let source_path = paths[self.rng.below(paths.len())].clone();
        let (occurrence, content) = self.model.content_for_path(&source_path)?;
        let sha = occurrence.sha.clone();
        let bytes = content.bytes.clone();
        let serial = self.next_serial();
        let source = self.add_source(&format!("dup-{serial:04}.png"), bytes.clone())?;
        let results = self.import_sources(&[source])?;
        if results.len() != 1 {
            return Err(format!(
                "import_duplicate expected 1 result, got {results:?}"
            ));
        }
        let imported = &results[0];
        if imported.status != ImportStatus::Duplicate {
            return Err(format!(
                "import_duplicate expected Duplicate, got {imported:?}"
            ));
        }
        if imported.sha256.as_deref() != Some(sha.as_str()) {
            return Err(format!("duplicate sha {:?} != {sha}", imported.sha256));
        }
        if self.model.paths().len() != paths.len() {
            return Err("duplicate import added a model occurrence".to_string());
        }
        self.log.push(format!("    duplicate of {source_path}"));
        self.wait_idle()
    }

    fn act_import_same_name(&mut self) -> Result<(), String> {
        let serial = self.next_serial();
        let bytes_a = png_bytes(serial);
        let bytes_b = png_bytes(serial.wrapping_add(1_000_000));
        let file_name = format!("same-{serial}.png");
        let source_a = self.add_source(&format!("same-{serial}-a/{file_name}"), bytes_a.clone())?;
        let source_b = self.add_source(&format!("same-{serial}-b/{file_name}"), bytes_b.clone())?;
        let results = self.import_sources(&[source_a, source_b])?;
        if results.len() != 2 {
            return Err(format!("same_name expected 2 results, got {results:?}"));
        }
        if results
            .iter()
            .any(|result| result.status != ImportStatus::Imported)
        {
            return Err(format!("same_name expected both Imported, got {results:?}"));
        }
        let path_a = results[0].path.clone().unwrap_or_default();
        let path_b = results[1].path.clone().unwrap_or_default();
        if path_a == path_b {
            return Err(format!("same_name gave both files path {path_a}"));
        }
        self.add_imported(&results[0], bytes_a)?;
        self.add_imported(&results[1], bytes_b)?;
        self.wait_idle()
    }

    fn act_import_similar_names(&mut self) -> Result<(), String> {
        let serial = self.next_serial();
        let bytes_a = png_bytes(serial.wrapping_add(2_000_000));
        let bytes_b = png_bytes(serial.wrapping_add(3_000_000));
        let source_a = self.add_source(
            &format!("similar-{serial}-a/Café-{serial}.png"),
            bytes_a.clone(),
        )?;
        let source_b = self.add_source(
            &format!("similar-{serial}-b/café-{serial}.png"),
            bytes_b.clone(),
        )?;
        let results = self.import_sources(&[source_a, source_b])?;
        if results.len() != 2
            || results
                .iter()
                .any(|result| result.status != ImportStatus::Imported)
        {
            return Err(format!(
                "similar_names expected both Imported, got {results:?}"
            ));
        }
        if results[0].path == results[1].path {
            return Err(format!(
                "similar_names gave both files path {:?}",
                results[0].path
            ));
        }
        self.add_imported(&results[0], bytes_a)?;
        self.add_imported(&results[1], bytes_b)?;
        self.wait_idle()
    }

    fn act_import_empty_odd(&mut self) -> Result<(), String> {
        let serial = self.next_serial();
        let empty = self.add_source(&format!("empty-{serial}.png"), Vec::new())?;
        let text = self.add_source(
            &format!("notes-{serial}.txt"),
            b"just some notes, not a paper".to_vec(),
        )?;
        let bytes = png_bytes(serial.wrapping_add(4_000_000));
        let odd = self.add_source(
            &format!("odd-{serial}/Résumé #{serial} (copy).png"),
            bytes.clone(),
        )?;
        let results = self.import_sources(&[empty, text, odd])?;
        if results.len() != 3 {
            return Err(format!("empty_odd expected 3 results, got {results:?}"));
        }
        if results[0].status != ImportStatus::NotAdded
            || results[0].code.as_deref() != Some("emptyFile")
        {
            return Err(format!("empty file result: {:?}", results[0]));
        }
        if results[1].status != ImportStatus::NotAdded
            || results[1].code.as_deref() != Some("unsupportedType")
        {
            return Err(format!("odd text file result: {:?}", results[1]));
        }
        if results[2].status != ImportStatus::Imported {
            return Err(format!("odd png result: {:?}", results[2]));
        }
        self.add_imported(&results[2], bytes)?;
        self.wait_idle()
    }

    fn act_file(&mut self) -> Result<(), String> {
        let path = self.ensure_inbox()?;
        let row = self.row_for_path(&path)?;
        let (occurrence, content) = self.model.content_for_path(&path)?;
        let prior = PriorState {
            path: path.clone(),
            sha: occurrence.sha.clone(),
            details: content.details.clone(),
            shelf: row.shelf.clone(),
        };
        let shelf = SHELVES[self.rng.below(SHELVES.len())];
        let date = self.random_date();
        let serial = self.next_serial();
        let store = format!("Shop {serial}");
        let item = format!("Item {serial}");
        let due_date = if self.rng.bool() {
            Some(self.random_date())
        } else {
            None
        };
        let reminder_note = if self.rng.bool() {
            Some(format!("Note {serial}"))
        } else {
            None
        };
        let filename = if self.rng.below(3) == 0 {
            None
        } else {
            Some(format!("typed-{serial}.png"))
        };
        let edits = FileEdits {
            shelf: Some(shelf.to_string()),
            date: Some(date.clone()),
            store: Some(store.clone()),
            item: Some(item.clone()),
            filename: filename.clone(),
            due_date: due_date.clone(),
            reminder_note: reminder_note.clone(),
            total_minor: None,
            currency: None,
            money_direction: None,
        };
        let result = command(self.app().file_file(row.id, edits), "file_file")?;
        let new_path = result.file.path.clone();
        if self.model.has_path(&new_path) {
            return Err(format!("file_file produced occupied path {new_path}"));
        }
        self.model.move_path(&path, &new_path)?;
        // Omitted due date and note edits keep the details already saved for
        // this content (identical copies share one metadata record).
        let details = Details {
            date: Some(date),
            store: Some(store),
            item: Some(item),
            due_date: due_date.or_else(|| prior.details.as_ref().and_then(|d| d.due_date.clone())),
            reminder_note: reminder_note
                .or_else(|| prior.details.as_ref().and_then(|d| d.reminder_note.clone())),
        };
        self.model.set_details(&prior.sha, Some(details.clone()))?;
        self.expected_undo.insert(row.id, prior.clone());
        self.history
            .entry(prior.sha.clone())
            .or_default()
            .push(prior);
        self.last_undo = None;
        self.log.push(format!(
            "    filed {path} -> {new_path} shelf={} details={:?}",
            result.file.shelf.as_deref().unwrap_or("none"),
            details
        ));
        self.wait_idle()
    }

    fn act_change_drawer(&mut self) -> Result<(), String> {
        let path = self.ensure_filed()?;
        let row = self.row_for_path(&path)?;
        let current_shelf = row
            .shelf
            .clone()
            .ok_or_else(|| format!("filed row {path} has no shelf"))?;
        let mut new_shelf = current_shelf.clone();
        while new_shelf == current_shelf {
            new_shelf = SHELVES[self.rng.below(SHELVES.len())].to_string();
        }
        let (occurrence, content) = self.model.content_for_path(&path)?;
        let prior = PriorState {
            path: path.clone(),
            sha: occurrence.sha.clone(),
            details: content.details.clone(),
            shelf: row.shelf.clone(),
        };
        let result = command(
            self.app().move_file(row.id, &new_shelf, None),
            "move_file drawer",
        )?;
        let new_path = result.file.path.clone();
        if new_path == path {
            return Err(format!("drawer move kept path {path}"));
        }
        self.model.move_path(&path, &new_path)?;
        self.expected_undo.insert(row.id, prior.clone());
        self.history
            .entry(prior.sha.clone())
            .or_default()
            .push(prior);
        self.last_undo = None;
        self.log
            .push(format!("    moved {path} -> {new_path} drawer={new_shelf}"));
        self.wait_idle()
    }

    fn act_change_date(&mut self) -> Result<(), String> {
        let path = self.ensure_filed()?;
        let row = self.row_for_path(&path)?;
        let current_shelf = row
            .shelf
            .clone()
            .ok_or_else(|| format!("filed row {path} has no shelf"))?;
        let current_date = row.date.clone();
        let mut new_date = self.random_date();
        while Some(&new_date) == current_date.as_ref() {
            new_date = self.random_date();
        }
        let (occurrence, content) = self.model.content_for_path(&path)?;
        let prior = PriorState {
            path: path.clone(),
            sha: occurrence.sha.clone(),
            details: content.details.clone(),
            shelf: row.shelf.clone(),
        };
        let result = command(
            self.app()
                .move_file(row.id, &current_shelf, Some(&new_date)),
            "move_file date",
        )?;
        let new_path = result.file.path.clone();
        if new_path == path && Some(&new_date) == current_date.as_ref() {
            return Err(format!("date move changed nothing for {path}"));
        }
        let mut details = prior.details.clone().unwrap_or_default();
        self.model.move_path(&path, &new_path)?;
        details.date = Some(new_date.clone());
        self.model.set_details(&prior.sha, Some(details))?;
        self.expected_undo.insert(row.id, prior.clone());
        self.history
            .entry(prior.sha.clone())
            .or_default()
            .push(prior);
        self.last_undo = None;
        self.log.push(format!(
            "    changed date {path} -> {new_path} date={new_date}"
        ));
        self.wait_idle()
    }

    fn act_rename(&mut self) -> Result<(), String> {
        let path = self.ensure_filed()?;
        let row = self.row_for_path(&path)?;
        let (occurrence, content) = self.model.content_for_path(&path)?;
        let prior = PriorState {
            path: path.clone(),
            sha: occurrence.sha.clone(),
            details: content.details.clone(),
            shelf: row.shelf.clone(),
        };
        let old_name = path.rsplit('/').next().unwrap_or("");
        let serial = self.next_serial();
        let mut new_name = format!("renamed-{serial}.png");
        if new_name == old_name {
            new_name = format!("renamed-{serial}-again.png");
        }
        let result = command(self.app().rename_file(row.id, &new_name), "rename_file")?;
        let new_path = result.file.path.clone();
        if new_path == path {
            return Err(format!("rename kept path {path}"));
        }
        self.model.move_path(&path, &new_path)?;
        self.expected_undo.insert(row.id, prior.clone());
        self.history
            .entry(prior.sha.clone())
            .or_default()
            .push(prior);
        self.last_undo = None;
        self.log.push(format!("    renamed {path} -> {new_path}"));
        self.wait_idle()
    }

    fn act_turn(&mut self) -> Result<(), String> {
        let path = self.any_path()?;
        let row = self.row_for_path(&path)?;
        let (occurrence, content) = self.model.content_for_path(&path)?;
        let sha = occurrence.sha.clone();
        let clockwise = self.rng.bool();
        let turned = command(self.app().rotate_file(row.id, clockwise), "rotate_file")?;
        let delta = if clockwise { 90 } else { 270 };
        let rotation = (content.rotation + delta).rem_euclid(360);
        self.model.set_rotation(&sha, rotation)?;
        if turned.rotated_deg.rem_euclid(360) != rotation {
            return Err(format!(
                "turn returned {} expected {rotation}",
                turned.rotated_deg
            ));
        }
        self.last_undo = None;
        self.log.push(format!("    turned {path} to {rotation}"));
        self.wait_idle()
    }

    fn act_read_again(&mut self) -> Result<(), String> {
        let path = self.any_path()?;
        let row = self.row_for_path(&path)?;
        let before = row.clone();
        let after = command(self.app().read_again(row.id), "read_again")?;
        if after.path != before.path || after.sha256 != before.sha256 {
            return Err(format!(
                "read_again changed identity: {before:?} -> {after:?}"
            ));
        }
        self.last_undo = None;
        self.log.push(format!("    read {path} again"));
        self.wait_idle()
    }

    fn choose_undo_id(&mut self) -> Result<Option<i64>, String> {
        let rows = self.rows()?;
        let row_ids: HashSet<i64> = rows.iter().map(|row| row.id).collect();
        let expected_ids: Vec<i64> = self
            .expected_undo
            .keys()
            .copied()
            .filter(|id| row_ids.contains(id))
            .collect();
        if !expected_ids.is_empty() {
            let pick = self.rng.below(expected_ids.len());
            return Ok(Some(expected_ids[pick]));
        }
        if rows.is_empty() {
            return Ok(None);
        }
        let pick = self.rng.below(rows.len());
        Ok(Some(rows[pick].id))
    }

    fn undo_once(&mut self, forced_id: Option<i64>) -> Result<bool, String> {
        let Some(id) = forced_id.or(self.choose_undo_id()?) else {
            return Ok(false);
        };
        let before_vault = vault_snapshot(&self.vault)?;
        let before_rows = self.rows_snapshot()?;
        let before_path = self
            .rows()?
            .into_iter()
            .find(|row| row.id == id)
            .map(|row| row.path);
        let expected = self.expected_undo.get(&id).cloned();
        let outcome = self.app().undo_filing(id);
        match outcome {
            Ok(undone) => {
                let file = undone.file.clone();
                let prior = if let Some(prior) = expected.clone() {
                    prior
                } else {
                    let Some(history) = self.history.get(&file.sha256) else {
                        return Err(format!(
                            "undo unexpectedly succeeded for id {id} without history: {file:?}"
                        ));
                    };
                    let remaining = self
                        .model
                        .occurrences
                        .values()
                        .filter(|occurrence| occurrence.sha == file.sha256)
                        .count();
                    let current_details = self
                        .model
                        .contents
                        .get(&file.sha256)
                        .map(|content| content.details.clone());
                    let found = history
                        .iter()
                        .find(|state| self.undo_matches(&file, &undone.restored_name, state))
                        .or_else(|| {
                            history.iter().find(|state| {
                                self.undo_matches_keeping_shared(
                                    &file,
                                    &undone.restored_name,
                                    state,
                                    remaining,
                                    current_details.as_ref(),
                                )
                            })
                        })
                        .cloned();
                    match found {
                        Some(prior) => prior,
                        None => {
                            return Err(format!(
                                "undo succeeded for id {id} with no matching history: {file:?} restoredName={} history={history:?}",
                                undone.restored_name
                            ));
                        }
                    }
                };
                let remaining = self
                    .model
                    .occurrences
                    .values()
                    .filter(|occurrence| occurrence.sha == prior.sha)
                    .count();
                let current_details = self
                    .model
                    .contents
                    .get(&prior.sha)
                    .map(|content| content.details.clone());
                let restored_prior = self.undo_matches(&file, &undone.restored_name, &prior);
                let kept_shared = self.undo_matches_keeping_shared(
                    &file,
                    &undone.restored_name,
                    &prior,
                    remaining,
                    current_details.as_ref(),
                );
                if !restored_prior && !kept_shared {
                    return Err(format!(
                        "undo restored wrong place/details: got path={} drawer={:?} details={:?} restoredName={} expected path={} drawer={:?} details={:?} current={:?} remaining={}",
                        file.path,
                        file.shelf,
                        (file.date.clone(), file.store.clone(), file.item.clone(), file.due_date.clone(), file.reminder_note.clone()),
                        undone.restored_name,
                        prior.path,
                        prior.shelf,
                        prior.details,
                        current_details,
                        remaining
                    ));
                }
                let new_path = norm(&file.path);
                if let Some(old_path) = before_path {
                    if !metadata::same_rel_path(&old_path, &new_path) {
                        self.model.move_path(&old_path, &new_path)?;
                    }
                } else if !self.model.has_path(&new_path) {
                    return Err(format!("undo produced path {new_path} not in model"));
                }
                if !kept_shared {
                    self.model.set_details(&prior.sha, prior.details.clone())?;
                }
                self.expected_undo.remove(&id);
                self.last_undo = Some((id, true));
                self.log.push(format!(
                    "    undo {id} restored {} (restoredName={})",
                    file.path, undone.restored_name
                ));
                self.wait_idle()?;
                Ok(true)
            }
            Err(error) => {
                if error.code.trim().is_empty() || error.message.trim().is_empty() {
                    return Err(format!("undo refused without a plain error: {error:?}"));
                }
                let after_vault = vault_snapshot(&self.vault)?;
                let after_rows = self.rows_snapshot()?;
                if before_vault != after_vault || before_rows != after_rows {
                    return Err(format!(
                        "undo refused ({}) but changed the Vault or rows",
                        error.code
                    ));
                }
                self.last_undo = Some((id, false));
                self.log.push(format!(
                    "    undo {id} refused: {} ({})",
                    error.message, error.code
                ));
                self.wait_idle()?;
                Ok(false)
            }
        }
    }

    fn undo_place_matches(&self, file: &FileView, restored_name: &str, prior: &PriorState) -> bool {
        let prior_parent = prior
            .path
            .rsplit_once('/')
            .map(|(parent, _)| parent)
            .unwrap_or("");
        let got_parent = file
            .path
            .rsplit_once('/')
            .map(|(parent, _)| parent)
            .unwrap_or("");
        let path_ok = if restored_name == "original" {
            metadata::same_rel_path(&file.path, &prior.path)
        } else {
            restored_name == "changed" && prior_parent == got_parent
        };
        path_ok && file.shelf == prior.shelf
    }

    fn file_details(file: &FileView) -> Details {
        Details {
            date: file.date.clone(),
            store: file.store.clone(),
            item: file.item.clone(),
            due_date: file.due_date.clone(),
            reminder_note: file.reminder_note.clone(),
        }
    }

    fn undo_matches(&self, file: &FileView, restored_name: &str, prior: &PriorState) -> bool {
        let want_details = prior.details.clone().unwrap_or_default();
        self.undo_place_matches(file, restored_name, prior)
            && Self::file_details(file) == want_details
    }

    fn undo_matches_keeping_shared(
        &self,
        file: &FileView,
        restored_name: &str,
        prior: &PriorState,
        remaining: usize,
        current_details: Option<&Option<Details>>,
    ) -> bool {
        remaining > 1
            && self.undo_place_matches(file, restored_name, prior)
            && current_details
                .is_some_and(|details| Some(&Self::file_details(file)) == details.as_ref())
    }

    fn act_undo(&mut self) -> Result<(), String> {
        if self.model.paths().is_empty() {
            self.act_import_new()?;
        }
        self.undo_once(None)?;
        Ok(())
    }

    fn act_undo_again(&mut self) -> Result<(), String> {
        if let Some((id, succeeded)) = self.last_undo {
            let still_exists = self.rows()?.iter().any(|row| row.id == id);
            if still_exists {
                let before_vault = vault_snapshot(&self.vault)?;
                let before_rows = self.rows_snapshot()?;
                match self.app().undo_filing(id) {
                    Ok(_) => {
                        return Err(format!(
                            "undo again succeeded unexpectedly for id {id} (first={succeeded})"
                        ));
                    }
                    Err(error) => {
                        if error.code.trim().is_empty() || error.message.trim().is_empty() {
                            return Err(format!(
                                "undo again refused without a plain error: {error:?}"
                            ));
                        }
                        if vault_snapshot(&self.vault)? != before_vault
                            || self.rows_snapshot()? != before_rows
                        {
                            return Err(format!(
                                "undo again refused ({}) but changed the Vault or rows",
                                error.code
                            ));
                        }
                        self.log.push(format!(
                            "    undo again {id} refused: {} ({})",
                            error.message, error.code
                        ));
                        self.wait_idle()?;
                        return Ok(());
                    }
                }
            }
        }
        self.act_undo()
    }

    fn act_rebuild(&mut self) -> Result<(), String> {
        let report = command(self.app().rebuild_index(), "rebuild_index")?;
        if !report.complete {
            return Err(format!("rebuild incomplete: {report:?}"));
        }
        self.expected_undo.clear();
        self.last_undo = None;
        self.log.push(format!(
            "    rebuilt index files={} issues={}",
            report.files_indexed,
            report.issues.len()
        ));
        self.wait_idle()
    }

    fn act_close_open(&mut self) -> Result<(), String> {
        self.last_undo = None;
        self.restart()
    }

    fn act_switch_vault(&mut self) -> Result<(), String> {
        let before = vault_snapshot(&self.vault)?;
        if !self.vault2_created {
            command(self.app().vault_choose(&self.vault2), "choose second vault")?;
            self.vault2_created = true;
        } else {
            command(
                self.app().vault_use_existing(&self.vault2),
                "switch to second vault",
            )?;
        }
        let status = self.app().vault_status();
        if status.state != VaultState::Ready {
            return Err(format!(
                "second vault not ready: {:?} {:?}",
                status.state, status.code
            ));
        }
        if vault_snapshot(&self.vault)? != before {
            return Err("switching away changed the first vault".to_string());
        }
        command(
            self.app().vault_use_existing(&self.vault),
            "switch back to first vault",
        )?;
        let status = self.app().vault_status();
        if status.state != VaultState::Ready {
            return Err(format!(
                "first vault not ready after switch: {:?} {:?}",
                status.state, status.code
            ));
        }
        self.expected_undo.clear();
        self.last_undo = None;
        self.log.push("    switched Vault and back".to_string());
        self.wait_idle()
    }

    fn act_external_rename(&mut self) -> Result<(), String> {
        let path = self.any_path()?;
        let serial = self.next_serial();
        let parent = path
            .rsplit_once('/')
            .map(|(parent, _)| parent)
            .unwrap_or("");
        let new_name = format!("outside-renamed-{serial}.png");
        let new_path = if parent.is_empty() {
            new_name
        } else {
            format!("{parent}/{new_name}")
        };
        if self.model.has_path(&new_path) {
            return Err(format!("external rename target occupied: {new_path}"));
        }
        let old_abs = rel_abs(&self.vault, &path);
        let new_abs = rel_abs(&self.vault, &new_path);
        fs::rename(&old_abs, &new_abs)
            .map_err(|error| format!("external rename {}: {error}", old_abs.display()))?;
        self.model.move_path(&path, &new_path)?;
        self.log
            .push(format!("    outside rename {path} -> {new_path}"));
        self.refresh_after_external()
    }

    fn act_external_move(&mut self) -> Result<(), String> {
        let path = self.any_path()?;
        let serial = self.next_serial();
        let target = if self.rng.below(3) == 0 {
            format!("Inbox/outside-moved-{serial}.png")
        } else {
            let shelf = SHELVES[self.rng.below(SHELVES.len())];
            let year = [2024, 2025, 2026, 2027][self.rng.below(4)];
            format!("{shelf}/{year}/outside-moved-{serial}.png")
        };
        if self.model.has_path(&target) {
            return Err(format!("external move target occupied: {target}"));
        }
        let old_abs = rel_abs(&self.vault, &path);
        let new_abs = rel_abs(&self.vault, &target);
        if let Some(parent) = new_abs.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                format!("create external move dir {}: {error}", parent.display())
            })?;
        }
        fs::rename(&old_abs, &new_abs)
            .map_err(|error| format!("external move {}: {error}", old_abs.display()))?;
        self.model.move_path(&path, &target)?;
        self.log
            .push(format!("    outside move {path} -> {target}"));
        self.refresh_after_external()
    }

    fn act_external_delete(&mut self) -> Result<(), String> {
        if self.model.paths().is_empty() {
            self.act_import_new()?;
        }
        let path = self.any_path()?;
        let abs = rel_abs(&self.vault, &path);
        fs::remove_file(&abs)
            .map_err(|error| format!("external delete {}: {error}", abs.display()))?;
        let removed = self.model.remove_occurrence(&path)?;
        self.log.push(format!(
            "    outside delete {path} sha={}",
            short_sha(&removed.sha)
        ));
        self.refresh_after_external()
    }

    fn act_external_copy(&mut self) -> Result<(), String> {
        let path = self.any_path()?;
        let serial = self.next_serial();
        let parent = path
            .rsplit_once('/')
            .map(|(parent, _)| parent)
            .unwrap_or("Inbox");
        let target = format!("{parent}/outside-copy-{serial}.png");
        if self.model.has_path(&target) {
            return Err(format!("external copy target occupied: {target}"));
        }
        let old_abs = rel_abs(&self.vault, &path);
        let new_abs = rel_abs(&self.vault, &target);
        fs::copy(&old_abs, &new_abs)
            .map_err(|error| format!("external copy {}: {error}", old_abs.display()))?;
        let (occurrence, content) = self.model.content_for_path(&path)?;
        let sha = occurrence.sha.clone();
        let bytes = content.bytes.clone();
        let details = content.details.clone();
        let rotation = content.rotation;
        self.model
            .add_occurrence(&target, &sha, bytes, details, rotation)?;
        self.log
            .push(format!("    outside copy {path} -> {target}"));
        self.refresh_after_external()
    }

    fn act_external_replace(&mut self) -> Result<(), String> {
        let unique: Vec<String> = self
            .model
            .paths()
            .into_iter()
            .filter(|path| {
                self.model.occurrences.get(path).is_some_and(|occ| {
                    self.model
                        .occurrences
                        .values()
                        .filter(|other| other.sha == occ.sha)
                        .count()
                        == 1
                })
            })
            .collect();
        let mut unique = unique;
        if unique.is_empty() {
            self.act_import_new()?;
            unique = self
                .model
                .paths()
                .into_iter()
                .filter(|path| {
                    self.model.occurrences.get(path).is_some_and(|occ| {
                        self.model
                            .occurrences
                            .values()
                            .filter(|other| other.sha == occ.sha)
                            .count()
                            == 1
                    })
                })
                .collect();
        }
        if unique.is_empty() {
            return Err("external replace could not find a unique paper".to_string());
        }
        let path = unique[self.rng.below(unique.len())].clone();
        let (occurrence, content) = self.model.content_for_path(&path)?;
        let old_sha = occurrence.sha.clone();
        let old_details = content.details.clone();
        let old_rotation = content.rotation;
        let serial = self.next_serial();
        let bytes = png_bytes(serial.wrapping_add(5_000_000));
        let abs = rel_abs(&self.vault, &path);
        write_bytes(&abs, &bytes)?;
        let new_sha = real_sha256(&bytes);
        if new_sha == old_sha {
            return Err("external replace produced same sha".to_string());
        }
        let new_path = path.clone();
        // Replace the occurrence's content in the model: the old hash is gone
        // so the metadata record migrates to the new one. The engine keeps the
        // old metadata record on disk, so remember the paths it could return to.
        let old_seen_paths = self.model.seen_paths.remove(&old_sha).unwrap_or_default();
        self.model.remove_occurrence(&path)?;
        self.model
            .add_occurrence(&new_path, &new_sha, bytes, old_details, old_rotation)?;
        self.model
            .seen_paths
            .entry(new_sha.clone())
            .or_default()
            .extend(old_seen_paths);
        self.log.push(format!(
            "    outside replace {path} sha {} -> {}",
            short_sha(&old_sha),
            short_sha(&new_sha)
        ));
        self.refresh_after_external()
    }

    fn delete_metadata_candidate(&self) -> Result<Option<String>, String> {
        let dir = metadata::metadata_dir(&self.vault);
        let mut other_records: Vec<(String, String, bool)> = Vec::new();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(stem) = name.strip_suffix(".json") else {
                    continue;
                };
                if !metadata::is_valid_sha256(stem) {
                    continue;
                }
                match metadata::read_metadata(&self.vault, stem) {
                    Ok(Some(record)) => {
                        let has_user_values = record.has_user_values();
                        other_records.push((
                            stem.to_string(),
                            record.last_known_rel_path,
                            has_user_values,
                        ));
                    }
                    Ok(None) => {}
                    Err(error) => {
                        return Err(format!("read metadata {stem}: {error}"));
                    }
                }
            }
        }
        for (sha, content) in self.model.contents.iter() {
            if content.details.is_none() {
                continue;
            }
            let record_path = metadata::metadata_path(&self.vault, sha);
            if !record_path.is_file() {
                continue;
            }
            if !other_records.iter().any(|(stem, _, _)| stem == sha) {
                continue;
            }
            // An older record kept by a content edit can migrate back to any
            // path this content has held when the current record is removed.
            // Pick a record with no such older copy on any of those paths, so
            // this is a clean external removal with nothing left to migrate.
            let seen_paths = self.model.seen_paths.get(sha);
            let has_older_same_path = other_records.iter().any(|(stem, other_path, has_values)| {
                stem != sha
                    && *has_values
                    && seen_paths.is_some_and(|paths| {
                        paths
                            .iter()
                            .any(|path| metadata::same_rel_path(path, other_path))
                    })
            });
            if !has_older_same_path {
                return Ok(Some(sha.clone()));
            }
        }
        Ok(None)
    }

    fn act_delete_metadata(&mut self) -> Result<(), String> {
        let mut candidate = self.delete_metadata_candidate()?;
        if candidate.is_none() {
            self.act_file()?;
            candidate = self.delete_metadata_candidate()?;
        }
        if candidate.is_none() {
            self.act_import_new()?;
            self.act_file()?;
            candidate = self.delete_metadata_candidate()?;
        }
        let Some(sha) = candidate else {
            // Every record left has an older one that would move back: skip.
            self.log
                .push("    skipped: no record to delete cleanly".to_string());
            return Ok(());
        };
        let path = metadata::metadata_path(&self.vault, &sha);
        fs::remove_file(&path)
            .map_err(|error| format!("delete metadata {}: {error}", path.display()))?;
        self.model.set_details(&sha, None)?;
        self.model.set_rotation(&sha, 0)?;
        self.log
            .push(format!("    deleted metadata record {}", short_sha(&sha)));
        self.refresh_after_external()
    }

    fn act_fault_move_fail(&mut self) -> Result<(), String> {
        #[cfg(not(debug_assertions))]
        {
            return self.act_change_drawer();
        }
        let path = self.ensure_filed()?;
        let row = self.row_for_path(&path)?;
        let current_shelf = row
            .shelf
            .clone()
            .ok_or_else(|| format!("filed row {path} has no shelf"))?;
        let mut new_shelf = current_shelf.clone();
        while new_shelf == current_shelf {
            new_shelf = SHELVES[self.rng.below(SHELVES.len())].to_string();
        }
        let before_vault = vault_snapshot(&self.vault)?;
        let before_rows = self.rows_snapshot()?;
        #[cfg(debug_assertions)]
        {
            fsops_testing::set_publish_strategy(
                fsops_testing::PublishStrategy::ForceReserveFallback,
            );
            fsops_testing::set_fault(|point| {
                if point == fsops_testing::FaultPoint::BeforePublish {
                    Some(std::io::Error::other("random days injected publish fault"))
                } else {
                    None
                }
            });
        }
        let result = self.app().move_file(row.id, &new_shelf, None);
        #[cfg(debug_assertions)]
        {
            fsops_testing::clear();
            fsops_testing::set_publish_strategy(fsops_testing::PublishStrategy::Auto);
        }
        if result.is_ok() {
            return Err(format!("faulted move unexpectedly succeeded: {result:?}"));
        }
        if vault_snapshot(&self.vault)? != before_vault || self.rows_snapshot()? != before_rows {
            return Err("a move that failed before publish changed the Vault or rows".to_string());
        }
        self.log.push(format!(
            "    injected publish fault on {path}: {}",
            result
                .err()
                .map(|e| format!("{} ({})", e.message, e.code))
                .unwrap_or_default()
        ));
        self.wait_idle()
    }

    fn act_fault_import_insert(&mut self) -> Result<(), String> {
        #[cfg(not(debug_assertions))]
        {
            return self.act_import_new();
        }
        let serial = self.next_serial();
        let bytes = png_bytes(serial.wrapping_add(6_000_000));
        let source = self.add_source(&format!("fault-import-{serial}.png"), bytes.clone())?;
        #[cfg(debug_assertions)]
        commands_testing::fail_next_import_index_insert();
        let path_text = source.to_string_lossy().into_owned();
        let result = self.app().import_paths(vec![path_text]);
        let results = command(result, "import_paths with index fault")?;
        if results.len() != 1 {
            return Err(format!("fault import expected 1 result, got {results:?}"));
        }
        let imported = &results[0];
        if imported.status != ImportStatus::Imported || imported.id.is_some() {
            return Err(format!(
                "fault import expected Imported without id, got {imported:?}"
            ));
        }
        let path = imported
            .path
            .clone()
            .ok_or_else(|| format!("fault import has no path: {imported:?}"))?;
        let sha = imported
            .sha256
            .clone()
            .ok_or_else(|| format!("fault import has no sha: {imported:?}"))?;
        self.model.add_occurrence(&path, &sha, bytes, None, 0)?;
        self.log.push(format!(
            "    import index insert failed, paper copied to {path}"
        ));
        self.act_rebuild()
    }

    fn act_fault_move_metadata(&mut self) -> Result<(), String> {
        #[cfg(not(debug_assertions))]
        {
            return self.act_change_date();
        }
        let path = self.ensure_filed()?;
        let row = self.row_for_path(&path)?;
        let current_shelf = row
            .shelf
            .clone()
            .ok_or_else(|| format!("filed row {path} has no shelf"))?;
        let mut new_shelf = current_shelf.clone();
        while new_shelf == current_shelf {
            new_shelf = SHELVES[self.rng.below(SHELVES.len())].to_string();
        }
        let mut new_date = self.random_date();
        while Some(&new_date) == row.date.as_ref() {
            new_date = self.random_date();
        }
        let (occurrence, content) = self.model.content_for_path(&path)?;
        let prior = PriorState {
            path: path.clone(),
            sha: occurrence.sha.clone(),
            details: content.details.clone(),
            shelf: row.shelf.clone(),
        };
        // The date changes, so the engine writes metadata before moving; the
        // post-move write is what will fail.
        #[cfg(debug_assertions)]
        commands_testing::fail_next_post_move_metadata_write();
        let result = self.app().move_file(row.id, &new_shelf, Some(&new_date));
        let error = result
            .err()
            .ok_or_else(|| format!("move with metadata fault unexpectedly succeeded for {path}"))?;
        if error.code != "moveFailed" {
            return Err(format!(
                "move metadata fault code {} message {}",
                error.code, error.message
            ));
        }
        let moved_row = command(self.app().get_file(row.id), "get row after metadata fault")?;
        let moved_path = moved_row.path.clone();
        let mut details = prior.details.clone().unwrap_or_default();
        details.date = Some(new_date.clone());
        self.model.move_path(&path, &moved_path)?;
        self.model.set_details(&prior.sha, Some(details))?;
        self.expected_undo.clear();
        self.last_undo = None;
        self.log.push(format!(
            "    move metadata write failed, paper now at {moved_path}"
        ));
        // Starting again repairs the metadata path, as promised by the error.
        self.restart()?;
        self.wait_idle()
    }

    fn check_invariants(&mut self) -> Result<(), String> {
        // 1. Every expected paper is present once, unchanged; no extra papers.
        let mut actual_files = BTreeMap::new();
        for root_name in [
            "Inbox",
            "Receipts",
            "Warranties",
            "Bills",
            "IDs",
            "Medical",
            "Important",
        ] {
            let dir = self.vault.join(root_name);
            if !dir.is_dir() {
                return Err(format!("vault folder missing: {}", dir.display()));
            }
            walk_entries(&self.vault, root_name, &mut actual_files, &mut Vec::new())?;
        }
        let expected_paths: HashSet<String> = self.model.occurrences.keys().cloned().collect();
        let actual_paths: HashSet<String> = actual_files.keys().cloned().collect();
        if actual_paths != expected_paths {
            let missing: Vec<_> = expected_paths.difference(&actual_paths).cloned().collect();
            let extra: Vec<_> = actual_paths.difference(&expected_paths).cloned().collect();
            return Err(format!(
                "vault paper files differ: missing={missing:?} extra={extra:?}"
            ));
        }
        for (path, bytes) in &actual_files {
            let (occurrence, content) = self.model.content_for_path(path)?;
            if bytes != &content.bytes {
                return Err(format!("bytes changed for {path}"));
            }
            if real_sha256(bytes) != occurrence.sha {
                return Err(format!("sha mismatch for {path}"));
            }
        }
        // Every copy of a content corresponds to one model occurrence; the
        // physical copy count is checked by set equality above. Check bytes
        // and metadata records for each active content.
        let mut sha_paths: HashMap<String, Vec<String>> = HashMap::new();
        for occ in self.model.occurrences.values() {
            sha_paths
                .entry(occ.sha.clone())
                .or_default()
                .push(occ.path.clone());
        }
        for (sha, content) in &self.model.contents {
            let paths = sha_paths.get(sha).cloned().unwrap_or_default();
            if paths.is_empty() {
                return Err(format!("model content {} has no paths", short_sha(sha)));
            }
            let meta = metadata::read_metadata(&self.vault, sha)
                .map_err(|error| format!("read metadata {}: {error}", short_sha(sha)))?;
            match meta {
                Some(meta) => {
                    if meta.sha256 != *sha {
                        return Err(format!("metadata hash mismatch for {}", short_sha(sha)));
                    }
                    if !paths
                        .iter()
                        .any(|path| metadata::same_rel_path(path, &meta.last_known_rel_path))
                    {
                        return Err(format!(
                            "metadata last path {} is not one of {paths:?} for {}",
                            meta.last_known_rel_path,
                            short_sha(sha)
                        ));
                    }
                    let want = content.details.clone().unwrap_or_default();
                    let got = Details::from_metadata(&meta);
                    if got != want {
                        return Err(format!(
                            "metadata details differ for {}: got {got:?} want {want:?}",
                            short_sha(sha)
                        ));
                    }
                    let rotation = meta.rotated_deg.unwrap_or(0).rem_euclid(360);
                    if rotation != content.rotation {
                        return Err(format!(
                            "metadata rotation {rotation} != {} for {}",
                            content.rotation,
                            short_sha(sha)
                        ));
                    }
                }
                None => {
                    if content.details.is_some() || content.rotation != 0 {
                        return Err(format!(
                            "missing metadata record for {} details={:?} rotation={}",
                            short_sha(sha),
                            content.details,
                            content.rotation
                        ));
                    }
                }
            }
        }

        // 2. Every list row points to an existing file and matches the model.
        let rows = self.rows()?;
        let mut row_paths = HashSet::new();
        for row in &rows {
            let path = norm(&row.path);
            if !row_paths.insert(path.clone()) {
                return Err(format!("duplicate row path {path}"));
            }
            let (occurrence, content) = self.model.content_for_path(&path)?;
            if row.sha256 != occurrence.sha {
                return Err(format!(
                    "row sha {} != model {} for {path}",
                    row.sha256, occurrence.sha
                ));
            }
            if row.bytes != content.bytes.len() as u64 {
                return Err(format!(
                    "row bytes {} != {} for {path}",
                    row.bytes,
                    content.bytes.len()
                ));
            }
            if row.ext != "png" {
                return Err(format!("row ext {} for {path}", row.ext));
            }
            let want_details = content.details.clone().unwrap_or_default();
            let got_details = Details {
                date: row.date.clone(),
                store: row.store.clone(),
                item: row.item.clone(),
                due_date: row.due_date.clone(),
                reminder_note: row.reminder_note.clone(),
            };
            if got_details != want_details {
                return Err(format!(
                    "row details differ for {path}: got {got_details:?} want {want_details:?}"
                ));
            }
            if row.rotated_deg.rem_euclid(360) != content.rotation {
                return Err(format!(
                    "row rotation {} != {} for {path}",
                    row.rotated_deg, content.rotation
                ));
            }
            let (shelf, year) = expected_shelf_year(&path)?;
            if row.shelf != shelf || row.year != year {
                return Err(format!(
                    "row drawer/year {:?}/{:?} != {:?}/{:?} for {path}",
                    row.shelf, row.year, shelf, year
                ));
            }
            if row.ocr_state != OcrState::Done {
                return Err(format!(
                    "row {path} not read after idle: {:?}",
                    row.ocr_state
                ));
            }
        }
        let model_paths: HashSet<String> = self.model.occurrences.keys().cloned().collect();
        if row_paths != model_paths {
            let missing: Vec<_> = model_paths.difference(&row_paths).cloned().collect();
            let extra: Vec<_> = row_paths.difference(&model_paths).cloned().collect();
            return Err(format!(
                "lists differ from model: missing={missing:?} extra={extra:?}"
            ));
        }

        // 3. Drawer counts match folder files and list rows.
        let summary = command(self.app().shelf_summary(), "shelf_summary")?;
        if summary.len() != SHELVES.len() {
            return Err(format!("shelf summary has {} drawers", summary.len()));
        }
        for shelf in SHELVES {
            let summary_row = summary
                .iter()
                .find(|row| row.shelf == shelf)
                .ok_or_else(|| format!("shelf summary missing {shelf}"))?;
            let model_count = self
                .model
                .occurrences
                .keys()
                .filter(|path| path.starts_with(&format!("{shelf}/")))
                .count();
            let listed_count = rows
                .iter()
                .filter(|row| row.shelf.as_deref() == Some(shelf))
                .count();
            let mut folder_files = BTreeMap::new();
            walk_entries(&self.vault, shelf, &mut folder_files, &mut Vec::new())?;
            if summary_row.count != model_count
                || listed_count != model_count
                || folder_files.len() != model_count
            {
                return Err(format!(
                    "drawer {shelf} count mismatch: summary={} listed={} folder={} model={}",
                    summary_row.count,
                    listed_count,
                    folder_files.len(),
                    model_count
                ));
            }
        }

        // 4. Search finds every live paper by a word in its reading and
        // never returns a deleted paper.
        let answer = command(self.app().search_page(SEARCH_TOKEN, 1000, 0), "search")?;
        let hit_paths: HashSet<String> = answer
            .results
            .iter()
            .map(|result| norm(&result.path))
            .collect();
        if hit_paths != model_paths || answer.total != model_paths.len() {
            let missing: Vec<_> = model_paths.difference(&hit_paths).cloned().collect();
            let extra: Vec<_> = hit_paths.difference(&model_paths).cloned().collect();
            return Err(format!(
                "search results differ: total={} expected={} missing={missing:?} extra={extra:?}",
                answer.total,
                model_paths.len()
            ));
        }
        for result in &answer.results {
            if result.missing {
                return Err(format!("search returned missing paper {}", result.path));
            }
        }

        // 5. Nothing new was written outside the Vault and app-data folder;
        // input source files are untouched.
        let (vault_files, _) = snapshot_tree(&self.vault)?;
        self.check_no_work_files(&vault_files)?;
        let app_files = snapshot_tree(&self.app_data)?.0;
        self.check_no_work_files(&app_files)?;

        for (path, bytes) in &self.source_files {
            let got = fs::read(path)
                .map_err(|error| format!("source file {} disappeared: {error}", path.display()))?;
            if &got != bytes {
                return Err(format!("source file changed: {}", path.display()));
            }
        }
        let (source_tree, _) = snapshot_tree(&self.sources)?;
        let want_sources: HashSet<String> = self
            .source_files
            .iter()
            .map(|(path, _)| {
                norm(
                    path.strip_prefix(&self.sources)
                        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default()
                        .as_str(),
                )
            })
            .collect();
        let got_sources: HashSet<String> = source_tree.keys().cloned().collect();
        if got_sources != want_sources {
            return Err(format!(
                "sources folder changed: got {:?} want {:?}",
                got_sources, want_sources
            ));
        }
        let (sentinel_files, sentinel_dirs) = snapshot_tree(&self.sentinel)?;
        if !sentinel_files.is_empty() || !sentinel_dirs.is_empty() {
            return Err("sentinel folder is not empty".to_string());
        }
        let mut top_names: Vec<String> = fs::read_dir(self.temp.path())
            .map_err(|error| format!("read temp root: {error}"))?
            .map(|entry| {
                entry
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .map_err(|error| format!("temp root entry: {error}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        top_names.sort();
        let allowed: HashSet<&str> = ["app-data", "Vault", "Vault2", "sources", "sentinel"]
            .into_iter()
            .collect();
        for name in &top_names {
            if !allowed.contains(name.as_str()) {
                return Err(format!("unexpected entry outside Vault/app-data: {name}"));
            }
        }
        Ok(())
    }

    fn check_no_work_files(&self, files: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
        for rel in files.keys() {
            let name = rel.rsplit('/').next().unwrap_or(rel);
            if name.starts_with(".ligpit-tmp-")
                || name.contains(".ligpit-partial-")
                || name.contains(".ligpit-rename-")
            {
                return Err(format!("work file left behind: {rel}"));
            }
            if rel.starts_with(".ligpit/") && name.starts_with("move-") && name.ends_with(".json") {
                return Err(format!("move journal left behind: {rel}"));
            }
        }
        Ok(())
    }

    fn assert_no_work_files(&self) -> Result<(), String> {
        let (vault_files, _) = snapshot_tree(&self.vault)?;
        self.check_no_work_files(&vault_files)?;
        let (app_files, _) = snapshot_tree(&self.app_data)?;
        self.check_no_work_files(&app_files)
    }

    fn plan_actions(&mut self, count: usize) -> Vec<Action> {
        let mut required = vec![
            Action::ImportNew,
            Action::ImportDuplicate,
            Action::ImportSameName,
            Action::ImportSimilarNames,
            Action::ImportEmptyOdd,
            Action::File,
            Action::File,
            Action::ChangeDrawer,
            Action::ChangeDrawer,
            Action::ChangeDate,
            Action::Rename,
            Action::Turn,
            Action::ReadAgain,
            Action::Undo,
            Action::UndoAgain,
            Action::Rebuild,
            Action::CloseOpen,
            Action::SwitchVault,
            Action::ExternalRename,
            Action::ExternalMove,
            Action::ExternalDelete,
            Action::ExternalCopy,
            Action::ExternalReplace,
            Action::DeleteMetadata,
            Action::FaultMoveFail,
            Action::FaultImportInsert,
            Action::FaultMoveMetadata,
        ];
        self.rng.shuffle(&mut required);
        let mut actions = Vec::with_capacity(count);
        if count >= 1 {
            actions.push(Action::ImportNew);
        }
        if count >= 2 {
            actions.push(Action::ImportSameName);
        }
        let mut tail = required;
        self.rng.shuffle(&mut tail);
        for action in tail {
            if actions.len() >= count {
                break;
            }
            actions.push(action);
        }
        let choices = [
            Action::ImportNew,
            Action::ImportDuplicate,
            Action::File,
            Action::ChangeDrawer,
            Action::ChangeDate,
            Action::Rename,
            Action::Turn,
            Action::ReadAgain,
            Action::Undo,
            Action::ExternalRename,
            Action::ExternalMove,
            Action::ExternalCopy,
            Action::ExternalReplace,
            Action::DeleteMetadata,
            Action::Rebuild,
            Action::CloseOpen,
            Action::SwitchVault,
        ];
        while actions.len() < count {
            let pick = choices[self.rng.below(choices.len())];
            actions.push(pick);
        }
        actions
    }

    fn perform(&mut self, action: Action) -> Result<(), String> {
        match action {
            Action::ImportNew => self.act_import_new(),
            Action::ImportDuplicate => self.act_import_duplicate(),
            Action::ImportSameName => self.act_import_same_name(),
            Action::ImportSimilarNames => self.act_import_similar_names(),
            Action::ImportEmptyOdd => self.act_import_empty_odd(),
            Action::File => self.act_file(),
            Action::ChangeDrawer => self.act_change_drawer(),
            Action::ChangeDate => self.act_change_date(),
            Action::Rename => self.act_rename(),
            Action::Turn => self.act_turn(),
            Action::ReadAgain => self.act_read_again(),
            Action::Undo => self.act_undo(),
            Action::UndoAgain => self.act_undo_again(),
            Action::Rebuild => self.act_rebuild(),
            Action::CloseOpen => self.act_close_open(),
            Action::SwitchVault => self.act_switch_vault(),
            Action::ExternalRename => self.act_external_rename(),
            Action::ExternalMove => self.act_external_move(),
            Action::ExternalDelete => self.act_external_delete(),
            Action::ExternalCopy => self.act_external_copy(),
            Action::ExternalReplace => self.act_external_replace(),
            Action::DeleteMetadata => self.act_delete_metadata(),
            Action::FaultMoveFail => self.act_fault_move_fail(),
            Action::FaultImportInsert => self.act_fault_import_insert(),
            Action::FaultMoveMetadata => self.act_fault_move_metadata(),
        }
    }

    fn run(&mut self) -> Result<(), String> {
        self.log.push(format!("seed {}", self.seed));
        self.wait_idle()?;
        self.check_invariants()?;
        let count = 60 + self.rng.below(91);
        let actions = self.plan_actions(count);
        for (index, action) in actions.into_iter().enumerate() {
            self.log
                .push(format!("step {:03}: {}", index + 1, action.name()));
            self.perform(action)?;
            self.wait_idle()?;
            self.assert_no_work_files()?;
            self.check_invariants()
                .map_err(|error| format!("invariant failed after step {}: {error}", index + 1))?;
        }
        self.log
            .push(format!("seed {} finished {} steps", self.seed, count));
        Ok(())
    }
}

fn short_sha(sha: &str) -> &str {
    sha.get(..8).unwrap_or(sha)
}

fn expected_shelf_year(path: &str) -> Result<(Option<String>, Option<i32>), String> {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() == 2 && parts[0] == "Inbox" {
        return Ok((None, None));
    }
    if parts.len() == 2 && SHELVES.contains(&parts[0]) {
        return Ok((Some(parts[0].to_string()), None));
    }
    if parts.len() == 3 && SHELVES.contains(&parts[0]) && parts[1].len() == 4 {
        let year = parts[1]
            .parse::<i32>()
            .map_err(|_| format!("bad year in path {path}"))?;
        return Ok((Some(parts[0].to_string()), Some(year)));
    }
    Err(format!("unexpected paper path {path}"))
}

fn run_seed(seed: u32) -> Result<(), String> {
    let mut harness = Harness::new(seed).map_err(|error| format!("seed {seed} setup: {error}"))?;
    let result = catch_unwind(AssertUnwindSafe(|| harness.run()));
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(format!(
            "seed {} failed: {}\nstep log:\n{}",
            seed,
            error,
            harness.log.join("\n")
        )),
        Err(payload) => {
            let message = if let Some(text) = payload.downcast_ref::<&str>() {
                (*text).to_string()
            } else if let Some(text) = payload.downcast_ref::<String>() {
                text.clone()
            } else {
                "panic with non-text payload".to_string()
            };
            Err(format!(
                "seed {} panicked: {}\nstep log:\n{}",
                seed,
                message,
                harness.log.join("\n")
            ))
        }
    }
}

#[test]
fn random_days_keep_papers_details_and_folders_consistent() {
    let seeds = [1u32, 2, 3, 4];
    let mut failures = Vec::new();
    for seed in seeds {
        if let Err(error) = run_seed(seed) {
            failures.push(error);
        }
    }
    if !failures.is_empty() {
        panic!("{}", failures.join("\n\n"));
    }
}

#[test]
#[ignore]
fn random_days_long_run() {
    let start: u32 = std::env::var("LIGPIT_RANDOM_DAYS_START")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);
    let count: u32 = std::env::var("LIGPIT_RANDOM_DAYS_SEEDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1000);
    let workers: usize = std::env::var("LIGPIT_RANDOM_DAYS_THREADS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1)
        .max(1);
    let next = AtomicU32::new(0);
    let done = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::<String>::new());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let offset = next.fetch_add(1, Ordering::SeqCst);
                if offset >= count {
                    break;
                }
                if !failures.lock().unwrap().is_empty() {
                    break;
                }
                let seed = start.saturating_add(offset);
                if let Err(error) = run_seed(seed) {
                    failures.lock().unwrap().push(error);
                    break;
                }
                let finished = done.fetch_add(1, Ordering::SeqCst) + 1;
                if finished.is_multiple_of(50) {
                    eprintln!("random_days: {finished}/{count} seeds finished");
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    if !failures.is_empty() {
        panic!("{}", failures.join("\n\n"));
    }
}
