//! Launch-at-login via a Login Items–style open-at-login helper.
//!
//! Uses `SMAppService` when available (macOS 13+), otherwise opens System Settings.

use objc2::runtime::AnyClass;
use objc2::{msg_send, sel};
use objc2_foundation::NSString;

pub fn set_launch_at_login(enabled: bool) -> bool {
    // Prefer SMAppService.mainApp on Ventura+.
    let Some(cls) = AnyClass::get("SMAppService") else {
        open_login_items_settings();
        return false;
    };
    unsafe {
        let service: *mut objc2::runtime::AnyObject = msg_send![cls, mainApp];
        if service.is_null() {
            open_login_items_settings();
            return false;
        }
        if enabled {
            // registerAndReturnError:
            let mut err: *mut objc2::runtime::AnyObject = std::ptr::null_mut();
            let ok: bool = msg_send![service, registerAndReturnError: &mut err];
            if !ok {
                tracing::warn!("SMAppService register failed");
                open_login_items_settings();
            }
            ok
        } else {
            let mut err: *mut objc2::runtime::AnyObject = std::ptr::null_mut();
            let ok: bool = msg_send![service, unregisterAndReturnError: &mut err];
            ok
        }
    }
}

fn open_login_items_settings() {
    let url =
        NSString::from_str("x-apple.systempreferences:com.apple.LoginItems-Settings.extension");
    unsafe {
        let workspace = objc2_app_kit::NSWorkspace::sharedWorkspace();
        if let Some(nsurl) = objc2_foundation::NSURL::URLWithString(&url) {
            let _ = workspace.openURL(&nsurl);
        }
    }
    let _ = sel!(openURL:);
}
