//! On-device OCR via Apple's Vision `VNRecognizeTextRequest`.
//!
//! Includes:
//! - Safe Latin-only `Fast` mode gate (automatically falls back to `Accurate`
//!   whenever any CJK or non-Latin language is active),
//! - Lightweight lossless Pass 1 preprocessing (edge padding + small/1x 2× upscale),
//! - Two-stage low-confidence / empty-result automatic fallback retry (Pass 2)
//!   with quality-based candidate selection.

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
use super::preprocess::{preprocess_for_ocr, preprocess_for_retry};

const WARMUP_WIDTH: u32 = 64;
const WARMUP_HEIGHT: u32 = 32;

/// Minimum Pass 1 average confidence in `Accurate` mode to return immediately
/// without triggering a Pass 2 enhanced retry.
pub const LOW_CONFIDENCE_THRESHOLD: f32 = 0.55;

/// Minimum Pass 1 average confidence in `Fast` mode to return immediately.
/// Apple Vision's `VNRequestTextRecognitionLevel::Fast` caps confidence at
/// `0.50` even on clean text (using `{0.3, 0.5}` buckets), so using `0.55`
/// would spuriously trigger Pass 2 retries on every clean Fast-mode capture.
pub const FAST_LOW_CONFIDENCE_THRESHOLD: f32 = 0.40;

/// The 6 Latin language IDs supported by Apple Vision's `Fast` recognition level.
const FAST_SUPPORTED_LANGUAGE_IDS: &[&str] = &[
    "en-US", "fr-FR", "de-DE", "es-ES", "it-IT", "pt-BR",
];

static SUPPORTED_LANGUAGES: OnceLock<Vec<String>> = OnceLock::new();

#[derive(Debug, Clone, PartialEq)]
pub struct OcrPassResult {
    pub lines: Vec<String>,
    pub avg_confidence: f32,
    pub non_ws_chars: usize,
}

fn new_text_request(level: VNRequestTextRecognitionLevel) -> Retained<VNRecognizeTextRequest> {
    let request = VNRecognizeTextRequest::new();
    // Explicitly pin Revision 3 (available on macOS 13+; required for
    // `automaticallyDetectsLanguage` and latest neural text models on macOS 14+).
    unsafe {
        request.setRevision(VNRecognizeTextRequestRevision3);
    }
    request.setRecognitionLevel(level);
    request
}

/// Query Vision once at runtime for the language identifiers supported by
/// `VNRecognizeTextRequestRevision3` at `Accurate` level on this macOS version.
pub fn supported_recognition_languages() -> &'static [String] {
    SUPPORTED_LANGUAGES
        .get_or_init(|| {
            let request = new_text_request(VNRequestTextRecognitionLevel::Accurate);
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

/// Compute the mean confidence across observations (`0.0` when empty).
pub fn average_confidence(observations: &[TextObservation]) -> f32 {
    if observations.is_empty() {
        return 0.0;
    }
    let sum: f32 = observations.iter().map(|o| o.confidence.clamp(0.0, 1.0)).sum();
    sum / observations.len() as f32
}

/// Count non-whitespace characters in reconstructed OCR lines.
pub fn non_whitespace_char_count(lines: &[String]) -> usize {
    lines
        .iter()
        .flat_map(|line| line.chars())
        .filter(|c| !c.is_whitespace())
        .count()
}

/// Composite quality score balancing effective character yield and confidence
/// when deciding between Pass 1 and Pass 2 retry candidates.
pub fn quality_score(non_ws_chars: usize, avg_confidence: f32) -> f32 {
    if non_ws_chars == 0 {
        return 0.0;
    }
    let conf = avg_confidence.clamp(0.0, 1.0);
    (non_ws_chars as f32).powf(0.6) * (0.25 + conf)
}

/// Select the better result between Pass 1 and Pass 2 retry based on non-empty
/// yield and composite quality (effective characters × confidence).
pub fn pick_better_ocr_result(pass1: OcrPassResult, pass2: OcrPassResult) -> OcrPassResult {
    if pass1.lines.is_empty() {
        return pass2;
    }
    if pass2.lines.is_empty() {
        return pass1;
    }
    let score1 = quality_score(pass1.non_ws_chars, pass1.avg_confidence);
    let score2 = quality_score(pass2.non_ws_chars, pass2.avg_confidence);
    if score2 > score1 { pass2 } else { pass1 }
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
    let _ = run_vision_text_request(&image, settings)?;
    tracing::debug!(
        elapsed_ms = started.elapsed().as_millis(),
        "Vision OCR warmup completed"
    );
    Ok(())
}

fn run_vision_text_request(
    image: &CapturedImage,
    settings: &AppSettings,
) -> Result<OcrPassResult> {
    if image.is_empty() {
        return Ok(OcrPassResult {
            lines: Vec::new(),
            avg_confidence: 0.0,
            non_ws_chars: 0,
        });
    }

    let handler = unsafe {
        VNImageRequestHandler::initWithCGImage_options(
            VNImageRequestHandler::alloc(),
            image.cg_image(),
            &NSDictionary::new(),
        )
    };

    let use_fast = settings.should_use_fast_recognition();
    let level = if use_fast {
        VNRequestTextRecognitionLevel::Fast
    } else {
        VNRequestTextRecognitionLevel::Accurate
    };
    let request = new_text_request(level);
    request.setUsesLanguageCorrection(settings.uses_language_correction);
    // In Fast mode we already verified all effective languages are among the
    // 6 Latin languages; disable auto-detect so Vision stays on the lightweight
    // Fast Latin path with no CJK language classifier overhead.
    request.setAutomaticallyDetectsLanguage(!use_fast && settings.auto_detect_language);

    let supported = supported_recognition_languages();
    let mut ids = settings.effective_vision_language_ids(supported);
    if use_fast {
        ids.retain(|id| FAST_SUPPORTED_LANGUAGE_IDS.contains(&id.as_str()));
        if ids.is_empty() {
            ids.push("en-US".to_string());
        }
    }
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

    let avg_conf = average_confidence(&observations);
    let lines = reconstruct_lines(
        &observations,
        image.width() as f64,
        image.height() as f64,
    );
    let non_ws_chars = non_whitespace_char_count(&lines);
    Ok(OcrPassResult {
        lines,
        avg_confidence: avg_conf,
        non_ws_chars,
    })
}

/// Run raw single-pass Apple Vision OCR directly on `image` without preprocessing
/// or Pass 2 retry, returning lines and confidence metrics.
pub fn recognize_text_raw_with_metrics(
    image: &CapturedImage,
    settings: &AppSettings,
) -> Result<OcrPassResult> {
    run_vision_text_request(image, settings)
}

/// Run raw single-pass Apple Vision OCR directly on `image` without preprocessing
/// or Pass 2 retry (useful for diagnostics and A/B integration benchmarks).
pub fn recognize_text_raw(image: &CapturedImage, settings: &AppSettings) -> Result<Vec<String>> {
    Ok(run_vision_text_request(image, settings)?.lines)
}

/// Run full P1 OCR pipeline:
/// 1. Pass 1 lightweight lossless preprocessing + Vision recognition.
/// 2. If Pass 1 returns non-empty text with average confidence `>= 0.55`,
///    return immediately (zero extra overhead on normal screenshots).
/// 3. Otherwise automatically trigger Pass 2 enhanced retry (2× Lanczos +
///    32px border-color padding + mild `CIUnsharpMask`) and pick the superior result.
pub fn recognize_text(image: &CapturedImage, settings: &AppSettings) -> Result<Vec<String>> {
    if image.is_empty() {
        return Ok(Vec::new());
    }

    let prep = preprocess_for_ocr(image)?;
    let pass1 = run_vision_text_request(&prep.image, settings)?;

    let threshold = if settings.should_use_fast_recognition() {
        FAST_LOW_CONFIDENCE_THRESHOLD
    } else {
        LOW_CONFIDENCE_THRESHOLD
    };
    if !pass1.lines.is_empty() && pass1.avg_confidence >= threshold {
        return Ok(pass1.lines);
    }

    tracing::debug!(
        pass1_lines = pass1.lines.len(),
        pass1_conf = pass1.avg_confidence,
        "triggering Pass 2 enhanced OCR retry"
    );

    let retry_image = match preprocess_for_retry(image, prep.was_upscaled) {
        Ok(img) => img,
        Err(err) => {
            tracing::debug!("Pass 2 preprocessing failed ({err:#}); returning Pass 1 result");
            return Ok(pass1.lines);
        }
    };

    let pass2 = match run_vision_text_request(&retry_image, settings) {
        Ok(res) => res,
        Err(err) => {
            tracing::debug!("Pass 2 OCR failed ({err:#}); returning Pass 1 result");
            return Ok(pass1.lines);
        }
    };

    Ok(pick_better_ocr_result(pass1, pass2).lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass(lines: &[&str], conf: f32) -> OcrPassResult {
        let lines: Vec<String> = lines.iter().map(|s| (*s).to_string()).collect();
        let non_ws_chars = non_whitespace_char_count(&lines);
        OcrPassResult {
            lines,
            avg_confidence: conf,
            non_ws_chars,
        }
    }

    #[test]
    fn average_confidence_handles_empty_and_normal_observations() {
        assert_eq!(average_confidence(&[]), 0.0);
        let obs = vec![
            TextObservation::new("hello", 0.4, 0.0, 0.0, 0.2, 0.1),
            TextObservation::new("world", 0.8, 0.2, 0.0, 0.2, 0.1),
        ];
        assert!((average_confidence(&obs) - 0.6).abs() < 1e-6);
    }

    #[test]
    fn pick_better_ocr_result_prefers_higher_quality_candidate() {
        // Empty Pass 1 → Pass 2 wins.
        let picked = pick_better_ocr_result(pass(&[], 0.0), pass(&["Recovered"], 0.62));
        assert_eq!(picked.lines, vec!["Recovered"]);

        // Empty Pass 2 → Pass 1 preserved.
        let picked = pick_better_ocr_result(pass(&["Fallback"], 0.40), pass(&[], 0.0));
        assert_eq!(picked.lines, vec!["Fallback"]);

        // Pass 2 recovers significantly more text and confidence.
        let picked = pick_better_ocr_result(
            pass(&["75tps"], 0.30),
            pass(&["https://github.com/Ricinix"], 0.88),
        );
        assert_eq!(picked.lines, vec!["https://github.com/Ricinix"]);

        // Same text length: higher confidence wins.
        let picked = pick_better_ocr_result(pass(&["Hello"], 0.45), pass(&["Hello"], 0.90));
        assert!((picked.avg_confidence - 0.90).abs() < 1e-6);

        // Pass 1 has rich real text; Pass 2 collapses to 1 noisy char → Pass 1 wins.
        let picked = pick_better_ocr_result(pass(&["Hello world"], 0.52), pass(&["H"], 0.85));
        assert_eq!(picked.lines, vec!["Hello world"]);

        // Pass 2 degrades confidence on same text → Pass 1 preserved.
        let picked = pick_better_ocr_result(pass(&["port 8080"], 0.50), pass(&["port 8080"], 0.38));
        assert!((picked.avg_confidence - 0.50).abs() < 1e-6);
    }
}
