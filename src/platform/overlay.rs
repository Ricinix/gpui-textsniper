//! Full-screen translucent capture overlay on every display.

use std::cell::RefCell;
use std::sync::mpsc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSColor, NSEvent, NSEventType, NSScreen, NSTrackingArea, NSTrackingAreaOptions, NSView,
    NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use super::capture::displays;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    Text,
    TextKeepBreaks,
    TextJoinLines,
    Qr,
    TextWithSpeech,
}

#[derive(Debug, Clone, Copy)]
pub struct SelectionRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl SelectionRect {
    pub fn normalized(mut self) -> Self {
        if self.width < 0.0 {
            self.x += self.width;
            self.width = -self.width;
        }
        if self.height < 0.0 {
            self.y += self.height;
            self.height = -self.height;
        }
        self
    }

    pub fn is_meaningful(&self) -> bool {
        self.width.abs() >= 2.0 && self.height.abs() >= 2.0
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

struct OverlayIvars {
    start: RefCell<Option<NSPoint>>,
    current: RefCell<Option<NSPoint>>,
    mode: RefCell<CaptureMode>,
    tx: RefCell<Option<mpsc::Sender<CaptureOutcome>>>,
}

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

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            let cursor = unsafe { objc2_app_kit::NSCursor::crosshairCursor() };
            self.addCursorRect_cursor(self.bounds(), &cursor);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            *self.ivars().start.borrow_mut() = Some(p);
            *self.ivars().current.borrow_mut() = Some(p);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            *self.ivars().current.borrow_mut() = Some(p);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let end = self.convertPoint_fromView(event.locationInWindow(), None);
            let start = self.ivars().start.borrow().unwrap_or(end);
            let mode = *self.ivars().mode.borrow();
            let win = self.window();
            let Some(win) = win else {
                return;
            };
            let frame = win.frame();
            // Convert view coords (bottom-left) to global top-left style used by CG.
            // AppKit window frame origin is bottom-left in global Cocoa coords.
            let cocoa_x = frame.origin.x + start.x.min(end.x);
            let cocoa_y = frame.origin.y + start.y.min(end.y);
            let w = (end.x - start.x).abs();
            let h = (end.y - start.y).abs();
            // Convert Cocoa bottom-left global → top-left global for ScreenCaptureKit.
            let screens = NSScreen::screens(self.mtm());
            let mut max_y = 0.0f64;
            for screen in screens.iter() {
                let f = screen.frame();
                max_y = max_y.max(f.origin.y + f.size.height);
            }
            let top_left_y = max_y - (cocoa_y + h);
            let rect = SelectionRect {
                x: cocoa_x,
                y: top_left_y,
                width: w,
                height: h,
            }
            .normalized();

            if let Some(tx) = self.ivars().tx.borrow_mut().take() {
                if rect.is_meaningful() {
                    let _ = tx.send(CaptureOutcome::Selected { rect, mode });
                } else {
                    let _ = tx.send(CaptureOutcome::Cancelled);
                }
            }
            close_all_overlays();
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            let chars = event.charactersIgnoringModifiers().map(|s| s.to_string());
            let key = chars.as_deref().unwrap_or("");
            let mods = event.modifierFlags();
            let cmd = mods.contains(objc2_app_kit::NSEventModifierFlags::Command);

            // Esc cancels
            if event.keyCode() == 53 {
                if let Some(tx) = self.ivars().tx.borrow_mut().take() {
                    let _ = tx.send(CaptureOutcome::Cancelled);
                }
                close_all_overlays();
                return;
            }

            // In-capture toggles (TextSniper: ⌘L / ⌘H / ⌘S)
            if cmd {
                match key {
                    "l" | "L" => {
                        let mut mode = self.ivars().mode.borrow_mut();
                        *mode = match *mode {
                            CaptureMode::TextJoinLines => CaptureMode::TextKeepBreaks,
                            _ => CaptureMode::TextJoinLines,
                        };
                    }
                    "s" | "S" => {
                        let mut mode = self.ivars().mode.borrow_mut();
                        *mode = match *mode {
                            CaptureMode::TextWithSpeech => CaptureMode::Text,
                            _ => CaptureMode::TextWithSpeech,
                        };
                    }
                    _ => {}
                }
            }
            let _ = AnyObject::as_ref(event as *const NSEvent as *const AnyObject);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let bounds = self.bounds();
            unsafe {
                let dim = NSColor::colorWithCalibratedRed_green_blue_alpha(0.0, 0.0, 0.0, 0.35);
                dim.set();
                let _: () = msg_send![class_nsbezier(), fillRect: bounds];
            }

            let start = *self.ivars().start.borrow();
            let current = *self.ivars().current.borrow();
            if let (Some(a), Some(b)) = (start, current) {
                let x = a.x.min(b.x);
                let y = a.y.min(b.y);
                let w = (a.x - b.x).abs();
                let h = (a.y - b.y).abs();
                let sel = NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
                unsafe {
                    let clear = NSColor::colorWithCalibratedRed_green_blue_alpha(0.0, 0.0, 0.0, 0.0);
                    clear.set();
                    // Punch a hole by drawing clear — use compositing.
                    let _: () = msg_send![class_nsbezier(), fillRect: sel];
                    let border = NSColor::colorWithCalibratedRed_green_blue_alpha(0.2, 0.6, 1.0, 1.0);
                    border.set();
                    let _: () = msg_send![class_nsbezier(), setDefaultLineWidth: 2.0f64];
                    let _: () = msg_send![class_nsbezier(), strokeRect: sel];
                }
            }
        }
    }
);

fn class_nsbezier() -> &'static objc2::runtime::AnyClass {
    objc2::runtime::AnyClass::get("NSBezierPath").expect("NSBezierPath")
}

thread_local! {
    static OVERLAY_WINDOWS: RefCell<Vec<Retained<NSWindow>>> = const { RefCell::new(Vec::new()) };
}

fn close_all_overlays() {
    OVERLAY_WINDOWS.with(|w| {
        for win in w.borrow_mut().drain(..) {
            win.orderOut(None);
            win.close();
        }
    });
}

pub struct OverlaySession;

impl OverlaySession {
    /// Show overlays and block until the user selects a region or cancels.
    pub fn run(mode: CaptureMode) -> CaptureOutcome {
        let mtm = MainThreadMarker::new().expect("overlay requires main thread");
        let (tx, rx) = mpsc::channel();

        // Ensure we have display metrics (also warms CG).
        let _ = displays();

        let screens = NSScreen::screens(mtm);
        OVERLAY_WINDOWS.with(|store| {
            let mut store = store.borrow_mut();
            store.clear();
            for screen in screens.iter() {
                let frame = screen.frame();
                let style = NSWindowStyleMask::Borderless;
                let window = unsafe {
                    NSWindow::initWithContentRect_styleMask_backing_defer_screen(
                        NSWindow::alloc(mtm),
                        frame,
                        style,
                        objc2_app_kit::NSBackingStoreType::Buffered,
                        false,
                        Some(&screen),
                    )
                };
                window.setLevel(objc2_app_kit::NSMainMenuWindowLevel.wrapping_add(2));
                window.setOpaque(false);
                window.setBackgroundColor(Some(&NSColor::clearColor()));
                window.setIgnoresMouseEvents(false);
                window.setAcceptsMouseMovedEvents(true);
                window.setCollectionBehavior(
                    objc2_app_kit::NSWindowCollectionBehavior::CanJoinAllSpaces
                        | objc2_app_kit::NSWindowCollectionBehavior::FullScreenAuxiliary,
                );

                let view = OverlayView::alloc(mtm).set_ivars(OverlayIvars {
                    start: RefCell::new(None),
                    current: RefCell::new(None),
                    mode: RefCell::new(mode),
                    tx: RefCell::new(Some(tx.clone())),
                });
                let view: Retained<OverlayView> = unsafe { msg_send![super(view), init] };
                view.setFrame(NSRect::new(
                    NSPoint::new(0.0, 0.0),
                    NSSize::new(frame.size.width, frame.size.height),
                ));
                view.setWantsLayer(true);

                let tracking = unsafe {
                    NSTrackingArea::initWithRect_options_owner_userInfo(
                        NSTrackingArea::alloc(mtm),
                        view.bounds(),
                        NSTrackingAreaOptions::ActiveAlways
                            | NSTrackingAreaOptions::MouseMoved
                            | NSTrackingAreaOptions::InVisibleRect,
                        Some(ProtocolObject::from_ref(&*view)),
                        None,
                    )
                };
                view.addTrackingArea(&tracking);

                window.setContentView(Some(&view));
                window.makeKeyAndOrderFront(None);
                let _ = window.makeFirstResponder(Some(&view));
                store.push(window);
            }
        });

        // Pump the run loop until the overlay sends a result.
        loop {
            if let Ok(outcome) = rx.try_recv() {
                close_all_overlays();
                return outcome;
            }
            // Dequeue and dispatch the next AppKit event so mouse/keyboard work.
            let mtm = MainThreadMarker::new().unwrap();
            let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
            if let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                objc2_app_kit::NSEventMask::Any,
                Some(&objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(
                    0.05,
                )),
                unsafe { objc2_foundation::NSDefaultRunLoopMode },
                true,
            ) {
                // Ignore other app events while capturing.
                let _ = event.event_type();
                app.sendEvent(&event);
            }
            let _ = NSEventType::LeftMouseDown;
        }
    }
}
