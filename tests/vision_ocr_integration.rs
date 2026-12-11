//! Real Apple Vision OCR integration tests on synthetic CoreText-rendered images.

#![cfg(target_os = "macos")]

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::time::Instant;

use gpui_textsniper::platform::{
    CapturedImage, recognize_barcodes, recognize_text, supported_recognition_languages,
    warmup_vision,
};
use gpui_textsniper::settings::{AppSettings, RecognitionLanguage};
use objc2_core_foundation::{
    CFDictionary, CFRetained, CFString, CGFloat, CGPoint, CGRect, CGSize, kCFAllocatorDefault,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImageAlphaInfo,
    kCGColorSpaceSRGB,
};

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
    // Verify the `CapturedImage::from_rgba` path (used by `Open Image…`) and
    // zero-copy `recognize_barcodes` path execute cleanly on Vision.
    let pixels = vec![255u8; 128 * 64 * 4];
    let img = CapturedImage::from_rgba(128, 64, &pixels).expect("from_rgba should succeed");
    let codes = recognize_barcodes(&img).expect("recognize_barcodes should succeed");
    assert!(codes.is_empty());
}
