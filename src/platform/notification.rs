//! Success sound and lightweight reusable HUD confirmation window.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSFloatingWindowLevel, NSFont,
    NSFontWeightMedium, NSImage, NSImageSymbolConfiguration, NSImageView, NSScreen, NSSound,
    NSTextField, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
    NSVisualEffectView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

const HUD_DURATION: Duration = Duration::from_millis(1200);
const HUD_HEIGHT: f64 = 44.0;
const HUD_PADDING: f64 = 16.0;
const ICON_SIZE: f64 = 22.0;
const ICON_GAP: f64 = 7.0;
const HUD_MAX_WIDTH: f64 = 440.0;

pub enum HudKind {
    Success,
    Info,
    Warning,
    Error,
}

impl HudKind {
    fn symbol(self) -> (&'static str, Retained<NSColor>) {
        match self {
            Self::Success => ("checkmark.circle.fill", NSColor::systemGreenColor()),
            Self::Info => ("info.circle.fill", NSColor::systemBlueColor()),
            Self::Warning => (
                "exclamationmark.triangle.fill",
                NSColor::systemOrangeColor(),
            ),
            Self::Error => ("xmark.circle.fill", NSColor::systemRedColor()),
        }
    }
}

struct HudState {
    window: Retained<NSWindow>,
    icon: Retained<NSImageView>,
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

fn hud_frame(width: f64, mtm: MainThreadMarker) -> NSRect {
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
    NSRect::new(
        NSPoint::new(ox.round(), oy.round()),
        NSSize::new(width, HUD_HEIGHT),
    )
}

fn create_reusable_hud(mtm: MainThreadMarker) -> Option<HudState> {
    let initial_frame = NSRect::new(NSPoint::ZERO, NSSize::new(HUD_MAX_WIDTH, HUD_HEIGHT));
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

    // Clip the entire effect, including AppKit's material edge, to the capsule.
    let content = window.contentView()?;
    content.setWantsLayer(true);
    if let Some(layer) = content.layer() {
        layer.setCornerRadius(HUD_HEIGHT / 2.0);
        layer.setMasksToBounds(true);
    }
    let backdrop = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), initial_frame);
    backdrop.setMaterial(NSVisualEffectMaterial::Popover);
    backdrop.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    backdrop.setState(NSVisualEffectState::Active);
    backdrop.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    content.addSubview(&backdrop);

    let weight = unsafe { NSFontWeightMedium };
    let icon = NSImageView::initWithFrame(
        NSImageView::alloc(mtm),
        NSRect::new(
            NSPoint::new(HUD_PADDING, (HUD_HEIGHT - ICON_SIZE) / 2.0),
            NSSize::new(ICON_SIZE, ICON_SIZE),
        ),
    );
    icon.setSymbolConfiguration(Some(
        &NSImageSymbolConfiguration::configurationWithPointSize_weight(17.0, weight),
    ));
    content.addSubview(&icon);

    let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    label.setFont(Some(&NSFont::systemFontOfSize_weight(14.0, weight)));
    label.setTextColor(Some(&NSColor::labelColor()));
    content.addSubview(&label);

    Some(HudState {
        window,
        icon,
        label,
        expires_at: None,
    })
}

/// Show (or update) the single reusable HUD window without allocating or
/// destroying `NSWindow` / `NSTextField` objects on every recognition.
pub fn show_hud(kind: HudKind, message: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    HUD.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = create_reusable_hud(mtm);
        }
        let Some(state) = slot.as_mut() else { return };
        let (symbol, tint) = kind.symbol();
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(symbol),
            None,
        );
        state.icon.setImage(image.as_deref());
        state.icon.setContentTintColor(Some(&tint));
        state.label.setStringValue(&NSString::from_str(message));

        let text_x = HUD_PADDING
            + if image.is_some() {
                ICON_SIZE + ICON_GAP
            } else {
                0.0
            };
        let size = state.label.intrinsicContentSize();
        let width = (text_x + size.width.ceil() + HUD_PADDING).min(HUD_MAX_WIDTH);
        state.label.setFrame(NSRect::new(
            NSPoint::new(text_x, ((HUD_HEIGHT - size.height) / 2.0).round()),
            NSSize::new(width - text_x - HUD_PADDING, size.height),
        ));
        state.window.setFrame_display(hud_frame(width, mtm), true);
        state.window.orderFrontRegardless();
        state.expires_at = Some(Instant::now() + HUD_DURATION);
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
