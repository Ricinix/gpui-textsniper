//! On-device OCR via Apple's Vision `VNRecognizeTextRequest`.

use std::sync::OnceLock;
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use objc2::rc::Retained;
use objc2::{AnyThread, ClassType};
use objc2_foundation::{NSArray, NSDictionary, NSString};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRecognizeTextRequestRevision3,
    VNRequestTextRecognitionLevel,
};

use crate::ocr_layout::{TextObservation, reconstruct_lines};
use crate::settings::AppSettings;

use super::capture::CapturedImage;

const WARMUP_WIDTH: u32 = 64;
const WARMUP_HEIGHT: u32 = 32;

static SUPPORTED_LANGUAGES: OnceLock<Vec<String>> = OnceLock::new();

fn new_text_request() -> Retained<VNRecognizeTextRequest> {
    let request = VNRecognizeTextRequest::new();
    // Explicitly pin Revision 3 (available on macOS 13+; required for
    // `automaticallyDetectsLanguage` and latest neural text models on macOS 14+).
    unsafe {
        request.setRevision(VNRecognizeTextRequestRevision3);
    }
    request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
    request
}

/// Query Vision once at runtime for the language identifiers supported by
/// `VNRecognizeTextRequestRevision3` at `Accurate` level on this macOS version.
pub fn supported_recognition_languages() -> &'static [String] {
    SUPPORTED_LANGUAGES
        .get_or_init(|| {
            let request = new_text_request();
            match unsafe { request.supportedRecognitionLanguagesAndReturnError() } {
                Ok(langs) => langs.iter().map(|s| s.to_string()).collect(),
                Err(err) => {
                    tracing::warn!(
                        "failed to query Vision supported recognition languages: {}",
                        err.localizedDescription()
                    );
                    Vec::new()
                }
            }
        })
        .as_slice()
}

/// Silently warm up Vision's text recognition pipeline using a tiny in-memory
/// `CGImage` so the first real user capture avoids cold-start latency.
pub fn warmup_vision(settings: &AppSettings) -> Result<()> {
    let started = Instant::now();
    // Tiny 64x32 sRGB white image (8 KB) containing crisp synthetic "中A"
    // strokes so Vision loads BOTH the text detector and CJK/Latin recognition
    // networks during warmup instead of short-circuiting on a blank canvas.
    let mut pixels = vec![255u8; (WARMUP_WIDTH * WARMUP_HEIGHT * 4) as usize];
    let mut set_dark = |x: i32, y: i32| {
        if (0..WARMUP_WIDTH as i32).contains(&x) && (0..WARMUP_HEIGHT as i32).contains(&y) {
            let idx = ((y as u32 * WARMUP_WIDTH + x as u32) * 4) as usize;
            pixels[idx] = 20;
            pixels[idx + 1] = 20;
            pixels[idx + 2] = 20;
            pixels[idx + 3] = 255;
        }
    };

    // Draw "中" (x: 10..27, y: 6..27)
    for x in 10..=26 {
        for dy in 0..2 {
            set_dark(x, 11 + dy);
            set_dark(x, 19 + dy);
        }
    }
    for y in 11..=20 {
        for dx in 0..2 {
            set_dark(10 + dx, y);
            set_dark(25 + dx, y);
        }
    }
    for y in 6..=26 {
        for dx in 0..2 {
            set_dark(18 + dx, y);
        }
    }

    // Draw "A" (x: 36..54, y: 6..26)
    for step in 0..=20 {
        let y = 6 + step;
        let offset = (step * 9) / 20;
        for dx in 0..2 {
            set_dark(45 - offset + dx, y);
            set_dark(45 + offset + dx, y);
        }
    }
    for x in 39..=51 {
        for dy in 0..2 {
            set_dark(x, 18 + dy);
        }
    }

    let image = CapturedImage::from_rgba(WARMUP_WIDTH, WARMUP_HEIGHT, &pixels)?;
    let _ = recognize_text(&image, settings)?;
    tracing::debug!(
        elapsed_ms = started.elapsed().as_millis(),
        "Vision OCR warmup completed"
    );
    Ok(())
}

pub fn recognize_text(image: &CapturedImage, settings: &AppSettings) -> Result<Vec<String>> {
    if image.is_empty() {
        return Ok(Vec::new());
    }

    let handler = unsafe {
        VNImageRequestHandler::initWithCGImage_options(
            VNImageRequestHandler::alloc(),
            image.cg_image(),
            &NSDictionary::new(),
        )
    };

    let request = new_text_request();
    request.setUsesLanguageCorrection(settings.uses_language_correction);
    request.setAutomaticallyDetectsLanguage(settings.auto_detect_language);

    let supported = supported_recognition_languages();
    let ids = settings.effective_vision_language_ids(supported);
    if !ids.is_empty() {
        let ns: Vec<_> = ids.iter().map(|s| NSString::from_str(s)).collect();
        let refs: Vec<&NSString> = ns.iter().map(|s| s.as_ref()).collect();
        let arr = NSArray::from_slice(&refs);
        request.setRecognitionLanguages(&arr);
    }

    if !settings.custom_words.is_empty() {
        let words: Vec<_> = settings
            .custom_words
            .iter()
            .map(|w| NSString::from_str(w))
            .collect();
        let refs: Vec<&NSString> = words.iter().map(|s| s.as_ref()).collect();
        let arr = NSArray::from_slice(&refs);
        request.setCustomWords(&arr);
    }

    let requests = NSArray::from_slice(&[request.as_super().as_super()]);
    handler
        .performRequests_error(&requests)
        .map_err(|e| anyhow!("{}", e.localizedDescription()))
        .context("Vision text recognition failed")?;

    let mut observations = Vec::new();
    if let Some(results) = request.results() {
        for obs in results.iter() {
            if let Some(candidate) = obs.topCandidates(1).firstObject() {
                let text = candidate.string().to_string();
                if !text.trim().is_empty() {
                    let confidence = candidate.confidence();
                    let bbox = unsafe { obs.boundingBox() };
                    observations.push(TextObservation::new(
                        text,
                        confidence,
                        bbox.origin.x,
                        bbox.origin.y,
                        bbox.size.width,
                        bbox.size.height,
                    ));
                }
            }
        }
    }

    Ok(reconstruct_lines(
        &observations,
        image.width() as f64,
        image.height() as f64,
    ))
}
