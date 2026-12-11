//! QR / barcode detection via Vision `VNDetectBarcodesRequest`.

use anyhow::{Result, anyhow};
use objc2::{AnyThread, ClassType};
use objc2_foundation::NSDictionary;
use objc2_vision::{VNDetectBarcodesRequest, VNImageRequestHandler};

use super::capture::CapturedImage;

pub fn recognize_barcodes(image: &CapturedImage) -> Result<Vec<String>> {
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
