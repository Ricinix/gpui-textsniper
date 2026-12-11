//! Region capture via ScreenCaptureKit at backing-pixel resolution.

use std::ptr::NonNull;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_foundation::{CFData, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGDisplayBounds,
    CGDisplayCopyDisplayMode, CGDisplayMode, CGError, CGGetActiveDisplayList, CGImage,
    CGImageAlphaInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCContentFilter, SCDisplay, SCRunningApplication, SCScreenshotManager,
    SCShareableContent, SCStreamConfiguration, SCWindow,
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

/// Zero-copy wrapper around an immutable CoreGraphics `CGImage`.
#[derive(Debug, Clone)]
pub struct CapturedImage {
    cg_image: CFRetained<CGImage>,
    width: u32,
    height: u32,
}

// SAFETY: `CGImage` is an immutable CoreGraphics/CoreFoundation object whose
// pixel data cannot be mutated after creation, and CoreFoundation's reference
// counting (`CFRetain`/`CFRelease`) is thread-safe. Apple's Core Graphics and
// Vision frameworks explicitly permit passing and reading `CGImageRef` across
// threads.
unsafe impl Send for CapturedImage {}
unsafe impl Sync for CapturedImage {}

impl CapturedImage {
    /// Wrap a retained `CGImage` directly without copying its pixel buffer.
    pub fn from_cg_image(cg_image: CFRetained<CGImage>) -> Self {
        let width = CGImage::width(Some(&cg_image)) as u32;
        let height = CGImage::height(Some(&cg_image)) as u32;
        Self {
            cg_image,
            width,
            height,
        }
    }

    /// Build a `CapturedImage` from raw 8-bit sRGB straight RGBA bytes (`R,G,B,A`).
    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Self> {
        if width == 0 || height == 0 {
            return Err(anyhow!("image dimensions must be non-zero"));
        }
        let expected_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| anyhow!("image dimensions overflow"))?;
        if rgba.len() != expected_len {
            return Err(anyhow!(
                "RGBA buffer length mismatch: expected {expected_len}, got {}",
                rgba.len()
            ));
        }

        let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(rgba)))
            .ok_or_else(|| anyhow!("could not wrap RGBA pixels"))?;
        let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
            .ok_or_else(|| anyhow!("missing sRGB color space"))?;
        let stride = width as usize * 4;
        let cg_image = unsafe {
            CGImage::new(
                width as usize,
                height as usize,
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
        .ok_or_else(|| anyhow!("could not build CGImage from RGBA"))?;

        Ok(Self {
            cg_image,
            width,
            height,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn cg_image(&self) -> &CGImage {
        &self.cg_image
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

/// Capture a global-point selection (top-left origin, points) as a zero-copy
/// `CGImage` at backing-pixel resolution, excluding all windows belonging to
/// the current process so capture overlays never appear in the frame.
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
                                } else if let Some(ptr) = NonNull::new(image) {
                                    // SAFETY: ScreenCaptureKit passes a valid,
                                    // non-owned `CGImageRef` for the duration
                                    // of the completion block. Retaining it
                                    // takes an independent +1 CoreFoundation
                                    // reference with zero pixel copying.
                                    let retained = CFRetained::retain(ptr);
                                    Ok(CapturedImage::from_cg_image(retained))
                                } else {
                                    Err(anyhow!("ScreenCaptureKit returned no image"))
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

    let filter = unsafe { build_content_filter(content, &sc_display, std::process::id()) };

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
        // Capture at the display's highest backing resolution.
        config.setCaptureResolution(SCCaptureResolutionType::Best);
        config.setScalesToFit(false);
    }
    Ok((filter, config))
}

/// Exclude the current process via `initWithDisplay_excludingApplications_exceptingWindows`
/// so overlay/HUD windows are omitted directly by WindowServer without needing
/// any teardown sleep. Falls back to `initWithDisplay_excludingWindows` by
/// matching `owningApplication.processID` if the process is absent from
/// `content.applications()`.
unsafe fn build_content_filter(
    content: &SCShareableContent,
    sc_display: &SCDisplay,
    current_pid: u32,
) -> Retained<SCContentFilter> {
    let applications = unsafe { content.applications() };
    let own_apps: Vec<Retained<SCRunningApplication>> = applications
        .iter()
        .filter(|app| {
            let pid = unsafe { app.processID() };
            pid > 0 && pid as u32 == current_pid
        })
        .collect();

    if !own_apps.is_empty() {
        let app_refs: Vec<&SCRunningApplication> = own_apps.iter().map(|a| a.as_ref()).collect();
        let excluded_apps = NSArray::from_slice(&app_refs);
        let empty_windows = NSArray::<SCWindow>::from_slice(&[]);
        return unsafe {
            SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                SCContentFilter::alloc(),
                sc_display,
                &excluded_apps,
                &empty_windows,
            )
        };
    }

    let windows = unsafe { content.windows() };
    let own_windows: Vec<Retained<SCWindow>> = windows
        .iter()
        .filter(|w| {
            unsafe { w.owningApplication() }.is_some_and(|app| {
                let pid = unsafe { app.processID() };
                pid > 0 && pid as u32 == current_pid
            })
        })
        .collect();
    let window_refs: Vec<&SCWindow> = own_windows.iter().map(|w| w.as_ref()).collect();
    let excluded_windows = NSArray::from_slice(&window_refs);
    unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            sc_display,
            &excluded_windows,
        )
    }
}

fn find_display(displays: &NSArray<SCDisplay>, id: u32) -> Option<Retained<SCDisplay>> {
    displays
        .iter()
        .find(|display| unsafe { display.displayID() } == id)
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
    fn captured_image_is_send_and_sync_and_builds_from_rgba() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<CapturedImage>();

        let pixels = vec![255u8; 64 * 32 * 4];
        let img = CapturedImage::from_rgba(64, 32, &pixels).expect("valid RGBA");
        assert_eq!(img.width(), 64);
        assert_eq!(img.height(), 32);
        assert!(!img.is_empty());
        assert_eq!(CGImage::width(Some(img.cg_image())), 64);
        assert_eq!(CGImage::height(Some(img.cg_image())), 32);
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
        assert!(img.width() > 0 && img.height() > 0);

        let settings = crate::settings::AppSettings::default();
        let lines = crate::platform::recognize_text(&img, &settings)
            .expect("Vision OCR should succeed");
        eprintln!(
            "Captured {}x{}, OCR lines: {:?}",
            img.width(),
            img.height(),
            lines
        );
    }
}
