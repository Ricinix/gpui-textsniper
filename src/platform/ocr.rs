//! On-device OCR via Apple's Vision `VNRecognizeTextRequest`.

use anyhow::{Context, Result, anyhow};
use objc2::AnyThread;
use objc2_core_foundation::CFData;
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
    kCGColorSpaceSRGB,
};
use objc2_foundation::{NSArray, NSDictionary, NSString};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequestTextRecognitionLevel};

use crate::settings::{AppSettings, RecognitionLanguage};

use super::capture::CapturedImage;

pub fn recognize_text(image: &CapturedImage, settings: &AppSettings) -> Result<Vec<String>> {
    if image.width == 0 || image.height == 0 || image.rgba.is_empty() {
        return Ok(Vec::new());
    }

    let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(&image.rgba)))
        .ok_or_else(|| anyhow!("could not wrap OCR pixels"))?;
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .ok_or_else(|| anyhow!("missing sRGB color space"))?;
    let stride = image.width as usize * 4;
    let cg_image = unsafe {
        CGImage::new(
            image.width as usize,
            image.height as usize,
            8,
            32,
            stride,
            Some(&space),
            CGBitmapInfo(CGImageAlphaInfo::Last.0),
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
    .ok_or_else(|| anyhow!("could not build CGImage for OCR"))?;

    let handler = unsafe {
        VNImageRequestHandler::initWithCGImage_options(
            VNImageRequestHandler::alloc(),
            &cg_image,
            &NSDictionary::new(),
        )
    };

    let request = VNRecognizeTextRequest::new();
    request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
    request.setUsesLanguageCorrection(true);

    let auto =
        settings.auto_detect_language || settings.recognition_language == RecognitionLanguage::Auto;
    if auto {
        // Available on macOS Ventura+; older systems ignore / no-op safely when unavailable.
        request.setAutomaticallyDetectsLanguage(true);
    } else {
        let ids = settings.recognition_language.vision_ids();
        if !ids.is_empty() {
            let ns: Vec<_> = ids.iter().map(|s| NSString::from_str(s)).collect();
            let refs: Vec<&NSString> = ns.iter().map(|s| s.as_ref()).collect();
            let arr = NSArray::from_slice(&refs);
            request
                .setRecognitionLanguages(&arr)
                .map_err(|e| anyhow!("{}", e.localizedDescription()))?;
        }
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

    // Prefer vertical text when CJK is primary.
    match settings.recognition_language {
        RecognitionLanguage::SimplifiedChinese
        | RecognitionLanguage::TraditionalChinese
        | RecognitionLanguage::Japanese
        | RecognitionLanguage::Korean => {
            request.setPreferBackgroundProcessing(false);
        }
        _ => {}
    }

    let requests = NSArray::from_slice(&[request.as_super().as_super()]);
    handler
        .performRequests_error(&requests)
        .map_err(|e| anyhow!("{}", e.localizedDescription()))
        .context("Vision text recognition failed")?;

    let mut lines = Vec::new();
    if let Some(results) = request.results() {
        for result in results.iter() {
            if let Some(candidate) = result.topCandidates(1).firstObject() {
                let text = candidate.string().to_string();
                if !text.trim().is_empty() {
                    lines.push(text);
                }
            }
        }
    }
    Ok(lines)
}
