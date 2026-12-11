//! Persisted preferences matching TextSniper's General / Shortcuts surface.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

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
    pub auto_detect_language: bool,
    pub recognition_language: RecognitionLanguage,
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
            auto_detect_language: true,
            recognition_language: RecognitionLanguage::Auto,
            custom_words: Vec::new(),
            launch_at_login: false,
            hotkeys: HotkeyBindings::default(),
            recent_limit: 20,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecognitionLanguage {
    Auto,
    English,
    SimplifiedChinese,
    TraditionalChinese,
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
    Finnish,
    Hindi,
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
        Self::Finnish,
        Self::Hindi,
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
            Self::Finnish => "Finnish",
            Self::Hindi => "Hindi",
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
            Self::Finnish => &["fi-FI"],
            Self::Hindi => &["hi-IN"],
            Self::Czech => &["cs-CZ"],
            Self::Romanian => &["ro-RO"],
            Self::Malay => &["ms-MY"],
        }
    }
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

    /// Join OCR lines into a paragraph when keep_line_breaks is off.
    pub fn format_text(&self, lines: &[String]) -> String {
        if self.keep_line_breaks {
            lines.join("\n")
        } else {
            join_as_paragraph(lines)
        }
    }
}

fn join_as_paragraph(lines: &[String]) -> String {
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
            // Hyphenated line wrap: "exam-\nple" → "example"
            if out.ends_with('-') {
                out.pop();
            } else {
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
    fn joins_paragraph_and_hyphens() {
        let text =
            join_as_paragraph(&["This is a hyphen-".into(), "ated word across lines.".into()]);
        assert_eq!(text, "This is a hyphenated word across lines.");
    }

    #[test]
    fn old_settings_default_ui_language_to_system() {
        let settings: AppSettings = toml::from_str("keep_line_breaks = false\n").unwrap();
        assert_eq!(settings.ui_language, UiLanguage::System);
        assert!(!settings.keep_line_breaks);
    }
}
