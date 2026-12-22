//! Apple Vision text recognition through `objc2-vision`.
//!
//! Every reading runs inside an autorelease pool. Observations keep their
//! corner points so the shared grouping code can rotate them into the page's
//! own frame before pairing columns into reading lines.

use crate::decode;
use crate::ocr::group::{self, OcrPoint, TextObservation};
use crate::ocr::{OcrEngine, OcrError, OcrLine, OcrOutput, Result};
use image::DynamicImage;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::AnyThread;
use objc2_foundation::{NSArray, NSDictionary};
use objc2_vision::{
    VNImageOption, VNImageRequestHandler, VNRecognizeTextRequest, VNRecognizeTextRequestRevision3,
    VNRequest, VNRequestTextRecognitionLevel,
};
use std::time::Instant;

/// Apple Vision accurate-level text reader.
#[derive(Debug, Default, Clone, Copy)]
pub struct VisionEngine;

impl VisionEngine {
    pub fn new() -> Self {
        Self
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

impl OcrEngine for VisionEngine {
    fn ocr_image(&self, image: &DynamicImage) -> Result<OcrOutput> {
        let started = Instant::now();
        autoreleasepool(|_| {
            let cg_image = decode::cg_image_from_dynamic(image).ok_or(OcrError::Engine)?;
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
                    &cg_image,
                    &options,
                )
            };
            handler
                .performRequests_error(&requests)
                .map_err(|_| OcrError::Engine)?;

            let mut observations = Vec::new();
            if let Some(results) = request.results() {
                for observation in results.iter() {
                    let candidates = observation.topCandidates(3);
                    let mut texts = Vec::new();
                    for index in 0..candidates.count() {
                        let candidate = candidates.objectAtIndex(index);
                        texts.push(candidate.string().to_string());
                    }
                    let chosen = group::choose_candidate(&texts);
                    if chosen.trim().is_empty() {
                        continue;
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
                    let corners = [
                        to_point(top_left),
                        to_point(top_right),
                        to_point(bottom_right),
                        to_point(bottom_left),
                    ];
                    observations.push(TextObservation {
                        text: chosen,
                        confidence,
                        corners,
                    });
                }
            }

            let lines: Vec<OcrLine> = group::group_observations(observations);
            let text = lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            Ok(OcrOutput {
                text,
                lines,
                engine: "vision".to_string(),
                duration_ms: started.elapsed().as_millis() as u64,
            })
        })
    }
}
