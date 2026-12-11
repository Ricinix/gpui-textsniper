//! Region capture via ScreenCaptureKit at backing-pixel resolution.

use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use block2::RcBlock;
use image::RgbaImage;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDisplayBounds, CGDisplayCopyDisplayMode,
    CGDisplayMode, CGError, CGGetActiveDisplayList, CGImage, CGImageAlphaInfo, kCGColorSpaceSRGB,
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
    if unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut count) } != CGError::Success {
        return Vec::new();
    }
    ids[..count as usize]
        .iter()
        .map(|&id| {
            let b = CGDisplayBounds(id);
            let scale = match CGDisplayCopyDisplayMode(id) {
                Some(mode) => {
                    let px = CGDisplayMode::pixel_width(Some(&mode)) as f64;
                    let pt = CGDisplayMode::width(Some(&mode)).max(1) as f64;
                    (px / pt).max(1.0)
                }
                None => 1.0,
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

/// Pick the display with the largest overlap area with `selection`.
fn select_display(displays: &[DisplayInfo], selection: SelectionRect) -> Option<DisplayInfo> {
    displays
        .iter()
        .filter_map(|d| {
            let ix = (selection.x + selection.width).min(d.x + d.width) - selection.x.max(d.x);
            let iy = (selection.y + selection.height).min(d.y + d.height) - selection.y.max(d.y);
            if ix > 0.0 && iy > 0.0 {
                Some((ix * iy, d))
            } else {
                None
            }
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, d)| d.clone())
}

/// Capture a global-point selection (top-left origin, points) as RGBA at backing pixels.
pub fn capture_region(selection: SelectionRect) -> Result<CapturedImage> {
    let displays = displays();
    let display = select_display(&displays, selection)
        .ok_or_else(|| anyhow!("selection is outside any display"))?;

    let clip_x = selection.x.max(display.x);
    let clip_y = selection.y.max(display.y);
    let clip_r = (selection.x + selection.width).min(display.x + display.width);
    let clip_b = (selection.y + selection.height).min(display.y + display.height);
    let w = (clip_r - clip_x).max(1.0);
    let h = (clip_b - clip_y).max(1.0);

    let local_x = clip_x - display.x;
    let local_y = clip_y - display.y;

    let source_rect = CGRect::new(CGPoint::new(local_x, local_y), CGSize::new(w, h));
    let (tx, rx) = mpsc::channel::<Result<CapturedImage>>();

    unsafe {
        // Never block inside this callback: ScreenCaptureKit delivers both
        // shareable-content and screenshot completions on its internal serial
        // XPC reply queue, so waiting synchronously for the screenshot here
        // deadlocks until timeout.
        let handler = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                match build_screenshot_request(content, error, &display, source_rect) {
                    Ok((filter, config)) => {
                        let img_tx = tx.clone();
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
                            Some(&img_handler),
                        );
                    }
                    Err(err) => {
                        let _ = tx.send(Err(err));
                    }
                }
            },
        );

        SCShareableContent::getShareableContentWithCompletionHandler(&handler);
    }

    rx.recv_timeout(Duration::from_secs(10))
        .map_err(|_| anyhow!("capture timed out"))?
}

unsafe fn build_screenshot_request(
    content: *mut SCShareableContent,
    error: *mut NSError,
    display: &DisplayInfo,
    source_rect: CGRect,
) -> Result<(Retained<SCContentFilter>, Retained<SCStreamConfiguration>)> {
    if !error.is_null() {
        let err = unsafe { &*error };
        return Err(anyhow!("{}", err.localizedDescription()));
    }
    let content = unsafe { content.as_ref() }.context("no shareable content")?;
    let displays = unsafe { content.displays() };
    let sc_display = find_display(&displays, display.id)
        .ok_or_else(|| anyhow!("display {} not in shareable content", display.id))?;

    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &sc_display,
            &NSArray::from_slice(&[]),
        )
    };

    let filter_scale = unsafe { filter.pointPixelScale() } as f64;
    let scale = if filter_scale > 0.0 {
        filter_scale
    } else {
        display.scale
    };
    let pixel_w = (source_rect.size.width * scale).round().max(1.0) as usize;
    let pixel_h = (source_rect.size.height * scale).round().max(1.0) as usize;

    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        config.setWidth(pixel_w);
        config.setHeight(pixel_h);
        config.setShowsCursor(false);
        config.setSourceRect(source_rect);
        // Capture at the display's backing scale.
        config.setScalesToFit(false);
    }
    Ok((filter, config))
}

fn find_display(displays: &NSArray<SCDisplay>, id: u32) -> Option<Retained<SCDisplay>> {
    displays
        .iter()
        .find(|display| unsafe { display.displayID() } == id)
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

    Ok(CapturedImage {
        width: width as u32,
        height: height as u32,
        rgba: bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dual_displays() -> Vec<DisplayInfo> {
        vec![
            DisplayInfo {
                id: 3,
                x: 0.0,
                y: 0.0,
                width: 2560.0,
                height: 1440.0,
                scale: 2.0,
            },
            DisplayInfo {
                id: 1,
                x: 2560.0,
                y: 0.0,
                width: 2560.0,
                height: 1440.0,
                scale: 2.0,
            },
        ]
    }

    #[test]
    fn select_display_picks_largest_overlap() {
        let displays = dual_displays();
        // Slightly crosses the left border of display 1 into display 3.
        let sel = SelectionRect {
            x: 2558.0,
            y: 100.0,
            width: 200.0,
            height: 100.0,
        };
        let picked = select_display(&displays, sel).expect("should match a display");
        assert_eq!(picked.id, 1);
    }

    #[test]
    fn select_display_returns_none_outside_bounds() {
        let displays = dual_displays();
        let sel = SelectionRect {
            x: 6000.0,
            y: 100.0,
            width: 100.0,
            height: 100.0,
        };
        assert!(select_display(&displays, sel).is_none());
    }

    #[test]
    #[ignore = "requires interactive macOS session with Screen Recording permission"]
    fn capture_region_and_ocr_smoke() {
        let img = capture_region(SelectionRect {
            x: 100.0,
            y: 50.0,
            width: 400.0,
            height: 200.0,
        })
        .expect("capture_region should succeed without deadlocking");
        assert!(img.width > 0 && img.height > 0);
        assert_eq!(img.rgba.len(), (img.width * img.height * 4) as usize);

        let settings = crate::settings::AppSettings::default();
        let lines = crate::platform::recognize_text(&img, &settings)
            .expect("Vision OCR should succeed");
        eprintln!("Captured {}x{}, OCR lines: {:?}", img.width, img.height, lines);
    }
}
