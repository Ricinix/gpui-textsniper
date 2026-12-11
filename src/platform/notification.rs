//! Success sound and lightweight HUD confirmation.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSFloatingWindowLevel, NSFont, NSScreen, NSSound, NSTextAlignment,
    NSTextField, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

const HUD_DURATION: Duration = Duration::from_millis(1200);

thread_local! {
    static HUD: RefCell<Option<(Retained<NSWindow>, Instant)>> = const { RefCell::new(None) };
}

pub fn play_success_sound() {
    if let Some(sound) = NSSound::soundNamed(&NSString::from_str("Tink")) {
        sound.play();
    }
}

fn close_hud() {
    HUD.with(|h| {
        if let Some((win, _)) = h.borrow_mut().take() {
            win.orderOut(None);
            win.close();
        }
    });
}

pub fn show_hud(message: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    close_hud();

    let width = 280.0f64;
    let height = 64.0f64;
    let (ox, oy) = match NSScreen::mainScreen(mtm) {
        Some(screen) => {
            let f = screen.visibleFrame();
            (
                f.origin.x + (f.size.width - width) / 2.0,
                f.origin.y + f.size.height * 0.18,
            )
        }
        None => (200.0, 200.0),
    };

    let frame = NSRect::new(NSPoint::new(ox, oy), NSSize::new(width, height));
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // The Rust side owns the window; AppKit must not also release it on close.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setLevel(NSFloatingWindowLevel);
    window.setIgnoresMouseEvents(true);
    window.setHasShadow(true);

    let Some(content) = window.contentView() else {
        return;
    };
    content.setWantsLayer(true);
    if let Some(layer) = content.layer() {
        let bg = NSColor::colorWithCalibratedRed_green_blue_alpha(0.12, 0.12, 0.14, 0.92);
        layer.setBackgroundColor(Some(&bg.CGColor()));
        layer.setCornerRadius(12.0);
    }

    let label = NSTextField::labelWithString(&NSString::from_str(message), mtm);
    label.setFrame(NSRect::new(
        NSPoint::new(12.0, 20.0),
        NSSize::new(width - 24.0, 24.0),
    ));
    label.setAlignment(NSTextAlignment::Center);
    label.setFont(Some(&NSFont::boldSystemFontOfSize(14.0)));
    label.setTextColor(Some(&NSColor::whiteColor()));
    content.addSubview(&label);

    window.orderFrontRegardless();
    HUD.with(|h| *h.borrow_mut() = Some((window, Instant::now())));
}

/// Called periodically from the app loop to dismiss an expired HUD.
pub fn tick_hud() {
    let expired = HUD.with(|h| {
        h.borrow()
            .as_ref()
            .is_some_and(|(_, started)| started.elapsed() > HUD_DURATION)
    });
    if expired {
        close_hud();
    }
}
