//! Settings window built with GPUI.

use gpui::{
    App, AppContext, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, TaskExt, Window, WindowBounds, WindowKind,
    WindowOptions, div, prelude::FluentBuilder, px, rgb, size,
};

use crate::app::{AppHandle, mutate_settings};
use crate::i18n::{self, Locale};
use crate::platform;
use crate::settings::{RecognitionLanguage, UiLanguage};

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
        let settings = handle.state.lock().unwrap().settings.clone();
        let t = i18n::resolve_locale(settings.ui_language);
        let page = self.page;

        div()
            .flex()
            .flex_row()
            .size_full()
            .overflow_hidden()
            .bg(rgb(0xf4f4f5))
            .text_color(rgb(0x18181b))
            .font_family(".SystemUIFont")
            .child(sidebar(page, t, cx))
            .child(
                div()
                    .id(("settings-content", page as usize))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .p_6()
                            .gap_4()
                            .children(match page {
                                Page::General => general_page(&settings, t, cx),
                                Page::Recognition => recognition_page(&settings, t, cx),
                                Page::Shortcuts => shortcuts_page(&settings, t),
                                Page::About => about_page(t),
                            }),
                    ),
            )
    }
}

fn sidebar(page: Page, t: Locale, cx: &mut Context<SettingsView>) -> impl IntoElement {
    let items = [
        (Page::General, "tab-general", t.tab_general()),
        (Page::Recognition, "tab-recognition", t.tab_recognition()),
        (Page::Shortcuts, "tab-shortcuts", t.tab_shortcuts()),
        (Page::About, "tab-about", t.tab_about()),
    ];
    div()
        .w(px(180.))
        .h_full()
        .flex_shrink_0()
        .bg(rgb(0xe4e4e7))
        .border_r_1()
        .border_color(rgb(0xd4d4d8))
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
                .child(t.settings_sidebar_title()),
        )
        .children(items.into_iter().map(|(p, id, label)| {
            let active = page == p;
            div()
                .id(id)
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
    t: Locale,
    cx: &mut Context<SettingsView>,
) -> Vec<gpui::AnyElement> {
    vec![
        heading(t.tab_general()).into_any_element(),
        ui_language_row(settings.ui_language, t, cx),
        toggle_row(
            "toggle-keep-line-breaks",
            t.menu_keep_line_breaks(),
            t.keep_line_breaks_subtitle(),
            settings.keep_line_breaks,
            t,
            cx,
            |s| s.keep_line_breaks = !s.keep_line_breaks,
        ),
        toggle_row(
            "toggle-additive-clipboard",
            t.menu_additive_clipboard(),
            t.additive_clipboard_subtitle(),
            settings.additive_clipboard,
            t,
            cx,
            |s| s.additive_clipboard = !s.additive_clipboard,
        ),
        toggle_row(
            "toggle-clear-additive",
            t.clear_additive_on_paste_title(),
            t.clear_additive_on_paste_subtitle(),
            settings.clear_additive_on_paste,
            t,
            cx,
            |s| s.clear_additive_on_paste = !s.clear_additive_on_paste,
        ),
        toggle_row(
            "toggle-text-to-speech",
            t.menu_text_to_speech(),
            t.text_to_speech_subtitle(),
            settings.text_to_speech,
            t,
            cx,
            |s| s.text_to_speech = !s.text_to_speech,
        ),
        toggle_row(
            "toggle-play-sound",
            t.menu_play_sound(),
            t.play_sound_subtitle(),
            settings.play_sound,
            t,
            cx,
            |s| s.play_sound = !s.play_sound,
        ),
        toggle_row(
            "toggle-show-notification",
            t.show_notification_title(),
            t.show_notification_subtitle(),
            settings.show_notification,
            t,
            cx,
            |s| s.show_notification = !s.show_notification,
        ),
        toggle_row(
            "toggle-auto-open-links",
            t.auto_open_links_title(),
            t.auto_open_links_subtitle(),
            settings.auto_open_links,
            t,
            cx,
            |s| s.auto_open_links = !s.auto_open_links,
        ),
        toggle_row(
            "toggle-launch-at-login",
            t.launch_at_login_title(),
            t.launch_at_login_subtitle(),
            settings.launch_at_login,
            t,
            cx,
            |s| s.launch_at_login = !s.launch_at_login,
        ),
        rate_row(settings.speech_rate, t, cx),
        permission_row(t, cx),
    ]
}

fn ui_language_row(
    current: UiLanguage,
    t: Locale,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .px_3()
        .py_3()
        .rounded_lg()
        .bg(rgb(0xffffff))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .w_full()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(t.ui_language_title()),
                )
                .child(
                    div()
                        .w_full()
                        .text_sm()
                        .text_color(rgb(0x71717a))
                        .child(t.ui_language_subtitle()),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .gap_1()
                .children(UiLanguage::ALL.iter().enumerate().map(|(idx, &choice)| {
                    let active = current == choice;
                    div()
                        .id(("ui-lang", idx))
                        .whitespace_nowrap()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .bg(if active { rgb(0x2563eb) } else { rgb(0xe4e4e7) })
                        .text_color(if active { rgb(0xffffff) } else { rgb(0x3f3f46) })
                        .child(t.ui_language_option(choice))
                        .on_click(cx.listener(move |_, _, window, cx| {
                            let handle = cx.global::<AppHandle>().clone();
                            mutate_settings(&handle, |s| s.ui_language = choice);
                            window.set_window_title(
                                i18n::resolve_locale(choice).settings_window_title(),
                            );
                            cx.notify();
                        }))
                })),
        )
        .into_any_element()
}

fn recognition_page(
    settings: &crate::settings::AppSettings,
    t: Locale,
    cx: &mut Context<SettingsView>,
) -> Vec<gpui::AnyElement> {
    let supported_ids = platform::supported_recognition_languages();
    let configured = settings.configured_languages();
    let is_auto = configured.is_empty();
    let effective = settings.effective_recognition_languages();

    let summary_text = effective
        .iter()
        .map(|&l| t.recognition_language_label(l))
        .collect::<Vec<_>>()
        .join(" → ");

    let priority_card: gpui::AnyElement = if is_auto {
        div()
            .w_full()
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(rgb(0xffffff))
            .text_sm()
            .text_color(rgb(0x52525b))
            .child(format!("{}{}", t.active_priority_auto_prefix(), summary_text))
            .into_any_element()
    } else {
        let count = configured.len();
        let mut prio_rows = Vec::with_capacity(count);
        for (idx, &lang) in configured.iter().enumerate() {
            let can_up = idx > 0;
            let can_down = idx + 1 < count;
            prio_rows.push(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(0xf4f4f5))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(rgb(0x2563eb))
                                    .text_color(rgb(0xffffff))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(format!("#{}", idx + 1)),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(t.recognition_language_label(lang)),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when(can_up, |el| {
                                el.child(
                                    div()
                                        .id(("prio-up", idx))
                                        .px_2()
                                        .py_0p5()
                                        .rounded_md()
                                        .bg(rgb(0xe4e4e7))
                                        .hover(|el| el.bg(rgb(0xd4d4d8)))
                                        .cursor_pointer()
                                        .text_xs()
                                        .child("↑")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            let handle = cx.global::<AppHandle>().clone();
                                            mutate_settings(&handle, |s| {
                                                let mut langs = s.configured_languages();
                                                if idx > 0 && idx < langs.len() {
                                                    langs.swap(idx - 1, idx);
                                                    s.set_recognition_languages(langs);
                                                }
                                            });
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(can_down, |el| {
                                el.child(
                                    div()
                                        .id(("prio-down", idx))
                                        .px_2()
                                        .py_0p5()
                                        .rounded_md()
                                        .bg(rgb(0xe4e4e7))
                                        .hover(|el| el.bg(rgb(0xd4d4d8)))
                                        .cursor_pointer()
                                        .text_xs()
                                        .child("↓")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            let handle = cx.global::<AppHandle>().clone();
                                            mutate_settings(&handle, |s| {
                                                let mut langs = s.configured_languages();
                                                if idx + 1 < langs.len() {
                                                    langs.swap(idx, idx + 1);
                                                    s.set_recognition_languages(langs);
                                                }
                                            });
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .id(("prio-remove", idx))
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(rgb(0xe4e4e7))
                                    .hover(|el| el.bg(rgb(0xfecaca)))
                                    .cursor_pointer()
                                    .text_xs()
                                    .child("×")
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        let handle = cx.global::<AppHandle>().clone();
                                        mutate_settings(&handle, |s| {
                                            let mut langs = s.configured_languages();
                                            if idx < langs.len() {
                                                langs.remove(idx);
                                                s.set_recognition_languages(langs);
                                            }
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .bg(rgb(0xffffff))
            .children(prio_rows)
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .id("reset-auto-languages")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(rgb(0xe4e4e7))
                            .hover(|el| el.bg(rgb(0xd4d4d8)))
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(t.reset_to_automatic_button())
                            .on_click(cx.listener(|_, _, _, cx| {
                                let handle = cx.global::<AppHandle>().clone();
                                mutate_settings(&handle, |s| {
                                    s.set_recognition_languages(Vec::new());
                                });
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    };

    let mut lang_rows = Vec::with_capacity(RecognitionLanguage::CONCRETE.len() + 1);
    lang_rows.push(
        div()
            .id("lang-auto")
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .cursor_pointer()
            .when(is_auto, |el| el.bg(rgb(0xdbeafe)))
            .hover(|el| el.bg(rgb(0xe4e4e7)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(t.automatic_system_label()),
            )
            .when(is_auto, |el| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(0x2563eb))
                        .child("✓"),
                )
            })
            .on_click(cx.listener(|_, _, _, cx| {
                let handle = cx.global::<AppHandle>().clone();
                mutate_settings(&handle, |s| s.set_recognition_languages(Vec::new()));
                cx.notify();
            }))
            .into_any_element(),
    );

    for &lang in RecognitionLanguage::CONCRETE {
        if !lang.is_supported_by(supported_ids) {
            continue;
        }
        let rank = configured.iter().position(|&l| l == lang);
        let selected = rank.is_some();
        lang_rows.push(
            div()
                .id(SharedString::from(lang.label()))
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |el| el.bg(rgb(0xdbeafe)))
                .hover(|el| el.bg(rgb(0xe4e4e7)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(t.recognition_language_label(lang)),
                )
                .when_some(rank, |el, idx| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(0x2563eb))
                            .child(format!("#{}", idx + 1)),
                    )
                })
                .on_click(cx.listener(move |_, _, _, cx| {
                    let handle = cx.global::<AppHandle>().clone();
                    mutate_settings(&handle, |s| {
                        let mut langs = s.configured_languages();
                        if let Some(pos) = langs.iter().position(|&l| l == lang) {
                            langs.remove(pos);
                        } else {
                            langs.push(lang);
                        }
                        s.set_recognition_languages(langs);
                    });
                    cx.notify();
                }))
                .into_any_element(),
        );
    }

    vec![
        heading(t.tab_recognition()).into_any_element(),
        toggle_row(
            "toggle-language-correction",
            t.language_correction_title(),
            t.language_correction_subtitle(),
            settings.uses_language_correction,
            t,
            cx,
            |s| s.uses_language_correction = !s.uses_language_correction,
        ),
        toggle_row(
            "toggle-auto-detect-language",
            t.auto_detect_language_title(),
            t.auto_detect_language_subtitle(),
            settings.auto_detect_language,
            t,
            cx,
            |s| s.auto_detect_language = !s.auto_detect_language,
        ),
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(label(t.recognition_languages_title()))
            .child(
                div()
                    .w_full()
                    .text_sm()
                    .text_color(rgb(0x71717a))
                    .child(t.recognition_languages_subtitle()),
            )
            .into_any_element(),
        priority_card,
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_lg()
            .bg(rgb(0xffffff))
            .children(lang_rows)
            .into_any_element(),
    ]
}

fn shortcuts_page(settings: &crate::settings::AppSettings, t: Locale) -> Vec<gpui::AnyElement> {
    let config_path = crate::settings::AppSettings::config_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| t.unknown_path().into());
    vec![
        heading(t.tab_shortcuts()).into_any_element(),
        div()
            .w_full()
            .text_sm()
            .text_color(rgb(0x52525b))
            .child(t.shortcuts_subtitle())
            .into_any_element(),
        shortcut_row(
            t.shortcut_capture_text(),
            &settings.hotkeys.capture_text.display(),
        ),
        shortcut_row(
            t.shortcut_capture_with_line_breaks(),
            &optional_hotkey(&settings.hotkeys.capture_with_line_breaks, t),
        ),
        shortcut_row(
            t.shortcut_capture_without_line_breaks(),
            &optional_hotkey(&settings.hotkeys.capture_without_line_breaks, t),
        ),
        shortcut_row(
            t.shortcut_capture_previous(),
            &optional_hotkey(&settings.hotkeys.capture_previous, t),
        ),
        shortcut_row(
            t.shortcut_capture_qr(),
            &optional_hotkey(&settings.hotkeys.capture_qr, t),
        ),
        shortcut_row(
            t.shortcut_capture_with_speech(),
            &optional_hotkey(&settings.hotkeys.capture_with_speech, t),
        ),
        shortcut_row(
            t.shortcut_toggle_additive(),
            &optional_hotkey(&settings.hotkeys.toggle_additive, t),
        ),
        shortcut_row(
            t.shortcut_clear_additive(),
            &optional_hotkey(&settings.hotkeys.clear_additive, t),
        ),
        shortcut_row(
            t.shortcut_stop_speaking(),
            &optional_hotkey(&settings.hotkeys.stop_speaking, t),
        ),
        div()
            .w_full()
            .mt_2()
            .text_xs()
            .text_color(rgb(0x71717a))
            .child(t.config_file_label(&config_path))
            .into_any_element(),
    ]
}

fn about_page(t: Locale) -> Vec<gpui::AnyElement> {
    vec![
        heading(t.tab_about()).into_any_element(),
        div()
            .w_full()
            .text_lg()
            .font_weight(gpui::FontWeight::BOLD)
            .child("GPUI TextSniper")
            .into_any_element(),
        div()
            .w_full()
            .text_sm()
            .text_color(rgb(0x52525b))
            .child(t.about_description())
            .into_any_element(),
        div()
            .w_full()
            .text_sm()
            .child(t.about_stack())
            .into_any_element(),
        div()
            .w_full()
            .text_sm()
            .text_color(rgb(0x71717a))
            .child(t.about_license())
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

#[allow(clippy::too_many_arguments)]
fn toggle_row(
    id: &'static str,
    title: &str,
    subtitle: &str,
    on: bool,
    t: Locale,
    cx: &mut Context<SettingsView>,
    update: impl Fn(&mut crate::settings::AppSettings) + 'static + Clone,
) -> gpui::AnyElement {
    div()
        .id(id)
        .w_full()
        .flex()
        .items_center()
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
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .w_full()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(title.to_string()),
                )
                .child(
                    div()
                        .w_full()
                        .text_sm()
                        .text_color(rgb(0x71717a))
                        .child(subtitle.to_string()),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(if on { rgb(0x2563eb) } else { rgb(0xd4d4d8) })
                .text_color(if on { rgb(0xffffff) } else { rgb(0x3f3f46) })
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(if on { t.toggle_on() } else { t.toggle_off() }),
        )
        .on_click(cx.listener(move |_, _, _, cx| {
            let handle = cx.global::<AppHandle>().clone();
            mutate_settings(&handle, |s| update(s));
            cx.notify();
        }))
        .into_any_element()
}

fn rate_row(rate: f32, t: Locale, cx: &mut Context<SettingsView>) -> gpui::AnyElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .px_3()
        .py_3()
        .rounded_lg()
        .bg(rgb(0xffffff))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .w_full()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(t.speech_rate_title()),
                )
                .child(
                    div()
                        .w_full()
                        .text_sm()
                        .text_color(rgb(0x71717a))
                        .child(format!("{:.0}%", rate * 100.0)),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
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

fn permission_row(t: Locale, cx: &mut Context<SettingsView>) -> gpui::AnyElement {
    let granted = platform::has_screen_recording();
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .px_3()
        .py_3()
        .rounded_lg()
        .bg(rgb(0xffffff))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .w_full()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(t.screen_recording_title()),
                )
                .child(
                    div()
                        .w_full()
                        .text_sm()
                        .text_color(rgb(0x71717a))
                        .child(if granted {
                            t.permission_granted()
                        } else {
                            t.permission_required_subtitle()
                        }),
                ),
        )
        .child(
            div()
                .id("open-perm")
                .flex_shrink_0()
                .whitespace_nowrap()
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(0x2563eb))
                .text_color(rgb(0xffffff))
                .cursor_pointer()
                .child(if granted {
                    t.open_settings_button()
                } else {
                    t.grant_button()
                })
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
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(rgb(0xffffff))
        .child(div().flex_1().min_w_0().child(title.to_string()))
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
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

fn optional_hotkey(hk: &Option<crate::settings::Hotkey>, t: Locale) -> String {
    hk.as_ref()
        .map(|h| h.display())
        .unwrap_or_else(|| t.shortcut_not_set().into())
}

pub fn open_settings(cx: &mut App) {
    let ui_language = cx
        .global::<AppHandle>()
        .state
        .lock()
        .unwrap()
        .settings
        .ui_language;
    let title = i18n::resolve_locale(ui_language).settings_window_title();
    let bounds = Bounds::centered(None, size(px(720.), px(560.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some(title.into()),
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
