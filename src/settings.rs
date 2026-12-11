//! Persisted preferences matching TextSniper's General / Shortcuts surface.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Deserializer, Serialize};

use crate::ocr_layout::needs_space_between;

/// Maximum number of system-inferred default recognition languages so Vision
/// does not waste cycles on a long OS preferred-language list.
const MAX_SYSTEM_DEFAULT_LANGUAGES: usize = 4;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UiLanguage {
    #[default]
    System,
    English,
    SimplifiedChinese,
}

impl UiLanguage {
    pub const ALL: &'static [UiLanguage] = &[Self::System, Self::English, Self::SimplifiedChinese];
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub ui_language: UiLanguage,
    pub keep_line_breaks: bool,
    pub additive_clipboard: bool,
    pub clear_additive_on_paste: bool,
    pub text_to_speech: bool,
    pub speech_rate: f32,
    pub play_sound: bool,
    pub show_notification: bool,
    pub auto_open_links: bool,
    /// Freeze the screen immediately when starting a region capture so tooltips,
    /// dropdown menus, and videos stay still while dragging and OCR starts
    /// immediately on mouse release.
    #[serde(default = "default_true")]
    pub freeze_screen_on_capture: bool,
    pub auto_detect_language: bool,
    /// Enable Vision's dictionary-based language correction. Disable when
    /// capturing source code, terminal logs, or exact symbols.
    pub uses_language_correction: bool,
    /// Enable Vision's Fast recognition level for pure Latin captures.
    /// Automatically falls back to Accurate whenever any non-Latin / CJK
    /// language is active so Chinese/Japanese/Korean text is never garbled.
    #[serde(default)]
    pub fast_recognition_mode: bool,
    /// Legacy single-language setting kept for strict backward compatibility
    /// with existing `settings.toml` files.
    #[serde(deserialize_with = "deserialize_legacy_language")]
    pub recognition_language: RecognitionLanguage,
    /// Ordered priority list of recognition languages. When empty (and
    /// `recognition_language` is `Auto`), defaults automatically from the
    /// system's `NSLocale::preferredLanguages()` (e.g. `["zh-Hans", "en-US"]`).
    #[serde(deserialize_with = "deserialize_language_list")]
    pub recognition_languages: Vec<RecognitionLanguage>,
    pub custom_words: Vec<String>,
    pub launch_at_login: bool,
    pub hotkeys: HotkeyBindings,
    pub recent_limit: usize,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            ui_language: UiLanguage::System,
            keep_line_breaks: true,
            additive_clipboard: false,
            clear_additive_on_paste: false,
            text_to_speech: false,
            speech_rate: 0.5,
            play_sound: true,
            show_notification: true,
            auto_open_links: false,
            freeze_screen_on_capture: true,
            auto_detect_language: true,
            uses_language_correction: true,
            fast_recognition_mode: false,
            recognition_language: RecognitionLanguage::Auto,
            recognition_languages: Vec::new(),
            custom_words: Vec::new(),
            launch_at_login: false,
            hotkeys: HotkeyBindings::default(),
            recent_limit: 20,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecognitionLanguage {
    Auto,
    English,
    SimplifiedChinese,
    TraditionalChinese,
    CantoneseSimplified,
    CantoneseTraditional,
    Japanese,
    Korean,
    French,
    German,
    Spanish,
    Italian,
    Portuguese,
    Russian,
    Ukrainian,
    Thai,
    Vietnamese,
    Arabic,
    Turkish,
    Indonesian,
    Dutch,
    Polish,
    Swedish,
    Danish,
    Norwegian,
    Czech,
    Romanian,
    Malay,
}

impl RecognitionLanguage {
    pub const ALL: &'static [RecognitionLanguage] = &[
        Self::Auto,
        Self::English,
        Self::SimplifiedChinese,
        Self::TraditionalChinese,
        Self::CantoneseSimplified,
        Self::CantoneseTraditional,
        Self::Japanese,
        Self::Korean,
        Self::French,
        Self::German,
        Self::Spanish,
        Self::Italian,
        Self::Portuguese,
        Self::Russian,
        Self::Ukrainian,
        Self::Thai,
        Self::Vietnamese,
        Self::Arabic,
        Self::Turkish,
        Self::Indonesian,
        Self::Dutch,
        Self::Polish,
        Self::Swedish,
        Self::Danish,
        Self::Norwegian,
        Self::Czech,
        Self::Romanian,
        Self::Malay,
    ];

    /// All concrete (non-`Auto`) recognition languages supported by Apple Vision.
    pub const CONCRETE: &'static [RecognitionLanguage] = &[
        Self::English,
        Self::SimplifiedChinese,
        Self::TraditionalChinese,
        Self::CantoneseSimplified,
        Self::CantoneseTraditional,
        Self::Japanese,
        Self::Korean,
        Self::French,
        Self::German,
        Self::Spanish,
        Self::Italian,
        Self::Portuguese,
        Self::Russian,
        Self::Ukrainian,
        Self::Thai,
        Self::Vietnamese,
        Self::Arabic,
        Self::Turkish,
        Self::Indonesian,
        Self::Dutch,
        Self::Polish,
        Self::Swedish,
        Self::Danish,
        Self::Norwegian,
        Self::Czech,
        Self::Romanian,
        Self::Malay,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::English => "English",
            Self::SimplifiedChinese => "Chinese (Simplified)",
            Self::TraditionalChinese => "Chinese (Traditional)",
            Self::CantoneseSimplified => "Cantonese (Simplified)",
            Self::CantoneseTraditional => "Cantonese (Traditional)",
            Self::Japanese => "Japanese",
            Self::Korean => "Korean",
            Self::French => "French",
            Self::German => "German",
            Self::Spanish => "Spanish",
            Self::Italian => "Italian",
            Self::Portuguese => "Portuguese",
            Self::Russian => "Russian",
            Self::Ukrainian => "Ukrainian",
            Self::Thai => "Thai",
            Self::Vietnamese => "Vietnamese",
            Self::Arabic => "Arabic",
            Self::Turkish => "Turkish",
            Self::Indonesian => "Indonesian",
            Self::Dutch => "Dutch",
            Self::Polish => "Polish",
            Self::Swedish => "Swedish",
            Self::Danish => "Danish",
            Self::Norwegian => "Norwegian",
            Self::Czech => "Czech",
            Self::Romanian => "Romanian",
            Self::Malay => "Malay",
        }
    }

    /// Vision framework language identifiers (`en-US`, `zh-Hans`, …).
    pub fn vision_ids(self) -> &'static [&'static str] {
        match self {
            Self::Auto => &[],
            Self::English => &["en-US"],
            Self::SimplifiedChinese => &["zh-Hans"],
            Self::TraditionalChinese => &["zh-Hant"],
            Self::CantoneseSimplified => &["yue-Hans"],
            Self::CantoneseTraditional => &["yue-Hant"],
            Self::Japanese => &["ja-JP"],
            Self::Korean => &["ko-KR"],
            Self::French => &["fr-FR"],
            Self::German => &["de-DE"],
            Self::Spanish => &["es-ES"],
            Self::Italian => &["it-IT"],
            Self::Portuguese => &["pt-BR"],
            Self::Russian => &["ru-RU"],
            Self::Ukrainian => &["uk-UA"],
            Self::Thai => &["th-TH"],
            Self::Vietnamese => &["vi-VT"],
            Self::Arabic => &["ar-SA"],
            Self::Turkish => &["tr-TR"],
            Self::Indonesian => &["id-ID"],
            Self::Dutch => &["nl-NL"],
            Self::Polish => &["pl-PL"],
            Self::Swedish => &["sv-SE"],
            Self::Danish => &["da-DK"],
            Self::Norwegian => &["no-NO"],
            Self::Czech => &["cs-CZ"],
            Self::Romanian => &["ro-RO"],
            Self::Malay => &["ms-MY"],
        }
    }

    /// Parse from a serde kebab-case string (e.g. `"simplified-chinese"`).
    fn from_config_str(s: &str) -> Option<Self> {
        match s.trim() {
            "auto" => Some(Self::Auto),
            "english" => Some(Self::English),
            "simplified-chinese" => Some(Self::SimplifiedChinese),
            "traditional-chinese" => Some(Self::TraditionalChinese),
            "cantonese-simplified" => Some(Self::CantoneseSimplified),
            "cantonese-traditional" => Some(Self::CantoneseTraditional),
            "japanese" => Some(Self::Japanese),
            "korean" => Some(Self::Korean),
            "french" => Some(Self::French),
            "german" => Some(Self::German),
            "spanish" => Some(Self::Spanish),
            "italian" => Some(Self::Italian),
            "portuguese" => Some(Self::Portuguese),
            "russian" => Some(Self::Russian),
            "ukrainian" => Some(Self::Ukrainian),
            "thai" => Some(Self::Thai),
            "vietnamese" => Some(Self::Vietnamese),
            "arabic" => Some(Self::Arabic),
            "turkish" => Some(Self::Turkish),
            "indonesian" => Some(Self::Indonesian),
            "dutch" => Some(Self::Dutch),
            "polish" => Some(Self::Polish),
            "swedish" => Some(Self::Swedish),
            "danish" => Some(Self::Danish),
            "norwegian" => Some(Self::Norwegian),
            "czech" => Some(Self::Czech),
            "romanian" => Some(Self::Romanian),
            "malay" => Some(Self::Malay),
            _ => None,
        }
    }

    /// Map a BCP-47 locale tag (such as `"zh-Hans-CN"`, `"en-US"`, `"ja-JP"`)
    /// to a concrete Vision `RecognitionLanguage`.
    pub fn from_bcp47_tag(tag: &str) -> Option<Self> {
        let normalized = tag.trim().replace('_', "-").to_ascii_lowercase();
        let parts: Vec<&str> = normalized.split('-').collect();
        let primary = *parts.first()?;

        match primary {
            "zh" => {
                if parts.contains(&"hant")
                    || parts.contains(&"tw")
                    || parts.contains(&"hk")
                    || parts.contains(&"mo")
                {
                    Some(Self::TraditionalChinese)
                } else {
                    Some(Self::SimplifiedChinese)
                }
            }
            "yue" => {
                if parts.contains(&"hans") || parts.contains(&"cn") {
                    Some(Self::CantoneseSimplified)
                } else {
                    Some(Self::CantoneseTraditional)
                }
            }
            "en" => Some(Self::English),
            "ja" => Some(Self::Japanese),
            "ko" => Some(Self::Korean),
            "fr" => Some(Self::French),
            "de" => Some(Self::German),
            "es" => Some(Self::Spanish),
            "it" => Some(Self::Italian),
            "pt" => Some(Self::Portuguese),
            "ru" => Some(Self::Russian),
            "uk" => Some(Self::Ukrainian),
            "th" => Some(Self::Thai),
            "vi" => Some(Self::Vietnamese),
            "ar" | "ars" => Some(Self::Arabic),
            "tr" => Some(Self::Turkish),
            "id" => Some(Self::Indonesian),
            "nl" => Some(Self::Dutch),
            "pl" => Some(Self::Polish),
            "sv" => Some(Self::Swedish),
            "da" => Some(Self::Danish),
            "no" | "nb" | "nn" => Some(Self::Norwegian),
            "cs" => Some(Self::Czech),
            "ro" => Some(Self::Romanian),
            "ms" => Some(Self::Malay),
            _ => None,
        }
    }

    /// True if Vision supports this language on the current macOS system.
    /// When `supported_ids` is empty (e.g. query failed), conservatively returns `true`.
    pub fn is_supported_by(self, supported_ids: &[String]) -> bool {
        if self == Self::Auto || supported_ids.is_empty() {
            return true;
        }
        self.vision_ids()
            .iter()
            .any(|id| supported_ids.iter().any(|s| s == id))
    }

    /// True ONLY for the 6 Latin languages supported by Apple Vision's
    /// `VNRequestTextRecognitionLevel::Fast` mode (`en-US`, `fr-FR`, `de-DE`,
    /// `es-ES`, `it-IT`, `pt-BR`).
    pub fn supports_fast_mode(self) -> bool {
        matches!(
            self,
            Self::English
                | Self::French
                | Self::German
                | Self::Spanish
                | Self::Italian
                | Self::Portuguese
        )
    }
}

fn deserialize_legacy_language<'de, D>(
    deserializer: D,
) -> std::result::Result<RecognitionLanguage, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    Ok(RecognitionLanguage::from_config_str(&raw).unwrap_or(RecognitionLanguage::Auto))
}

fn deserialize_language_list<'de, D>(
    deserializer: D,
) -> std::result::Result<Vec<RecognitionLanguage>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Vec::<String>::deserialize(deserializer)?;
    let mut out = Vec::new();
    for item in raw {
        if let Some(lang) = RecognitionLanguage::from_config_str(&item)
            && lang != RecognitionLanguage::Auto
            && !out.contains(&lang)
        {
            out.push(lang);
        }
    }
    Ok(out)
}

/// Derive a sensible default priority list from BCP-47 preferred language tags.
/// Always includes `English` as a secondary fallback when not already present
/// (e.g. Chinese macOS `["zh-Hans-CN"]` → `[SimplifiedChinese, English]`).
pub fn default_languages_from_preferred_tags(tags: &[String]) -> Vec<RecognitionLanguage> {
    let mut out = Vec::new();
    for tag in tags {
        if let Some(lang) = RecognitionLanguage::from_bcp47_tag(tag)
            && lang != RecognitionLanguage::Auto
            && !out.contains(&lang)
        {
            out.push(lang);
            if out.len() >= MAX_SYSTEM_DEFAULT_LANGUAGES {
                break;
            }
        }
    }
    if !out.contains(&RecognitionLanguage::English) {
        if out.len() >= MAX_SYSTEM_DEFAULT_LANGUAGES {
            out.pop();
        }
        out.push(RecognitionLanguage::English);
    }
    if out.is_empty() {
        out.push(RecognitionLanguage::English);
    }
    out
}

/// Read the system's preferred locale tags (`NSLocale::preferredLanguages()` on macOS).
pub fn system_preferred_language_tags() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        let langs = objc2_foundation::NSLocale::preferredLanguages();
        let tags: Vec<String> = langs.iter().map(|s| s.to_string()).collect();
        if !tags.is_empty() {
            return tags;
        }
    }

    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var)
            && !val.is_empty()
        {
            let cleaned = val.split('.').next().unwrap_or(&val).to_string();
            return vec![cleaned];
        }
    }

    vec!["en-US".to_string()]
}

pub fn system_preferred_languages() -> Vec<RecognitionLanguage> {
    default_languages_from_preferred_tags(&system_preferred_language_tags())
}

/// Convert an ordered list of `RecognitionLanguage`s into deduplicated Vision
/// language identifiers, optionally filtering against the runtime-supported
/// list from `VNRecognizeTextRequest::supportedRecognitionLanguagesAndReturnError()`.
pub fn filter_vision_language_ids(
    languages: &[RecognitionLanguage],
    supported_ids: &[String],
) -> Vec<String> {
    let mut ids = Vec::new();
    for &lang in languages {
        for &id in lang.vision_ids() {
            let allowed =
                supported_ids.is_empty() || supported_ids.iter().any(|supported| supported == id);
            if allowed && !ids.iter().any(|existing| existing == id) {
                ids.push(id.to_string());
            }
        }
    }
    ids
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyBindings {
    pub capture_text: Hotkey,
    pub capture_with_line_breaks: Option<Hotkey>,
    pub capture_without_line_breaks: Option<Hotkey>,
    pub capture_previous: Option<Hotkey>,
    pub capture_qr: Option<Hotkey>,
    pub capture_with_speech: Option<Hotkey>,
    pub toggle_additive: Option<Hotkey>,
    pub clear_additive: Option<Hotkey>,
    pub stop_speaking: Option<Hotkey>,
}

impl Default for HotkeyBindings {
    fn default() -> Self {
        Self {
            capture_text: Hotkey::parse("cmd-shift-2").expect("default hotkey"),
            capture_with_line_breaks: None,
            capture_without_line_breaks: None,
            capture_previous: None,
            capture_qr: None,
            capture_with_speech: None,
            toggle_additive: None,
            clear_additive: None,
            stop_speaking: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotkey {
    pub key: String,
    pub cmd: bool,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Hotkey {
    pub fn parse(s: &str) -> Option<Self> {
        let mut cmd = false;
        let mut shift = false;
        let mut alt = false;
        let mut ctrl = false;
        let mut key = None;
        for part in s.to_lowercase().split(['-', '+', ' ']) {
            match part {
                "" => {}
                "cmd" | "command" | "meta" | "super" => cmd = true,
                "shift" => shift = true,
                "alt" | "option" | "opt" => alt = true,
                "ctrl" | "control" | "controlkey" => ctrl = true,
                other => key = Some(other.to_string()),
            }
        }
        Some(Self {
            key: key?,
            cmd,
            shift,
            alt,
            ctrl,
        })
    }

    pub fn display(&self) -> String {
        let mut out = String::new();
        if self.ctrl {
            out.push('⌃');
        }
        if self.alt {
            out.push('⌥');
        }
        if self.shift {
            out.push('⇧');
        }
        if self.cmd {
            out.push('⌘');
        }
        out.push_str(&self.key.to_uppercase());
        out
    }

    pub fn as_binding_string(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("ctrl");
        }
        if self.alt {
            parts.push("alt");
        }
        if self.shift {
            parts.push("shift");
        }
        if self.cmd {
            parts.push("cmd");
        }
        parts.push(self.key.as_str());
        parts.join("-")
    }
}

impl AppSettings {
    pub fn config_path() -> Result<PathBuf> {
        let dirs = directories::ProjectDirs::from("app", "GPUI", "TextSniper")
            .context("could not resolve config directory")?;
        Ok(dirs.config_dir().join("settings.toml"))
    }

    pub fn load() -> Self {
        match Self::try_load() {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!("using default settings: {err:#}");
                Self::default()
            }
        }
    }

    pub fn try_load() -> Result<Self> {
        let path = Self::config_path()?;
        if !path.exists() {
            let defaults = Self::default();
            defaults.save()?;
            return Ok(defaults);
        }
        let raw = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        toml::from_str(&raw).context("parse settings.toml")
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::config_path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let raw = toml::to_string_pretty(self)?;
        fs::write(&path, raw).with_context(|| format!("write {}", path.display()))
    }

    /// Return the explicitly configured priority list (honoring the legacy
    /// `recognition_language` field if `recognition_languages` is empty).
    /// Returns an empty `Vec` when using automatic system language derivation.
    pub fn configured_languages(&self) -> Vec<RecognitionLanguage> {
        let mut out = Vec::new();
        for &lang in &self.recognition_languages {
            if lang != RecognitionLanguage::Auto && !out.contains(&lang) {
                out.push(lang);
            }
        }
        if out.is_empty() && self.recognition_language != RecognitionLanguage::Auto {
            out.push(self.recognition_language);
        }
        out
    }

    pub fn is_using_automatic_languages(&self) -> bool {
        self.configured_languages().is_empty()
    }

    /// Update the ordered multi-language priority list and keep the legacy
    /// `recognition_language` field synchronized with the primary entry.
    pub fn set_recognition_languages(&mut self, langs: Vec<RecognitionLanguage>) {
        let mut clean = Vec::new();
        for lang in langs {
            if lang != RecognitionLanguage::Auto && !clean.contains(&lang) {
                clean.push(lang);
            }
        }
        self.recognition_language = clean.first().copied().unwrap_or(RecognitionLanguage::Auto);
        self.recognition_languages = clean;
    }

    /// Resolve the effective ordered recognition language list, falling back to
    /// the provided system preferred language tags when uncustomized.
    pub fn effective_recognition_languages_with_system(
        &self,
        system_tags: &[String],
    ) -> Vec<RecognitionLanguage> {
        let configured = self.configured_languages();
        if !configured.is_empty() {
            configured
        } else {
            default_languages_from_preferred_tags(system_tags)
        }
    }

    /// Resolve the effective ordered recognition languages using the current OS
    /// preferred languages when uncustomized.
    pub fn effective_recognition_languages(&self) -> Vec<RecognitionLanguage> {
        let configured = self.configured_languages();
        if !configured.is_empty() {
            configured
        } else {
            system_preferred_languages()
        }
    }

    /// Resolve the ordered Vision language identifiers, filtered against the
    /// languages supported by the current macOS Vision runtime.
    pub fn effective_vision_language_ids(&self, supported_ids: &[String]) -> Vec<String> {
        let langs = self.effective_recognition_languages();
        filter_vision_language_ids(&langs, supported_ids)
    }

    /// Return `true` only when `fast_recognition_mode` is enabled AND every
    /// effective recognition language belongs to the 6 Latin languages
    /// supported by Vision's `Fast` mode (`en-US`, `fr-FR`, `de-DE`, `es-ES`,
    /// `it-IT`, `pt-BR`). Any CJK or non-Latin language forces safe fallback
    /// to `Accurate`.
    pub fn should_use_fast_recognition_with_system(&self, system_tags: &[String]) -> bool {
        if !self.fast_recognition_mode {
            return false;
        }
        let effective = self.effective_recognition_languages_with_system(system_tags);
        !effective.is_empty() && effective.iter().all(|l| l.supports_fast_mode())
    }

    /// Runtime variant of [`Self::should_use_fast_recognition_with_system`] using
    /// the current OS preferred languages when uncustomized.
    pub fn should_use_fast_recognition(&self) -> bool {
        if !self.fast_recognition_mode {
            return false;
        }
        let effective = self.effective_recognition_languages();
        !effective.is_empty() && effective.iter().all(|l| l.supports_fast_mode())
    }

    /// Join OCR lines into a paragraph when keep_line_breaks is off.
    pub fn format_text(&self, lines: &[String]) -> String {
        if self.keep_line_breaks {
            lines.join("\n")
        } else {
            join_as_paragraph(lines)
        }
    }
}

/// Parse user-entered custom vocabulary words separated by newlines or commas
/// (ASCII `,` or fullwidth `，`), trimming whitespace and deduplicating while
/// preserving order.
pub fn parse_custom_words(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in raw.split(['\n', '\r', ',', '，']) {
        let word = token.trim();
        if !word.is_empty() && !out.iter().any(|existing: &String| existing == word) {
            out.push(word.to_string());
        }
    }
    out
}

/// Format saved custom vocabulary words for multi-line editing.
pub fn format_custom_words(words: &[String]) -> String {
    words.join("\n")
}

fn is_english_line_wrap_hyphen(prev: &str, next: &str) -> bool {
    let Some(before_hyphen) = prev.strip_suffix('-') else {
        return false;
    };
    let Some(char_before_hyphen) = before_hyphen.chars().next_back() else {
        return false;
    };
    let Some(next_first) = next.chars().next() else {
        return false;
    };
    if !char_before_hyphen.is_ascii_alphabetic() || !next_first.is_ascii_lowercase() {
        return false;
    }
    // Protect CLI options like `--output-` or `-f-` from having `-` stripped.
    let last_token = prev.split_whitespace().next_back().unwrap_or("");
    !last_token.starts_with('-')
}

pub(crate) fn join_as_paragraph(lines: &[String]) -> String {
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            continue;
        }
        if i > 0 && !out.is_empty() && !out.ends_with('\n') {
            // Hyphenated English line wrap: "exam-\nple" → "example"
            if is_english_line_wrap_hyphen(&out, trimmed) {
                out.pop();
            } else if let (Some(prev_ch), Some(next_ch)) =
                (out.chars().next_back(), trimmed.chars().next())
                && needs_space_between(prev_ch, next_ch)
            {
                out.push(' ');
            }
        }
        out.push_str(trimmed);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_hotkey() {
        let hk = Hotkey::parse("cmd-shift-2").unwrap();
        assert!(hk.cmd && hk.shift && !hk.alt && !hk.ctrl);
        assert_eq!(hk.key, "2");
    }

    #[test]
    fn joins_paragraph_and_english_wrap_hyphens() {
        let text =
            join_as_paragraph(&["This is a hyphen-".into(), "ated word across lines.".into()]);
        assert_eq!(text, "This is a hyphenated word across lines.");
    }

    #[test]
    fn joins_cjk_kana_and_fullwidth_punctuation_without_spaces() {
        assert_eq!(
            join_as_paragraph(&["这是一段".into(), "中文文本。".into()]),
            "这是一段中文文本。"
        );
        assert_eq!(
            join_as_paragraph(&["你好，".into(), "世界！".into()]),
            "你好，世界！"
        );
        assert_eq!(
            join_as_paragraph(&["今日は".into(), "いい天気です".into()]),
            "今日はいい天気です"
        );
        assert_eq!(
            join_as_paragraph(&["版本号：".into(), "v1.2.3".into()]),
            "版本号：v1.2.3"
        );
        assert_eq!(
            join_as_paragraph(&[
                "使用 Apple".into(),
                "Vision 进行".into(),
                "OCR 识别".into(),
            ]),
            "使用 Apple Vision 进行 OCR 识别"
        );
        assert_eq!(
            join_as_paragraph(&[
                "第一段第一行".into(),
                "第一段第二行".into(),
                "".into(),
                "第二段内容".into(),
            ]),
            "第一段第一行第一段第二行\n第二段内容"
        );
    }

    #[test]
    fn preserves_cli_flags_dashes_minus_and_compounds() {
        // Double dash CLI separator
        assert_eq!(
            join_as_paragraph(&["cargo test --".into(), "nocapture".into()]),
            "cargo test -- nocapture"
        );
        // CLI flag ending with hyphen
        assert_eq!(
            join_as_paragraph(&["--output-".into(), "dir".into()]),
            "--output- dir"
        );
        // Standalone minus / en-dash
        assert_eq!(
            join_as_paragraph(&["value -".into(), "other".into()]),
            "value - other"
        );
        // Numeric subtraction / date
        assert_eq!(
            join_as_paragraph(&["x = 10-".into(), "5".into()]),
            "x = 10- 5"
        );
        // Uppercase compound / technical identifier
        assert_eq!(
            join_as_paragraph(&["TextSniper-".into(), "Pro".into()]),
            "TextSniper- Pro"
        );
        assert_eq!(
            join_as_paragraph(&["UTF-".into(), "8".into()]),
            "UTF- 8"
        );
    }

    #[test]
    fn old_settings_default_ui_language_and_correction() {
        let settings: AppSettings = toml::from_str("keep_line_breaks = false\n").unwrap();
        assert_eq!(settings.ui_language, UiLanguage::System);
        assert!(!settings.keep_line_breaks);
        assert!(settings.uses_language_correction);
        assert!(settings.auto_detect_language);
        assert_eq!(settings.recognition_language, RecognitionLanguage::Auto);
        assert!(settings.recognition_languages.is_empty());
    }

    #[test]
    fn backward_compatible_with_legacy_single_recognition_language() {
        let settings: AppSettings =
            toml::from_str("recognition_language = \"simplified-chinese\"\n").unwrap();
        assert_eq!(
            settings.recognition_language,
            RecognitionLanguage::SimplifiedChinese
        );
        assert_eq!(
            settings.configured_languages(),
            vec![RecognitionLanguage::SimplifiedChinese]
        );
        assert_eq!(
            settings.effective_recognition_languages_with_system(&["en-US".into()]),
            vec![RecognitionLanguage::SimplifiedChinese]
        );
    }

    #[test]
    fn gracefully_handles_removed_finnish_and_hindi_in_legacy_config() {
        let s1: AppSettings = toml::from_str("recognition_language = \"finnish\"\n").unwrap();
        assert_eq!(s1.recognition_language, RecognitionLanguage::Auto);
        assert!(s1.is_using_automatic_languages());

        let s2: AppSettings =
            toml::from_str("recognition_languages = [\"hindi\", \"english\", \"simplified-chinese\"]\n")
                .unwrap();
        assert_eq!(
            s2.configured_languages(),
            vec![
                RecognitionLanguage::English,
                RecognitionLanguage::SimplifiedChinese
            ]
        );
    }

    #[test]
    fn parses_ordered_multi_language_priority_and_filters_supported_ids() {
        let settings: AppSettings = toml::from_str(
            r#"
uses_language_correction = false
recognition_languages = ["simplified-chinese", "english", "japanese"]
"#,
        )
        .unwrap();
        assert!(!settings.uses_language_correction);
        assert_eq!(
            settings.configured_languages(),
            vec![
                RecognitionLanguage::SimplifiedChinese,
                RecognitionLanguage::English,
                RecognitionLanguage::Japanese,
            ]
        );

        let supported = vec!["en-US".to_string(), "zh-Hans".to_string()];
        let filtered = filter_vision_language_ids(&settings.configured_languages(), &supported);
        assert_eq!(filtered, vec!["zh-Hans", "en-US"]);
    }

    #[test]
    fn derives_system_default_priority_languages() {
        assert_eq!(
            default_languages_from_preferred_tags(&["zh-Hans-CN".into()]),
            vec![
                RecognitionLanguage::SimplifiedChinese,
                RecognitionLanguage::English
            ]
        );
        assert_eq!(
            default_languages_from_preferred_tags(&["zh-Hant-TW".into(), "en-US".into()]),
            vec![
                RecognitionLanguage::TraditionalChinese,
                RecognitionLanguage::English
            ]
        );
        assert_eq!(
            default_languages_from_preferred_tags(&["ja-JP".into()]),
            vec![RecognitionLanguage::Japanese, RecognitionLanguage::English]
        );
        assert_eq!(
            default_languages_from_preferred_tags(&["en-US".into()]),
            vec![RecognitionLanguage::English]
        );
    }

    #[test]
    fn setting_recognition_languages_keeps_legacy_field_synced() {
        let mut settings = AppSettings::default();
        settings.set_recognition_languages(vec![
            RecognitionLanguage::SimplifiedChinese,
            RecognitionLanguage::English,
            RecognitionLanguage::SimplifiedChinese, // duplicate stripped
        ]);
        assert_eq!(
            settings.recognition_languages,
            vec![
                RecognitionLanguage::SimplifiedChinese,
                RecognitionLanguage::English
            ]
        );
        assert_eq!(
            settings.recognition_language,
            RecognitionLanguage::SimplifiedChinese
        );

        settings.set_recognition_languages(Vec::new());
        assert!(settings.recognition_languages.is_empty());
        assert_eq!(settings.recognition_language, RecognitionLanguage::Auto);
    }

    #[test]
    fn settings_toml_round_trip_preserves_new_fields() {
        let mut original = AppSettings::default();
        assert!(original.uses_language_correction);
        assert!(original.freeze_screen_on_capture);
        assert!(!original.fast_recognition_mode);
        original.uses_language_correction = false;
        original.freeze_screen_on_capture = false;
        original.fast_recognition_mode = true;
        original.custom_words = vec!["GPUI".into(), "TextSniper".into()];
        original.set_recognition_languages(vec![
            RecognitionLanguage::CantoneseSimplified,
            RecognitionLanguage::English,
        ]);

        let encoded = toml::to_string_pretty(&original).expect("serialize settings");
        let decoded: AppSettings = toml::from_str(&encoded).expect("deserialize settings");
        assert!(!decoded.uses_language_correction);
        assert!(!decoded.freeze_screen_on_capture);
        assert!(decoded.fast_recognition_mode);
        assert_eq!(decoded.custom_words, vec!["GPUI", "TextSniper"]);
        assert_eq!(
            decoded.configured_languages(),
            vec![
                RecognitionLanguage::CantoneseSimplified,
                RecognitionLanguage::English,
            ]
        );
        assert_eq!(
            decoded.recognition_language,
            RecognitionLanguage::CantoneseSimplified
        );
    }

    #[test]
    fn backward_compatible_p1_defaults_when_missing_from_old_settings_toml() {
        let legacy: AppSettings = toml::from_str(
            r#"
keep_line_breaks = true
recognition_language = "english"
"#,
        )
        .unwrap();
        assert!(legacy.freeze_screen_on_capture);
        assert!(!legacy.fast_recognition_mode);
        assert!(legacy.uses_language_correction);
        assert!(legacy.custom_words.is_empty());
    }

    #[test]
    fn fast_mode_safety_gate_only_allows_six_latin_languages() {
        let allowed = [
            RecognitionLanguage::English,
            RecognitionLanguage::French,
            RecognitionLanguage::German,
            RecognitionLanguage::Spanish,
            RecognitionLanguage::Italian,
            RecognitionLanguage::Portuguese,
        ];
        for lang in RecognitionLanguage::CONCRETE {
            assert_eq!(
                lang.supports_fast_mode(),
                allowed.contains(lang),
                "unexpected fast mode support for {lang:?}"
            );
        }

        // Disabled by default even for pure English.
        let mut s = AppSettings::default();
        s.set_recognition_languages(vec![RecognitionLanguage::English]);
        assert!(!s.should_use_fast_recognition_with_system(&["en-US".into()]));

        // Enabled for pure Latin languages.
        s.fast_recognition_mode = true;
        assert!(s.should_use_fast_recognition_with_system(&["zh-Hans-CN".into()]));
        s.set_recognition_languages(vec![
            RecognitionLanguage::English,
            RecognitionLanguage::French,
            RecognitionLanguage::German,
            RecognitionLanguage::Spanish,
            RecognitionLanguage::Italian,
            RecognitionLanguage::Portuguese,
        ]);
        assert!(s.should_use_fast_recognition_with_system(&["zh-Hans-CN".into()]));

        // Must force Accurate whenever CJK or non-Latin language is included.
        for blocked in [
            RecognitionLanguage::SimplifiedChinese,
            RecognitionLanguage::TraditionalChinese,
            RecognitionLanguage::CantoneseSimplified,
            RecognitionLanguage::Japanese,
            RecognitionLanguage::Korean,
            RecognitionLanguage::Russian,
            RecognitionLanguage::Dutch,
            RecognitionLanguage::Arabic,
        ] {
            s.set_recognition_languages(vec![RecognitionLanguage::English, blocked]);
            assert!(
                !s.should_use_fast_recognition_with_system(&["en-US".into()]),
                "Fast mode must fall back to Accurate when {blocked:?} is active"
            );
        }

        // Automatic language mode on Chinese macOS must force Accurate.
        s.set_recognition_languages(Vec::new());
        assert!(!s.should_use_fast_recognition_with_system(&["zh-Hans-CN".into(), "en-US".into()]));
        assert!(!s.should_use_fast_recognition_with_system(&["ja-JP".into()]));
        // Automatic language mode on pure English/French macOS may use Fast.
        assert!(s.should_use_fast_recognition_with_system(&["en-US".into()]));
        assert!(s.should_use_fast_recognition_with_system(&["fr-FR".into(), "en-US".into()]));
    }

    #[test]
    fn parses_and_formats_custom_words() {
        let parsed = parse_custom_words("  GPUI, TextSniper，ScreenCaptureKit\nGPUI\n  \n  Ricinix , ");
        assert_eq!(
            parsed,
            vec!["GPUI", "TextSniper", "ScreenCaptureKit", "Ricinix"]
        );
        assert_eq!(
            format_custom_words(&parsed),
            "GPUI\nTextSniper\nScreenCaptureKit\nRicinix"
        );
        assert!(parse_custom_words("  , \n ， ").is_empty());
    }
}
