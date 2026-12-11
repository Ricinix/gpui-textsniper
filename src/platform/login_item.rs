//! Launch at login via `SMAppService.mainApp` (macOS 13+).
//!
//! Registration only succeeds when running from a signed `.app` bundle; a bare
//! `cargo run` binary is rejected by ServiceManagement.

use objc2_service_management::SMAppService;

pub fn set_launch_at_login(enabled: bool) -> bool {
    let service = unsafe { SMAppService::mainAppService() };
    let result = unsafe {
        if enabled {
            service.registerAndReturnError()
        } else {
            service.unregisterAndReturnError()
        }
    };
    match result {
        Ok(()) => true,
        Err(err) => {
            tracing::warn!(
                "SMAppService {} failed: {}",
                if enabled { "register" } else { "unregister" },
                err.localizedDescription()
            );
            false
        }
    }
}
