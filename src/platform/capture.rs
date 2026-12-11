//! Region capture via ScreenCaptureKit at backing-pixel resolution.

use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use block2::RcBlock;
use image::RgbaImage;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, ClassType};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDisplayBounds, CGDisplayCopyDisplayMode,
    CGDisplayModeGetPixelWidth, CGDisplayModeGetWidth, CGGetActiveDisplayList, CGImage,
    CGImageAlphaInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};

use super::overlay::SelectionRect;

#[derive(Debug, Clone)]
pub struct DisplayInfo {
    pub id: u32,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

#[derive(Debug, Clone)]
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl CapturedImage {
    pub fn to_rgba_image(&self) -> Option<RgbaImage> {
        RgbaImage::from_raw(self.width, self.height, self.rgba.clone())
    }
}

pub fn displays() -> Vec<DisplayInfo> {
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    unsafe {
        if CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) != 0 {
            return Vec::new();
        }
    }
    ids[..count as usize]
        .iter()
        .map(|&id| unsafe {
            let b = CGDisplayBounds(id);
            let mode = CGDisplayCopyDisplayMode(id);
            let scale = if mode.is_null() {
                1.0
            } else {
                let px = CGDisplayModeGetPixelWidth(mode) as f64;
                let pt = CGDisplayModeGetWidth(mode).max(1) as f64;
                // CGDisplayMode is CFType; release via CFRelease pattern if available.
                // objc2-core-graphics may return retained mode — leak is acceptable for short-lived calls.
                (px / pt).max(1.0)
            };
            DisplayInfo {
                id,
                x: b.origin.x,
                y: b.origin.y,
                width: b.size.width,
                height: b.size.height,
                scale,
            }
        })
        .collect()
}

/// Capture a global-point selection (top-left origin, points) as RGBA at backing pixels.
pub fn capture_region(selection: SelectionRect) -> Result<CapturedImage> {
    let displays = displays();
    let display = displays
        .iter()
        .find(|d| {
            selection.x + selection.width > d.x
                && selection.x < d.x + d.width
                && selection.y + selection.height > d.y
                && selection.y < d.y + d.height
        })
        .cloned()
        .ok_or_else(|| anyhow!("selection is outside any display"))?;

    let scale = display.scale;
    let clip_x = selection.x.max(display.x);
    let clip_y = selection.y.max(display.y);
    let clip_r = (selection.x + selection.width).min(display.x + display.width);
    let clip_b = (selection.y + selection.height).min(display.y + display.height);
    let w = (clip_r - clip_x).max(1.0);
    let h = (clip_b - clip_y).max(1.0);

    let local_x = clip_x - display.x;
    let local_y = clip_y - display.y;

    let pixel_w = (w * scale).round().max(1.0) as usize;
    let pixel_h = (h * scale).round().max(1.0) as usize;

    let (tx, rx) = mpsc::channel::<Result<CapturedImage>>();

    unsafe {
        let handler = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                let result = (|| {
                    if !error.is_null() {
                        let err = &*error;
                        return Err(anyhow!("{}", err.localizedDescription()));
                    }
                    let content = content.as_ref().context("no shareable content")?;
                    let displays: RetainedDisplays = content.displays();
                    let sc_display = find_display(&displays, display.id).ok_or_else(|| {
                        anyhow!("display {} not in shareable content", display.id)
                    })?;

                    let filter = SCContentFilter::initWithDisplay_excludingWindows(
                        SCContentFilter::alloc(),
                        &sc_display,
                        &NSArray::from_slice(&[]),
                    );

                    let config = SCStreamConfiguration::new();
                    config.setWidth(pixel_w);
                    config.setHeight(pixel_h);
                    config.setShowsCursor(false);
                    config.setSourceRect(CGRect::new(
                        CGPoint::new(local_x, local_y),
                        CGSize::new(w, h),
                    ));
                    // Capture at the display's backing scale.
                    config.setScalesToFit(false);

                    let (img_tx, img_rx) = mpsc::channel();
                    let img_handler =
                        RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
                            let res = if !error.is_null() {
                                Err(anyhow!("{}", (*error).localizedDescription()))
                            } else if image.is_null() {
                                Err(anyhow!("ScreenCaptureKit returned no image"))
                            } else {
                                cgimage_to_rgba(&*image)
                            };
                            let _ = img_tx.send(res);
                        });

                    SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                        &filter,
                        &config,
                        &img_handler,
                    );

                    img_rx
                        .recv_timeout(Duration::from_secs(8))
                        .map_err(|_| anyhow!("capture timed out"))?
                })();
                let _ = tx.send(result);
            },
        );

        SCShareableContent::getShareableContentWithCompletionHandler(&handler);
    }

    rx.recv_timeout(Duration::from_secs(10))
        .map_err(|_| anyhow!("shareable content timed out"))?
}

/// Helper alias — `SCShareableContent::displays` returns NSArray of SCDisplay.
type RetainedDisplays = objc2::rc::Retained<NSArray<SCDisplay>>;

unsafe fn find_display(
    displays: &NSArray<SCDisplay>,
    id: u32,
) -> Option<objc2::rc::Retained<SCDisplay>> {
    for display in displays.iter() {
        // SCDisplay::displayID
        if display.displayID() == id {
            return Some(display.retain());
        }
    }
    None
}

unsafe fn cgimage_to_rgba(source: &CGImage) -> Result<CapturedImage> {
    let width = CGImage::width(Some(source));
    let height = CGImage::height(Some(source));
    let mut bytes = vec![
        0u8;
        width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| anyhow!("invalid capture size"))?
    ];
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .ok_or_else(|| anyhow!("missing sRGB color space"))?;
    let info = CGImageAlphaInfo::PremultipliedLast.0 | (4 << 12); // 32-big
    let context = unsafe {
        CGBitmapContextCreate(
            bytes.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&space),
            info,
        )
    }
    .ok_or_else(|| anyhow!("cannot create bitmap context"))?;
    let bounds = CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64));
    CGContext::draw_image(Some(&context), bounds, Some(source));
    drop(context);

    // Premultiplied → straight-ish is fine for OCR; swap BGRA if needed.
    // PremultipliedLast on little-endian often yields RGBA byte order already.
    Ok(CapturedImage {
        width: width as u32,
        height: height as u32,
        rgba: bytes,
    })
}

// Silence unused import warnings when feature gates differ.
#[allow(dead_code)]
fn _touch_anyobject(_: &AnyObject) {}
