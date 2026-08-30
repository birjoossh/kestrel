//! Task 4: the hint overlay — labels drawn *on the screen*, over the app you
//! are acting on, instead of in a terminal you have to look away to read.
//!
//! # Threading
//!
//! AppKit is main-thread-only, and the owner thread in `hotkey` is not the main
//! thread. So the public functions here ([`show`], [`update`], [`hide`]) are
//! callable from anywhere: each packages its work into a closure and hands it
//! to the main queue. The window itself never leaves the main thread, and is
//! held in a thread-local rather than a shared static — there is no lock and
//! nothing for another thread to reach.
//!
//! # Coordinates
//!
//! The AX API reports rectangles top-left-origin with y growing downward.
//! AppKit windows are bottom-left-origin with y growing upward. Everything
//! crossing that boundary goes through [`ax_to_screen`].

use std::cell::RefCell;
use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSColor, NSFont, NSScreen,
    NSTextField, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

/// One label to paint: what it says, and the on-screen rectangle of the element
/// it belongs to (AX coordinates, top-left origin).
#[derive(Debug, Clone)]
pub struct HintLabel {
    pub text: String,
    pub frame: (f64, f64, f64, f64),
    pub style: Style,
}

/// How prominently to draw one hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// A normal candidate.
    Normal,
    /// Ruled out by the current query. Dimmed rather than removed, so the
    /// positions the eye has already learned do not reflow.
    Dimmed,
    /// The match `Enter` would commit — drawn so the user can see where the
    /// click is about to land.
    Current,
}

/// Floating above normal windows but below the screen saver.
const OVERLAY_WINDOW_LEVEL: isize = 25;

thread_local! {
    static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

struct Overlay {
    window: Retained<NSWindow>,
}

/// Total bounds of the primary screen, in AppKit coordinates.
fn primary_screen_frame(mtm: MainThreadMarker) -> NSRect {
    NSScreen::mainScreen(mtm)
        .map(|s| s.frame())
        .unwrap_or(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0)))
}

/// AX rect (top-left origin, y down) -> AppKit rect (bottom-left origin, y up).
fn ax_to_screen(frame: (f64, f64, f64, f64), screen: NSRect) -> NSRect {
    let (x, y, w, h) = frame;
    let flipped_y = screen.size.height - y - h;
    NSRect::new(NSPoint::new(x, flipped_y), NSSize::new(w, h))
}

impl Overlay {
    fn new(mtm: MainThreadMarker) -> Self {
        let screen = primary_screen_frame(mtm);
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                screen,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            )
        };

        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setLevel(OVERLAY_WINDOW_LEVEL);
        // Never take focus or swallow a click: the overlay is decoration over
        // whatever the user is really working in.
        window.setIgnoresMouseEvents(true);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        window.setHasShadow(false);

        Overlay { window }
    }

    /// Replace every label in one pass.
    fn set_labels(&self, mtm: MainThreadMarker, labels: &[HintLabel]) {
        let screen = primary_screen_frame(mtm);
        let content = NSView::initWithFrame(NSView::alloc(mtm), screen);

        for label in labels {
            let rect = ax_to_screen(label.frame, screen);
            // Anchor to the element's top-left corner, which is where the eye
            // goes, and let the badge size itself to the text.
            let badge = make_badge(mtm, &label.text, label.style);
            badge.sizeToFit();
            let size = badge.frame().size;
            let origin = NSPoint::new(
                rect.origin.x,
                // rect.origin.y is the element's bottom edge in AppKit space;
                // put the badge at its top edge.
                rect.origin.y + rect.size.height - size.height,
            );
            badge.setFrameOrigin(origin);
            content.addSubview(&badge);
        }

        self.window.setContentView(Some(&content));
    }

    fn show(&self) {
        self.window.orderFrontRegardless();
    }

    fn hide(&self) {
        self.window.orderOut(None);
    }
}

fn make_badge(mtm: MainThreadMarker, text: &str, style: Style) -> Retained<NSTextField> {
    let ns_text = NSString::from_str(text);
    let field = NSTextField::labelWithString(&ns_text, mtm);

    {
        field.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(
            13.0, 0.0,
        )));
        field.setDrawsBackground(true);
        let (bg, fg) = match style {
            Style::Dimmed => ((0.15, 0.15, 0.18, 0.55), (0.65, 0.65, 0.70, 1.0)),
            Style::Normal => ((0.98, 0.80, 0.20, 0.95), (0.08, 0.07, 0.02, 1.0)),
            // High-contrast so the committed target is unmistakable.
            Style::Current => ((0.15, 0.55, 0.98, 0.98), (1.0, 1.0, 1.0, 1.0)),
        };
        field.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(
            bg.0, bg.1, bg.2, bg.3,
        )));
        field.setTextColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(
            fg.0, fg.1, fg.2, fg.3,
        )));
        field.setBezeled(false);
        field.setEditable(false);
        field.setSelectable(false);
    }
    field
}

// --- cross-thread entry points ---------------------------------------------

/// Run `f` on the main thread. AppKit demands it, and the caller is usually the
/// hotkey owner thread.
fn on_main<F: FnOnce(MainThreadMarker) + Send + 'static>(f: F) {
    // Boxed twice: the outer box is a thin pointer we can hand to C.
    let boxed: Box<Box<dyn FnOnce(MainThreadMarker) + Send>> = Box::new(Box::new(f));
    let ctx = Box::into_raw(boxed) as *mut c_void;

    extern "C" fn trampoline(ctx: *mut c_void) {
        // Safety: we are on the main queue, so a MainThreadMarker is valid, and
        // `ctx` is the box we leaked in `on_main`.
        let f: Box<Box<dyn FnOnce(MainThreadMarker) + Send>> =
            unsafe { Box::from_raw(ctx as *mut _) };
        if let Some(mtm) = MainThreadMarker::new() {
            f(mtm);
        }
    }

    unsafe { dispatch_async_f(dispatch_get_main_queue(), ctx, trampoline) };
}

#[link(name = "System", kind = "dylib")]
extern "C" {
    static _dispatch_main_q: std::ffi::c_void;
    fn dispatch_async_f(
        queue: *mut c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

fn dispatch_get_main_queue() -> *mut c_void {
    unsafe { &_dispatch_main_q as *const _ as *mut c_void }
}

/// Paint `labels` and bring the overlay up. Safe to call from any thread.
pub fn show(labels: Vec<HintLabel>) {
    on_main(move |mtm| {
        OVERLAY.with(|cell| {
            let mut slot = cell.borrow_mut();
            let overlay = slot.get_or_insert_with(|| Overlay::new(mtm));
            overlay.set_labels(mtm, &labels);
            overlay.show();
        });
    });
}

/// Start the AppKit application and hand it the main thread.
///
/// The event tap's run-loop source is added to the main run loop, which
/// `NSApplication::run` drives — so one loop serves both the tap and the
/// overlay. `Accessory` policy means no Dock icon and no menu bar: Kestrel is
/// a background agent that happens to draw.
///
/// Never returns.
pub fn run_app_loop() -> ! {
    let mtm = MainThreadMarker::new().expect("run_app_loop must be called on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.run();
    unreachable!("NSApplication::run does not return")
}

/// Take the overlay down. Safe to call when it was never shown.
pub fn hide() {
    on_main(|_mtm| {
        OVERLAY.with(|cell| {
            if let Some(overlay) = cell.borrow().as_ref() {
                overlay.hide();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> NSRect {
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1000.0, 800.0))
    }

    #[test]
    fn ax_origin_flips_to_appkit_origin() {
        // An element flush against the top of the screen (AX y = 0) must land
        // at the top in AppKit space, i.e. y = screen height - element height.
        let r = ax_to_screen((10.0, 0.0, 100.0, 20.0), screen());
        assert_eq!(r.origin.x, 10.0);
        assert_eq!(r.origin.y, 780.0);
        assert_eq!(r.size.width, 100.0);
        assert_eq!(r.size.height, 20.0);
    }

    #[test]
    fn element_at_the_bottom_maps_to_y_zero() {
        let r = ax_to_screen((0.0, 780.0, 50.0, 20.0), screen());
        assert_eq!(r.origin.y, 0.0);
    }

    #[test]
    fn round_trip_preserves_height() {
        let r = ax_to_screen((5.0, 300.0, 40.0, 25.0), screen());
        assert_eq!(r.size.height, 25.0);
        assert_eq!(r.origin.y, 800.0 - 300.0 - 25.0);
    }
}
