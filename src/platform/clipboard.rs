//! System pasteboard helpers.

use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::NSString;

pub fn write_clipboard(text: &str) {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let value = NSString::from_str(text);
    let _ = pb.setString_forType(&value, unsafe { NSPasteboardTypeString });
}

pub fn read_clipboard() -> Option<String> {
    let pb = NSPasteboard::generalPasteboard();
    pb.stringForType(unsafe { NSPasteboardTypeString })
        .map(|s| s.to_string())
}

pub fn clear_clipboard() {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
}

/// Append text for Additive Clipboard mode.
pub fn append_clipboard(text: &str) {
    let existing = read_clipboard().unwrap_or_default();
    if existing.is_empty() {
        write_clipboard(text);
    } else {
        write_clipboard(&format!("{existing}\n{text}"));
    }
}
