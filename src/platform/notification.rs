//! Success sound and lightweight reusable HUD confirmation window.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSFloatingWindowLevel, NSFont, NSScreen, NSSound, NSTextAlignment,
    NSTextField, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

const HUD_DURATION: Duration = Duration::from_millis(1200);
const HUD_HEIGHT: f64 = 64.0;
const HUD_MIN_WIDTH: f64 = 260.0;
const HUD_MAX_WIDTH: f64 = 440.0;

struct HudState {
    window: Retained<NSWindow>,
    label: Retained<NSTextField>,
    expires_at: Option<Instant>,
}

thread_local! {
    static HUD: RefCell<Option<HudState>> = const { RefCell::new(None) };
}

pub fn play_success_sound() {
    if let Some(sound) = NSSound::soundNamed(&NSString::from_str("Tink")) {
        sound.play();
    }
}

fn hud_frame_for_message(message: &str, mtm: MainThreadMarker) -> NSRect {
    let char_count = message.chars().count() as f64;
    let width = (char_count * 12.0 + 48.0).clamp(HUD_MIN_WIDTH, HUD_MAX_WIDTH);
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
    NSRect::new(NSPoint::new(ox, oy), NSSize::new(width, HUD_HEIGHT))
}

fn create_reusable_hud(initial_frame: NSRect, mtm: MainThreadMarker) -> Option<HudState> {
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            initial_frame,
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
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );

    let content = window.contentView()?;
    content.setWantsLayer(true);
    if let Some(layer) = content.layer() {
        let bg = NSColor::colorWithCalibratedRed_green_blue_alpha(0.12, 0.12, 0.14, 0.92);
        layer.setBackgroundColor(Some(&bg.CGColor()));
        layer.setCornerRadius(12.0);
    }

    let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    label.setFrame(NSRect::new(
        NSPoint::new(12.0, 20.0),
        NSSize::new(initial_frame.size.width - 24.0, 24.0),
    ));
    label.setAlignment(NSTextAlignment::Center);
    label.setFont(Some(&NSFont::boldSystemFontOfSize(14.0)));
    label.setTextColor(Some(&NSColor::whiteColor()));
    content.addSubview(&label);

    Some(HudState {
        window,
        label,
        expires_at: None,
    })
}

/// Show (or update) the single reusable HUD window without allocating or
/// destroying `NSWindow` / `NSTextField` objects on every recognition.
pub fn show_hud(message: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let frame = hud_frame_for_message(message, mtm);

    HUD.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = create_reusable_hud(frame, mtm);
        }
        if let Some(state) = slot.as_mut() {
            state.label.setStringValue(&NSString::from_str(message));
            state.label.setFrame(NSRect::new(
                NSPoint::new(12.0, 20.0),
                NSSize::new(frame.size.width - 24.0, 24.0),
            ));
            state.window.setFrame_display(frame, true);
            state.window.orderFrontRegardless();
            state.expires_at = Some(Instant::now() + HUD_DURATION);
        }
    });
}

/// Called periodically from the app loop to hide an expired HUD window while
/// keeping it alive for instant reuse on the next capture.
pub fn tick_hud() {
    HUD.with(|cell| {
        let mut slot = cell.borrow_mut();
        if let Some(state) = slot.as_mut()
            && state
                .expires_at
                .is_some_and(|deadline| Instant::now() >= deadline)
        {
            state.window.orderOut(None);
            state.expires_at = None;
        }
    });
}
