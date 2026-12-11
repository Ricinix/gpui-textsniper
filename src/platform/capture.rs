//! Region & full-screen capture via ScreenCaptureKit at backing-pixel resolution.
//!
//! Architecture notes:
//! - Uses `getShareableContentExcludingDesktopWindows(true, onScreenWindowsOnly: true)`
//!   to avoid enumerating off-screen/minimized/desktop windows.
//! - Caches per-display `SCContentFilter` instances (excluding our own process)
//!   and invalidates the cache via `CGDisplayRegisterReconfigurationCallback`
//!   whenever display topology or resolution changes, with automatic one-shot
//!   live fallback on any capture error.
//! - Intentionally does NOT use macOS 15.2+ `SCScreenshotManager::captureImageInRect`,
//!   because that API accepts neither an `SCContentFilter` (cannot exclude our
//!   own overlay/HUD windows without reintroducing teardown sleeps) nor an
//!   `SCStreamConfiguration` (cannot disable `showsCursor`). Instead, cached
//!   `SCContentFilter + captureImageWithFilter` and Freeze-Screen mode achieve
//!   zero teardown wait and hide XPC latency during user selection.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, Once, OnceLock, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_foundation::{CFData, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGDirectDisplayID,
    CGDisplayBounds, CGDisplayChangeSummaryFlags, CGDisplayCopyDisplayMode, CGDisplayMode,
    CGDisplayRegisterReconfigurationCallback, CGError, CGGetActiveDisplayList, CGImage,
    CGImageAlphaInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCContentFilter, SCDisplay, SCRunningApplication, SCScreenshotManager,
    SCShareableContent, SCStreamConfiguration, SCWindow,
};

use super::overlay::SelectionRect;

/// Maximum age before proactively refreshing cached `SCContentFilter` entries.
const FILTER_CACHE_TTL: Duration = Duration::from_secs(300);

/// Timeout waiting for ScreenCaptureKit screenshot completion.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(10);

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
    /// Backing pixel scale factor of the source display (e.g. `1.0` on non-Retina
    /// external monitors, `2.0` on Retina displays), or `None` for image files.
    backing_scale: Option<f64>,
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
        Self::from_cg_image_with_scale(cg_image, None)
    }

    /// Wrap a retained `CGImage` along with its source display backing scale.
    pub fn from_cg_image_with_scale(
        cg_image: CFRetained<CGImage>,
        backing_scale: Option<f64>,
    ) -> Self {
        let width = CGImage::width(Some(&cg_image)) as u32;
        let height = CGImage::height(Some(&cg_image)) as u32;
        Self {
            cg_image,
            width,
            height,
            backing_scale,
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
            backing_scale: None,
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

    pub fn backing_scale(&self) -> Option<f64> {
        self.backing_scale
    }

    pub fn with_backing_scale(mut self, scale: Option<f64>) -> Self {
        self.backing_scale = scale;
        self
    }

    pub fn cg_image(&self) -> &CGImage {
        &self.cg_image
    }

    pub fn retained_cg_image(&self) -> CFRetained<CGImage> {
        self.cg_image.clone()
    }
}

/// A full-screen snapshot captured for one display before showing the overlay.
#[derive(Debug, Clone)]
pub struct FrozenDisplay {
    pub display: DisplayInfo,
    pub image: CapturedImage,
}

// ── Display reconfiguration tracking & SCContentFilter cache ─────────────────

static DISPLAY_GENERATION: AtomicU64 = AtomicU64::new(1);
static DISPLAY_CALLBACK_ONCE: Once = Once::new();
static PREFETCH_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

unsafe extern "C-unwind" fn display_reconfiguration_callback(
    _display: CGDirectDisplayID,
    _flags: CGDisplayChangeSummaryFlags,
    _user_info: *mut c_void,
) {
    // Lock-free invalidation: CoreGraphics invokes this callback on an
    // arbitrary display reconfiguration thread/runloop.
    DISPLAY_GENERATION.fetch_add(1, Ordering::AcqRel);
}

fn ensure_display_reconfig_listener() {
    DISPLAY_CALLBACK_ONCE.call_once(|| {
        let err = unsafe {
            CGDisplayRegisterReconfigurationCallback(
                Some(display_reconfiguration_callback),
                std::ptr::null_mut(),
            )
        };
        if err != CGError::Success {
            tracing::warn!("CGDisplayRegisterReconfigurationCallback failed: {err:?}");
        }
    });
}

#[derive(Clone)]
struct SendableFilter(Retained<SCContentFilter>);

// SAFETY: `SCContentFilter` is immutable once initialized with a display and
// exclusion lists; ScreenCaptureKit supports passing retained filters across
// threads to `SCScreenshotManager`.
unsafe impl Send for SendableFilter {}
unsafe impl Sync for SendableFilter {}

#[derive(Clone)]
struct CachedDisplayFilter {
    filter: SendableFilter,
    scale: f64,
    excludes_own_app: bool,
}

#[derive(Default)]
struct FilterCache {
    generation: u64,
    updated_at: Option<Instant>,
    by_display: HashMap<u32, CachedDisplayFilter>,
}

fn filter_cache() -> &'static Mutex<FilterCache> {
    static CACHE: OnceLock<Mutex<FilterCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(FilterCache::default()))
}

/// Explicitly invalidate all cached `SCContentFilter` entries.
pub fn invalidate_filter_cache() {
    DISPLAY_GENERATION.fetch_add(1, Ordering::AcqRel);
    if let Ok(mut cache) = filter_cache().lock() {
        cache.by_display.clear();
        cache.updated_at = None;
    }
}

fn lookup_cached_filter(
    display_id: u32,
    require_own_app_exclusion: bool,
) -> Option<CachedDisplayFilter> {
    let current_gen = DISPLAY_GENERATION.load(Ordering::Acquire);
    let cache = filter_cache().lock().ok()?;
    if cache.generation != current_gen {
        return None;
    }
    let updated = cache.updated_at?;
    if updated.elapsed() > FILTER_CACHE_TTL {
        return None;
    }
    let entry = cache.by_display.get(&display_id)?;
    if require_own_app_exclusion && !entry.excludes_own_app {
        return None;
    }
    Some(entry.clone())
}

fn store_cached_filters(generation: u64, filters: HashMap<u32, CachedDisplayFilter>) {
    if let Ok(mut cache) = filter_cache().lock() {
        // Only commit if no display reconfiguration occurred while fetching.
        if DISPLAY_GENERATION.load(Ordering::Acquire) == generation {
            cache.generation = generation;
            cache.updated_at = Some(Instant::now());
            cache.by_display = filters;
        }
    }
}

/// Build filters for every display in `content` and store them in the cache.
unsafe fn build_and_cache_filters_from_content(
    content: &SCShareableContent,
    generation: u64,
) -> HashMap<u32, CachedDisplayFilter> {
    let sc_displays = unsafe { content.displays() };
    let pid = std::process::id();
    let mut map = HashMap::with_capacity(sc_displays.len());

    for sc_display in sc_displays.iter() {
        let display_id = unsafe { sc_display.displayID() };
        let (filter, excludes_own_app) =
            unsafe { build_content_filter(content, &sc_display, pid) };
        let scale = unsafe { filter.pointPixelScale() } as f64;
        map.insert(
            display_id,
            CachedDisplayFilter {
                filter: SendableFilter(filter),
                scale,
                excludes_own_app,
            },
        );
    }

    store_cached_filters(generation, map.clone());
    map
}

/// Asynchronously pre-fetch and cache `SCDisplay` / `SCContentFilter` entries
/// for all active displays without blocking the caller.
pub fn prefetch_capture_filters() {
    ensure_display_reconfig_listener();
    if PREFETCH_IN_FLIGHT.swap(true, Ordering::AcqRel) {
        return;
    }
    let generation = DISPLAY_GENERATION.load(Ordering::Acquire);
    unsafe {
        let handler = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                if error.is_null()
                    && let Some(content_ref) = content.as_ref()
                {
                    let _ = build_and_cache_filters_from_content(content_ref, generation);
                } else if !error.is_null() {
                    tracing::debug!(
                        "async SCShareableContent prefetch failed: {}",
                        (*error).localizedDescription()
                    );
                }
                PREFETCH_IN_FLIGHT.store(false, Ordering::Release);
            },
        );
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true,
            true,
            &handler,
        );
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
pub fn select_display(displays: &[DisplayInfo], selection: SelectionRect) -> Option<DisplayInfo> {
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

fn build_stream_config(source_rect: CGRect, scale: f64) -> Retained<SCStreamConfiguration> {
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
    config
}

fn capture_with_cached_filter(
    cached: &CachedDisplayFilter,
    display: &DisplayInfo,
    source_rect: CGRect,
) -> Result<CapturedImage> {
    let scale = if cached.scale > 0.0 {
        cached.scale
    } else {
        display.scale
    };
    let config = build_stream_config(source_rect, scale);
    let (tx, rx) = mpsc::channel::<Result<CapturedImage>>();

    unsafe {
        let img_handler = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
            let res = if !error.is_null() {
                Err(anyhow!("{}", (*error).localizedDescription()))
            } else if let Some(ptr) = NonNull::new(image) {
                let retained = CFRetained::retain(ptr);
                Ok(CapturedImage::from_cg_image_with_scale(
                    retained,
                    Some(scale),
                ))
            } else {
                Err(anyhow!("ScreenCaptureKit returned no image"))
            };
            let _ = tx.send(res);
        });

        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &cached.filter.0,
            &config,
            Some(&img_handler),
        );
    }

    rx.recv_timeout(CAPTURE_TIMEOUT)
        .map_err(|_| anyhow!("capture timed out"))?
}

/// Live fallback path: fetch `SCShareableContent` (excluding desktop windows,
/// on-screen windows only), refresh the cache, and capture `source_rect` inside
/// ScreenCaptureKit's callback without ever blocking its serial XPC queue.
fn capture_region_live(display: &DisplayInfo, source_rect: CGRect) -> Result<CapturedImage> {
    let display = display.clone();
    let generation = DISPLAY_GENERATION.load(Ordering::Acquire);
    let (tx, rx) = mpsc::channel::<Result<CapturedImage>>();

    unsafe {
        let handler = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                if !error.is_null() {
                    let _ = tx.send(Err(anyhow!("{}", (*error).localizedDescription())));
                    return;
                }
                let Some(content_ref) = content.as_ref() else {
                    let _ = tx.send(Err(anyhow!("no shareable content")));
                    return;
                };

                let filters = build_and_cache_filters_from_content(content_ref, generation);
                let Some(cached) = filters.get(&display.id) else {
                    let _ = tx.send(Err(anyhow!(
                        "display {} not in shareable content",
                        display.id
                    )));
                    return;
                };

                let scale = if cached.scale > 0.0 {
                    cached.scale
                } else {
                    display.scale
                };
                let config = build_stream_config(source_rect, scale);
                let img_tx = tx.clone();
                let img_handler =
                    RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
                        let res = if !error.is_null() {
                            Err(anyhow!("{}", (*error).localizedDescription()))
                        } else if let Some(ptr) = NonNull::new(image) {
                            let retained = CFRetained::retain(ptr);
                            Ok(CapturedImage::from_cg_image_with_scale(
                                retained,
                                Some(scale),
                            ))
                        } else {
                            Err(anyhow!("ScreenCaptureKit returned no image"))
                        };
                        let _ = img_tx.send(res);
                    });

                SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                    &cached.filter.0,
                    &config,
                    Some(&img_handler),
                );
            },
        );

        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true,
            true,
            &handler,
        );
    }

    rx.recv_timeout(CAPTURE_TIMEOUT)
        .map_err(|_| anyhow!("capture timed out"))?
}

/// Capture a global-point selection (top-left origin, points) as a zero-copy
/// `CGImage` at backing-pixel resolution, excluding all windows belonging to
/// the current process so capture overlays never appear in the frame.
pub fn capture_region(selection: SelectionRect) -> Result<CapturedImage> {
    ensure_display_reconfig_listener();
    let active = displays();
    let display = select_display(&active, selection)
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

    // Fast path: reuse cached `SCContentFilter` with 0ms enumeration overhead.
    if let Some(cached) = lookup_cached_filter(display.id, true) {
        match capture_with_cached_filter(&cached, &display, source_rect) {
            Ok(img) => return Ok(img),
            Err(err) => {
                tracing::debug!(
                    "cached SCContentFilter capture failed ({err:#}); invalidating cache and retrying live"
                );
                invalidate_filter_cache();
            }
        }
    }

    capture_region_live(&display, source_rect)
}

/// Capture full-screen HD `CGImage` snapshots for every active display in
/// parallel, used by Freeze-Screen mode before opening the selection overlay.
pub fn capture_all_displays() -> Result<Vec<FrozenDisplay>> {
    ensure_display_reconfig_listener();
    let active = displays();
    if active.is_empty() {
        return Err(anyhow!("no active displays"));
    }

    // Check if every active display already has a cached filter.
    let cached_all: Option<Vec<(DisplayInfo, CachedDisplayFilter)>> = active
        .iter()
        .map(|d| {
            lookup_cached_filter(d.id, false).map(|f| (d.clone(), f))
        })
        .collect();

    if let Some(pairs) = cached_all {
        match capture_displays_with_filters(&pairs) {
            Ok(frozen) => return Ok(frozen),
            Err(err) => {
                tracing::debug!(
                    "cached full-screen capture failed ({err:#}); invalidating cache and retrying live"
                );
                invalidate_filter_cache();
            }
        }
    }

    // Live single-fetch for all displays + concurrent capture.
    let generation = DISPLAY_GENERATION.load(Ordering::Acquire);
    let active_clone = active.clone();
    let (tx, rx) = mpsc::channel::<Result<Vec<FrozenDisplay>>>();

    unsafe {
        let handler = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                if !error.is_null() {
                    let _ = tx.send(Err(anyhow!("{}", (*error).localizedDescription())));
                    return;
                }
                let Some(content_ref) = content.as_ref() else {
                    let _ = tx.send(Err(anyhow!("no shareable content")));
                    return;
                };

                let filters = build_and_cache_filters_from_content(content_ref, generation);
                let Some(pairs) = active_clone
                    .iter()
                    .map(|d| filters.get(&d.id).cloned().map(|f| (d.clone(), f)))
                    .collect::<Option<Vec<_>>>()
                else {
                    let _ = tx.send(Err(anyhow!(
                        "not all active displays are in shareable content"
                    )));
                    return;
                };

                // Dispatch parallel screenshot captures without blocking this XPC queue.
                let total = pairs.len();
                let collector = std::sync::Arc::new(Mutex::new((
                    Vec::<FrozenDisplay>::with_capacity(total),
                    0usize,
                    Option::<String>::None,
                )));
                let outer_tx = tx.clone();

                for (display, cached) in pairs {
                    let scale = if cached.scale > 0.0 {
                        cached.scale
                    } else {
                        display.scale
                    };
                    let source_rect = CGRect::new(
                        CGPoint::ZERO,
                        CGSize::new(display.width, display.height),
                    );
                    let config = build_stream_config(source_rect, scale);
                    let col = collector.clone();
                    let done_tx = outer_tx.clone();
                    let img_handler =
                        RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
                            let mut guard = col.lock().unwrap();
                            guard.1 += 1;
                            if !error.is_null() {
                                if guard.2.is_none() {
                                    guard.2 = Some((*error).localizedDescription().to_string());
                                }
                            } else if let Some(ptr) = NonNull::new(image) {
                                let retained = CFRetained::retain(ptr);
                                guard.0.push(FrozenDisplay {
                                    display: display.clone(),
                                    image: CapturedImage::from_cg_image_with_scale(
                                        retained,
                                        Some(scale),
                                    ),
                                });
                            } else if guard.2.is_none() {
                                guard.2 = Some("ScreenCaptureKit returned no image".into());
                            }

                            if guard.1 == total {
                                if let Some(err_msg) = guard.2.take() {
                                    let _ = done_tx.send(Err(anyhow!("{err_msg}")));
                                } else {
                                    let out = std::mem::take(&mut guard.0);
                                    let _ = done_tx.send(Ok(out));
                                }
                            }
                        });

                    SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                        &cached.filter.0,
                        &config,
                        Some(&img_handler),
                    );
                }
            },
        );

        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true,
            true,
            &handler,
        );
    }

    rx.recv_timeout(CAPTURE_TIMEOUT)
        .map_err(|_| anyhow!("frozen screen capture timed out"))?
}

fn capture_displays_with_filters(
    pairs: &[(DisplayInfo, CachedDisplayFilter)],
) -> Result<Vec<FrozenDisplay>> {
    let total = pairs.len();
    let (tx, rx) = mpsc::channel::<Result<FrozenDisplay>>();

    for (display, cached) in pairs {
        let scale = if cached.scale > 0.0 {
            cached.scale
        } else {
            display.scale
        };
        let source_rect = CGRect::new(
            CGPoint::ZERO,
            CGSize::new(display.width, display.height),
        );
        let config = build_stream_config(source_rect, scale);
        let disp = display.clone();
        let img_tx = tx.clone();

        unsafe {
            let img_handler = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
                let res = if !error.is_null() {
                    Err(anyhow!("{}", (*error).localizedDescription()))
                } else if let Some(ptr) = NonNull::new(image) {
                    let retained = CFRetained::retain(ptr);
                    Ok(FrozenDisplay {
                        display: disp.clone(),
                        image: CapturedImage::from_cg_image_with_scale(retained, Some(scale)),
                    })
                } else {
                    Err(anyhow!("ScreenCaptureKit returned no image"))
                };
                let _ = img_tx.send(res);
            });

            SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                &cached.filter.0,
                &config,
                Some(&img_handler),
            );
        }
    }

    let mut out = Vec::with_capacity(total);
    for _ in 0..total {
        let item = rx
            .recv_timeout(CAPTURE_TIMEOUT)
            .map_err(|_| anyhow!("frozen screen capture timed out"))??;
        out.push(item);
    }
    Ok(out)
}

/// Compute the pixel-space crop rectangle (top-left origin, as expected by
/// `CGImageCreateWithImageInRect`) for `selection` inside a frozen display snapshot.
pub fn compute_frozen_crop_rect(
    display: &DisplayInfo,
    image_width: u32,
    image_height: u32,
    selection: SelectionRect,
) -> Option<CGRect> {
    if image_width == 0 || image_height == 0 || display.width <= 0.0 || display.height <= 0.0 {
        return None;
    }

    let clip_x = selection.x.max(display.x);
    let clip_y = selection.y.max(display.y);
    let clip_r = (selection.x + selection.width).min(display.x + display.width);
    let clip_b = (selection.y + selection.height).min(display.y + display.height);
    if clip_r <= clip_x || clip_b <= clip_y {
        return None;
    }

    let local_x = clip_x - display.x;
    let local_y = clip_y - display.y;
    let local_r = clip_r - display.x;
    let local_b = clip_b - display.y;

    let img_w = image_width as f64;
    let img_h = image_height as f64;
    let scale_x = img_w / display.width;
    let scale_y = img_h / display.height;

    let px_x = (local_x * scale_x).floor().clamp(0.0, (img_w - 1.0).max(0.0));
    let px_y = (local_y * scale_y).floor().clamp(0.0, (img_h - 1.0).max(0.0));
    let px_r = (local_r * scale_x).ceil().clamp(px_x + 1.0, img_w);
    let px_b = (local_b * scale_y).ceil().clamp(px_y + 1.0, img_h);

    let px_w = (px_r - px_x).max(1.0);
    let px_h = (px_b - px_y).max(1.0);
    Some(CGRect::new(
        CGPoint::new(px_x, px_y),
        CGSize::new(px_w, px_h),
    ))
}

/// Zero-copy crop of `selection` from the matching display's frozen full-screen
/// `CGImage` using `CGImageCreateWithImageInRect` (`CGImage::with_image_in_rect`).
pub fn crop_frozen_selection(
    frozen: &[FrozenDisplay],
    selection: SelectionRect,
) -> Result<CapturedImage> {
    let display_infos: Vec<DisplayInfo> = frozen.iter().map(|f| f.display.clone()).collect();
    let matched = select_display(&display_infos, selection)
        .ok_or_else(|| anyhow!("selection is outside any frozen display"))?;
    let target = frozen
        .iter()
        .find(|f| f.display.id == matched.id)
        .ok_or_else(|| anyhow!("missing frozen snapshot for display {}", matched.id))?;

    let crop_rect = compute_frozen_crop_rect(
        &target.display,
        target.image.width(),
        target.image.height(),
        selection,
    )
    .ok_or_else(|| anyhow!("selection does not intersect frozen display image"))?;

    let cropped = CGImage::with_image_in_rect(Some(target.image.cg_image()), crop_rect)
        .ok_or_else(|| anyhow!("CGImageCreateWithImageInRect failed"))?;

    let scale = target
        .image
        .backing_scale()
        .or_else(|| {
            if target.display.width > 0.0 {
                Some(target.image.width() as f64 / target.display.width)
            } else {
                None
            }
        });
    Ok(CapturedImage::from_cg_image_with_scale(cropped, scale))
}

/// Exclude the current process via `initWithDisplay_excludingApplications_exceptingWindows`
/// so overlay/HUD windows are omitted directly by WindowServer without needing
/// any teardown sleep. Falls back to `initWithDisplay_excludingWindows` by
/// matching `owningApplication.processID` if the process is absent from
/// `content.applications()`.
///
/// Returns `(filter, excluded_own_app)`.
unsafe fn build_content_filter(
    content: &SCShareableContent,
    sc_display: &SCDisplay,
    current_pid: u32,
) -> (Retained<SCContentFilter>, bool) {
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
        let filter = unsafe {
            SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                SCContentFilter::alloc(),
                sc_display,
                &excluded_apps,
                &empty_windows,
            )
        };
        return (filter, true);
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
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            sc_display,
            &excluded_windows,
        )
    };
    (filter, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_graphics::{CGBitmapContextCreate, CGBitmapContextCreateImage, CGContext};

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
                width: 1920.0,
                height: 1080.0,
                scale: 1.0,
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
    fn compute_frozen_crop_rect_handles_multi_display_and_fractional_scales() {
        // Secondary display offset to the left with negative X and 1.5x scaling.
        let disp = DisplayInfo {
            id: 7,
            x: -1440.0,
            y: -200.0,
            width: 1440.0,
            height: 900.0,
            scale: 1.5,
        };
        let rect = compute_frozen_crop_rect(
            &disp,
            2160,
            1350,
            SelectionRect {
                x: -1340.0, // local_x = 100pt -> 150px
                y: -120.0,  // local_y = 80pt  -> 120px
                width: 200.0,
                height: 100.0,
            },
        )
        .expect("should compute crop rect");
        assert_eq!(rect.origin.x, 150.0);
        assert_eq!(rect.origin.y, 120.0);
        assert_eq!(rect.size.width, 300.0);
        assert_eq!(rect.size.height, 150.0);

        // Selection extending past right/bottom edge clamps safely inside image bounds.
        let clamped = compute_frozen_crop_rect(
            &disp,
            2160,
            1350,
            SelectionRect {
                x: -100.0, // local_x = 1340pt -> 2010px
                y: 650.0,  // local_y = 850pt  -> 1275px
                width: 300.0,
                height: 300.0,
            },
        )
        .expect("should clamp");
        assert_eq!(clamped.origin.x, 2010.0);
        assert_eq!(clamped.origin.y, 1275.0);
        assert_eq!(clamped.size.width, 150.0);
        assert_eq!(clamped.size.height, 75.0);
    }

    #[test]
    fn crop_frozen_selection_extracts_exact_top_left_pixels() {
        // Build a 100x80 image (representing a 50x40pt Retina 2x display):
        // Top half (y < 40 in top-left image coords) is solid RED (255, 0, 0),
        // Bottom half (y >= 40) is solid BLUE (0, 0, 255).
        let (w, h) = (100u32, 80u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                if y < 40 {
                    rgba[idx] = 255;
                    rgba[idx + 1] = 0;
                    rgba[idx + 2] = 0;
                    rgba[idx + 3] = 255;
                } else {
                    rgba[idx] = 0;
                    rgba[idx + 1] = 0;
                    rgba[idx + 2] = 255;
                    rgba[idx + 3] = 255;
                }
            }
        }
        let img = CapturedImage::from_rgba(w, h, &rgba)
            .unwrap()
            .with_backing_scale(Some(2.0));
        let frozen = vec![FrozenDisplay {
            display: DisplayInfo {
                id: 42,
                x: 100.0,
                y: 200.0,
                width: 50.0,
                height: 40.0,
                scale: 2.0,
            },
            image: img,
        }];

        // Select top half in global top-left coordinates: y in [200, 210) -> local_y in [0, 10) -> px y in [0, 20).
        let cropped = crop_frozen_selection(
            &frozen,
            SelectionRect {
                x: 105.0,
                y: 200.0,
                width: 20.0,
                height: 10.0,
            },
        )
        .expect("crop should succeed");
        assert_eq!(cropped.width(), 40);
        assert_eq!(cropped.height(), 20);
        assert_eq!(cropped.backing_scale(), Some(2.0));

        // Read back cropped pixels via CGBitmapContext to confirm we got RED (top half), not BLUE!
        let mut out = vec![0u8; 40 * 20 * 4];
        let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).unwrap();
        let ctx = unsafe {
            CGBitmapContextCreate(
                out.as_mut_ptr().cast(),
                40,
                20,
                8,
                40 * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0 | (4 << 12),
            )
        }
        .unwrap();
        CGContext::draw_image(
            Some(&ctx),
            CGRect::new(CGPoint::ZERO, CGSize::new(40.0, 20.0)),
            Some(cropped.cg_image()),
        );
        let _ = CGBitmapContextCreateImage(Some(&ctx));
        assert!(out[0] > 240 && out[2] < 15, "top selection must be RED, got {:?}", &out[..4]);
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
        let active = displays();
        assert!(!active.is_empty(), "the smoke test needs an active display");
        let sample_region = |display: &DisplayInfo| SelectionRect {
            x: display.x + display.width / 4.0,
            y: display.y + display.height / 4.0,
            width: (display.width / 2.0).min(400.0),
            height: (display.height / 2.0).min(200.0),
        };

        invalidate_filter_cache();
        let img = capture_region(sample_region(&active[0])).expect("live region capture");
        assert!(!img.is_empty());
        let settings = crate::settings::AppSettings::default();
        crate::platform::recognize_text(&img, &settings).expect("Vision OCR should succeed");

        invalidate_filter_cache();
        let live_frozen = capture_all_displays().expect("live full-screen snapshots");
        assert_eq!(live_frozen.len(), active.len());
        drop(live_frozen);

        invalidate_filter_cache();
        prefetch_capture_filters();
        let deadline = Instant::now() + CAPTURE_TIMEOUT;
        while active
            .iter()
            .any(|display| lookup_cached_filter(display.id, false).is_none())
        {
            assert!(
                Instant::now() < deadline,
                "prefetch did not populate the display cache"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        let generation = DISPLAY_GENERATION.load(Ordering::Acquire);
        let frozen = capture_all_displays().expect("full-screen snapshots with prefetched filters");
        assert_eq!(
            DISPLAY_GENERATION.load(Ordering::Acquire),
            generation,
            "prefetched snapshot capture should not fall back to live enumeration"
        );
        assert_eq!(frozen.len(), active.len());
        for display in &active {
            let image = crop_frozen_selection(&frozen, sample_region(display))
                .expect("crop the region from its display snapshot");
            assert!(!image.is_empty());
        }
    }
}
