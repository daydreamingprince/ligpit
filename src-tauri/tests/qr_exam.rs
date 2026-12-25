//! Font exam: invented short papers and code cards drawn with real system
//! fonts. The ordinary test uses saved words so it runs on every system; the
//! ignored test runs the Mac's real text reader over every picture.

mod common;

use common::{temp_dir, WAIT_TIMEOUT};
use image::DynamicImage;
use ligpit_lib::commands::{AppState, VaultState};
use ligpit_lib::intake::ImportStatus;
use ligpit_lib::ocr::{OcrEngine, OcrLine, OcrOutput};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const FIXTURES: &str = "tests/fixtures/qr-exam";
const MANIFEST: &str = include_str!("fixtures/qr-exam/exam.tsv");

#[derive(Clone)]
struct ExamItem {
    kind: String,
    name: String,
    width: u32,
    height: u32,
    words: String,
}

fn load_manifest() -> Vec<ExamItem> {
    let mut items = Vec::new();
    for (index, line) in MANIFEST.lines().enumerate() {
        if index == 0 || line.trim().is_empty() {
            continue;
        }
        let mut parts = line.splitn(5, '\t');
        let kind = parts.next().expect("kind").to_string();
        let name = parts.next().expect("name").to_string();
        let width: u32 = parts.next().expect("width").parse().expect("number");
        let height: u32 = parts.next().expect("height").parse().expect("number");
        let words = parts.next().expect("words").replace("\\n", "\n");
        items.push(ExamItem {
            kind,
            name,
            width,
            height,
            words,
        });
    }
    items
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURES)
}

struct SavedWordsEngine {
    words_by_size: Mutex<HashMap<(u32, u32), String>>,
    calls: AtomicUsize,
}

impl SavedWordsEngine {
    fn new(items: &[ExamItem]) -> Arc<Self> {
        let mut map = HashMap::new();
        for item in items {
            map.insert((item.width, item.height), item.words.clone());
            map.insert((item.width * 2, item.height * 2), item.words.clone());
        }
        Arc::new(Self {
            words_by_size: Mutex::new(map),
            calls: AtomicUsize::new(0),
        })
    }
}

impl OcrEngine for SavedWordsEngine {
    fn ocr_image(&self, image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let text = self
            .words_by_size
            .lock()
            .expect("words lock")
            .get(&(image.width(), image.height()))
            .cloned()
            .unwrap_or_default();
        Ok(OcrOutput {
            text: text.clone(),
            lines: if text.is_empty() {
                Vec::new()
            } else {
                text.lines()
                    .map(|line| OcrLine {
                        text: line.to_string(),
                        bbox: None,
                        confidence: Some(0.9),
                    })
                    .collect()
            },
            engine: "saved-words".to_string(),
            duration_ms: 1,
        })
    }
}

fn variants(item: &ExamItem) -> Vec<(String, PathBuf)> {
    let folder = if item.kind == "paper" {
        "papers"
    } else {
        "codes"
    };
    vec![
        (
            format!("{}.png", item.name),
            fixture_dir()
                .join(folder)
                .join(format!("{}.png", item.name)),
        ),
        (
            format!("{}@2x.png", item.name),
            fixture_dir()
                .join(folder)
                .join(format!("{}@2x.png", item.name)),
        ),
        (
            format!("{}.jpg", item.name),
            fixture_dir()
                .join(folder)
                .join(format!("{}.jpg", item.name)),
        ),
    ]
}

fn all_picture_files() -> usize {
    let root = fixture_dir();
    let mut count = 0;
    for folder in ["papers", "codes"] {
        count += fs::read_dir(root.join(folder))
            .expect("fixture folder")
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                let path = entry.path();
                path.extension()
                    .is_some_and(|ext| ext == "png" || ext == "jpg")
            })
            .count();
    }
    count
}

fn setup(engine: Arc<dyn OcrEngine + Send + Sync>, prefix: &str) -> (tempfile::TempDir, AppState) {
    let temp = temp_dir(prefix);
    let app_data = temp.path().join("app-data");
    let root = temp.path().join("Vault");
    let state = AppState::new(&app_data, engine);
    state.vault_choose(&root).expect("choose vault");
    assert_eq!(state.vault_status().state, VaultState::Ready);
    (temp, state)
}

#[test]
fn saved_words_exam_keeps_every_paper_in_inbox_and_files_every_code() {
    let items = load_manifest();
    assert!(
        items.iter().filter(|item| item.kind == "paper").count() >= 30,
        "need at least 30 short papers"
    );
    assert!(
        items.iter().filter(|item| item.kind == "code").count() >= 30,
        "need at least 30 codes"
    );
    assert_eq!(
        all_picture_files(),
        items.len() * 3,
        "each picture has single PNG, double PNG and JPEG70"
    );
    let engine = SavedWordsEngine::new(&items);
    let (_temp, state) = setup(engine.clone(), "qr-font-exam");
    let mut imported = 0usize;
    for item in &items {
        for (label, path) in variants(item) {
            let results = state
                .import_paths(vec![path.to_string_lossy().into_owned()])
                .expect("import answers");
            assert_eq!(results.len(), 1, "{label}");
            let result = &results[0];
            assert_eq!(result.status, ImportStatus::Imported, "{label}: {result:?}");
            if item.kind == "paper" {
                assert!(
                    !result.in_qr_codes,
                    "paper taken for a code: {label}: {result:?}"
                );
                assert!(
                    result
                        .path
                        .as_deref()
                        .is_some_and(|p| p.starts_with("Inbox/")),
                    "{label}: {result:?}"
                );
            } else {
                assert!(
                    result.in_qr_codes,
                    "code picture should go to QR Codes: {label}: {result:?}"
                );
                assert!(
                    result
                        .path
                        .as_deref()
                        .is_some_and(|p| p.starts_with("QR Codes/")),
                    "{label}: {result:?}"
                );
            }
            imported += 1;
        }
    }
    assert_eq!(imported, items.len() * 3);
    assert!(
        state.wait_until_ocr_idle(WAIT_TIMEOUT),
        "saved-word readings finish"
    );
    assert_eq!(
        engine.calls.load(Ordering::SeqCst),
        imported,
        "each candidate picture is handed to the reader once"
    );
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn warm_helper_executable() {
    static WARM: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    WARM.get_or_init(|| {
        let status = std::process::Command::new(env!("CARGO_BIN_EXE_ligpit"))
            .arg("--ligpit-ocr-helper")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("warm helper executable");
        assert!(status.success(), "helper exited with {status:?}");
    });
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
#[ignore = "runs the Mac system text reader on every committed font exam picture"]
fn real_reader_exam_takes_no_paper_for_a_code() {
    use std::time::Instant;
    warm_helper_executable();
    let items = load_manifest();
    let engine: Arc<dyn OcrEngine + Send + Sync> =
        Arc::new(ligpit_lib::ocr::vision::VisionEngine::with_test_helper(
            PathBuf::from(env!("CARGO_BIN_EXE_ligpit")),
            None,
            std::time::Duration::from_secs(300),
            std::time::Duration::from_secs(300),
        ));
    let (_temp, state) = setup(engine, "qr-font-exam-real");
    let mut papers = 0usize;
    let mut codes = 0usize;
    let mut code_filed = 0usize;
    let mut double_codes = 0usize;
    let mut double_codes_filed = 0usize;
    let mut cold_ms = None;
    let mut warm_ms = Vec::new();
    for item in &items {
        for (label, path) in variants(item) {
            let started = Instant::now();
            let results = state
                .import_paths(vec![path.to_string_lossy().into_owned()])
                .expect("real import answers");
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            if cold_ms.is_none() {
                cold_ms = Some(elapsed_ms);
            } else {
                warm_ms.push(elapsed_ms);
            }
            let result = &results[0];
            assert_eq!(result.status, ImportStatus::Imported, "{label}: {result:?}");
            if item.kind == "paper" {
                papers += 1;
                assert!(
                    !result.in_qr_codes,
                    "paper taken for a code: {label}: {result:?}"
                );
                assert!(
                    result
                        .path
                        .as_deref()
                        .is_some_and(|p| p.starts_with("Inbox/")),
                    "{label}: {result:?}"
                );
            } else {
                codes += 1;
                if result.in_qr_codes {
                    code_filed += 1;
                }
                if label.ends_with("@2x.png") {
                    double_codes += 1;
                    if result.in_qr_codes {
                        double_codes_filed += 1;
                    }
                }
            }
            assert!(
                state.wait_until_ocr_idle(WAIT_TIMEOUT),
                "reading finishes for {label}"
            );
        }
    }
    let cold = cold_ms.unwrap_or(0.0);
    let warm = if warm_ms.is_empty() {
        cold
    } else {
        let mut sorted = warm_ms.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        sorted[sorted.len() / 2]
    };
    println!(
        "exam pictures={} papers={} codes={} codes_filed={} first_import_ms={cold:.1} median_later_import_ms={warm:.1}",
        papers + codes,
        papers,
        codes,
        code_filed
    );
    assert_eq!(
        papers,
        items.iter().filter(|i| i.kind == "paper").count() * 3
    );
    assert_eq!(
        double_codes_filed, double_codes,
        "the real reader should file every double-size code"
    );
}
