//! GPUI TextSniper — a macOS menu-bar OCR utility inspired by TextSniper.

pub mod i18n;
pub mod ocr_layout;
pub mod settings;

#[cfg(target_os = "macos")]
pub mod app;
#[cfg(target_os = "macos")]
pub mod history;
#[cfg(target_os = "macos")]
pub mod platform;
#[cfg(target_os = "macos")]
pub mod ui;

pub use settings::{AppSettings, Hotkey, RecognitionLanguage, UiLanguage};
