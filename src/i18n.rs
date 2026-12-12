//! UI localization (English and Simplified Chinese), with automatic macOS locale detection.

use crate::settings::{RecognitionLanguage, UiLanguage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locale {
    En,
    ZhHans,
}

pub fn resolve_locale(pref: UiLanguage) -> Locale {
    match pref {
        UiLanguage::English => Locale::En,
        UiLanguage::SimplifiedChinese => Locale::ZhHans,
        UiLanguage::System => detect_system_locale(),
    }
}

fn detect_system_locale() -> Locale {
    #[cfg(target_os = "macos")]
    {
        if let Some(first) = objc2_foundation::NSLocale::preferredLanguages().firstObject() {
            return locale_from_tag(&first.to_string());
        }
    }

    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var)
            && !val.is_empty()
        {
            return locale_from_tag(&val);
        }
    }

    Locale::En
}

fn locale_from_tag(tag: &str) -> Locale {
    let lower = tag.trim().to_ascii_lowercase();
    if lower == "zh" || lower.starts_with("zh-") || lower.starts_with("zh_") {
        Locale::ZhHans
    } else {
        Locale::En
    }
}

impl Locale {
    fn pick(self, en: &'static str, zh: &'static str) -> &'static str {
        match self {
            Self::En => en,
            Self::ZhHans => zh,
        }
    }

    // ── Menu bar ──────────────────────────────────────────────────────────────

    pub fn menu_capture_text(self) -> &'static str {
        self.pick("Capture Text", "截取文字")
    }

    pub fn menu_capture_qr(self) -> &'static str {
        self.pick("Capture QR / Barcode", "识别二维码 / 条码")
    }

    pub fn menu_capture_previous(self) -> &'static str {
        self.pick("Capture Previous Selection", "重新截取上次区域")
    }

    pub fn menu_open_image(self) -> &'static str {
        self.pick("Open Image…", "打开图片…")
    }

    pub fn menu_keep_line_breaks(self) -> &'static str {
        self.pick("Keep Line Breaks", "保留换行")
    }

    pub fn menu_language_correction(self) -> &'static str {
        self.pick("Language Correction", "语言纠错")
    }

    pub fn menu_additive_clipboard(self) -> &'static str {
        self.pick("Additive Clipboard", "叠加剪贴板")
    }

    pub fn menu_text_to_speech(self) -> &'static str {
        self.pick("Text to Speech", "朗读文字")
    }

    pub fn menu_play_sound(self) -> &'static str {
        self.pick("Play Sound", "提示音")
    }

    pub fn menu_clear_additive(self) -> &'static str {
        self.pick("Clear Additive Clipboard", "清空叠加剪贴板")
    }

    pub fn menu_no_recent(self) -> &'static str {
        self.pick("No Recent Captures", "暂无最近记录")
    }

    pub fn menu_recent(self) -> &'static str {
        self.pick("Recent", "最近记录")
    }

    pub fn menu_clear_history(self) -> &'static str {
        self.pick("Clear History", "清空历史")
    }

    pub fn menu_screen_recording_settings(self) -> &'static str {
        self.pick("Screen Recording Settings…", "屏幕录制权限设置…")
    }

    pub fn menu_settings(self) -> &'static str {
        self.pick("Settings…", "设置…")
    }

    pub fn menu_quit(self) -> &'static str {
        self.pick("Quit", "退出")
    }

    pub fn empty_preview(self) -> &'static str {
        self.pick("(empty)", "（空）")
    }

    // ── HUD & dialogs ─────────────────────────────────────────────────────────

    pub fn hud_copied(self) -> &'static str {
        self.pick("Copied to Clipboard", "已复制到剪贴板")
    }

    pub fn hud_permission_required(self) -> &'static str {
        self.pick("Screen Recording permission required", "需要屏幕录制权限")
    }

    pub fn hud_no_previous_selection(self) -> &'static str {
        self.pick("No previous selection", "没有上次选区记录")
    }

    pub fn hud_no_text_found(self) -> &'static str {
        self.pick("No text found", "未识别到文字")
    }

    pub fn hud_no_barcode_found(self) -> &'static str {
        self.pick("No QR code or barcode found", "未识别到二维码或条码")
    }

    pub fn hud_recognition_failed(self) -> &'static str {
        self.pick("Recognition failed", "识别失败")
    }

    pub fn open_image_prompt(self) -> &'static str {
        self.pick("Choose an image to recognize", "选择要识别的图片")
    }

    // ── Settings shell ────────────────────────────────────────────────────────

    pub fn settings_window_title(self) -> &'static str {
        self.pick("GPUI TextSniper Settings", "GPUI TextSniper 设置")
    }

    pub fn settings_sidebar_title(self) -> &'static str {
        self.pick("Settings", "设置")
    }

    pub fn tab_general(self) -> &'static str {
        self.pick("General", "通用")
    }

    pub fn tab_recognition(self) -> &'static str {
        self.pick("Recognition", "识别")
    }

    pub fn tab_shortcuts(self) -> &'static str {
        self.pick("Shortcuts", "快捷键")
    }

    pub fn tab_about(self) -> &'static str {
        self.pick("About", "关于")
    }

    pub fn toggle_on(self) -> &'static str {
        self.pick("ON", "开")
    }

    pub fn toggle_off(self) -> &'static str {
        self.pick("OFF", "关")
    }

    // ── General page ──────────────────────────────────────────────────────────

    pub fn ui_language_title(self) -> &'static str {
        self.pick("Interface Language", "界面语言")
    }

    pub fn ui_language_subtitle(self) -> &'static str {
        self.pick(
            "Choose the language for menus, notifications, and settings.",
            "设置菜单栏、提示浮窗与设置界面的显示语言。",
        )
    }

    pub fn ui_language_option(self, lang: UiLanguage) -> &'static str {
        match lang {
            UiLanguage::System => self.pick("System", "跟随系统"),
            UiLanguage::English => "English",
            UiLanguage::SimplifiedChinese => "简体中文",
        }
    }

    pub fn keep_line_breaks_subtitle(self) -> &'static str {
        self.pick(
            "Preserve line breaks from the selection. Off joins lines into a paragraph.",
            "保留选区中的原始换行；关闭时将多行合并为段落。",
        )
    }

    pub fn additive_clipboard_subtitle(self) -> &'static str {
        self.pick(
            "Append each capture to the clipboard until you clear it.",
            "将每次识别结果追加到剪贴板，直到手动清空。",
        )
    }

    pub fn clear_additive_on_paste_title(self) -> &'static str {
        self.pick("Clear Additive on Clipboard Change", "剪贴板变化时清空叠加区")
    }

    pub fn clear_additive_on_paste_subtitle(self) -> &'static str {
        self.pick(
            "Clear the additive buffer when the clipboard changes (e.g. after paste).",
            "检测到剪贴板内容被外部修改时自动清空叠加缓存。",
        )
    }

    pub fn text_to_speech_subtitle(self) -> &'static str {
        self.pick("Speak recognized text with the system voice.", "使用系统语音朗读识别出的文字。")
    }

    pub fn play_sound_subtitle(self) -> &'static str {
        self.pick("Play a short confirmation sound after a successful capture.", "识别成功后播放简短的提示音。")
    }

    pub fn show_notification_title(self) -> &'static str {
        self.pick("Show Notification", "显示浮窗提示")
    }

    pub fn show_notification_subtitle(self) -> &'static str {
        self.pick("Show a brief “Copied to Clipboard” HUD.", "识别完成后显示简短的“已复制到剪贴板”浮窗提示。")
    }

    pub fn auto_open_links_title(self) -> &'static str {
        self.pick("Automatically Open Links", "自动打开链接")
    }

    pub fn auto_open_links_subtitle(self) -> &'static str {
        self.pick("Open http(s) URLs found in text or QR payloads.", "自动打开识别文本或二维码中的 http(s) 链接。")
    }

    pub fn freeze_screen_title(self) -> &'static str {
        self.pick("Freeze Screen on Capture", "框选时冻结屏幕")
    }

    pub fn freeze_screen_subtitle(self) -> &'static str {
        self.pick(
            "Capture an instant snapshot before selecting to freeze tooltips, menus, and videos and eliminate post-drag capture wait.",
            "按下截屏快捷键时立即定格当前画面，方便框选悬浮提示、下拉菜单与视频帧，松手即零等待识别。",
        )
    }

    pub fn launch_at_login_title(self) -> &'static str {
        self.pick("Launch at Login", "登录时启动")
    }

    pub fn launch_at_login_subtitle(self) -> &'static str {
        self.pick("Start GPUI TextSniper when you log in.", "登录 macOS 时自动启动 GPUI TextSniper。")
    }

    pub fn speech_rate_title(self) -> &'static str {
        self.pick("Speech Rate", "朗读语速")
    }

    pub fn screen_recording_title(self) -> &'static str {
        self.pick("Screen Recording", "屏幕录制权限")
    }

    pub fn permission_granted(self) -> &'static str {
        self.pick("Permission granted", "已授权")
    }

    pub fn permission_required_subtitle(self) -> &'static str {
        self.pick("Required to capture the screen", "需要授权才能截取屏幕上的文字")
    }

    pub fn open_settings_button(self) -> &'static str {
        self.pick("Open Settings", "打开设置")
    }

    pub fn grant_button(self) -> &'static str {
        self.pick("Grant…", "去授权…")
    }

    pub fn permission_recovery_hint(self) -> &'static str {
        self.pick(
            "Restart after granting access. If capture still fails after an update, request access again.",
            "授权后请重启应用。如果更新后仍无法截屏，请重新授权。",
        )
    }

    pub fn restart_button(self) -> &'static str {
        self.pick("Restart App", "重启应用")
    }

    pub fn reauthorize_button(self) -> &'static str {
        self.pick("Request Again…", "重新授权…")
    }

    pub fn reset_permission_title(self) -> &'static str {
        self.pick("Reset Screen Recording permission?", "重置屏幕录制权限？")
    }

    pub fn reset_permission_detail(self) -> &'static str {
        self.pick(
            "This clears only GPUI TextSniper’s Screen Recording permission. The app will restart and ask for access again. Allow access in System Settings, then quit and reopen the app.",
            "仅清除 GPUI TextSniper 的屏幕录制授权记录。应用会自动重启并重新申请权限。请在系统设置中允许访问，然后退出并重新打开应用。",
        )
    }

    pub fn reset_and_restart(self) -> &'static str {
        self.pick("Reset and Restart", "重置并重启")
    }

    pub fn cancel_button(self) -> &'static str {
        self.pick("Cancel", "取消")
    }

    pub fn reset_permission_failed(self) -> &'static str {
        self.pick(
            "Couldn’t reset Screen Recording permission",
            "无法重置屏幕录制权限",
        )
    }

    pub fn manual_permission_recovery(self) -> &'static str {
        self.pick(
            "In System Settings, select GPUI TextSniper and click − to remove it. Click + to add the current app, enable access, then quit and reopen the app.",
            "请在系统设置中选中 GPUI TextSniper，点击「−」移除旧记录，再点击「+」添加当前应用。开启权限后，退出并重新打开应用。",
        )
    }

    // ── Recognition page ──────────────────────────────────────────────────────

    pub fn language_correction_title(self) -> &'static str {
        self.pick("Language Correction", "语言纠错")
    }

    pub fn language_correction_subtitle(self) -> &'static str {
        self.pick(
            "Use Vision's lexicon to correct natural prose. Turn off for code, terminal logs, or exact symbols.",
            "使用 Vision 词典自动纠正自然语言文本；识别代码、终端日志或原始符号时建议关闭。",
        )
    }

    pub fn fast_mode_title(self) -> &'static str {
        self.pick("Fast Mode (Latin Only)", "纯拉丁极速模式")
    }

    pub fn fast_mode_subtitle(self) -> &'static str {
        self.pick(
            "Use Vision's Fast level (~5–10× faster) when all active languages are among the 6 supported Latin languages (EN/FR/DE/ES/IT/PT). Automatically falls back to Accurate when CJK or other languages are active.",
            "仅当有效语言全部属于 Vision 支持的 6 种拉丁语（英/法/德/西/意/葡）时启用极速模式；包含中日韩或其他语言时将自动安全回退高精度模式。",
        )
    }

    pub fn fast_mode_status_active(self) -> &'static str {
        self.pick(
            "Active: using Vision Fast level (all effective languages are supported Latin languages).",
            "已生效：当前有效语言均为拉丁语，正在使用 Vision 极速模式。",
        )
    }

    pub fn fast_mode_status_fallback(self) -> &'static str {
        self.pick(
            "Safety fallback to Accurate: current language list includes CJK or non-Latin languages.",
            "已自动安全回退高精度模式：当前语言列表包含中日韩或非拉丁语言。",
        )
    }

    pub fn custom_words_title(self) -> &'static str {
        self.pick("Custom Vocabulary", "自定义词库")
    }

    pub fn custom_words_subtitle(self) -> &'static str {
        self.pick(
            "Domain terms, identifiers, or proper nouns to boost Vision recognition. Separate words with new lines or commas.",
            "添加专业术语、项目标识符或人名地名以辅助 Vision 识别。支持换行或逗号分隔。",
        )
    }

    pub fn custom_words_placeholder(self) -> &'static str {
        self.pick(
            "Click here to type or paste words (e.g. TextSniper, GPUI, ScreenCaptureKit)…",
            "点击此处输入或粘贴自定义词（例如 TextSniper、GPUI、ScreenCaptureKit）…",
        )
    }

    pub fn custom_words_save(self) -> &'static str {
        self.pick("Save Words", "保存词库")
    }

    pub fn custom_words_saved(self) -> &'static str {
        self.pick("Saved", "已保存")
    }

    pub fn custom_words_clear(self) -> &'static str {
        self.pick("Clear", "清空")
    }

    pub fn custom_words_paste(self) -> &'static str {
        self.pick("Paste", "粘贴")
    }

    pub fn custom_words_count(self, n: usize) -> String {
        match self {
            Self::En => {
                if n == 1 {
                    "1 custom word".into()
                } else {
                    format!("{n} custom words")
                }
            }
            Self::ZhHans => format!("共 {n} 个自定义词"),
        }
    }

    pub fn auto_detect_language_title(self) -> &'static str {
        self.pick("Automatically Detect Language", "自动检测语言")
    }

    pub fn auto_detect_language_subtitle(self) -> &'static str {
        self.pick(
            "Let Vision detect languages while honoring the priority list below. Disable to strictly lock to the list.",
            "由 Apple Vision 自动检测语言并参考下方优先级；关闭后将严格限定仅使用下方语言列表。",
        )
    }

    pub fn recognition_languages_title(self) -> &'static str {
        self.pick("Recognition Languages (Priority Order)", "识别语言优先级")
    }

    pub fn recognition_languages_subtitle(self) -> &'static str {
        self.pick(
            "Click languages below to build an ordered priority list, or use Automatic to follow macOS preferred languages.",
            "点击下方语言可自定义有序识别优先级，或选择“自动”跟随 macOS 系统首选语言。",
        )
    }

    pub fn automatic_system_label(self) -> &'static str {
        self.pick("Automatic (System Default)", "自动（跟随系统）")
    }

    pub fn active_priority_auto_prefix(self) -> &'static str {
        self.pick("Automatic: ", "自动：")
    }

    pub fn reset_to_automatic_button(self) -> &'static str {
        self.pick("Reset to Auto", "恢复自动")
    }

    pub fn recognition_language_label(self, lang: RecognitionLanguage) -> &'static str {
        match self {
            Self::En => lang.label(),
            Self::ZhHans => match lang {
                RecognitionLanguage::Auto => "自动",
                RecognitionLanguage::English => "英语",
                RecognitionLanguage::SimplifiedChinese => "简体中文",
                RecognitionLanguage::TraditionalChinese => "繁体中文",
                RecognitionLanguage::CantoneseSimplified => "粤语（简体）",
                RecognitionLanguage::CantoneseTraditional => "粤语（繁体）",
                RecognitionLanguage::Japanese => "日语",
                RecognitionLanguage::Korean => "韩语",
                RecognitionLanguage::French => "法语",
                RecognitionLanguage::German => "德语",
                RecognitionLanguage::Spanish => "西班牙语",
                RecognitionLanguage::Italian => "意大利语",
                RecognitionLanguage::Portuguese => "葡萄牙语",
                RecognitionLanguage::Russian => "俄语",
                RecognitionLanguage::Ukrainian => "乌克兰语",
                RecognitionLanguage::Thai => "泰语",
                RecognitionLanguage::Vietnamese => "越南语",
                RecognitionLanguage::Arabic => "阿拉伯语",
                RecognitionLanguage::Turkish => "土耳其语",
                RecognitionLanguage::Indonesian => "印度尼西亚语",
                RecognitionLanguage::Dutch => "荷兰语",
                RecognitionLanguage::Polish => "波兰语",
                RecognitionLanguage::Swedish => "瑞典语",
                RecognitionLanguage::Danish => "丹麦语",
                RecognitionLanguage::Norwegian => "挪威语",
                RecognitionLanguage::Czech => "捷克语",
                RecognitionLanguage::Romanian => "罗马尼亚语",
                RecognitionLanguage::Malay => "马来语",
            },
        }
    }

    // ── Shortcuts page ────────────────────────────────────────────────────────

    pub fn shortcuts_subtitle(self) -> &'static str {
        self.pick(
            "Edit shortcuts by changing settings.toml, or use the defaults below. Carbon hotkeys do not require Accessibility permission.",
            "可通过编辑 settings.toml 自定义快捷键，或使用以下默认配置。基于 Carbon 实现的全局快捷键无需辅助功能权限。",
        )
    }

    pub fn shortcut_capture_text(self) -> &'static str {
        self.pick("Capture Text", "截取文字")
    }

    pub fn shortcut_capture_with_line_breaks(self) -> &'static str {
        self.pick("Capture with Line Breaks", "截取文字（保留换行）")
    }

    pub fn shortcut_capture_without_line_breaks(self) -> &'static str {
        self.pick("Capture without Line Breaks", "截取文字（合并段落）")
    }

    pub fn shortcut_capture_previous(self) -> &'static str {
        self.pick("Capture Previous Selection", "重新截取上次区域")
    }

    pub fn shortcut_capture_qr(self) -> &'static str {
        self.pick("Capture QR / Barcode", "识别二维码 / 条码")
    }

    pub fn shortcut_capture_with_speech(self) -> &'static str {
        self.pick("Capture with Speech", "截取并朗读")
    }

    pub fn shortcut_toggle_additive(self) -> &'static str {
        self.pick("Toggle Additive Clipboard", "切换叠加剪贴板")
    }

    pub fn shortcut_clear_additive(self) -> &'static str {
        self.pick("Clear Additive Clipboard", "清空叠加剪贴板")
    }

    pub fn shortcut_stop_speaking(self) -> &'static str {
        self.pick("Stop Speaking", "停止朗读")
    }

    pub fn shortcut_not_set(self) -> &'static str {
        self.pick("Not set", "未设置")
    }

    pub fn config_file_label(self, path: &str) -> String {
        match self {
            Self::En => format!("Config file: {path}"),
            Self::ZhHans => format!("配置文件：{path}"),
        }
    }

    pub fn unknown_path(self) -> &'static str {
        self.pick("(unknown)", "（未知）")
    }

    // ── About page ────────────────────────────────────────────────────────────

    pub fn about_description(self) -> &'static str {
        self.pick(
            "A macOS-only, open-source OCR menu bar app inspired by TextSniper.",
            "一款受 TextSniper 启发的 macOS 开源菜单栏 OCR 工具。",
        )
    }

    pub fn about_stack(self) -> &'static str {
        self.pick(
            "Built with Rust, GPUI, ScreenCaptureKit, and Vision.",
            "基于 Rust、GPUI、ScreenCaptureKit 与 Apple Vision 构建。",
        )
    }

    pub fn about_license(self) -> &'static str {
        self.pick("License: MIT", "开源协议：MIT")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_locale_tags() {
        assert_eq!(locale_from_tag("zh-Hans-CN"), Locale::ZhHans);
        assert_eq!(locale_from_tag("zh_CN.UTF-8"), Locale::ZhHans);
        assert_eq!(locale_from_tag("zh-Hant-TW"), Locale::ZhHans);
        assert_eq!(locale_from_tag("en-US"), Locale::En);
        assert_eq!(locale_from_tag("ja-JP"), Locale::En);
    }

    #[test]
    fn resolves_explicit_ui_language() {
        assert_eq!(resolve_locale(UiLanguage::English), Locale::En);
        assert_eq!(resolve_locale(UiLanguage::SimplifiedChinese), Locale::ZhHans);
    }
}
