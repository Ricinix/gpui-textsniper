//! Full-screen capture overlay on every display, supporting both live translucent
//! capture and zero-wait Freeze-Screen mode with GPU-backed `CALayer` backdrops.
//!
//! The overlay is non-blocking: `OverlaySession::begin` / `begin_with_frozen`
//! shows one borderless window per screen and returns immediately. The result
//! arrives later on the channel passed in, so the GPUI event loop is never re-entered.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBezierPath, NSColor, NSCursor, NSEvent,
    NSEventModifierFlags, NSScreen, NSScreenSaverWindowLevel, NSView, NSWindow,
    NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSNumber, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::CALayer;

use super::capture::{CapturedImage, FrozenDisplay, crop_frozen_selection};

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
        /// Zero-copy cropped image from the frozen screen snapshot when
        /// Freeze-Screen mode was active; `None` falls back to live capture.
        frozen_image: Option<CapturedImage>,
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
            match self.window() {
                Some(window) => {
                    let rect = to_global_top_left(window.frame(), start, end, self.mtm());
                    if rect.is_meaningful() {
                        finish_selected(rect, mode);
                    } else {
                        finish_cancelled();
                    }
                }
                None => finish_cancelled(),
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, _event: &NSEvent) {
            finish_cancelled();
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if event.keyCode() == ESCAPE_KEY_CODE {
                finish_cancelled();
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
    backdrop_layers: Vec<Retained<CALayer>>,
    frozen_displays: Vec<FrozenDisplay>,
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

fn screen_display_id(screen: &NSScreen) -> Option<u32> {
    let desc = screen.deviceDescription();
    let key = NSString::from_str("NSScreenNumber");
    let obj = desc.objectForKey(&key)?;
    let num: &NSNumber = obj.downcast_ref()?;
    Some(num.unsignedIntValue())
}

fn find_frozen_for_screen<'a>(
    screen: &NSScreen,
    primary_height: f64,
    frozen_displays: &'a [FrozenDisplay],
) -> Option<&'a FrozenDisplay> {
    if let Some(id) = screen_display_id(screen)
        && let Some(found) = frozen_displays.iter().find(|f| f.display.id == id)
    {
        return Some(found);
    }
    // Coordinate fallback matching top-left CGDisplayBounds.
    let frame = screen.frame();
    let cg_x = frame.origin.x;
    let cg_y = primary_height - (frame.origin.y + frame.size.height);
    frozen_displays.iter().find(|f| {
        (f.display.x - cg_x).abs() < 2.0
            && (f.display.y - cg_y).abs() < 2.0
            && (f.display.width - frame.size.width).abs() < 2.0
            && (f.display.height - frame.size.height).abs() < 2.0
    })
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

fn teardown_session(mut session: Session) -> OutcomeSender {
    // Release GPU layer references to full-screen frozen snapshots immediately.
    for layer in &session.backdrop_layers {
        unsafe { layer.setContents(None) };
    }
    session.backdrop_layers.clear();
    session.frozen_displays.clear();

    for window in &session.windows {
        window.orderOut(None);
        window.close();
    }
    session.tx
}

fn finish_selected(rect: SelectionRect, mode: CaptureMode) {
    let session = SESSION.with(|s| s.borrow_mut().take());
    if let Some(session) = session {
        let frozen_image = if !session.frozen_displays.is_empty() {
            match crop_frozen_selection(&session.frozen_displays, rect) {
                Ok(img) => Some(img),
                Err(err) => {
                    tracing::debug!(
                        "failed to crop frozen snapshot ({err:#}); falling back to live capture"
                    );
                    None
                }
            }
        } else {
            None
        };
        let tx = teardown_session(session);
        let _ = tx.try_send(CaptureOutcome::Selected {
            rect,
            mode,
            frozen_image,
        });
    }
}

fn finish_cancelled() {
    let session = SESSION.with(|s| s.borrow_mut().take());
    if let Some(session) = session {
        let tx = teardown_session(session);
        let _ = tx.try_send(CaptureOutcome::Cancelled);
    }
}

pub struct OverlaySession;

impl OverlaySession {
    pub fn is_active() -> bool {
        SESSION.with(|s| s.borrow().is_some())
    }

    /// Show the live translucent overlay on every screen.
    pub fn begin(mode: CaptureMode, tx: OutcomeSender) {
        Self::begin_with_frozen(mode, tx, Vec::new());
    }

    /// Show the overlay on every screen, optionally displaying per-display
    /// frozen full-screen `CGImage` snapshots as GPU-backed static backdrops.
    pub fn begin_with_frozen(
        mode: CaptureMode,
        tx: OutcomeSender,
        frozen_displays: Vec<FrozenDisplay>,
    ) {
        let mtm = MainThreadMarker::new().expect("overlay requires the main thread");
        if Self::is_active() {
            drop(frozen_displays);
            return;
        }

        let screens = NSScreen::screens(mtm);
        let primary_height = screens
            .iter()
            .next()
            .map(|s| s.frame().size.height)
            .unwrap_or(0.0);

        let mut windows = Vec::new();
        let mut views = Vec::new();
        let mut backdrop_layers = Vec::new();

        for screen in screens.iter() {
            let frame = screen.frame();
            let content_bounds = NSRect::new(NSPoint::new(0.0, 0.0), frame.size);
            let frozen = find_frozen_for_screen(&screen, primary_height, &frozen_displays);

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
            // Show the capture overlay at full size as soon as it is ordered front.
            window.setAnimationBehavior(NSWindowAnimationBehavior::None);
            window.setLevel(NSScreenSaverWindowLevel);
            window.setOpaque(frozen.is_some());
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
                    initWithFrame: content_bounds
                ]
            };

            if let Some(frozen_disp) = frozen {
                // Place the frozen full-screen CGImage on a GPU-backed CALayer
                // container underneath `OverlayView` so mouse drag redraws only
                // the lightweight dim mask + selection rect at full refresh rate.
                let container = NSView::initWithFrame(NSView::alloc(mtm), content_bounds);
                container.setWantsLayer(true);
                if let Some(layer) = container.layer() {
                    let cg_ptr: *const CGImage = frozen_disp.image.cg_image();
                    // SAFETY: Apple documents `CALayer.contents` as accepting a
                    // `CGImageRef` directly (toll-free CFType with an ObjC isa),
                    // retaining it internally until `setContents(None)` on teardown.
                    let cg_obj: &AnyObject = unsafe { &*(cg_ptr.cast::<AnyObject>()) };
                    unsafe { layer.setContents(Some(cg_obj)) };
                    backdrop_layers.push(layer);
                }
                container.addSubview(&view);
                window.setContentView(Some(&container));
            } else {
                window.setContentView(Some(&view));
            }

            window.makeKeyAndOrderFront(None);
            window.makeFirstResponder(Some(&view));
            windows.push(window);
            views.push(view);
        }

        if windows.is_empty() {
            drop(frozen_displays);
            let _ = tx.try_send(CaptureOutcome::Cancelled);
            return;
        }

        NSCursor::crosshairCursor().set();
        #[allow(deprecated)]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        SESSION.with(|s| {
            *s.borrow_mut() = Some(Session {
                windows,
                views,
                backdrop_layers,
                frozen_displays,
                tx,
            });
        });
    }
}
