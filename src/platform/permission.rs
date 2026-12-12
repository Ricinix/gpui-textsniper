//! Screen Recording permission helpers.

use std::process::Command;

use anyhow::{Context, ensure};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSString, NSURL};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

const SCREEN_RECORDING_PANE: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
const BUNDLE_ID: &str = "app.gpui.textsniper";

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

pub fn supports_screen_recording_reset() -> bool {
    NSBundle::mainBundle()
        .bundleIdentifier()
        .is_some_and(|id| id.to_string() == BUNDLE_ID)
}

// Omitting the bundle ID would reset Screen Recording for ALL applications.
fn reset_command() -> Command {
    let mut command = Command::new("/usr/bin/tccutil");
    command.args(["reset", "ScreenCapture", BUNDLE_ID]);
    command
}

/// Call only after confirmation. Relaunch before requesting access again so
/// the current process's cached permission decision cannot mask the reset.
pub fn reset_screen_recording() -> anyhow::Result<()> {
    ensure!(supports_screen_recording_reset(), "Unexpected app bundle");
    let output = reset_command().output().context("Running tccutil")?;
    ensure!(
        output.status.success(),
        "tccutil failed ({}): {} {}",
        output.status,
        String::from_utf8_lossy(&output.stdout).trim(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_is_scoped_to_screen_capture_for_the_packaged_app() {
        let command = reset_command();
        assert_eq!(command.get_program(), "/usr/bin/tccutil");
        assert!(
            command
                .get_args()
                .eq(["reset", "ScreenCapture", "app.gpui.textsniper"])
        );
        let plist = include_str!("../../packaging/Info.plist");
        let (_, identifier) = plist.split_once("<key>CFBundleIdentifier</key>").unwrap();
        assert!(
            identifier
                .trim_start()
                .starts_with(&format!("<string>{BUNDLE_ID}</string>"))
        );
    }

    #[test]
    fn unbundled_test_binary_cannot_reset_permissions() {
        assert!(!supports_screen_recording_reset());
    }
}
