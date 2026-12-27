//! Saving new PDF files from chosen pages.
//!
//! Every new file is built and checked aside first, then placed without
//! overwriting. Source files are only read through the checked reader.

use super::files::{ensure_real_folders, normalize_requested_filename};
use super::pdftools::{lock_opened, open_row, read_unchanged_pdf};
use super::{AppState, CommandError, VaultSession};
use crate::fsops::{self, EntryKind};
use crate::metadata;
use crate::pdf::clean::{
    clean_pdf_join_to_file, CleanRefusal, CleanRefusalCode, JobControl, JoinPage, PageTurn,
    PdfSource,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;

/// One chosen page in a new PDF file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPdfPage {
    pub paper: String,
    pub index: usize,
    pub turn: u16,
}

/// One new PDF file to make from chosen pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPdfFile {
    pub name: String,
    pub folder: String,
    pub pages: Vec<NewPdfPage>,
}

fn save_failed() -> CommandError {
    CommandError::new("saveFailed", "It could not be saved. No new file was made.")
}

fn file_moved() -> CommandError {
    CommandError::new(
        "fileMoved",
        "A file was moved or changed since you chose it. Nothing was saved. Choose the papers again.",
    )
}

fn page_damaged() -> CommandError {
    CommandError::new(
        "pageDamaged",
        "A damaged page could not be copied. Nothing was saved. Remove that page and save again.",
    )
}

fn page_out_of_range() -> CommandError {
    CommandError::new("pageOutOfRange", "This page isn't in the file.")
}

fn cancelled() -> CommandError {
    CommandError::new("cancelled", "Cancelled. No new file was saved.")
}

fn map_clean_refusal(error: CleanRefusal) -> CommandError {
    match error.code {
        CleanRefusalCode::Cancelled => cancelled(),
        CleanRefusalCode::PageOutOfRange => page_out_of_range(),
        _ => save_failed(),
    }
}

struct LoadedSource {
    bytes: Vec<u8>,
    password: Option<String>,
    pages: usize,
    damaged: Vec<bool>,
}

fn load_checked_source(session: &VaultSession, id_num: i64) -> Result<LoadedSource, CommandError> {
    let row = open_row(session, id_num).map_err(|error| {
        if error.code == "fileMoved" {
            file_moved()
        } else {
            error
        }
    })?;
    if !row.ext.eq_ignore_ascii_case("pdf") {
        return Err(file_moved());
    }
    let entry = {
        let opened = lock_opened(session);
        opened.get(&id_num).cloned()
    }
    .ok_or_else(file_moved)?;
    if entry.rel_path != row.vault_rel_path
        || entry.sha256 != row.sha256
        || entry.bytes != row.bytes
    {
        return Err(file_moved());
    }
    let (bytes, stamp) = read_unchanged_pdf(session, &row).map_err(|error| {
        if error.code == "fileMoved" {
            file_moved()
        } else {
            error
        }
    })?;
    if stamp != entry.stamp {
        return Err(file_moved());
    }
    let password = entry.password().map(str::to_string);
    Ok(LoadedSource {
        bytes,
        password,
        pages: entry.pages,
        damaged: entry.damaged,
    })
}

struct TempOutput {
    path: PathBuf,
}

impl Drop for TempOutput {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn temp_output_path(session: &VaultSession) -> Result<PathBuf, CommandError> {
    let stash = session.root.join(".ligpit");
    fsops::ensure_dir(&stash).map_err(|_| save_failed())?;
    for _ in 0..32 {
        let nonce: u64 = rand::random();
        let path = stash.join(format!(".ligpit-tmp-{}-{nonce:016x}", std::process::id()));
        if fs::symlink_metadata(&path).is_err() {
            return Ok(path);
        }
    }
    Err(save_failed())
}

fn validate_folder(session: &VaultSession, folder: &str) -> Result<(), CommandError> {
    if folder.contains('\\')
        || (!folder.is_empty()
            && !metadata::is_valid_rel_path(&format!("{folder}/placeholder.pdf")))
    {
        return Err(save_failed());
    }
    if !matches!(
        fsops::entry_kind_no_follow(&session.root),
        Ok(Some(EntryKind::Dir))
    ) {
        return Err(save_failed());
    }
    Ok(())
}

struct FolderPlan {
    dir: PathBuf,
    missing: Vec<PathBuf>,
}

impl FolderPlan {
    fn remove_created(&self) {
        for path in self.missing.iter().rev() {
            let _ = fs::remove_dir(path);
        }
    }
}

fn create_folder(session: &VaultSession, folder: &str) -> Result<FolderPlan, CommandError> {
    let mut dir = session.root.clone();
    let mut missing = Vec::new();
    let mut creating = false;
    for part in folder.split('/').filter(|part| !part.is_empty()) {
        dir.push(part);
        if creating {
            missing.push(dir.clone());
            continue;
        }
        match fsops::entry_kind_no_follow(&dir) {
            Ok(Some(EntryKind::Dir)) => {}
            Ok(None) => {
                creating = true;
                missing.push(dir.clone());
            }
            Ok(Some(_)) | Err(_) => return Err(save_failed()),
        }
    }
    if ensure_real_folders(&session.root, folder).is_err() {
        for path in missing.iter().rev() {
            let _ = fs::remove_dir(path);
        }
        return Err(save_failed());
    }
    Ok(FolderPlan { dir, missing })
}

impl AppState {
    /// Saves one new PDF file from chosen pages and answers the name written.
    pub fn save_pdfs(
        &self,
        files: &[NewPdfFile],
        _job_id: &str,
    ) -> Result<Vec<String>, CommandError> {
        if files.len() != 1 {
            return Err(save_failed());
        }
        let request = &files[0];
        let session = self.session()?;
        let name = normalize_requested_filename(&request.name, "pdf");
        if name.is_empty()
            || !metadata::is_valid_rel_path(&name)
            || !name.to_ascii_lowercase().ends_with(".pdf")
        {
            return Err(save_failed());
        }
        let folder = request.folder.clone();
        validate_folder(&session, &folder)?;
        if request.pages.is_empty() {
            return Err(save_failed());
        }

        let mut sources: Vec<LoadedSource> = Vec::new();
        let mut source_index: HashMap<String, usize> = HashMap::new();
        let mut join_pages: Vec<JoinPage> = Vec::with_capacity(request.pages.len());
        for page in &request.pages {
            let turn = PageTurn::from_degrees(page.turn).ok_or_else(save_failed)?;
            let id_num = page.paper.parse::<i64>().map_err(|_| file_moved())?;
            let index = if let Some(&existing) = source_index.get(&page.paper) {
                existing
            } else {
                let loaded = load_checked_source(&session, id_num)?;
                let at = sources.len();
                sources.push(loaded);
                source_index.insert(page.paper.clone(), at);
                at
            };
            let source = &sources[index];
            if page.index >= source.pages {
                return Err(page_out_of_range());
            }
            if source.damaged.get(page.index).copied().unwrap_or(true) {
                return Err(page_damaged());
            }
            join_pages.push(JoinPage::turned(index, page.index, turn));
        }

        self.ensure_session_current(&session)?;
        let temp_path = temp_output_path(&session)?;
        let temp = TempOutput {
            path: temp_path.clone(),
        };
        let pdf_sources: Vec<PdfSource<'_>> = sources
            .iter()
            .map(|source| PdfSource {
                bytes: &source.bytes,
                password: source.password.as_deref(),
            })
            .collect();
        let _output = clean_pdf_join_to_file(&pdf_sources, &join_pages, &temp.path, &mut |_, _| {
            JobControl::Continue
        })
        .map_err(map_clean_refusal)?;

        let _storage = self.lock_storage();
        self.ensure_session_current(&session)?;
        let plan = create_folder(&session, &folder)?;
        let published = match fsops::move_into_dir(&temp.path, &plan.dir, &name) {
            Ok(published) => published,
            Err(error) => {
                if let Some(path) = error.published_path() {
                    let _ = fs::remove_file(path);
                }
                plan.remove_created();
                return Err(save_failed());
            }
        };
        let written = published
            .path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .ok_or_else(save_failed)?;
        Ok(vec![written])
    }
}

#[tauri::command]
pub async fn save_pdfs(
    state: State<'_, Arc<AppState>>,
    files: Vec<NewPdfFile>,
    job_id: String,
) -> Result<Vec<String>, CommandError> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.save_pdfs(&files, &job_id))
        .await
        .map_err(|_| CommandError::internal())?
}
