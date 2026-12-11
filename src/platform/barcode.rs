//! QR / barcode detection via Vision `VNDetectBarcodesRequest`.

use anyhow::{Result, anyhow};
use objc2::{AnyThread, ClassType};
use objc2_core_foundation::CFData;
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
    kCGColorSpaceSRGB,
};
use objc2_foundation::NSDictionary;
use objc2_vision::{VNDetectBarcodesRequest, VNImageRequestHandler};

use super::capture::CapturedImage;

pub fn recognize_barcodes(image: &CapturedImage) -> Result<Vec<String>> {
    if image.width == 0 || image.height == 0 || image.rgba.is_empty() {
        return Ok(Vec::new());
    }

    let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(&image.rgba)))
        .ok_or_else(|| anyhow!("could not wrap barcode pixels"))?;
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
    .ok_or_else(|| anyhow!("could not build CGImage for barcodes"))?;

    let handler = unsafe {
        VNImageRequestHandler::initWithCGImage_options(
            VNImageRequestHandler::alloc(),
            &cg_image,
            &NSDictionary::new(),
        )
    };

    let request = unsafe { VNDetectBarcodesRequest::new() };
    let requests = objc2_foundation::NSArray::from_slice(&[request.as_super().as_super()]);
    handler
        .performRequests_error(&requests)
        .map_err(|e| anyhow!("{}", e.localizedDescription()))?;

    let mut payloads = Vec::new();
    if let Some(results) = unsafe { request.results() } {
        for obs in results.iter() {
            if let Some(payload) = unsafe { obs.payloadStringValue() } {
                let s = payload.to_string();
                if !s.is_empty() {
                    payloads.push(s);
                }
            }
        }
    }
    Ok(payloads)
}
