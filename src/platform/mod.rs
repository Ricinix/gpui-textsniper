//! macOS platform integrations (status item, hotkeys, capture, Vision, TTS).

mod barcode;
mod capture;
mod clipboard;
pub mod hotkeys;
mod login_item;
pub mod notification;
mod ocr;
mod overlay;
mod permission;
mod status_item;
mod tts;

pub use barcode::recognize_barcodes;
pub use capture::{CapturedImage, DisplayInfo, capture_region, displays};
pub use clipboard::{clear_clipboard, read_clipboard, write_clipboard};
pub use hotkeys::{HotkeyAction, HotkeyHub};
pub use login_item::set_launch_at_login;
pub use notification::{play_success_sound, show_hud};
pub use ocr::{recognize_text, supported_recognition_languages, warmup_vision};
pub use overlay::{CaptureMode, CaptureOutcome, OverlaySession, SelectionRect};
pub use permission::{
    ensure_screen_recording, has_screen_recording, open_screen_recording_settings,
    request_screen_recording,
};
pub use status_item::{MenuCommand, StatusItem};
pub use tts::{speak, stop_speaking};
