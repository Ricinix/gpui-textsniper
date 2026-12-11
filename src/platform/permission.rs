//! Screen Recording permission helpers.

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSString};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

pub fn has_screen_recording() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

pub fn request_screen_recording() -> bool {
    unsafe { CGRequestScreenCaptureAccess() }
}

pub fn open_screen_recording_settings() {
    // Prefer the deep link into Privacy → Screen Recording.
    let url = NSString::from_str(
        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
    );
    unsafe {
        let workspace = NSWorkspace::sharedWorkspace();
        let _ = workspace.openURL(&objc2_foundation::NSURL::URLWithString(&url).unwrap());
    }
}

pub fn ensure_screen_recording() -> Result<(), PermissionError> {
    if has_screen_recording() {
        return Ok(());
    }
    let granted = request_screen_recording();
    if granted || has_screen_recording() {
        return Ok(());
    }
    Err(PermissionError::Denied)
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
                "Screen Recording permission is required. Enable GPUI TextSniper in System Settings → Privacy & Security → Screen Recording."
            ),
        }
    }
}

impl std::error::Error for PermissionError {}

/// Keep a silent reference so the linker does not strip AppKit.
#[allow(dead_code)]
fn _keep_nsarray() {
    let _: &NSArray<NSString> = &NSArray::from_slice(&[]);
}
