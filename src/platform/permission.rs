//! Screen Recording permission helpers.

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

const SCREEN_RECORDING_PANE: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

pub fn has_screen_recording() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Shows the system prompt the first time; afterwards it only reports the state.
pub fn request_screen_recording() -> bool {
    unsafe { CGRequestScreenCaptureAccess() }
}

pub fn open_screen_recording_settings() {
    if let Some(url) = NSURL::URLWithString(&NSString::from_str(SCREEN_RECORDING_PANE)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

pub fn ensure_screen_recording() -> Result<(), PermissionError> {
    if has_screen_recording() || request_screen_recording() {
        Ok(())
    } else {
        Err(PermissionError::Denied)
    }
}

#[derive(Debug)]
pub enum PermissionError {
    Denied,
}

impl std::fmt::Display for PermissionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Denied => write!(
                f,
                "Screen Recording permission is required. Enable GPUI TextSniper in System Settings → Privacy & Security → Screen Recording, then relaunch the app."
            ),
        }
    }
}

impl std::error::Error for PermissionError {}
