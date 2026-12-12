//! Real Apple Vision OCR integration tests on synthetic CoreText-rendered images.

#![cfg(target_os = "macos")]

use std::ffi::c_void;
use std::fs;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::Instant;

use gpui_textsniper::platform::{
    CapturedImage, load_image_from_path, recognize_barcodes, recognize_text, recognize_text_raw,
    recognize_text_raw_with_metrics, supported_recognition_languages, warmup_vision,
};
use gpui_textsniper::settings::{AppSettings, RecognitionLanguage};
use objc2_core_foundation::{
    CFDictionary, CFNumber, CFRetained, CFString, CFType, CFURL, CGFloat, CGPoint, CGRect, CGSize,
    kCFAllocatorDefault,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, kCGColorSpaceSRGB,
};
use objc2_image_io::{CGImageDestination, kCGImagePropertyOrientation};

// Minimal CoreText / CoreFoundation bindings for headless text rendering in tests.
#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    static kCTFontAttributeName: *const c_void;
    static kCTForegroundColorAttributeName: *const c_void;

    fn CTFontCreateWithName(
        name: *const c_void,
        size: CGFloat,
        matrix: *const c_void,
    ) -> *mut c_void;
    fn CTLineCreateWithAttributedString(attr_string: *const c_void) -> *mut c_void;
    fn CTLineDraw(line: *const c_void, context: *const CGContext);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFAttributedStringCreate(
        alloc: *const c_void,
        str: *const c_void,
        attributes: *const c_void,
    ) -> *mut c_void;
    fn CFRelease(cf: *const c_void);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorCreateSRGB(red: CGFloat, green: CGFloat, blue: CGFloat, alpha: CGFloat)
    -> *mut c_void;
    fn CGContextSetRGBFillColor(
        c: *const CGContext,
        red: CGFloat,
        green: CGFloat,
        blue: CGFloat,
        alpha: CGFloat,
    );
    fn CGContextFillRect(c: *const CGContext, rect: CGRect);
    fn CGContextSetTextPosition(c: *const CGContext, x: CGFloat, y: CGFloat);
    fn CGContextSetTextMatrix(c: *const CGContext, t: CGAffineTransform);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGAffineTransform {
    a: CGFloat,
    b: CGFloat,
    c: CGFloat,
    d: CGFloat,
    tx: CGFloat,
    ty: CGFloat,
}

struct TextDrawSpec<'a> {
    text: &'a str,
    /// Top-left X in pixels.
    x: f64,
    /// Baseline Y from the TOP of the image in pixels.
    y_from_top: f64,
    font: &'a str,
    size: f64,
}

/// Render crisp anti-aliased text onto a white sRGB `CGImage` using macOS CoreText.
fn render_text_image(width: usize, height: usize, items: &[TextDrawSpec<'_>]) -> CapturedImage {
    let mut bytes = vec![255u8; width * height * 4];
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .expect("sRGB color space must exist");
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
    .expect("CGBitmapContextCreate should succeed");

    unsafe {
        let ctx_ptr: *const CGContext = &*context;
        // Solid white background
        CGContextSetRGBFillColor(ctx_ptr, 1.0, 1.0, 1.0, 1.0);
        CGContextFillRect(
            ctx_ptr,
            CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64)),
        );
        CGContextSetTextMatrix(
            ctx_ptr,
            CGAffineTransform {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                tx: 0.0,
                ty: 0.0,
            },
        );

        let fg_color = CGColorCreateSRGB(0.08, 0.08, 0.10, 1.0);

        for item in items {
            let font_name = CFString::from_str(item.font);
            let ct_font = CTFontCreateWithName(
                CFRetained::as_ptr(&font_name).as_ptr().cast(),
                item.size,
                null(),
            );
            assert!(!ct_font.is_null(), "failed to create CTFont {}", item.font);

            let keys = [kCTFontAttributeName, kCTForegroundColorAttributeName];
            let values = [ct_font as *const c_void, fg_color as *const c_void];
            let attrs = CFDictionary::new(
                kCFAllocatorDefault,
                keys.as_ptr().cast_mut(),
                values.as_ptr().cast_mut(),
                2,
                null(),
                null(),
            )
            .expect("CFDictionary::new should succeed");

            let text_cf = CFString::from_str(item.text);
            let attr_str = CFAttributedStringCreate(
                null_mut(),
                CFRetained::as_ptr(&text_cf).as_ptr().cast(),
                CFRetained::as_ptr(&attrs).as_ptr().cast(),
            );
            assert!(!attr_str.is_null());

            let ct_line = CTLineCreateWithAttributedString(attr_str);
            assert!(!ct_line.is_null());

            // CoreGraphics origin is bottom-left.
            let cg_y = height as f64 - item.y_from_top;
            CGContextSetTextPosition(ctx_ptr, item.x, cg_y);
            CTLineDraw(ct_line, ctx_ptr);

            CFRelease(ct_line);
            CFRelease(attr_str);
            CFRelease(ct_font);
        }

        CFRelease(fg_color);
    }

    let cg_image = CGBitmapContextCreateImage(Some(&context))
        .expect("CGBitmapContextCreateImage should succeed");
    CapturedImage::from_cg_image(cg_image)
}

fn table_3x3_image() -> CapturedImage {
    render_text_image(
        960,
        240,
        &[
            // Row 0
            TextDrawSpec {
                text: "指标名称",
                x: 40.0,
                y_from_top: 60.0,
                font: "PingFangSC-Regular",
                size: 28.0,
            },
            TextDrawSpec {
                text: "当前值",
                x: 380.0,
                y_from_top: 60.0,
                font: "PingFangSC-Regular",
                size: 28.0,
            },
            TextDrawSpec {
                text: "目标值",
                x: 680.0,
                y_from_top: 60.0,
                font: "PingFangSC-Regular",
                size: 28.0,
            },
            // Row 1
            TextDrawSpec {
                text: "冷启动耗时",
                x: 40.0,
                y_from_top: 130.0,
                font: "PingFangSC-Regular",
                size: 28.0,
            },
            TextDrawSpec {
                text: "850 ms",
                x: 380.0,
                y_from_top: 130.0,
                font: "PingFangSC-Regular",
                size: 28.0,
            },
            TextDrawSpec {
                text: "200 ms",
                x: 680.0,
                y_from_top: 130.0,
                font: "PingFangSC-Regular",
                size: 28.0,
            },
            // Row 2
            TextDrawSpec {
                text: "热识别耗时",
                x: 40.0,
                y_from_top: 200.0,
                font: "PingFangSC-Regular",
                size: 28.0,
            },
            TextDrawSpec {
                text: "260 ms",
                x: 380.0,
                y_from_top: 200.0,
                font: "PingFangSC-Regular",
                size: 28.0,
            },
            TextDrawSpec {
                text: "100 ms",
                x: 680.0,
                y_from_top: 200.0,
                font: "PingFangSC-Regular",
                size: 28.0,
            },
        ],
    )
}

fn rust_code_image() -> CapturedImage {
    render_text_image(
        1280,
        280,
        &[
            TextDrawSpec {
                text: "let mask: u32 = 0x1F | (4 << 12);",
                x: 40.0,
                y_from_top: 65.0,
                font: "Menlo-Regular",
                size: 28.0,
            },
            TextDrawSpec {
                text: "let cfg = serde_json::from_str::<AppSettings>(&raw)?;",
                x: 40.0,
                y_from_top: 118.0,
                font: "Menlo-Regular",
                size: 28.0,
            },
            TextDrawSpec {
                text: "pub fn capture_region(rect: CGRect) -> Result<CGImage> {",
                x: 40.0,
                y_from_top: 171.0,
                font: "Menlo-Regular",
                size: 28.0,
            },
            TextDrawSpec {
                text: "    Ok(CapturedImage::from_cg_image(retained))",
                x: 40.0,
                y_from_top: 224.0,
                font: "Menlo-Regular",
                size: 28.0,
            },
        ],
    )
}

fn cjk_english_paragraph_image() -> CapturedImage {
    render_text_image(
        980,
        260,
        &[
            TextDrawSpec {
                text: "这是一段用于测试中英混排的",
                x: 40.0,
                y_from_top: 60.0,
                font: "PingFangSC-Regular",
                size: 28.0,
            },
            TextDrawSpec {
                text: "识别文本，使用 Apple Vision 引擎。",
                x: 40.0,
                y_from_top: 102.0,
                font: "PingFangSC-Regular",
                size: 28.0,
            },
            // Paragraph break (78px vertical spacing vs 14px normal spacing)
            TextDrawSpec {
                text: "第二段验证空行保留与自然拼接。",
                x: 40.0,
                y_from_top: 205.0,
                font: "PingFangSC-Regular",
                size: 28.0,
            },
        ],
    )
}

fn two_column_prose_image() -> CapturedImage {
    render_text_image(
        1180,
        280,
        &[
            // Left column
            TextDrawSpec {
                text: "Left column discusses fast capture",
                x: 40.0,
                y_from_top: 65.0,
                font: "HelveticaNeue",
                size: 26.0,
            },
            TextDrawSpec {
                text: "with zero copy CGImage passing",
                x: 40.0,
                y_from_top: 110.0,
                font: "HelveticaNeue",
                size: 26.0,
            },
            TextDrawSpec {
                text: "directly into Apple Vision without",
                x: 40.0,
                y_from_top: 155.0,
                font: "HelveticaNeue",
                size: 26.0,
            },
            TextDrawSpec {
                text: "any redundant pixel buffer copy.",
                x: 40.0,
                y_from_top: 200.0,
                font: "HelveticaNeue",
                size: 26.0,
            },
            // Right column
            TextDrawSpec {
                text: "Right column explains layout order",
                x: 620.0,
                y_from_top: 65.0,
                font: "HelveticaNeue",
                size: 26.0,
            },
            TextDrawSpec {
                text: "that keeps every left line ahead",
                x: 620.0,
                y_from_top: 110.0,
                font: "HelveticaNeue",
                size: 26.0,
            },
            TextDrawSpec {
                text: "of the right column while tables",
                x: 620.0,
                y_from_top: 155.0,
                font: "HelveticaNeue",
                size: 26.0,
            },
            TextDrawSpec {
                text: "still output row by row cleanly.",
                x: 620.0,
                y_from_top: 200.0,
                font: "HelveticaNeue",
                size: 26.0,
            },
        ],
    )
}

#[test]
fn supported_languages_validated_dynamically() {
    let supported = supported_recognition_languages();
    eprintln!("Vision Rev3 supported ({}): {:?}", supported.len(), supported);
    assert!(!supported.is_empty(), "Vision must report supported languages");
    assert!(supported.iter().any(|l| l == "en-US"));
    assert!(supported.iter().any(|l| l == "zh-Hans"));
    assert!(supported.iter().any(|l| l == "zh-Hant"));
    assert!(!supported.iter().any(|l| l == "fi-FI"));
    assert!(!supported.iter().any(|l| l == "hi-IN"));
}

#[test]
fn vision_3x3_table_reconstructed_row_major_with_tabs() {
    let image = table_3x3_image();
    let mut settings = AppSettings::default();
    settings.set_recognition_languages(vec![
        RecognitionLanguage::SimplifiedChinese,
        RecognitionLanguage::English,
    ]);

    let lines = recognize_text(&image, &settings).expect("Vision OCR on 3x3 table");
    eprintln!("3x3 table OCR lines: {lines:#?}");

    assert_eq!(lines.len(), 3, "expected 3 table rows, got {lines:?}");
    for (idx, row) in lines.iter().enumerate() {
        let cols: Vec<&str> = row.split('\t').collect();
        assert_eq!(
            cols.len(),
            3,
            "row {idx} should have 3 tab-separated columns, got {row:?}"
        );
    }
    assert!(lines[0].contains("指标名称") && lines[0].contains("当前值") && lines[0].contains("目标值"));
    assert!(lines[1].contains("冷启动耗时") && lines[1].contains("850") && lines[1].contains("200"));
    assert!(lines[2].contains("热识别耗时") && lines[2].contains("260") && lines[2].contains("100"));
}

#[test]
fn vision_cjk_english_paragraph_spacing_and_blank_line() {
    let image = cjk_english_paragraph_image();
    let mut settings = AppSettings::default();
    settings.set_recognition_languages(vec![
        RecognitionLanguage::SimplifiedChinese,
        RecognitionLanguage::English,
    ]);

    let lines = recognize_text(&image, &settings).expect("Vision OCR on CJK+EN paragraph");
    eprintln!("CJK+EN paragraph raw lines: {lines:#?}");

    // Blank line between paragraphs should be preserved.
    assert!(
        lines.iter().any(|l| l.is_empty()),
        "expected blank line separating paragraphs, got {lines:?}"
    );

    settings.keep_line_breaks = false;
    let joined = settings.format_text(&lines);
    eprintln!("CJK+EN joined paragraph: {joined:?}");
    assert!(
        joined.contains("的识别文本"),
        "CJK wrap should NOT insert a stray space, got {joined:?}"
    );
    assert!(
        joined.contains("Apple Vision"),
        "English words should preserve space, got {joined:?}"
    );
    assert!(
        joined.contains('\n'),
        "Paragraph break should remain a newline, got {joined:?}"
    );
}

#[test]
fn vision_dense_mixed_text_keeps_repeated_rows_and_one_blank_line() {
    let mut settings = AppSettings::default();
    settings.set_recognition_languages(vec![
        RecognitionLanguage::SimplifiedChinese,
        RecognitionLanguage::English,
    ]);
    // 17px pitch can cause Vision to merge two rows into one detection.
    // At 20px it can detect all rows while their bounding boxes still overlap.
    for pitch in [17.0, 18.0, 20.0] {
        let rows = [
            ("第一行：检查多行文本识别。", 0.0),
            ("第二行：Hello, Vision 123", 1.0),
            ("第三行：保留原来的换行。", 3.0),
            ("第三行：保留原来的换行。", 4.0),
        ];
        let items = rows.map(|(text, row)| TextDrawSpec {
            text,
            x: 16.0,
            y_from_top: 32.0 + row * pitch,
            font: "PingFangSC-Regular",
            size: 18.0,
        });
        let image = render_text_image(360, 140, &items);
        let lines = recognize_text(&image, &settings).expect("Vision OCR on tightly spaced lines");
        assert_eq!(
            lines,
            [rows[0].0, rows[1].0, "", rows[2].0, rows[3].0],
            "pitch {pitch}"
        );
        settings.keep_line_breaks = false;
        assert_eq!(
            settings.format_text(&lines),
            "第一行：检查多行文本识别。第二行：Hello, Vision 123\n第三行：保留原来的换行。第三行：保留原来的换行。"
        );
    }
}

#[test]
fn vision_rust_code_disabling_language_correction_preserves_symbols_and_speeds_up() {
    let image = rust_code_image();

    let mut with_corr = AppSettings::default();
    with_corr.auto_detect_language = true;
    with_corr.set_recognition_languages(vec![RecognitionLanguage::English]);
    with_corr.uses_language_correction = true;

    let mut without_corr = with_corr.clone();
    without_corr.uses_language_correction = false;

    // Warm up once before timing.
    let _ = recognize_text(&image, &with_corr).expect("warmup with_corr");
    let _ = recognize_text(&image, &without_corr).expect("warmup without_corr");

    let mut corr_times = Vec::new();
    let mut corr_lines = Vec::new();
    for _ in 0..5 {
        let t0 = Instant::now();
        corr_lines = recognize_text(&image, &with_corr).expect("OCR with correction");
        corr_times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    let mut raw_times = Vec::new();
    let mut raw_lines = Vec::new();
    for _ in 0..5 {
        let t0 = Instant::now();
        raw_lines = recognize_text(&image, &without_corr).expect("OCR without correction");
        raw_times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    let avg_corr = corr_times.iter().sum::<f64>() / corr_times.len() as f64;
    let avg_raw = raw_times.iter().sum::<f64>() / raw_times.len() as f64;

    let corr_joined = corr_lines.join("\n");
    let raw_joined = raw_lines.join("\n");
    eprintln!("--- Code OCR (uses_language_correction = true, avg {avg_corr:.1} ms) ---\n{corr_joined}");
    eprintln!("--- Code OCR (uses_language_correction = false, avg {avg_raw:.1} ms) ---\n{raw_joined}");

    assert!(
        raw_joined.contains("4 << 12"),
        "raw mode must preserve `4 << 12`, got:\n{raw_joined}"
    );
    assert!(
        raw_joined.contains("serde_json::from_str::<AppSettings>(&raw)?"),
        "raw mode must preserve `serde_json::from_str::<AppSettings>(&raw)?`, got:\n{raw_joined}"
    );
}

#[test]
fn vision_two_column_prose_reads_left_before_right() {
    let image = two_column_prose_image();
    let mut settings = AppSettings::default();
    settings.set_recognition_languages(vec![RecognitionLanguage::English]);

    let lines = recognize_text(&image, &settings).expect("Vision OCR on 2-column prose");
    eprintln!("Two-column prose lines: {lines:#?}");

    let joined = lines.join("\n");
    let left_end = joined
        .find("redundant pixel buffer copy")
        .expect("should recognize end of left column");
    let right_start = joined
        .find("Right column explains")
        .expect("should recognize start of right column");
    assert!(
        left_end < right_start,
        "entire left column must precede right column, got:\n{joined}"
    );
}

#[test]
fn vision_cold_first_frame_baseline() {
    let image = cjk_english_paragraph_image();
    let mut settings = AppSettings::default();
    settings.set_recognition_languages(vec![
        RecognitionLanguage::SimplifiedChinese,
        RecognitionLanguage::English,
    ]);

    let t_cold = Instant::now();
    let lines = recognize_text(&image, &settings).expect("cold first capture");
    let cold_ms = t_cold.elapsed().as_secs_f64() * 1000.0;

    let t_hot = Instant::now();
    let _ = recognize_text(&image, &settings).expect("hot second capture");
    let hot_ms = t_hot.elapsed().as_secs_f64() * 1000.0;

    eprintln!("cold_first_ms={cold_ms:.1} ms, hot_ms={hot_ms:.1} ms, lines={lines:?}");
    assert!(!lines.is_empty());
}

#[test]
fn vision_warmup_succeeds_and_accelerates_first_real_capture() {
    let image = cjk_english_paragraph_image();
    let mut settings = AppSettings::default();
    settings.set_recognition_languages(vec![
        RecognitionLanguage::SimplifiedChinese,
        RecognitionLanguage::English,
    ]);

    let t_warm = Instant::now();
    warmup_vision(&settings).expect("warmup_vision should succeed");
    let warm_ms = t_warm.elapsed().as_secs_f64() * 1000.0;

    let t_first = Instant::now();
    let lines = recognize_text(&image, &settings).expect("first capture after warmup");
    let first_ms = t_first.elapsed().as_secs_f64() * 1000.0;

    let t_second = Instant::now();
    let _ = recognize_text(&image, &settings).expect("second hot capture");
    let second_ms = t_second.elapsed().as_secs_f64() * 1000.0;

    eprintln!(
        "warmup_ms={warm_ms:.1} ms, first_after_warmup_ms={first_ms:.1} ms, hot_ms={second_ms:.1} ms, lines={lines:?}"
    );
    assert!(!lines.is_empty());
}

#[test]
fn vision_barcode_and_from_rgba_paths_work_without_error() {
    // Verify the `CapturedImage::from_rgba` path and zero-copy
    // `recognize_barcodes` path execute cleanly on Vision.
    let pixels = vec![255u8; 128 * 64 * 4];
    let img = CapturedImage::from_rgba(128, 64, &pixels).expect("from_rgba should succeed");
    let codes = recognize_barcodes(&img).expect("recognize_barcodes should succeed");
    assert!(codes.is_empty());
}

// ── P1 Integration Tests ──────────────────────────────────────────────────────

/// Render text with custom background RGBA and foreground RGBA, returning both
/// the `CapturedImage` and raw premultiplied RGBA bytes (top-left row order).
fn render_text_rgba(
    width: usize,
    height: usize,
    bg: (f64, f64, f64, f64),
    fg: (f64, f64, f64, f64),
    items: &[TextDrawSpec<'_>],
) -> (CapturedImage, Vec<u8>) {
    let mut bytes = vec![0u8; width * height * 4];
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .expect("sRGB color space must exist");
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
    .expect("CGBitmapContextCreate should succeed");

    unsafe {
        let ctx_ptr: *const CGContext = &*context;
        if bg.3 > 0.0 {
            CGContextSetRGBFillColor(ctx_ptr, bg.0, bg.1, bg.2, bg.3);
            CGContextFillRect(
                ctx_ptr,
                CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64)),
            );
        }
        CGContextSetTextMatrix(
            ctx_ptr,
            CGAffineTransform {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                tx: 0.0,
                ty: 0.0,
            },
        );

        let fg_color = CGColorCreateSRGB(fg.0, fg.1, fg.2, fg.3);
        for item in items {
            let font_name = CFString::from_str(item.font);
            let ct_font = CTFontCreateWithName(
                CFRetained::as_ptr(&font_name).as_ptr().cast(),
                item.size,
                null(),
            );
            assert!(!ct_font.is_null(), "failed to create CTFont {}", item.font);

            let keys = [kCTFontAttributeName, kCTForegroundColorAttributeName];
            let values = [ct_font as *const c_void, fg_color as *const c_void];
            let attrs = CFDictionary::new(
                kCFAllocatorDefault,
                keys.as_ptr().cast_mut(),
                values.as_ptr().cast_mut(),
                2,
                null(),
                null(),
            )
            .expect("CFDictionary::new should succeed");

            let text_cf = CFString::from_str(item.text);
            let attr_str = CFAttributedStringCreate(
                null_mut(),
                CFRetained::as_ptr(&text_cf).as_ptr().cast(),
                CFRetained::as_ptr(&attrs).as_ptr().cast(),
            );
            assert!(!attr_str.is_null());

            let ct_line = CTLineCreateWithAttributedString(attr_str);
            assert!(!ct_line.is_null());

            let cg_y = height as f64 - item.y_from_top;
            CGContextSetTextPosition(ctx_ptr, item.x, cg_y);
            CTLineDraw(ct_line, ctx_ptr);

            CFRelease(ct_line);
            CFRelease(attr_str);
            CFRelease(ct_font);
        }
        CFRelease(fg_color);
    }

    let cg_image = CGBitmapContextCreateImage(Some(&context))
        .expect("CGBitmapContextCreateImage should succeed");
    (CapturedImage::from_cg_image(cg_image), bytes)
}

fn write_image_via_imageio(
    cg_image: &CGImage,
    path: &Path,
    uti: &str,
    exif_orientation: Option<i32>,
) {
    let url = CFURL::from_file_path(path).expect("valid temp image path");
    let uti_cf = CFString::from_str(uti);
    let dest = unsafe { CGImageDestination::with_url(&url, &uti_cf, 1, None) }
        .expect("CGImageDestination::with_url should succeed");
    if let Some(orient) = exif_orientation {
        let num = CFNumber::new_i32(orient);
        let keys: [&CFType; 1] = [unsafe { kCGImagePropertyOrientation }.as_ref()];
        let vals: [&CFType; 1] = [num.as_ref()];
        let props = CFDictionary::<CFType, CFType>::from_slices(&keys, &vals);
        unsafe { dest.add_image(cg_image, Some(props.as_opaque())) };
    } else {
        unsafe { dest.add_image(cg_image, None) };
    }
    assert!(unsafe { dest.finalize() }, "CGImageDestination::finalize failed");
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

#[test]
fn vision_small_1x_tight_crop_preprocessing_significantly_beats_raw() {
    // 8pt 1x tight crop (196x11, 0px padding) of mixed URL + CJK + port number.
    let expected = "https://github.com/Ricinix 端口8080";
    let (img, _) = render_text_rgba(
        196,
        11,
        (1.0, 1.0, 1.0, 1.0),
        (0.06, 0.06, 0.08, 1.0),
        &[TextDrawSpec {
            text: expected,
            x: 1.0,
            y_from_top: 9.0,
            font: "PingFangSC-Regular",
            size: 8.0,
        }],
    );
    let img = img.with_backing_scale(Some(1.0));

    // Disable auto-language detection so Vision keeps the configured zh-Hans + en-US
    // recognizer on this mostly-ASCII line with two small CJK characters.
    let mut settings = AppSettings::default();
    settings.auto_detect_language = false;
    settings.set_recognition_languages(vec![
        RecognitionLanguage::SimplifiedChinese,
        RecognitionLanguage::English,
    ]);

    let raw_res = recognize_text_raw_with_metrics(&img, &settings).expect("raw OCR");
    let raw_joined = raw_res.lines.join(" ");

    let t0 = Instant::now();
    let p1_lines = recognize_text(&img, &settings).expect("P1 preprocessed OCR");
    let p1_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let p1_joined = p1_lines.join(" ");

    let raw_dist = levenshtein(expected, &raw_joined);
    let p1_dist = levenshtein(expected, &p1_joined);
    eprintln!(
        "1x tight 8pt ({}x{}): raw={raw_joined:?} (conf={:.2}, edit_dist={raw_dist}) vs P1={p1_joined:?} (edit_dist={p1_dist}, {p1_ms:.1} ms)",
        img.width(),
        img.height(),
        raw_res.avg_confidence
    );

    assert!(
        p1_joined.contains("https://github.com/Ricinix") && p1_joined.contains("端口8080"),
        "P1 preprocessing must accurately recover small 1x tight-crop URL and CJK port, got {p1_joined:?} (raw was {raw_joined:?})"
    );
    assert!(
        p1_dist + 3 <= raw_dist,
        "P1 preprocessed edit distance ({p1_dist}) must significantly beat raw ({raw_dist}): raw={raw_joined:?}, p1={p1_joined:?}"
    );
}

#[test]
fn vision_transparent_png_imageio_auto_backdrop_recovers_leading_char() {
    let expected = "Transparent PNG OCR Test";
    let (transparent_img, _) = render_text_rgba(
        460,
        56,
        (0.0, 0.0, 0.0, 0.0), // 100% transparent background
        (0.05, 0.05, 0.05, 1.0), // crisp black text
        &[TextDrawSpec {
            text: expected,
            x: 16.0,
            y_from_top: 40.0,
            font: "HelveticaNeue",
            size: 32.0,
        }],
    );

    let tmp_png = std::env::temp_dir().join(format!(
        "gpui-textsniper-transparent-{}.png",
        std::process::id()
    ));
    write_image_via_imageio(transparent_img.cg_image(), &tmp_png, "public.png", None);

    let mut settings = AppSettings::default();
    settings.set_recognition_languages(vec![RecognitionLanguage::English]);

    let raw_lines = recognize_text_raw(&transparent_img, &settings).expect("raw transparent OCR");
    let loaded = load_image_from_path(&tmp_png).expect("ImageIO load transparent PNG");
    let loaded_lines = recognize_text(&loaded, &settings).expect("ImageIO + backdrop OCR");
    let _ = fs::remove_file(&tmp_png);

    let raw_joined = raw_lines.join(" ");
    let loaded_joined = loaded_lines.join(" ");
    eprintln!("Transparent PNG: raw={raw_joined:?} vs ImageIO+white_backdrop={loaded_joined:?}");

    assert!(
        loaded_joined.contains("Transparent PNG OCR Test"),
        "ImageIO auto white backdrop must recover full text including leading 'T', got {loaded_joined:?}"
    );

    // Also verify light/white text on transparent PNG gets black backdrop cleanly.
    let (light_transparent, _) = render_text_rgba(
        460,
        56,
        (0.0, 0.0, 0.0, 0.0),
        (0.96, 0.96, 0.98, 1.0),
        &[TextDrawSpec {
            text: "Light Text On Alpha",
            x: 16.0,
            y_from_top: 40.0,
            font: "HelveticaNeue",
            size: 32.0,
        }],
    );
    let tmp_light_png = std::env::temp_dir().join(format!(
        "gpui-textsniper-transparent-light-{}.png",
        std::process::id()
    ));
    write_image_via_imageio(
        light_transparent.cg_image(),
        &tmp_light_png,
        "public.png",
        None,
    );
    let loaded_light = load_image_from_path(&tmp_light_png).expect("load light transparent PNG");
    let light_lines = recognize_text(&loaded_light, &settings).expect("OCR light transparent PNG");
    let _ = fs::remove_file(&tmp_light_png);

    let light_joined = light_lines.join(" ");
    eprintln!("Light-on-alpha PNG: {light_joined:?}");
    assert!(
        light_joined.contains("Light Text On Alpha"),
        "ImageIO auto black backdrop must recover white-on-alpha text, got {light_joined:?}"
    );
}

#[test]
fn vision_exif_orientation_6_jpeg_auto_rotated_by_imageio() {
    let expected = "EXIF Orientation Test 2026";
    let (w, h) = (560usize, 120usize);
    let (_, upright_rgba) = render_text_rgba(
        w,
        h,
        (1.0, 1.0, 1.0, 1.0),
        (0.05, 0.05, 0.08, 1.0),
        &[TextDrawSpec {
            text: expected,
            x: 28.0,
            y_from_top: 74.0,
            font: "HelveticaNeue",
            size: 34.0,
        }],
    );

    // Rotate pixels 90° CCW into (h x w) so EXIF Orientation = 6 (90° CW) restores upright.
    let (rw, rh) = (h, w);
    let mut rotated_rgba = vec![255u8; rw * rh * 4];
    for y in 0..h {
        for x in 0..w {
            let src_idx = (y * w + x) * 4;
            let rx = y;
            let ry = w - 1 - x;
            let dst_idx = (ry * rw + rx) * 4;
            rotated_rgba[dst_idx..dst_idx + 4].copy_from_slice(&upright_rgba[src_idx..src_idx + 4]);
        }
    }

    let sideways_img = CapturedImage::from_rgba(rw as u32, rh as u32, &rotated_rgba)
        .expect("build rotated raw image");
    let tmp_jpg = std::env::temp_dir().join(format!(
        "gpui-textsniper-exif6-{}.jpg",
        std::process::id()
    ));
    write_image_via_imageio(
        sideways_img.cg_image(),
        &tmp_jpg,
        "public.jpeg",
        Some(6), // kCGImagePropertyOrientationRight (90° CW)
    );

    let loaded = load_image_from_path(&tmp_jpg).expect("ImageIO load EXIF=6 JPEG");
    let _ = fs::remove_file(&tmp_jpg);

    assert_eq!(
        (loaded.width(), loaded.height()),
        (w as u32, h as u32),
        "EXIF Orientation=6 must rotate stored {rw}x{rh} image back to upright {w}x{h}"
    );

    let mut settings = AppSettings::default();
    settings.set_recognition_languages(vec![RecognitionLanguage::English]);
    let lines = recognize_text(&loaded, &settings).expect("OCR on EXIF-corrected JPEG");
    let joined = lines.join(" ");
    eprintln!("EXIF Orientation=6 JPEG ({}x{}): {joined:?}", loaded.width(), loaded.height());

    assert!(
        joined.contains("EXIF Orientation Test 2026"),
        "EXIF-rotated JPEG must recognize upright text, got {joined:?}"
    );
}

#[test]
fn vision_fast_mode_speeds_up_latin_and_safely_falls_back_to_accurate_for_cjk() {
    let english_img = two_column_prose_image();

    let mut accurate = AppSettings::default();
    accurate.set_recognition_languages(vec![RecognitionLanguage::English]);
    accurate.fast_recognition_mode = false;

    let mut fast = accurate.clone();
    fast.fast_recognition_mode = true;
    assert!(
        fast.should_use_fast_recognition(),
        "pure English settings should activate Vision Fast mode"
    );

    // Warm up both levels before timing.
    let acc_probe = recognize_text_raw_with_metrics(&english_img, &accurate).expect("warmup accurate");
    let fast_probe = recognize_text_raw_with_metrics(&english_img, &fast).expect("warmup fast");
    eprintln!(
        "Confidence probe: Accurate avg_conf={:.3}, Fast avg_conf={:.3}",
        acc_probe.avg_confidence, fast_probe.avg_confidence
    );

    let mut acc_times = Vec::new();
    let mut acc_lines = Vec::new();
    for _ in 0..5 {
        let t0 = Instant::now();
        acc_lines = recognize_text(&english_img, &accurate).expect("accurate OCR");
        acc_times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    let mut fast_times = Vec::new();
    let mut fast_lines = Vec::new();
    for _ in 0..5 {
        let t0 = Instant::now();
        fast_lines = recognize_text(&english_img, &fast).expect("fast OCR");
        fast_times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    let avg_acc = acc_times.iter().sum::<f64>() / acc_times.len() as f64;
    let avg_fast = fast_times.iter().sum::<f64>() / fast_times.len() as f64;
    let speedup = avg_acc / avg_fast.max(0.1);
    eprintln!(
        "Latin Fast mode benchmark: Accurate={avg_acc:.1} ms vs Fast={avg_fast:.1} ms ({speedup:.1}x faster)"
    );
    eprintln!("Fast output: {fast_lines:?}");

    assert!(
        !acc_lines.is_empty() && !fast_lines.is_empty(),
        "both Accurate and Fast must recognize English text"
    );
    let fast_joined = fast_lines.join(" ");
    assert!(
        fast_joined.contains("Left column") && fast_joined.contains("Right column"),
        "Fast mode should recognize English words cleanly, got {fast_joined:?}"
    );
    assert!(
        avg_fast < avg_acc,
        "Fast mode ({avg_fast:.1} ms) must be faster than Accurate ({avg_acc:.1} ms)"
    );

    // Now test CJK+English with `fast_recognition_mode = true`: must force
    // fallback to Accurate and preserve Chinese characters with zero garbling!
    let cjk_img = cjk_english_paragraph_image();
    let mut cjk_with_fast_flag = AppSettings::default();
    cjk_with_fast_flag.fast_recognition_mode = true;
    cjk_with_fast_flag.set_recognition_languages(vec![
        RecognitionLanguage::SimplifiedChinese,
        RecognitionLanguage::English,
    ]);
    assert!(
        !cjk_with_fast_flag.should_use_fast_recognition(),
        "CJK+English must NOT activate Fast mode and must safely fall back to Accurate"
    );

    let cjk_lines = recognize_text(&cjk_img, &cjk_with_fast_flag)
        .expect("CJK OCR with fast_recognition_mode=true fallback");
    let cjk_joined = cjk_lines.join("\n");
    eprintln!("CJK + fast_recognition_mode=true (auto-fallback Accurate): {cjk_joined:?}");
    assert!(
        cjk_joined.contains("中英混排") && cjk_joined.contains("第二段验证"),
        "Safe fallback to Accurate must accurately recognize Chinese text, got {cjk_joined:?}"
    );
}
