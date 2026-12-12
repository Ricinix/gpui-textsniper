//! Lightweight lossless image preprocessing and native macOS ImageIO file loading.
//!
//! Design guidelines (validated by empirical Apple Vision Rev3 benchmarks):
//! - Regular medium/large screenshots (<= 4096px) are NEVER downsampled or
//!   color-inverted, and dark-mode screenshots are never binarized or forced
//!   through fixed-midpoint contrast stretching.
//! - Narrow / tightly-cropped selections receive median border-color padding
//!   (24px) to prevent edge-clipped glyphs and spurious line breaks.
//! - Tiny single-line selections (`height < 80px`) or small selections from 1x
//!   non-Retina displays (`backing_scale < 1.5`) receive adaptive 2× Lanczos
//!   upscaling (capped at 2× and <= 4096px) — padding is applied before Lanczos
//!   so border glyphs avoid kernel edge clipping.
//! - Extreme oversize photos (> 4096px on any edge) are proportionally capped
//!   at <= 4096px to guard against OOM.
//! - Local image files (`Open Image…`) are decoded via native macOS ImageIO
//!   (`CGImageSource`), supporting HEIC/PNG/JPEG/TIFF/WebP/RAW with automatic
//!   EXIF orientation transforms and foreground-luminance-aware transparent
//!   background compositing.

use std::path::Path;
use std::ptr::NonNull;
use std::sync::OnceLock;

use anyhow::{Result, anyhow};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFType, CFURL, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGInterpolationQuality, kCGColorSpaceSRGB,
};
use objc2_core_image::{
    CIContext, CIImage, kCIInputAspectRatioKey, kCIInputIntensityKey, kCIInputRadiusKey,
    kCIInputScaleKey,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString};
use objc2_image_io::{
    CGImageSource, kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth,
    kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
    kCGImageSourceShouldCacheImmediately, kCGImageSourceThumbnailMaxPixelSize,
};

use super::capture::CapturedImage;

/// Maximum pixel edge length allowed before proportional OOM-guard downscaling.
pub const MAX_IMAGE_DIMENSION: u32 = 4096;

/// Standard border padding (pixels in final image space) for tight/narrow crops.
pub const DEFAULT_PADDING_PX: u32 = 24;

/// Generous border padding (pixels in final image space) for low-confidence Pass 2 retries.
pub const RETRY_PADDING_PX: u32 = 32;

/// Maximum height (px) that automatically triggers 2× Lanczos upscaling.
pub const TINY_HEIGHT_UPSCALE_THRESHOLD: u32 = 80;

/// Maximum height (px) for 1x-display small selections to trigger 2× upscaling.
pub const LOW_DPI_SMALL_HEIGHT_THRESHOLD: u32 = 240;

/// Maximum width (px) for 1x-display small selections to trigger 2× upscaling.
pub const LOW_DPI_SMALL_WIDTH_THRESHOLD: u32 = 1600;

/// Minimum edge threshold (px) below which default border padding is applied.
pub const PADDING_MIN_EDGE_THRESHOLD: u32 = 200;

/// Mild unsharp mask parameters used only during Pass 2 low-confidence retries.
const RETRY_UNSHARP_RADIUS: f64 = 1.5;
const RETRY_UNSHARP_INTENSITY: f64 = 0.5;

/// Bitmap info for 8-bit premultiplied RGBA (byte order 32-big: R, G, B, A).
const RGBA_PREMUL_32BIG: u32 = CGImageAlphaInfo::PremultipliedLast.0 | (4 << 12);

/// Bitmap info for 8-bit opaque RGBX (byte order 32-big: R, G, B, unused).
const RGBX_OPAQUE_32BIG: u32 = CGImageAlphaInfo::NoneSkipLast.0 | (4 << 12);

struct SendableCIContext(Retained<CIContext>);

// SAFETY: Apple documents `CIContext` as thread-safe and recommends reusing a
// single instance across threads for Core Image rendering.
unsafe impl Send for SendableCIContext {}
unsafe impl Sync for SendableCIContext {}

fn shared_ci_context() -> &'static CIContext {
    static CTX: OnceLock<SendableCIContext> = OnceLock::new();
    &CTX.get_or_init(|| SendableCIContext(unsafe { CIContext::context() }))
        .0
}

/// Image and geometry used to map OCR results back to the original crop.
#[derive(Debug, Clone)]
pub struct PreprocessedImage {
    pub image: CapturedImage,
    pub was_upscaled: bool,
    pub padding_px: u32,
}

/// Determine target `(width, height)` if the image exceeds `MAX_IMAGE_DIMENSION`
/// on either axis. Regular screenshots `<= 4096px` return `None` (no downsampling).
pub fn oversize_target_dimensions(width: u32, height: u32) -> Option<(u32, u32)> {
    let max_edge = width.max(height);
    if max_edge <= MAX_IMAGE_DIMENSION || width == 0 || height == 0 {
        return None;
    }
    let scale = MAX_IMAGE_DIMENSION as f64 / max_edge as f64;
    let new_w = ((width as f64 * scale).round() as u32).clamp(1, MAX_IMAGE_DIMENSION);
    let new_h = ((height as f64 * scale).round() as u32).clamp(1, MAX_IMAGE_DIMENSION);
    Some((new_w, new_h))
}

/// Decide whether Pass 1 should apply 2× upscaling.
///
/// Triggers for:
/// - Single-line / tiny-height crops (`height < 80px`), OR
/// - Small crops captured from a 1x / low-DPI screen (`backing_scale < 1.5`).
///
/// Always guarded so the 2× output stays within `MAX_IMAGE_DIMENSION`.
pub fn should_upscale_2x(width: u32, height: u32, backing_scale: Option<f64>) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    // Leave room for the border before doubling the padded image.
    if width.max(height) > MAX_IMAGE_DIMENSION / 2 - DEFAULT_PADDING_PX {
        return false;
    }
    if height < TINY_HEIGHT_UPSCALE_THRESHOLD {
        return true;
    }
    if let Some(scale) = backing_scale
        && scale < 1.5
        && height < LOW_DPI_SMALL_HEIGHT_THRESHOLD
        && width <= LOW_DPI_SMALL_WIDTH_THRESHOLD
    {
        return true;
    }
    false
}

/// Decide whether Pass 1 should add solid border-color padding around the image.
///
/// Triggers for narrow/small crops (`min(w, h) < 200px`) or extreme aspect-ratio
/// strips (`aspect >= 5.0` with `min(w, h) < 260px`).
pub fn should_apply_default_padding(width: u32, height: u32) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    let min_edge = width.min(height);
    let max_edge = width.max(height);
    if min_edge < PADDING_MIN_EDGE_THRESHOLD {
        return true;
    }
    let aspect = max_edge as f64 / min_edge as f64;
    min_edge < 260 && aspect >= 5.0
}

/// Sample the perimeter (all four edges + corners) of an 8-bit RGBA buffer and
/// return the per-channel median `[R, G, B]` background color.
///
/// Using the median rather than mean ignores dark/light glyph strokes that
/// touch the crop edge and naturally adapts to light mode, dark mode, or colored
/// UI backgrounds.
pub fn sample_border_median_rgb(width: u32, height: u32, rgba: &[u8]) -> [u8; 3] {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return [255, 255, 255];
    }

    let mut rs = Vec::new();
    let mut gs = Vec::new();
    let mut bs = Vec::new();

    let mut push_px = |x: usize, y: usize| {
        let idx = (y * w + x) * 4;
        let a = rgba[idx + 3];
        if a >= 16 {
            // Convert premultiplied to straight RGB if semi-transparent, or read directly when opaque.
            if a == 255 {
                rs.push(rgba[idx]);
                gs.push(rgba[idx + 1]);
                bs.push(rgba[idx + 2]);
            } else {
                let af = a as f32 / 255.0;
                rs.push((rgba[idx] as f32 / af).round().clamp(0.0, 255.0) as u8);
                gs.push((rgba[idx + 1] as f32 / af).round().clamp(0.0, 255.0) as u8);
                bs.push((rgba[idx + 2] as f32 / af).round().clamp(0.0, 255.0) as u8);
            }
        }
    };

    // Subsample step along very long edges while always visiting corners.
    let step_x = (w / 128).max(1);
    let step_y = (h / 128).max(1);

    for x in (0..w).step_by(step_x) {
        push_px(x, 0);
        if h > 1 {
            push_px(x, h - 1);
        }
    }
    for y in (1..h.saturating_sub(1)).step_by(step_y) {
        push_px(0, y);
        if w > 1 {
            push_px(w - 1, y);
        }
    }
    // Always include all 4 corners explicitly.
    for &(cx, cy) in &[(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
        push_px(cx, cy);
    }

    if rs.is_empty() {
        return [255, 255, 255];
    }

    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let mid = rs.len() / 2;
    [rs[mid], gs[mid], bs[mid]]
}

/// Inspect a premultiplied RGBA pixel buffer for transparency and choose an
/// optimal solid backdrop color (`[255, 255, 255]` white for dark foregrounds,
/// `[0, 0, 0]` black for light foregrounds).
///
/// Returns `None` if all pixels are effectively opaque (`alpha >= 250`).
pub fn choose_backdrop_for_alpha(premul_rgba: &[u8]) -> Option<[u8; 3]> {
    let mut has_transparency = false;
    let mut weighted_luma_sum = 0.0f64;
    let mut alpha_sum = 0.0f64;

    for px in premul_rgba.chunks_exact(4) {
        let a = px[3];
        if a < 250 {
            has_transparency = true;
        }
        if a >= 16 {
            // Because `px` is premultiplied (C_premul = alpha * C_straight),
            // `0.2126*R_premul + 0.7152*G_premul + 0.0722*B_premul` equals
            // `alpha * L_straight`, so dividing the sum by `sum(alpha)` yields
            // the exact alpha-weighted mean straight luminance in [0.0, 1.0].
            let luma_premul =
                0.2126 * (px[0] as f64) + 0.7152 * (px[1] as f64) + 0.0722 * (px[2] as f64);
            weighted_luma_sum += luma_premul;
            alpha_sum += a as f64;
        }
    }

    if !has_transparency {
        return None;
    }

    if alpha_sum <= 0.0 {
        return Some([255, 255, 255]);
    }

    let mean_luma = (weighted_luma_sum / alpha_sum).clamp(0.0, 1.0);
    if mean_luma < 0.5 {
        Some([255, 255, 255]) // Dark text → pure white background
    } else {
        Some([0, 0, 0]) // Light text → pure black background
    }
}

fn cg_image_has_alpha_channel(cg_image: &CGImage) -> bool {
    matches!(
        CGImage::alpha_info(Some(cg_image)),
        CGImageAlphaInfo::PremultipliedLast
            | CGImageAlphaInfo::PremultipliedFirst
            | CGImageAlphaInfo::Last
            | CGImageAlphaInfo::First
            | CGImageAlphaInfo::Only
    )
}

/// Render `cg_image` into an 8-bit premultiplied sRGB RGBA buffer at `(out_w, out_h)`.
fn rasterize_premul_rgba(cg_image: &CGImage, out_w: usize, out_h: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; out_w * out_h * 4];
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .ok_or_else(|| anyhow!("missing sRGB color space"))?;
    let ctx = unsafe {
        CGBitmapContextCreate(
            buf.as_mut_ptr().cast(),
            out_w,
            out_h,
            8,
            out_w * 4,
            Some(&space),
            RGBA_PREMUL_32BIG,
        )
    }
    .ok_or_else(|| anyhow!("CGBitmapContextCreate failed"))?;

    CGContext::set_interpolation_quality(Some(&ctx), CGInterpolationQuality::Low);
    CGContext::draw_image(
        Some(&ctx),
        CGRect::new(CGPoint::ZERO, CGSize::new(out_w as f64, out_h as f64)),
        Some(cg_image),
    );
    Ok(buf)
}

/// Sample the border median RGB color of a `CGImage`.
fn sample_cg_image_border_color(cg_image: &CGImage) -> Result<[u8; 3]> {
    let w = CGImage::width(Some(cg_image));
    let h = CGImage::height(Some(cg_image));
    if w == 0 || h == 0 {
        return Ok([255, 255, 255]);
    }
    // Cap probe rasterization so border sampling stays sub-millisecond even on large images.
    let max_probe = 512usize;
    let (pw, ph) = if w.max(h) > max_probe {
        let s = max_probe as f64 / w.max(h) as f64;
        (
            ((w as f64 * s).round() as usize).max(1),
            ((h as f64 * s).round() as usize).max(1),
        )
    } else {
        (w, h)
    };
    let rgba = rasterize_premul_rgba(cg_image, pw, ph)?;
    Ok(sample_border_median_rgb(pw as u32, ph as u32, &rgba))
}

/// If `cg_image` contains transparent pixels, composite it over an optimal
/// solid white (for dark foreground) or black (for light foreground) backdrop.
pub fn composite_transparent_if_needed(cg_image: CFRetained<CGImage>) -> Result<CFRetained<CGImage>> {
    if !cg_image_has_alpha_channel(&cg_image) {
        return Ok(cg_image);
    }

    let w = CGImage::width(Some(&cg_image));
    let h = CGImage::height(Some(&cg_image));
    if w == 0 || h == 0 {
        return Ok(cg_image);
    }

    // Fast alpha + foreground luminance probe (at most 256px max dimension).
    let max_probe = 256usize;
    let (pw, ph) = if w.max(h) > max_probe {
        let s = max_probe as f64 / w.max(h) as f64;
        (
            ((w as f64 * s).round() as usize).max(1),
            ((h as f64 * s).round() as usize).max(1),
        )
    } else {
        (w, h)
    };
    let probe = rasterize_premul_rgba(&cg_image, pw, ph)?;
    let Some(bg_rgb) = choose_backdrop_for_alpha(&probe) else {
        return Ok(cg_image);
    };

    // Composite full-resolution image onto solid backdrop.
    let mut bytes = vec![0u8; w * h * 4];
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .ok_or_else(|| anyhow!("missing sRGB color space"))?;
    let ctx = unsafe {
        CGBitmapContextCreate(
            bytes.as_mut_ptr().cast(),
            w,
            h,
            8,
            w * 4,
            Some(&space),
            RGBX_OPAQUE_32BIG,
        )
    }
    .ok_or_else(|| anyhow!("CGBitmapContextCreate failed for transparency composite"))?;

    let rect = CGRect::new(CGPoint::ZERO, CGSize::new(w as f64, h as f64));
    CGContext::set_rgb_fill_color(
        Some(&ctx),
        bg_rgb[0] as f64 / 255.0,
        bg_rgb[1] as f64 / 255.0,
        bg_rgb[2] as f64 / 255.0,
        1.0,
    );
    CGContext::fill_rect(Some(&ctx), rect);
    CGContext::draw_image(Some(&ctx), rect, Some(&cg_image));

    CGBitmapContextCreateImage(Some(&ctx))
        .ok_or_else(|| anyhow!("CGBitmapContextCreateImage failed for transparency composite"))
}

/// Add `pad_px` pixels of solid `bg_rgb` padding on all four sides of `cg_image`.
pub fn pad_cg_image(
    cg_image: &CGImage,
    pad_px: u32,
    bg_rgb: [u8; 3],
) -> Result<CFRetained<CGImage>> {
    let w = CGImage::width(Some(cg_image));
    let h = CGImage::height(Some(cg_image));
    if pad_px == 0 || w == 0 || h == 0 {
        return Err(anyhow!("cannot pad empty image or zero padding"));
    }

    let p = pad_px as usize;
    let out_w = w + p * 2;
    let out_h = h + p * 2;
    let mut bytes = vec![0u8; out_w * out_h * 4];
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .ok_or_else(|| anyhow!("missing sRGB color space"))?;
    let ctx = unsafe {
        CGBitmapContextCreate(
            bytes.as_mut_ptr().cast(),
            out_w,
            out_h,
            8,
            out_w * 4,
            Some(&space),
            RGBX_OPAQUE_32BIG,
        )
    }
    .ok_or_else(|| anyhow!("CGBitmapContextCreate failed for padding"))?;

    CGContext::set_rgb_fill_color(
        Some(&ctx),
        bg_rgb[0] as f64 / 255.0,
        bg_rgb[1] as f64 / 255.0,
        bg_rgb[2] as f64 / 255.0,
        1.0,
    );
    CGContext::fill_rect(
        Some(&ctx),
        CGRect::new(CGPoint::ZERO, CGSize::new(out_w as f64, out_h as f64)),
    );
    CGContext::draw_image(
        Some(&ctx),
        CGRect::new(
            CGPoint::new(p as f64, p as f64),
            CGSize::new(w as f64, h as f64),
        ),
        Some(cg_image),
    );

    CGBitmapContextCreateImage(Some(&ctx))
        .ok_or_else(|| anyhow!("CGBitmapContextCreateImage failed for padding"))
}

/// Apply Core Image `CILanczosScaleTransform` (and optional mild `CIUnsharpMask`)
/// rendered via the shared GPU-accelerated `CIContext`.
pub fn transform_cg_image_core_image(
    cg_image: &CGImage,
    scale: Option<f64>,
    unsharp_mask: Option<(f64, f64)>,
) -> Result<CFRetained<CGImage>> {
    let mut ci = unsafe { CIImage::imageWithCGImage(cg_image) };

    if let Some(s) = scale
        && (s - 1.0).abs() > 1e-4
    {
        let scale_num = NSNumber::new_f64(s);
        let aspect_num = NSNumber::new_f64(1.0);
        let keys = [unsafe { kCIInputScaleKey }, unsafe { kCIInputAspectRatioKey }];
        let vals: [&AnyObject; 2] = [scale_num.as_ref(), aspect_num.as_ref()];
        let params = NSDictionary::from_slices(&keys, &vals);
        ci = unsafe {
            ci.imageByApplyingFilter_withInputParameters(
                &NSString::from_str("CILanczosScaleTransform"),
                &params,
            )
        };
    }

    if let Some((radius, intensity)) = unsharp_mask {
        let radius_num = NSNumber::new_f64(radius);
        let intensity_num = NSNumber::new_f64(intensity);
        let keys = [unsafe { kCIInputRadiusKey }, unsafe { kCIInputIntensityKey }];
        let vals: [&AnyObject; 2] = [radius_num.as_ref(), intensity_num.as_ref()];
        let params = NSDictionary::from_slices(&keys, &vals);
        ci = unsafe {
            ci.imageByApplyingFilter_withInputParameters(
                &NSString::from_str("CIUnsharpMask"),
                &params,
            )
        };
    }

    let extent = unsafe { ci.extent() };
    let ctx = shared_ci_context();
    let cg = unsafe { ctx.createCGImage_fromRect(&ci, extent) }
        .ok_or_else(|| anyhow!("CIContext::createCGImage_fromRect failed"))?;
    // Transfer +1 ownership from `objc2::rc::Retained<CGImage>` to `CFRetained<CGImage>`.
    let raw = Retained::into_raw(cg);
    Ok(unsafe { CFRetained::from_raw(NonNull::new_unchecked(raw)) })
}

/// Pass 1 lightweight safe default preprocessing.
///
/// - Normal screenshots (`min(w,h) >= 200`, `max(w,h) <= 4096`, `height >= 80` on Retina)
///   return immediately with zero pixel work.
/// - Extreme oversize photos (> 4096px) are downscaled to <= 4096px.
/// - Narrow/tiny/1x-small crops get border-color padding (24px) and/or 2× Lanczos upscaling.
pub fn preprocess_for_ocr(image: &CapturedImage) -> Result<PreprocessedImage> {
    if image.is_empty() {
        return Ok(PreprocessedImage {
            image: image.clone(),
            was_upscaled: false,
            padding_px: 0,
        });
    }

    let w = image.width();
    let h = image.height();

    // 1. Extreme oversize OOM guard (> 4096px on any edge).
    if let Some((target_w, target_h)) = oversize_target_dimensions(w, h) {
        let scale = target_w.max(target_h) as f64 / w.max(h) as f64;
        let scaled = transform_cg_image_core_image(image.cg_image(), Some(scale), None)?;
        return Ok(PreprocessedImage {
            image: CapturedImage::from_cg_image_with_scale(scaled, image.backing_scale()),
            was_upscaled: false,
            padding_px: 0,
        });
    }

    let upscale = should_upscale_2x(w, h, image.backing_scale());
    let padding_px = if should_apply_default_padding(w, h) || upscale {
        DEFAULT_PADDING_PX.min((MAX_IMAGE_DIMENSION - w.max(h)) / 2)
    } else {
        0
    };

    if padding_px == 0 {
        return Ok(PreprocessedImage {
            image: image.clone(),
            was_upscaled: false,
            padding_px: 0,
        });
    }

    let bg_rgb = sample_cg_image_border_color(image.cg_image())?;

    let final_cg = if upscale {
        // Pad BEFORE 2× Lanczos with half the final padding (12px → 24px after 2×)
        // so tightly cropped edge strokes are surrounded by clean background pixels
        // during Lanczos resampling and avoid edge clipping/ringing.
        let pre_pad = padding_px / 2;
        let padded = pad_cg_image(image.cg_image(), pre_pad, bg_rgb)?;
        transform_cg_image_core_image(&padded, Some(2.0), None)?
    } else {
        pad_cg_image(image.cg_image(), padding_px, bg_rgb)?
    };

    Ok(PreprocessedImage {
        image: CapturedImage::from_cg_image_with_scale(final_cg, image.backing_scale()),
        was_upscaled: upscale,
        padding_px,
    })
}

/// Last resort for tightly set text that Vision reads as one tall row.
/// Locate narrow valleys in the horizontal ink profile, insert background
/// there without resizing any glyphs, and remember the original row positions.
pub(super) fn separate_dense_rows(
    image: &CapturedImage,
) -> Result<Option<(CapturedImage, Vec<usize>)>> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    // Bound rasterization and avoid applying a document heuristic to large photos.
    if w == 0 || h < 16 || w.max(h) > 2048 || w * h > 2_000_000 {
        return Ok(None);
    }
    let rgba = rasterize_premul_rgba(image.cg_image(), w, h)?;
    let bg = sample_border_median_rgb(w as u32, h as u32, &rgba);
    let stride = w * 4;
    let ink: Vec<usize> = rgba
        .chunks_exact(stride)
        .map(|row| {
            row.chunks_exact(4)
                .map(|p| (0..3).map(|i| p[i].abs_diff(bg[i]) as usize).sum::<usize>())
                .sum()
        })
        .collect();
    let peak = ink.iter().copied().max().unwrap_or_default();
    let mut bands = Vec::new();
    let mut start = 0;
    for (y, &value) in ink.iter().chain([&0]).enumerate() {
        if value * 4 <= peak {
            if y - start >= 8 {
                bands.push(start..y);
            }
            start = y + 1;
        }
    }
    // Only split close, similarly sized bands. Avoid cutting inside ordinary
    // glyphs, adding space between paragraphs, or altering irregular layouts.
    let mut gaps = Vec::new();
    for pair in bands.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let height = a.len().min(b.len());
        if b.start - a.end <= height / 3 && a.len().max(b.len()) <= height * 3 / 2 {
            gaps.push(((a.end + b.start) / 2, height / 2));
        }
    }
    let new_h = h + gaps.iter().map(|&(_, size)| size).sum::<usize>();
    if gaps.is_empty() || new_h > MAX_IMAGE_DIMENSION as usize {
        return Ok(None);
    }
    let mut pixels = Vec::with_capacity(new_h * stride);
    let mut original_rows = Vec::with_capacity(new_h);
    let mut gaps = gaps.into_iter().peekable();
    let background = [bg[0], bg[1], bg[2], 255].repeat(w);
    for (y, row) in rgba.chunks_exact(stride).enumerate() {
        if let Some(&(split, size)) = gaps.peek()
            && split == y
        {
            for _ in 0..size {
                pixels.extend_from_slice(&background);
                original_rows.push(y);
            }
            gaps.next();
        }
        pixels.extend_from_slice(row);
        original_rows.push(y);
    }
    Ok(Some((
        CapturedImage::from_rgba(w as u32, new_h as u32, &pixels)?,
        original_rows,
    )))
}

/// Pass 2 enhanced preprocessing for empty or uncertain recognition results.
///
/// Applies:
/// - 2× Lanczos upscaling (if size permits `<= 4096px`; capped at 2× so we never
///   compound to 4× even if Pass 1 already upscaled),
/// - Up to 32px border-color padding within the dimension limit,
/// - mild `CIUnsharpMask` sharpening.
pub fn preprocess_for_retry(
    original: &CapturedImage,
    pass1_already_upscaled: bool,
) -> Result<CapturedImage> {
    Ok(preprocess_retry_with_geometry(original, pass1_already_upscaled)?.image)
}

pub(super) fn preprocess_retry_with_geometry(
    original: &CapturedImage,
    pass1_already_upscaled: bool,
) -> Result<PreprocessedImage> {
    if original.is_empty() {
        return preprocess_for_ocr(original);
    }

    // First honor the 4096px OOM guard on the base image.
    let (width, height) = (original.width(), original.height());
    let base_cg = if let Some((target_w, target_h)) = oversize_target_dimensions(width, height) {
        let scale = target_w.max(target_h) as f64 / width.max(height) as f64;
        transform_cg_image_core_image(original.cg_image(), Some(scale), None)?
    } else {
        original.retained_cg_image()
    };

    let w = CGImage::width(Some(&base_cg)) as u32;
    let h = CGImage::height(Some(&base_cg)) as u32;
    let max_edge = w.max(h);

    // Allow 2× upscale on retry if output fits safely within MAX_IMAGE_DIMENSION
    // (or preserve 2× if Pass 1 already upscaled the small original).
    let can_upscale_2x = max_edge <= MAX_IMAGE_DIMENSION / 2 - RETRY_PADDING_PX;
    let do_upscale = can_upscale_2x && (pass1_already_upscaled || max_edge <= 2000);

    let padding = if do_upscale {
        RETRY_PADDING_PX / 2
    } else {
        RETRY_PADDING_PX.min(MAX_IMAGE_DIMENSION.saturating_sub(max_edge) / 2)
    };
    let base_cg = if padding > 0 {
        let bg_rgb = sample_cg_image_border_color(&base_cg)?;
        pad_cg_image(&base_cg, padding, bg_rgb)?
    } else {
        base_cg
    };
    let enhanced = transform_cg_image_core_image(
        &base_cg,
        do_upscale.then_some(2.0),
        Some((RETRY_UNSHARP_RADIUS, RETRY_UNSHARP_INTENSITY)),
    )?;

    Ok(PreprocessedImage {
        image: CapturedImage::from_cg_image_with_scale(enhanced, original.backing_scale()),
        was_upscaled: do_upscale,
        padding_px: if do_upscale { padding * 2 } else { padding },
    })
}

// ── Native macOS ImageIO loading (`Open Image…`) ─────────────────────────────

fn read_source_max_pixel_dimension(source: &CGImageSource) -> Option<i32> {
    let props = unsafe { source.properties_at_index(0, None) }?;
    let get_dim = |key: &objc2_core_foundation::CFString| -> Option<i32> {
        let key_ptr: *const _ = key;
        let val_ptr = unsafe { props.value(key_ptr.cast()) };
        if val_ptr.is_null() {
            return None;
        }
        let num = unsafe { &*(val_ptr as *const CFNumber) };
        num.as_i32()
            .or_else(|| num.as_i64().map(|v| v as i32))
            .or_else(|| num.as_f64().map(|v| v.round() as i32))
    };
    let w = get_dim(unsafe { kCGImagePropertyPixelWidth })?;
    let h = get_dim(unsafe { kCGImagePropertyPixelHeight })?;
    if w > 0 && h > 0 {
        Some(w.max(h))
    } else {
        None
    }
}

fn decode_from_image_source(source: &CGImageSource) -> Result<CapturedImage> {
    if unsafe { source.count() } == 0 {
        return Err(anyhow!("image file contains no images"));
    }

    let max_pixel_size = read_source_max_pixel_dimension(source)
        .map(|dim| dim.clamp(1, MAX_IMAGE_DIMENSION as i32))
        .unwrap_or(MAX_IMAGE_DIMENSION as i32);

    let max_num = CFNumber::new_i32(max_pixel_size);
    let keys: [&CFType; 4] = [
        unsafe { kCGImageSourceCreateThumbnailFromImageAlways }.as_ref(),
        unsafe { kCGImageSourceCreateThumbnailWithTransform }.as_ref(),
        unsafe { kCGImageSourceThumbnailMaxPixelSize }.as_ref(),
        unsafe { kCGImageSourceShouldCacheImmediately }.as_ref(),
    ];
    let vals: [&CFType; 4] = [
        CFBoolean::new(true).as_ref(),
        CFBoolean::new(true).as_ref(),
        max_num.as_ref(),
        CFBoolean::new(true).as_ref(),
    ];
    let options = CFDictionary::<CFType, CFType>::from_slices(&keys, &vals);

    // `CGImageSourceCreateThumbnailAtIndex` with `CreateThumbnailFromImageAlways`
    // and `CreateThumbnailWithTransform` natively decodes HEIC/PNG/JPEG/TIFF/WebP/RAW,
    // bakes all 8 EXIF orientations into upright pixels, preserves full resolution for
    // images <= 4096px, and prevents OOM on giant camera photos at decode time.
    let cg_image = unsafe { source.thumbnail_at_index(0, Some(options.as_opaque())) }
        .or_else(|| unsafe { source.image_at_index(0, None) })
        .ok_or_else(|| anyhow!("ImageIO failed to decode image"))?;

    let composited = composite_transparent_if_needed(cg_image)?;
    Ok(CapturedImage::from_cg_image(composited))
}

/// Load any macOS-supported image file (HEIC, PNG, JPEG, TIFF, WebP, GIF, BMP, RAW)
/// using native ImageIO with automatic EXIF orientation correction, OOM dimension
/// capping (`<= 4096px`), and automatic white/black backdrop compositing for
/// transparent images.
pub fn load_image_from_path(path: &Path) -> Result<CapturedImage> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let url = CFURL::from_file_path(&abs)
        .ok_or_else(|| anyhow!("invalid image file path: {}", abs.display()))?;
    let source = unsafe { CGImageSource::with_url(&url, None) }
        .ok_or_else(|| anyhow!("ImageIO could not open {}", abs.display()))?;
    decode_from_image_source(&source)
}

/// Load an encoded image from in-memory bytes via native ImageIO.
pub fn load_image_from_data(bytes: &[u8]) -> Result<CapturedImage> {
    if bytes.is_empty() {
        return Err(anyhow!("empty image data"));
    }
    let data = CFData::from_bytes(bytes);
    let source = unsafe { CGImageSource::with_data(&data, None) }
        .ok_or_else(|| anyhow!("ImageIO could not parse image bytes"))?;
    decode_from_image_source(&source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_median_sampling_ignores_minority_text_touching_edges() {
        // 20x10 light background (245, 245, 248) with 4 black pixels touching the top edge.
        let (w, h) = (20u32, 10u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 245;
            px[1] = 245;
            px[2] = 248;
            px[3] = 255;
        }
        for x in 3..7 {
            let idx = (x * 4) as usize;
            rgba[idx..idx + 4].copy_from_slice(&[10, 10, 10, 255]);
        }
        assert_eq!(sample_border_median_rgb(w, h, &rgba), [245, 245, 248]);

        // Dark mode background (30, 32, 36) with white pixels touching an edge.
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 30;
            px[1] = 32;
            px[2] = 36;
            px[3] = 255;
        }
        for x in 0..3 {
            let idx = (x * 4) as usize;
            rgba[idx..idx + 4].copy_from_slice(&[250, 250, 250, 255]);
        }
        assert_eq!(sample_border_median_rgb(w, h, &rgba), [30, 32, 36]);
    }

    #[test]
    fn upscale_2x_trigger_conditions() {
        // Tiny single-line height (< 80px) always upscales regardless of scale.
        assert!(should_upscale_2x(210, 12, Some(2.0)));
        assert!(should_upscale_2x(400, 79, None));
        // Normal Retina screenshot (>= 80px) does NOT upscale.
        assert!(!should_upscale_2x(600, 120, Some(2.0)));
        assert!(!should_upscale_2x(1280, 280, None));
        // 1x external monitor small selection (< 240px height, <= 1600px width) DOES upscale.
        assert!(should_upscale_2x(600, 120, Some(1.0)));
        assert!(should_upscale_2x(1200, 200, Some(1.25)));
        // 1x full-screen capture (> 240px height or > 1600px width) does NOT upscale.
        assert!(!should_upscale_2x(1920, 1080, Some(1.0)));
        assert!(!should_upscale_2x(1800, 180, Some(1.0)));
        // Guard against exceeding 4096px.
        assert!(!should_upscale_2x(2500, 50, Some(1.0)));
    }

    #[test]
    fn default_padding_and_oversize_guard_rules() {
        // Small / narrow selections get padding.
        assert!(should_apply_default_padding(210, 12));
        assert!(should_apply_default_padding(600, 120));
        assert!(should_apply_default_padding(1400, 220)); // aspect > 6
        // Standard medium/large screenshots do NOT get default padding.
        assert!(!should_apply_default_padding(960, 240));
        assert!(!should_apply_default_padding(1280, 280));
        assert!(!should_apply_default_padding(3024, 1964));

        // OOM guard only fires strictly above 4096px.
        assert_eq!(oversize_target_dimensions(3024, 1964), None);
        assert_eq!(oversize_target_dimensions(4096, 2048), None);
        assert_eq!(oversize_target_dimensions(6000, 4000), Some((4096, 2731)));
        assert_eq!(oversize_target_dimensions(3000, 6000), Some((2048, 4096)));
    }

    #[test]
    fn dense_row_spacing_is_reversible_and_leaves_normal_gaps_alone() {
        for bg in [0u8, 255] {
            for gap in [2, 10] {
                let mut pixels = vec![255; 80 * 64 * 4];
                for (i, px) in pixels.chunks_exact_mut(4).enumerate() {
                    let (x, y) = (i % 80, i / 80);
                    let ink = (10..70).contains(&x)
                        && ((5..17).contains(&y) || (17 + gap..29 + gap).contains(&y));
                    px[..3].fill(if ink { 255 - bg } else { bg });
                }
                let image = CapturedImage::from_rgba(80, 64, &pixels).unwrap();
                let spaced = separate_dense_rows(&image).unwrap();
                if gap == 10 {
                    assert!(spaced.is_none());
                } else {
                    let (spaced, rows) = spaced.unwrap();
                    assert_eq!(spaced.height(), 70);
                    assert_eq!(rows[10], 10);
                    assert_eq!(rows[31], 25);
                    assert_eq!(rows.last(), Some(&63));
                }
            }
        }
    }

    #[test]
    fn preprocessing_keeps_both_passes_within_the_pixel_limit() {
        for (width, height) in [(3, 8192), (2040, 20), (4095, 20)] {
            let pixels = vec![255; (width * height * 4) as usize];
            let image = CapturedImage::from_rgba(width, height, &pixels).unwrap();
            let first = preprocess_for_ocr(&image).unwrap();
            let retry = preprocess_for_retry(&image, first.was_upscaled).unwrap();

            for processed in [first.image, retry] {
                assert!(
                    !processed.is_empty()
                        && processed.width().max(processed.height()) <= MAX_IMAGE_DIMENSION,
                    "{width}x{height} became {}x{}",
                    processed.width(),
                    processed.height(),
                );
            }
        }
    }

    #[test]
    fn transparent_backdrop_selection_matches_foreground_luminance() {
        // Fully opaque RGBA → None (no compositing needed).
        let opaque = vec![20, 20, 20, 255, 240, 240, 240, 255];
        assert_eq!(choose_backdrop_for_alpha(&opaque), None);

        // Dark text on transparent background → white backdrop.
        let dark_on_transparent = vec![
            0, 0, 0, 0, // transparent background
            0, 0, 0, 0, // transparent background
            15, 15, 20, 255, // dark foreground glyph
            10, 10, 10, 128, // semi-transparent dark anti-aliased edge (premultiplied)
        ];
        assert_eq!(
            choose_backdrop_for_alpha(&dark_on_transparent),
            Some([255, 255, 255])
        );

        // Light/white text on transparent background → black backdrop.
        let light_on_transparent = vec![
            0, 0, 0, 0, // transparent background
            250, 250, 250, 255, // white foreground glyph
            120, 120, 120, 128, // semi-transparent white edge (premultiplied ~240 straight)
        ];
        assert_eq!(
            choose_backdrop_for_alpha(&light_on_transparent),
            Some([0, 0, 0])
        );
    }

    #[test]
    fn preprocess_pads_and_upscales_tiny_image_while_leaving_normal_image_untouched() {
        // Tiny 100x20 image → padded + 2× Lanczos upscaled to (100+24)*2 x (20+24)*2 = 248x88.
        let tiny_px = vec![240u8; 100 * 20 * 4];
        let tiny = CapturedImage::from_rgba(100, 20, &tiny_px).unwrap();
        let prep = preprocess_for_ocr(&tiny).expect("preprocess tiny image");
        assert!(prep.was_upscaled);
        assert_eq!(prep.padding_px, DEFAULT_PADDING_PX);
        assert_eq!(prep.image.width(), 248);
        assert_eq!(prep.image.height(), 88);

        // Normal 960x240 Retina image → zero-copy passthrough (untouched).
        let normal_px = vec![255u8; 960 * 240 * 4];
        let normal = CapturedImage::from_rgba(960, 240, &normal_px)
            .unwrap()
            .with_backing_scale(Some(2.0));
        let prep_norm = preprocess_for_ocr(&normal).expect("preprocess normal image");
        assert!(!prep_norm.was_upscaled);
        assert_eq!(prep_norm.padding_px, 0);
        assert_eq!(prep_norm.image.width(), 960);
        assert_eq!(prep_norm.image.height(), 240);
    }
}
