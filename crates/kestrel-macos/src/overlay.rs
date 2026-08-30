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
use objc2_quartz_core::CALayer;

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

// --- palette -------------------------------------------------------------
//
// Taken from the bird: slate back, rufous wing, cream breast. One accent only,
// spent on the two things that change as you type (the mode sigil and the match
// count); everything else stays quiet. sRGB, 0-1.

/// Panel ground.
const SLATE: (f64, f64, f64) = (0.110, 0.126, 0.161);
/// The single accent.
const RUFOUS: (f64, f64, f64) = (0.761, 0.341, 0.122);
/// Query text.
const CREAM: (f64, f64, f64) = (0.929, 0.902, 0.855);
/// Secondary text — the target name.
const MUTED: (f64, f64, f64) = (0.478, 0.510, 0.565);

/// Panel geometry. Wide enough that a long query never reflows the layout, and
/// lifted off the bottom edge so it reads as deliberate rather than clipped.
const PANEL_W: f64 = 620.0;
const PANEL_H: f64 = 56.0;
const PANEL_BOTTOM_INSET: f64 = 96.0;
const PANEL_PAD: f64 = 20.0;
const PANEL_RADIUS: f64 = 10.0;

thread_local! {
    static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

/// The status panel's contents. `None` hides it entirely — an empty query has
/// nothing to say, and a panel showing nothing is just clutter.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    /// True after `/`: shows a `/` sigil rather than `›`.
    pub searching: bool,
    pub query: String,
    pub position: usize,
    pub total: usize,
    pub target: Option<String>,
}

struct Overlay {
    window: Retained<NSWindow>,
}

fn srgb(c: (f64, f64, f64), alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.0, c.1, c.2, alpha)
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

    /// Replace everything drawn — badges and panel — in one pass.
    fn set_contents(&self, mtm: MainThreadMarker, labels: &[HintLabel], status: Option<&Status>) {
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

        if let Some(status) = status {
            content.addSubview(&make_panel(mtm, screen, status));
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

/// The status panel: one row, read at a glance.
///
/// Anchored bottom-centre, where a vim user's eye already goes for `/`. Laid
/// out as sigil · query on the left, count · target on the right, so the part
/// that changes fastest (what you are typing) sits where reading starts and the
/// slower-changing target does not shift under it.
fn make_panel(mtm: MainThreadMarker, screen: NSRect, status: &Status) -> Retained<NSView> {
    let x = screen.origin.x + (screen.size.width - PANEL_W) / 2.0;
    let y = screen.origin.y + PANEL_BOTTOM_INSET;
    let panel = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::new(x, y), NSSize::new(PANEL_W, PANEL_H)),
    );

    panel.setWantsLayer(true);
    if let Some(layer) = panel.layer() {
        style_panel_layer(&layer);
    }

    // Left: the mode sigil, then the query.
    let sigil = if status.searching { "/" } else { "›" };
    let sigil_field = label(mtm, sigil, mono_bold(22.0), RUFOUS);
    sigil_field.sizeToFit();
    let sigil_w = sigil_field.frame().size.width;
    sigil_field.setFrameOrigin(NSPoint::new(
        PANEL_PAD,
        (PANEL_H - sigil_field.frame().size.height) / 2.0,
    ));
    panel.addSubview(&sigil_field);

    let query_field = label(mtm, &status.query, mono(22.0), CREAM);
    query_field.sizeToFit();
    query_field.setFrameOrigin(NSPoint::new(
        PANEL_PAD + sigil_w + 12.0,
        (PANEL_H - query_field.frame().size.height) / 2.0,
    ));
    panel.addSubview(&query_field);

    // Right, laid out from the edge inwards: target name, then the count.
    // With nothing typed yet there is no count to give — a bare "0⁄0" would be
    // noise next to an empty prompt.
    if status.query.is_empty() {
        return panel;
    }
    let mut right = PANEL_W - PANEL_PAD;

    if let Some(target) = &status.target {
        let t = label(mtm, &truncate(target, 28), sans(13.0), MUTED);
        t.sizeToFit();
        let w = t.frame().size.width;
        right -= w;
        t.setFrameOrigin(NSPoint::new(right, (PANEL_H - t.frame().size.height) / 2.0));
        panel.addSubview(&t);
        right -= 14.0;
    }

    // A real fraction slash, so the count reads as one glyph-group rather than
    // three characters competing with the query.
    let count = format!("{}\u{2044}{}", status.position, status.total);
    let c = label(mtm, &count, mono(13.0), RUFOUS);
    c.sizeToFit();
    right -= c.frame().size.width;
    c.setFrameOrigin(NSPoint::new(right, (PANEL_H - c.frame().size.height) / 2.0));
    panel.addSubview(&c);

    panel
}

fn style_panel_layer(layer: &CALayer) {
    layer.setCornerRadius(PANEL_RADIUS);
    layer.setMasksToBounds(true);
    layer.setBackgroundColor(Some(&srgb(SLATE, 0.96).CGColor()));
    // A hairline of the accent, not a full border: enough to seat the panel
    // against a bright window behind it without framing it like a dialog.
    layer.setBorderWidth(1.0);
    layer.setBorderColor(Some(&srgb(RUFOUS, 0.35).CGColor()));
}

fn mono(size: f64) -> Retained<NSFont> {
    NSFont::monospacedSystemFontOfSize_weight(size, 0.0)
}

fn mono_bold(size: f64) -> Retained<NSFont> {
    NSFont::monospacedSystemFontOfSize_weight(size, 0.4)
}

fn sans(size: f64) -> Retained<NSFont> {
    NSFont::systemFontOfSize(size)
}

/// A non-interactive text label with no background of its own.
fn label(
    mtm: MainThreadMarker,
    text: &str,
    font: Retained<NSFont>,
    color: (f64, f64, f64),
) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    field.setFont(Some(&font));
    field.setTextColor(Some(&srgb(color, 1.0)));
    field.setDrawsBackground(false);
    field.setBezeled(false);
    field.setEditable(false);
    field.setSelectable(false);
    field
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}\u{2026}")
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

/// Paint `labels` plus the status panel and bring the overlay up. Safe to call
/// from any thread.
pub fn show(labels: Vec<HintLabel>, status: Option<Status>) {
    on_main(move |mtm| {
        OVERLAY.with(|cell| {
            let mut slot = cell.borrow_mut();
            let overlay = slot.get_or_insert_with(|| Overlay::new(mtm));
            overlay.set_contents(mtm, &labels, status.as_ref());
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
