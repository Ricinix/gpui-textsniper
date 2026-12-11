//! Full-screen translucent capture overlay on every display.
//!
//! The overlay is non-blocking: `OverlaySession::begin` shows one borderless
//! window per screen and returns immediately. The result arrives later on the
//! channel passed in, so the GPUI event loop is never re-entered.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBezierPath, NSColor, NSCursor, NSEvent,
    NSEventModifierFlags, NSScreen, NSScreenSaverWindowLevel, NSView, NSWindow,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

const ESCAPE_KEY_CODE: u16 = 53;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    Text,
    TextKeepBreaks,
    TextJoinLines,
    TextRaw,
    Qr,
    TextWithSpeech,
}

/// A selection in global display coordinates: points, top-left origin at the
/// primary display (the Core Graphics / ScreenCaptureKit convention).
#[derive(Debug, Clone, Copy)]
pub struct SelectionRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl SelectionRect {
    pub fn is_meaningful(&self) -> bool {
        self.width >= 3.0 && self.height >= 3.0
    }
}

#[derive(Debug, Clone)]
pub enum CaptureOutcome {
    Selected {
        rect: SelectionRect,
        mode: CaptureMode,
    },
    Cancelled,
}

pub struct OverlayIvars {
    start: Cell<Option<NSPoint>>,
    current: Cell<Option<NSPoint>>,
    mode: Cell<CaptureMode>,
}

define_class!(
    // Borderless windows refuse key status by default, which would swallow Esc.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "GtsnOverlayWindow"]
    struct OverlayWindow;

    impl OverlayWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            true
        }
    }
);

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GtsnOverlayView"]
    #[ivars = OverlayIvars]
    struct OverlayView;

    impl OverlayView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::crosshairCursor());
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            self.ivars().start.set(Some(p));
            self.ivars().current.set(Some(p));
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            self.ivars().current.set(Some(p));
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let end = self.convertPoint_fromView(event.locationInWindow(), None);
            let start = self.ivars().start.get().unwrap_or(end);
            let mode = self.ivars().mode.get();
            let outcome = match self.window() {
                Some(window) => {
                    let rect = to_global_top_left(window.frame(), start, end, self.mtm());
                    if rect.is_meaningful() {
                        CaptureOutcome::Selected { rect, mode }
                    } else {
                        CaptureOutcome::Cancelled
                    }
                }
                None => CaptureOutcome::Cancelled,
            };
            finish(outcome);
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, _event: &NSEvent) {
            finish(CaptureOutcome::Cancelled);
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if event.keyCode() == ESCAPE_KEY_CODE {
                finish(CaptureOutcome::Cancelled);
                return;
            }
            if !event.modifierFlags().contains(NSEventModifierFlags::Command) {
                return;
            }
            let key = event
                .charactersIgnoringModifiers()
                .map(|s| s.to_string().to_lowercase())
                .unwrap_or_default();
            // In-capture toggles, as in TextSniper: ⌘L line breaks, ⌘S speech, ⌘R raw (no correction).
            let next = match (key.as_str(), self.ivars().mode.get()) {
                ("l", CaptureMode::TextJoinLines) => CaptureMode::TextKeepBreaks,
                ("l", _) => CaptureMode::TextJoinLines,
                ("s", CaptureMode::TextWithSpeech) => CaptureMode::Text,
                ("s", _) => CaptureMode::TextWithSpeech,
                ("r", CaptureMode::TextRaw) => CaptureMode::Text,
                ("r", _) => CaptureMode::TextRaw,
                _ => return,
            };
            set_mode_everywhere(next);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let bounds = self.bounds();
            let dim = NSColor::colorWithCalibratedRed_green_blue_alpha(0.0, 0.0, 0.0, 0.3);
            let selection = match (self.ivars().start.get(), self.ivars().current.get()) {
                (Some(a), Some(b)) => Some(NSRect::new(
                    NSPoint::new(a.x.min(b.x), a.y.min(b.y)),
                    NSSize::new((a.x - b.x).abs(), (a.y - b.y).abs()),
                )),
                _ => None,
            };

            dim.set();
            match selection {
                None => NSBezierPath::fillRect(bounds),
                Some(sel) => {
                    // Dim everything except the selection: below, above, left, right.
                    let (bx, by, bw, bh) =
                        (bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height);
                    let (sx, sy, sw, sh) =
                        (sel.origin.x, sel.origin.y, sel.size.width, sel.size.height);
                    for r in [
                        NSRect::new(NSPoint::new(bx, by), NSSize::new(bw, sy - by)),
                        NSRect::new(
                            NSPoint::new(bx, sy + sh),
                            NSSize::new(bw, by + bh - (sy + sh)),
                        ),
                        NSRect::new(NSPoint::new(bx, sy), NSSize::new(sx - bx, sh)),
                        NSRect::new(
                            NSPoint::new(sx + sw, sy),
                            NSSize::new(bx + bw - (sx + sw), sh),
                        ),
                    ] {
                        if r.size.width > 0.0 && r.size.height > 0.0 {
                            NSBezierPath::fillRect(r);
                        }
                    }
                    NSColor::colorWithCalibratedRed_green_blue_alpha(0.2, 0.6, 1.0, 1.0).set();
                    NSBezierPath::setDefaultLineWidth(1.5);
                    NSBezierPath::strokeRect(sel);
                }
            }
        }
    }
);

type OutcomeSender = async_channel::Sender<CaptureOutcome>;

struct Session {
    windows: Vec<Retained<OverlayWindow>>,
    views: Vec<Retained<OverlayView>>,
    tx: OutcomeSender,
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

/// Convert a drag inside one overlay window (view coordinates, bottom-left
/// origin) into global top-left coordinates.
fn to_global_top_left(
    window_frame: NSRect,
    a: NSPoint,
    b: NSPoint,
    mtm: MainThreadMarker,
) -> SelectionRect {
    let x = window_frame.origin.x + a.x.min(b.x);
    let cocoa_bottom = window_frame.origin.y + a.y.min(b.y);
    let width = (a.x - b.x).abs();
    let height = (a.y - b.y).abs();
    // Cocoa's global origin is the bottom-left of the primary screen (index 0),
    // while Core Graphics uses that screen's top-left.
    let primary_height = NSScreen::screens(mtm)
        .iter()
        .next()
        .map(|s| s.frame().size.height)
        .unwrap_or(0.0);
    SelectionRect {
        x,
        y: primary_height - (cocoa_bottom + height),
        width,
        height,
    }
}

fn set_mode_everywhere(mode: CaptureMode) {
    SESSION.with(|s| {
        if let Some(session) = s.borrow().as_ref() {
            for view in &session.views {
                view.ivars().mode.set(mode);
            }
        }
    });
}

fn finish(outcome: CaptureOutcome) {
    let session = SESSION.with(|s| s.borrow_mut().take());
    if let Some(session) = session {
        for window in &session.windows {
            window.orderOut(None);
            window.close();
        }
        let _ = session.tx.try_send(outcome);
    }
}

pub struct OverlaySession;

impl OverlaySession {
    pub fn is_active() -> bool {
        SESSION.with(|s| s.borrow().is_some())
    }

    /// Show the overlay on every screen. The outcome is sent on `tx`.
    pub fn begin(mode: CaptureMode, tx: OutcomeSender) {
        let mtm = MainThreadMarker::new().expect("overlay requires the main thread");
        if Self::is_active() {
            return;
        }

        let mut windows = Vec::new();
        let mut views = Vec::new();
        for screen in NSScreen::screens(mtm).iter() {
            let frame = screen.frame();
            let window: Retained<OverlayWindow> = unsafe {
                msg_send![
                    OverlayWindow::alloc(mtm),
                    initWithContentRect: frame,
                    styleMask: NSWindowStyleMask::Borderless,
                    backing: NSBackingStoreType::Buffered,
                    defer: false,
                ]
            };
            unsafe { window.setReleasedWhenClosed(false) };
            window.setLevel(NSScreenSaverWindowLevel);
            window.setOpaque(false);
            window.setBackgroundColor(Some(&NSColor::clearColor()));
            window.setHasShadow(false);
            window.setIgnoresMouseEvents(false);
            window.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::FullScreenAuxiliary
                    | NSWindowCollectionBehavior::Stationary,
            );
            // `frame` is in global coordinates; position exactly over the screen.
            window.setFrame_display(frame, false);

            let view = OverlayView::alloc(mtm).set_ivars(OverlayIvars {
                start: Cell::new(None),
                current: Cell::new(None),
                mode: Cell::new(mode),
            });
            let view: Retained<OverlayView> = unsafe {
                msg_send![
                    super(view),
                    initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), frame.size)
                ]
            };
            window.setContentView(Some(&view));
            window.makeKeyAndOrderFront(None);
            window.makeFirstResponder(Some(&view));
            windows.push(window);
            views.push(view);
        }

        if windows.is_empty() {
            let _ = tx.try_send(CaptureOutcome::Cancelled);
            return;
        }

        NSCursor::crosshairCursor().set();
        #[allow(deprecated)]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        SESSION.with(|s| *s.borrow_mut() = Some(Session { windows, views, tx }));
    }
}
