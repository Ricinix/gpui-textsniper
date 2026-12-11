//! Settings window built with GPUI.

use gpui::{
    AbsoluteLength, App, AppContext, Bounds, Context, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    WindowBounds, WindowKind, WindowOptions, div, prelude::FluentBuilder, px, rgb, size,
};

use crate::app::{AppHandle, mutate_settings, rebind_hotkeys_from_settings};
use crate::platform;
use crate::settings::RecognitionLanguage;

/// Placeholder type retained for API symmetry with HUD requests.
pub struct HudRequest;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    General,
    Recognition,
    Shortcuts,
    About,
}

pub struct SettingsView {
    page: Page,
}

impl SettingsView {
    pub fn new() -> Self {
        Self {
            page: Page::General,
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let handle = cx.global::<AppHandle>().clone();
        let settings = handle.0.lock().unwrap().settings.clone();
        let page = self.page;

        div()
            .flex()
            .size_full()
            .bg(rgb(0xf4f4f5))
            .text_color(rgb(0x18181b))
            .font_family(".SystemUIFont")
            .child(sidebar(page, cx))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .p_6()
                    .gap_4()
                    .overflow_y_scroll()
                    .children(match page {
                        Page::General => general_page(&settings, cx),
                        Page::Recognition => recognition_page(&settings, cx),
                        Page::Shortcuts => shortcuts_page(&settings, cx),
                        Page::About => about_page(),
                    }),
            )
    }
}

fn sidebar(page: Page, cx: &mut Context<SettingsView>) -> impl IntoElement {
    let items = [
        (Page::General, "General"),
        (Page::Recognition, "Recognition"),
        (Page::Shortcuts, "Shortcuts"),
        (Page::About, "About"),
    ];
    div()
        .w(px(180.))
        .h_full()
        .bg(rgb(0xe4e4e7))
        .p_3()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .px_2()
                .py_2()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(0x52525b))
                .child("Settings"),
        )
        .children(items.into_iter().map(|(p, label)| {
            let active = page == p;
            div()
                .id(SharedString::from(label))
                .px_3()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .when(active, |el| el.bg(rgb(0xffffff)))
                .hover(|el| el.bg(rgb(0xf4f4f5)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.page = p;
                    cx.notify();
                }))
        }))
}

fn general_page(
    settings: &crate::settings::AppSettings,
    cx: &mut Context<SettingsView>,
) -> Vec<gpui::AnyElement> {
    vec![
        heading("General").into_any_element(),
        toggle_row(
            "Keep Line Breaks",
            "Preserve line breaks from the selection. Off joins lines into a paragraph.",
            settings.keep_line_breaks,
            cx,
            |s| s.keep_line_breaks = !s.keep_line_breaks,
        ),
        toggle_row(
            "Additive Clipboard",
            "Append each capture to the clipboard until you clear it.",
            settings.additive_clipboard,
            cx,
            |s| s.additive_clipboard = !s.additive_clipboard,
        ),
        toggle_row(
            "Clear Additive on Clipboard Change",
            "Clear the additive buffer when the clipboard changes (e.g. after paste).",
            settings.clear_additive_on_paste,
            cx,
            |s| s.clear_additive_on_paste = !s.clear_additive_on_paste,
        ),
        toggle_row(
            "Text to Speech",
            "Speak recognized text with the system voice.",
            settings.text_to_speech,
            cx,
            |s| s.text_to_speech = !s.text_to_speech,
        ),
        toggle_row(
            "Play Sound",
            "Play a short confirmation sound after a successful capture.",
            settings.play_sound,
            cx,
            |s| s.play_sound = !s.play_sound,
        ),
        toggle_row(
            "Show Notification",
            "Show a brief “Copied to Clipboard” HUD.",
            settings.show_notification,
            cx,
            |s| s.show_notification = !s.show_notification,
        ),
        toggle_row(
            "Automatically Open Links",
            "Open http(s) URLs found in text or QR payloads.",
            settings.auto_open_links,
            cx,
            |s| s.auto_open_links = !s.auto_open_links,
        ),
        toggle_row(
            "Launch at Login",
            "Start GPUI TextSniper when you log in.",
            settings.launch_at_login,
            cx,
            |s| {
                s.launch_at_login = !s.launch_at_login;
            },
        ),
        rate_row(settings.speech_rate, cx),
        permission_row(cx),
    ]
}

fn recognition_page(
    settings: &crate::settings::AppSettings,
    cx: &mut Context<SettingsView>,
) -> Vec<gpui::AnyElement> {
    let mut els = vec![
        heading("Recognition").into_any_element(),
        toggle_row(
            "Automatically Detect Language",
            "Let Vision pick languages (macOS Ventura+). Disable to force the primary language.",
            settings.auto_detect_language,
            cx,
            |s| s.auto_detect_language = !s.auto_detect_language,
        ),
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(label("Primary Language"))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(0x71717a))
                    .child(settings.recognition_language.label().to_string()),
            )
            .into_any_element(),
    ];

    for lang in RecognitionLanguage::ALL {
        let selected = settings.recognition_language == *lang;
        let lang = *lang;
        els.push(
            div()
                .id(SharedString::from(lang.label()))
                .flex()
                .items_center()
                .justify_between()
                .px_3()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |el| el.bg(rgb(0xdbeafe)))
                .hover(|el| el.bg(rgb(0xe4e4e7)))
                .child(lang.label())
                .on_click(cx.listener(move |_, _, _, cx| {
                    let handle = cx.global::<AppHandle>().clone();
                    mutate_settings(&handle, |s| s.recognition_language = lang);
                    cx.notify();
                }))
                .into_any_element(),
        );
    }
    els
}

fn shortcuts_page(
    settings: &crate::settings::AppSettings,
    _cx: &mut Context<SettingsView>,
) -> Vec<gpui::AnyElement> {
    vec![
        heading("Shortcuts").into_any_element(),
        div()
            .text_sm()
            .text_color(rgb(0x52525b))
            .child(
                "Edit shortcuts by changing settings.toml, or use the defaults below. Carbon hotkeys do not require Accessibility permission.",
            )
            .into_any_element(),
        shortcut_row("Capture Text", &settings.hotkeys.capture_text.display()),
        shortcut_row(
            "Capture with Line Breaks",
            &optional_hotkey(&settings.hotkeys.capture_with_line_breaks),
        ),
        shortcut_row(
            "Capture without Line Breaks",
            &optional_hotkey(&settings.hotkeys.capture_without_line_breaks),
        ),
        shortcut_row(
            "Capture Previous Selection",
            &optional_hotkey(&settings.hotkeys.capture_previous),
        ),
        shortcut_row(
            "Capture QR / Barcode",
            &optional_hotkey(&settings.hotkeys.capture_qr),
        ),
        shortcut_row(
            "Capture with Speech",
            &optional_hotkey(&settings.hotkeys.capture_with_speech),
        ),
        shortcut_row(
            "Toggle Additive Clipboard",
            &optional_hotkey(&settings.hotkeys.toggle_additive),
        ),
        shortcut_row(
            "Clear Additive Clipboard",
            &optional_hotkey(&settings.hotkeys.clear_additive),
        ),
        shortcut_row(
            "Stop Speaking",
            &optional_hotkey(&settings.hotkeys.stop_speaking),
        ),
        div()
            .mt_2()
            .text_xs()
            .text_color(rgb(0x71717a))
            .child(format!(
                "Config file: {}",
                crate::settings::AppSettings::config_path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| "(unknown)".into())
            ))
            .into_any_element(),
    ]
}

fn about_page() -> Vec<gpui::AnyElement> {
    vec![
        heading("About").into_any_element(),
        div()
            .text_lg()
            .font_weight(gpui::FontWeight::BOLD)
            .child("GPUI TextSniper")
            .into_any_element(),
        div()
            .text_sm()
            .text_color(rgb(0x52525b))
            .child("A macOS-only, open-source OCR menu bar app inspired by TextSniper.")
            .into_any_element(),
        div()
            .text_sm()
            .child("Built with Rust, GPUI, ScreenCaptureKit, and Vision.")
            .into_any_element(),
        div()
            .text_sm()
            .text_color(rgb(0x71717a))
            .child("License: MIT")
            .into_any_element(),
    ]
}

fn heading(title: &str) -> impl IntoElement {
    div()
        .text_xl()
        .font_weight(gpui::FontWeight::BOLD)
        .child(title.to_string())
}

fn label(title: &str) -> impl IntoElement {
    div()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(title.to_string())
}

fn toggle_row(
    title: &str,
    subtitle: &str,
    on: bool,
    cx: &mut Context<SettingsView>,
    update: impl Fn(&mut crate::settings::AppSettings) + 'static + Clone,
) -> gpui::AnyElement {
    let title_s = title.to_string();
    div()
        .id(SharedString::from(title_s.clone()))
        .flex()
        .items_start()
        .justify_between()
        .gap_4()
        .px_3()
        .py_3()
        .rounded_lg()
        .bg(rgb(0xffffff))
        .cursor_pointer()
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().font_weight(gpui::FontWeight::MEDIUM).child(title_s))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(0x71717a))
                        .child(subtitle.to_string()),
                ),
        )
        .child(
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(if on { rgb(0x2563eb) } else { rgb(0xd4d4d8) })
                .text_color(if on { rgb(0xffffff) } else { rgb(0x3f3f46) })
                .text_xs()
                .child(if on { "ON" } else { "OFF" }),
        )
        .on_click(cx.listener(move |_, _, _, cx| {
            let handle = cx.global::<AppHandle>().clone();
            mutate_settings(&handle, |s| update(s));
            // Keep hotkeys in sync if settings file bindings change later.
            rebind_hotkeys_from_settings(cx);
            cx.notify();
        }))
        .into_any_element()
}

fn rate_row(rate: f32, cx: &mut Context<SettingsView>) -> gpui::AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .px_3()
        .py_3()
        .rounded_lg()
        .bg(rgb(0xffffff))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child("Speech Rate"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(0x71717a))
                        .child(format!("{:.0}%", rate * 100.0)),
                ),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(step_btn("−", cx, |s| {
                    s.speech_rate = (s.speech_rate - 0.1).clamp(0.0, 1.0);
                }))
                .child(step_btn("+", cx, |s| {
                    s.speech_rate = (s.speech_rate + 0.1).clamp(0.0, 1.0);
                })),
        )
        .into_any_element()
}

fn step_btn(
    label: &'static str,
    cx: &mut Context<SettingsView>,
    update: impl Fn(&mut crate::settings::AppSettings) + 'static,
) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("rate-{label}")))
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(0xe4e4e7))
        .cursor_pointer()
        .child(label)
        .on_click(cx.listener(move |_, _, _, cx| {
            let handle = cx.global::<AppHandle>().clone();
            mutate_settings(&handle, |s| update(s));
            cx.notify();
        }))
}

fn permission_row(cx: &mut Context<SettingsView>) -> gpui::AnyElement {
    let granted = platform::has_screen_recording();
    div()
        .flex()
        .items_center()
        .justify_between()
        .px_3()
        .py_3()
        .rounded_lg()
        .bg(rgb(0xffffff))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child("Screen Recording"),
                )
                .child(div().text_sm().text_color(rgb(0x71717a)).child(if granted {
                    "Permission granted"
                } else {
                    "Required to capture the screen"
                })),
        )
        .child(
            div()
                .id("open-perm")
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(0x2563eb))
                .text_color(rgb(0xffffff))
                .cursor_pointer()
                .child(if granted { "Open Settings" } else { "Grant…" })
                .on_click(cx.listener(|_, _, _, _cx| {
                    if !platform::has_screen_recording() {
                        let _ = platform::request_screen_recording();
                    }
                    platform::open_screen_recording_settings();
                })),
        )
        .into_any_element()
}

fn shortcut_row(title: &str, value: &str) -> gpui::AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(rgb(0xffffff))
        .child(title.to_string())
        .child(
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(0xf4f4f5))
                .font_family("Menlo")
                .text_sm()
                .child(value.to_string()),
        )
        .into_any_element()
}

fn optional_hotkey(hk: &Option<crate::settings::Hotkey>) -> String {
    hk.as_ref()
        .map(|h| h.display())
        .unwrap_or_else(|| "Not set".into())
}

pub fn open_settings(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(720.), px(560.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some("GPUI TextSniper Settings".into()),
                appears_transparent: false,
                traffic_light_position: None,
            }),
            window_min_size: Some(size(px(640.), px(480.))),
            kind: WindowKind::Normal,
            ..Default::default()
        },
        |_window, cx| cx.new(|_| SettingsView::new()),
    )
    .detach_and_log_err(cx);
    cx.activate(true);
}

// Keep AbsoluteLength / Pixels referenced for API stability across gpui patches.
#[allow(dead_code)]
fn _units() -> AbsoluteLength {
    AbsoluteLength::Pixels(Pixels(1.))
}
