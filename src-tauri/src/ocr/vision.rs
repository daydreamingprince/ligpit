//! Apple Vision text recognition through `objc2-vision`.
//!
//! The app sends decoded, oriented RGB pixels on white to one long-lived helper
//! process and groups the observations it returns. The helper runs each Vision request
//! inside an autorelease pool with one call at a time in that process.
//! Observations keep their corner points so the shared grouping code can
//! rotate them into the page's own frame before pairing columns into reading
//! lines. Failures keep their error domain and code.

use crate::clock::Clock;
use crate::decode;
use crate::ocr::group::{self, OcrPoint, TextObservation};
use crate::ocr::helper::{self, HelperService};
use crate::ocr::{
    EngineFailure, OcrEngine, OcrError, OcrLine, OcrOutput, Result, HELPER_FAILURE_DOMAIN,
};
use image::DynamicImage;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::AnyThread;
use objc2_foundation::{NSArray, NSDictionary, NSError};
use objc2_vision::{
    VNImageOption, VNImageRequestHandler, VNRecognizeTextRequest, VNRecognizeTextRequestRevision3,
    VNRequest, VNRequestTextRecognitionLevel,
};
#[cfg(debug_assertions)]
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
#[cfg(debug_assertions)]
use std::time::Duration;
use std::time::Instant;

/// Only one Vision request may run in this process at a time. Concurrent
/// calls can freeze both threads inside Vision's own task queue.
static VISION_CALL_SLOT: Mutex<()> = Mutex::new(());

/// Runs one Vision request, from building the request and handler through
/// reading its results, with no other caller in this process. A panicking
/// holder poisons the lock; the next caller still proceeds instead of leaving
/// reading blocked for good.
fn with_vision_slot<R>(call: impl FnOnce() -> R) -> R {
    let _slot = VISION_CALL_SLOT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    call()
}

fn engine_failure(error: &NSError) -> EngineFailure {
    EngineFailure::new(error.domain().to_string(), error.code())
}

#[cfg(test)]
fn vision_failure(error: &NSError) -> OcrError {
    OcrError::EngineFailure(engine_failure(error))
}

/// Apple Vision accurate-level text reader in the app process.
#[derive(Debug, Clone)]
pub struct VisionEngine {
    helper: Arc<HelperService>,
}

impl Default for VisionEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl VisionEngine {
    pub fn new() -> Self {
        Self {
            helper: helper::shared_service(),
        }
    }

    #[cfg(debug_assertions)]
    pub fn with_test_helper(
        program: impl Into<PathBuf>,
        fake_mode: Option<&str>,
        first_answer: Duration,
        page: Duration,
    ) -> Self {
        Self {
            helper: HelperService::for_tests(program.into(), fake_mode, first_answer, page),
        }
    }

    #[cfg(debug_assertions)]
    pub fn with_test_helper_and_idle(
        program: impl Into<PathBuf>,
        fake_mode: Option<&str>,
        first_answer: Duration,
        page: Duration,
        idle: Duration,
    ) -> Self {
        Self {
            helper: HelperService::for_tests_with_idle(
                program.into(),
                fake_mode,
                first_answer,
                page,
                idle,
            ),
        }
    }

    #[cfg(debug_assertions)]
    pub fn with_test_helper_and_idle_clock(
        program: impl Into<PathBuf>,
        fake_mode: Option<&str>,
        first_answer: Duration,
        page: Duration,
        idle: Duration,
        clock: std::sync::Arc<dyn Clock>,
    ) -> Self {
        Self {
            helper: HelperService::for_tests_with_idle_clock(
                program.into(),
                fake_mode,
                first_answer,
                page,
                idle,
                clock,
            ),
        }
    }

    #[cfg(debug_assertions)]
    pub fn testing_helper_pid(&self) -> Option<u32> {
        self.helper.current_pid()
    }

    #[cfg(debug_assertions)]
    pub fn testing_helper_is_warm(&self) -> bool {
        self.helper.is_warm()
    }

    #[cfg(debug_assertions)]
    pub fn testing_helper_starts(&self) -> usize {
        self.helper.helper_starts()
    }

    #[cfg(debug_assertions)]
    pub fn testing_recognize_calls(&self) -> usize {
        self.helper.recognize_calls()
    }

    #[cfg(debug_assertions)]
    pub fn testing_helper_pids(&self) -> Vec<u32> {
        self.helper.helper_pids()
    }

    #[cfg(debug_assertions)]
    pub fn testing_advance_idle_clock(&self, by: Duration) {
        self.helper.advance_idle_clock(by);
    }

    #[cfg(debug_assertions)]
    pub fn testing_idle_wakes(&self) -> usize {
        self.helper.idle_wakes()
    }

    #[cfg(debug_assertions)]
    pub fn testing_idle_checks(&self) -> usize {
        self.helper.idle_checks()
    }

    #[cfg(debug_assertions)]
    pub fn testing_observed_timeouts(&self) -> Vec<Duration> {
        self.helper.observed_timeouts()
    }

    /// Languages Vision can currently recognize for an accurate request.
    pub fn supported_languages() -> Result<Vec<String>> {
        autoreleasepool(|_| {
            let request = VNRecognizeTextRequest::new();
            request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
            let languages = unsafe { request.supportedRecognitionLanguagesAndReturnError() }
                .map_err(|_| OcrError::Unavailable)?;
            Ok(languages.iter().map(|lang| lang.to_string()).collect())
        })
    }

    /// Whether this machine exposes Vision text recognition.
    pub fn is_supported() -> bool {
        matches!(Self::supported_languages(), Ok(languages) if !languages.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RawObservation {
    pub(crate) texts: Vec<String>,
    pub(crate) confidence: Option<f32>,
    pub(crate) corners: [OcrPoint; 4],
}

/// Runs one Vision request in the helper process and returns raw
/// observations.
fn recognize_cg_image(
    cg_image: &objc2_core_graphics::CGImage,
) -> std::result::Result<Vec<RawObservation>, EngineFailure> {
    with_vision_slot(|| {
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        request.setUsesLanguageCorrection(true);
        request.setAutomaticallyDetectsLanguage(true);
        unsafe {
            request.setRevision(VNRecognizeTextRequestRevision3);
        }
        let request_ref: &VNRequest = &request;
        let requests = NSArray::from_slice(&[request_ref]);
        let options: Retained<NSDictionary<VNImageOption, AnyObject>> = NSDictionary::new();
        let handler = unsafe {
            VNImageRequestHandler::initWithCGImage_options(
                VNImageRequestHandler::alloc(),
                cg_image,
                &options,
            )
        };
        handler
            .performRequests_error(&requests)
            .map_err(|error| engine_failure(&error))?;

        let mut raw = Vec::new();
        if let Some(results) = request.results() {
            for observation in results.iter() {
                let candidates = observation.topCandidates(3);
                let mut texts = Vec::new();
                for index in 0..candidates.count() {
                    let candidate = candidates.objectAtIndex(index);
                    texts.push(candidate.string().to_string());
                }
                let confidence = candidates
                    .firstObject()
                    .map(|candidate| candidate.confidence());
                let top_left = unsafe { observation.topLeft() };
                let top_right = unsafe { observation.topRight() };
                let bottom_right = unsafe { observation.bottomRight() };
                let bottom_left = unsafe { observation.bottomLeft() };
                let to_point = |point: objc2_core_foundation::CGPoint| OcrPoint {
                    x: point.x as f32,
                    y: 1.0 - point.y as f32,
                };
                raw.push(RawObservation {
                    texts,
                    confidence,
                    corners: [
                        to_point(top_left),
                        to_point(top_right),
                        to_point(bottom_right),
                        to_point(bottom_left),
                    ],
                });
            }
        }
        Ok(raw)
    })
}

pub(crate) fn recognize_rgb_pixels(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
) -> std::result::Result<Vec<RawObservation>, EngineFailure> {
    autoreleasepool(|_| {
        let cg_image = decode::cg_image_from_rgb_owned(width, height, pixels)
            .ok_or_else(|| EngineFailure::new(HELPER_FAILURE_DOMAIN, helper::CODE_PIXEL_ERROR))?;
        recognize_cg_image(&cg_image)
    })
}

pub(crate) fn recognize_pixels(
    width: u32,
    height: u32,
    pixels: &[u8],
) -> std::result::Result<Vec<RawObservation>, EngineFailure> {
    autoreleasepool(|_| {
        let cg_image = decode::cg_image_from_pixels(width, height, pixels)
            .ok_or_else(|| EngineFailure::new(HELPER_FAILURE_DOMAIN, helper::CODE_PIXEL_ERROR))?;
        recognize_cg_image(&cg_image)
    })
}

fn output_from_raw(raw: Vec<RawObservation>, started: Instant) -> OcrOutput {
    let mut observations = Vec::with_capacity(raw.len());
    for item in raw {
        let chosen = group::choose_candidate(&item.texts);
        if chosen.trim().is_empty() {
            continue;
        }
        observations.push(TextObservation {
            text: chosen,
            confidence: item.confidence,
            corners: item.corners,
        });
    }

    let lines: Vec<OcrLine> = group::group_observations(observations);
    let text = lines
        .iter()
        .map(|line| line.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    OcrOutput {
        text,
        lines,
        engine: "vision".to_string(),
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

impl OcrEngine for VisionEngine {
    fn ocr_image(&self, image: &DynamicImage) -> Result<OcrOutput> {
        let started = Instant::now();
        let (width, height, pixels) = decode::rgb_on_white(image)?;
        let mut output = output_from_raw(
            self.helper.recognize(width, height, pixels.as_slice())?,
            started,
        );
        if crate::ocr::alnum_count(&output.text) == 0 {
            output = output_from_raw(
                self.helper.recognize(width, height, pixels.as_slice())?,
                started,
            );
            if crate::ocr::alnum_count(&output.text) == 0 {
                output = output_from_raw(
                    self.helper
                        .recognize_fresh(width, height, pixels.as_slice())?,
                    started,
                );
            }
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::with_vision_slot;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};

    #[test]
    fn two_threads_never_enter_the_vision_call_together() {
        let threads = 4;
        let rounds = 100;
        let barrier = Arc::new(Barrier::new(threads));
        let inside = Arc::new(AtomicUsize::new(0));
        let overlap = Arc::new(AtomicBool::new(false));
        let entries = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..threads {
            let barrier = Arc::clone(&barrier);
            let inside = Arc::clone(&inside);
            let overlap = Arc::clone(&overlap);
            let entries = Arc::clone(&entries);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for _ in 0..rounds {
                    with_vision_slot(|| {
                        entries.fetch_add(1, Ordering::SeqCst);
                        let active = inside.fetch_add(1, Ordering::SeqCst) + 1;
                        if active > 1 {
                            overlap.store(true, Ordering::SeqCst);
                        }
                        for _ in 0..100 {
                            std::thread::yield_now();
                        }
                        inside.fetch_sub(1, Ordering::SeqCst);
                    });
                }
            }));
        }
        for handle in handles {
            handle.join().expect("vision slot test thread");
        }
        assert!(!overlap.load(Ordering::SeqCst));
        assert_eq!(entries.load(Ordering::SeqCst), threads * rounds);
    }

    #[test]
    fn a_panic_while_holding_the_vision_slot_does_not_block_the_next_call() {
        let panicked = std::panic::catch_unwind(|| {
            with_vision_slot(|| -> () {
                panic!("synthetic vision panic");
            });
        });
        assert!(panicked.is_err());
        assert_eq!(with_vision_slot(|| 7), 7);
    }

    #[test]
    fn vision_failure_keeps_only_domain_and_code() {
        use super::vision_failure;
        use crate::ocr::OcrError;
        use objc2::rc::Retained;
        use objc2::AnyThread;
        use objc2_foundation::{NSDictionary, NSError, NSString};

        let domain = NSString::from_str("com.apple.Vision");
        let error: Retained<NSError> = unsafe {
            NSError::initWithDomain_code_userInfo(
                NSError::alloc(),
                &domain,
                9,
                Some(&NSDictionary::new()),
            )
        };
        let mapped = vision_failure(&error);
        let OcrError::EngineFailure(failure) = &mapped else {
            panic!("expected a Vision engine failure");
        };
        assert_eq!(failure.domain(), "com.apple.Vision");
        assert_eq!(failure.code(), 9);
        assert!(mapped.is_temporary());
        assert_eq!(mapped.to_string(), "text recognition failed");
    }
}
