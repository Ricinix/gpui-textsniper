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
pub mod preprocess;
mod status_item;
mod tts;

pub use barcode::recognize_barcodes;
pub use capture::{
    CapturedImage, DisplayInfo, FrozenDisplay, capture_all_displays, capture_region,
    crop_frozen_selection, displays, invalidate_filter_cache, prefetch_capture_filters,
};
pub use clipboard::{clear_clipboard, read_clipboard, write_clipboard};
pub use hotkeys::{HotkeyAction, HotkeyHub};
pub use login_item::set_launch_at_login;
pub use notification::{HudKind, play_success_sound, show_hud};
pub use ocr::{
    LOW_CONFIDENCE_THRESHOLD, OcrPassResult, average_confidence, pick_better_ocr_result,
    recognize_text, recognize_text_raw, recognize_text_raw_with_metrics,
    supported_recognition_languages, warmup_vision,
};
pub use overlay::{CaptureMode, CaptureOutcome, OverlaySession, SelectionRect};
pub use permission::{
    ensure_screen_recording, has_screen_recording, open_screen_recording_settings,
    request_screen_recording, reset_screen_recording, supports_screen_recording_reset,
};
pub use preprocess::{load_image_from_data, load_image_from_path};
pub use status_item::{MenuCommand, StatusItem};
pub use tts::{speak, stop_speaking};
