//! Success sound and lightweight HUD confirmation.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::{NSColor, NSFont, NSSound, NSTextField, NSWindow, NSWindowStyleMask};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

thread_local! {
    static HUD: RefCell<Option<(Retained<NSWindow>, Instant)>> = const { RefCell::new(None) };
}

pub fn play_success_sound() {
    // System "Tink" is a gentle confirmation; fall back silently.
    if let Some(sound) = NSSound::soundNamed(&NSString::from_str("Tink")) {
        sound.play();
    }
}

pub fn show_hud(message: &str) {
    let mtm = match MainThreadMarker::new() {
        Some(m) => m,
        None => return,
    };

    // Close any previous HUD.
    HUD.with(|h| {
        if let Some((win, _)) = h.borrow_mut().take() {
            win.orderOut(None);
            win.close();
        }
    });

    let width = 280.0f64;
    let height = 64.0f64;
    let screen = objc2_app_kit::NSScreen::mainScreen(mtm);
    let (ox, oy) = if let Some(screen) = screen {
        let f = screen.visibleFrame();
        (
            f.origin.x + (f.size.width - width) / 2.0,
            f.origin.y + f.size.height * 0.18,
        )
    } else {
        (200.0, 200.0)
    };

    let frame = NSRect::new(NSPoint::new(ox, oy), NSSize::new(width, height));
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless,
            objc2_app_kit::NSBackingStoreType::Buffered,
            false,
        )
    };
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setLevel(objc2_app_kit::NSFloatingWindowLevel);
    window.setIgnoresMouseEvents(true);
    window.setHasShadow(true);

    let content = window.contentView().unwrap();
    unsafe {
        let bg = NSColor::colorWithCalibratedRed_green_blue_alpha(0.12, 0.12, 0.14, 0.92);
        let _: () = msg_send![&*content, setWantsLayer: true];
        if let Some(layer) = content.layer() {
            let _: () = msg_send![&*layer, setBackgroundColor: bg.cgColor()];
            let _: () = msg_send![&*layer, setCornerRadius: 12.0f64];
        }
    }

    let label = unsafe {
        NSTextField::initWithFrame(
            NSTextField::alloc(mtm),
            NSRect::new(NSPoint::new(12.0, 16.0), NSSize::new(width - 24.0, 32.0)),
        )
    };
    label.setStringValue(&NSString::from_str(message));
    label.setBezeled(false);
    label.setDrawsBackground(false);
    label.setEditable(false);
    label.setSelectable(false);
    label.setAlignment(objc2_app_kit::NSTextAlignment::Center);
    if let Some(font) = NSFont::boldSystemFontOfSize(14.0) {
        label.setFont(Some(&font));
    }
    label.setTextColor(Some(&NSColor::whiteColor()));
    content.addSubview(&label);

    window.orderFrontRegardless();
    HUD.with(|h| *h.borrow_mut() = Some((window, Instant::now())));

    // Schedule dismiss on next polls from the app loop.
    let _ = Duration::from_millis(1200);
}

pub fn tick_hud() {
    HUD.with(|h| {
        let mut slot = h.borrow_mut();
        if let Some((win, started)) = slot.as_ref() {
            if started.elapsed() > Duration::from_millis(1200) {
                win.orderOut(None);
                win.close();
                *slot = None;
            }
        }
    });
}
