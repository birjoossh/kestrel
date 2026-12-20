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

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSColor, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSScreen, NSTextField, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSMutableAttributedString, NSPoint, NSRange, NSRect, NSSize, NSString};
use objc2_quartz_core::CALayer;

use crate::cheatsheet;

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
    /// A candidate. Quiet system chrome.
    Normal,
    /// The match `Enter` would commit — the user's accent colour, so it is
    /// obvious where the click will land.
    Current,
}

/// Floating above normal windows but below the screen saver.
const OVERLAY_WINDOW_LEVEL: isize = 25;

// --- appearance ----------------------------------------------------------
//
// Everything here is drawn from AppKit's semantic colours and system materials
// rather than a palette of our own. That is what makes it look like part of the
// system: it follows the user's light/dark setting, their chosen accent colour,
// and their contrast settings, without us tracking any of it. An overlay that
// sits on top of every other app is exactly the wrong place to assert a brand.

/// Hint badges. These sit on top of the user's actual work, so the default is
/// to take as little of it as possible: small type, tight padding, no border,
/// and enough translucency that what is underneath still reads.
const BADGE_FONT_SIZE: f64 = 10.0;
const BADGE_PAD_X: f64 = 4.0;
const BADGE_PAD_Y: f64 = 1.0;
const BADGE_RADIUS: f64 = 3.0;
const BADGE_ALPHA: f64 = 0.86;
/// A badge is an address to type, not a description. Past this the name is
/// covering more of the interface than it is worth.
const BADGE_MAX_CHARS: usize = 14;
/// Nudge the chip up and left so it clips the element's corner rather than
/// sitting over its middle.
const BADGE_OFFSET_X: f64 = -2.0;
const BADGE_OFFSET_Y: f64 = 2.0;

/// Status panel. Standard HUD geometry: generous corner radius, comfortable
/// padding, and enough width that a long query never reflows the row.
const PANEL_W: f64 = 560.0;
const PANEL_H: f64 = 52.0;
const PANEL_BOTTOM_INSET: f64 = 96.0;
const PANEL_PAD: f64 = 18.0;
const PANEL_RADIUS: f64 = 12.0;
const PANEL_QUERY_SIZE: f64 = 18.0;
const PANEL_META_SIZE: f64 = 12.0;

/// Key banner (see [`crate::cheatsheet`]). Top-centre, clear of the menu bar
/// and of the status panel at the bottom, so the two never overlap.
const HELP_TOP_INSET: f64 = 44.0;
const HELP_PAD: f64 = 16.0;
const HELP_COL_GAP: f64 = 28.0;
const HELP_KEY_GAP: f64 = 10.0;
const HELP_TITLE_H: f64 = 22.0;
const HELP_ROW_H: f64 = 18.0;
const HELP_FOOT_H: f64 = 20.0;
const HELP_SIZE: f64 = 11.0;
const HELP_FOOT_SIZE: f64 = 10.0;

/// The status panel's contents. `None` hides it entirely — an empty query has
/// nothing to say, and a panel showing nothing is just clutter.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    /// True after `/`: shows a `/` sigil rather than `›`.
    pub searching: bool,
    /// True after `;`: shows a `;` sigil — `⏎` moves the pointer, no click.
    pub pointing: bool,
    pub query: String,
    pub position: usize,
    pub total: usize,
    pub target: Option<String>,
}

thread_local! {
    static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

struct Overlay {
    window: Retained<NSWindow>,
}

/// A view whose layer we can round and fill.
fn layered_view(mtm: MainThreadMarker, frame: NSRect) -> Retained<NSView> {
    let v = NSView::initWithFrame(NSView::alloc(mtm), frame);
    v.setWantsLayer(true);
    v
}

/// Total bounds of the primary screen, in AppKit coordinates.
fn primary_screen_frame(mtm: MainThreadMarker) -> NSRect {
    NSScreen::mainScreen(mtm)
        .map(|s| s.frame())
        .unwrap_or(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(1440.0, 900.0),
        ))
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
    fn set_contents(
        &self,
        mtm: MainThreadMarker,
        labels: &[HintLabel],
        status: Option<&Status>,
        help: bool,
    ) {
        let screen = primary_screen_frame(mtm);
        let content = NSView::initWithFrame(NSView::alloc(mtm), screen);

        for label in labels {
            let rect = ax_to_screen(label.frame, screen);
            // Anchor to the element's top-left corner, which is where the eye
            // goes, and let the badge size itself to the text.
            let badge = make_badge(mtm, &label.text, label.style);
            let size = badge.frame().size;
            let origin = NSPoint::new(
                rect.origin.x + BADGE_OFFSET_X,
                // rect.origin.y is the element's bottom edge in AppKit space;
                // put the badge at its top edge.
                rect.origin.y + rect.size.height - size.height + BADGE_OFFSET_Y,
            );
            badge.setFrameOrigin(origin);
            content.addSubview(&badge);
        }

        if let Some(status) = status {
            content.addSubview(&make_panel(mtm, screen, status));
        }
        if help {
            content.addSubview(&make_help_banner(mtm, screen));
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

/// One hint badge: a small chip sized to its text.
///
/// Uses the window background and label colours rather than a colour of our
/// own, so a badge reads as system chrome in both light and dark mode. Only the
/// committed match departs from that, taking the user's own accent colour —
/// which is the convention for "this is the selected thing" everywhere else on
/// the system.
fn make_badge(mtm: MainThreadMarker, text: &str, style: Style) -> Retained<NSView> {
    let field = label(
        mtm,
        &truncate(text, BADGE_MAX_CHARS),
        mono(BADGE_FONT_SIZE, 0.23),
        match style {
            Style::Current => NSColor::alternateSelectedControlTextColor(),
            Style::Normal => NSColor::labelColor(),
        },
    );
    if style == Style::Normal {
        paint_rainbow(&field);
    }
    field.sizeToFit();
    let text_size = field.frame().size;

    let chip = layered_view(
        mtm,
        NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(
                text_size.width + BADGE_PAD_X * 2.0,
                text_size.height + BADGE_PAD_Y * 2.0,
            ),
        ),
    );
    field.setFrameOrigin(NSPoint::new(BADGE_PAD_X, BADGE_PAD_Y));
    chip.addSubview(&field);

    if let Some(layer) = chip.layer() {
        layer.setCornerRadius(BADGE_RADIUS);
        layer.setMasksToBounds(true);
        {
            match style {
                Style::Current => {
                    set_layer_fill(mtm, &layer, &NSColor::controlAccentColor());
                }
                Style::Normal => {
                    // No border: a hairline around forty chips reads as forty
                    // boxes drawn over the interface. The fill alone is enough
                    // separation at this size.
                    set_layer_fill(
                        mtm,
                        &layer,
                        &NSColor::windowBackgroundColor().colorWithAlphaComponent(BADGE_ALPHA),
                    );
                }
            }
        }
    }

    chip
}

/// Colour a label's text one letter at a time, cycling through the spectrum.
///
/// System colours, so each hue stays legible in both Light and Dark mode.
fn paint_rainbow(field: &NSTextField) {
    let hues = [
        NSColor::systemRedColor(),
        NSColor::systemOrangeColor(),
        NSColor::systemYellowColor(),
        NSColor::systemGreenColor(),
        NSColor::systemBlueColor(),
        NSColor::systemPurpleColor(),
    ];
    let text = field.stringValue();
    let rainbow =
        NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &text);
    let all = NSRange::new(0, text.length());
    let mut at = 0;
    unsafe {
        if let Some(font) = field.font() {
            rainbow.addAttribute_value_range(NSFontAttributeName, &font, all);
        }
        // Ranges are in UTF-16 units; step per character so a letter outside
        // the BMP gets one colour, not two halves.
        for (i, ch) in text.to_string().chars().enumerate() {
            let len = ch.len_utf16();
            rainbow.addAttribute_value_range(
                NSForegroundColorAttributeName,
                &hues[i % hues.len()],
                NSRange::new(at, len),
            );
            at += len;
        }
    }
    field.setAttributedStringValue(&rainbow);
}

/// Fill a layer with a semantic colour, resolved for the user's appearance.
///
/// A `CGColor` is a fixed snapshot: `NSColor::CGColor()` resolves a dynamic
/// colour against the *current drawing* appearance, which outside a draw pass
/// is the light default. The text on top resolves `labelColor` at draw time
/// against the real (possibly dark) appearance — so in Dark mode the chip came
/// out light-mode white under dark-mode white text. Resolve both the same way.
fn set_layer_fill(mtm: MainThreadMarker, layer: &CALayer, color: &NSColor) {
    let appearance = NSApplication::sharedApplication(mtm).effectiveAppearance();
    appearance.performAsCurrentDrawingAppearance(&RcBlock::new(|| {
        layer.setBackgroundColor(Some(&color.CGColor()));
    }));
}

/// The status panel: one row, read at a glance.
///
/// Anchored bottom-centre, where a vim user's eye already goes for `/`. Built
/// on the HUD material AppKit uses for its own floating overlays, so it picks
/// up the system blur, vibrancy and appearance for free.
fn make_panel(mtm: MainThreadMarker, screen: NSRect, status: &Status) -> Retained<NSView> {
    let x = screen.origin.x + (screen.size.width - PANEL_W) / 2.0;
    let y = screen.origin.y + PANEL_BOTTOM_INSET;
    let frame = NSRect::new(NSPoint::new(x, y), NSSize::new(PANEL_W, PANEL_H));
    let panel = hud(mtm, frame);

    let centred = |h: f64| (PANEL_H - h) / 2.0;

    // Left: mode sigil, then the query. The sigil takes the accent colour —
    // it is the one thing that says which mode you are in.
    let sigil = if status.pointing {
        ";"
    } else if status.searching {
        "/"
    } else {
        "›"
    };
    let sigil_field = label(
        mtm,
        sigil,
        mono(PANEL_QUERY_SIZE, 0.3),
        NSColor::controlAccentColor(),
    );
    sigil_field.sizeToFit();
    let sigil_w = sigil_field.frame().size.width;
    sigil_field.setFrameOrigin(NSPoint::new(
        PANEL_PAD,
        centred(sigil_field.frame().size.height),
    ));
    panel.addSubview(&sigil_field);

    let query_field = label(
        mtm,
        &status.query,
        mono(PANEL_QUERY_SIZE, 0.0),
        NSColor::labelColor(),
    );
    query_field.sizeToFit();
    query_field.setFrameOrigin(NSPoint::new(
        PANEL_PAD + sigil_w + 10.0,
        centred(query_field.frame().size.height),
    ));
    panel.addSubview(&query_field);

    // With nothing typed yet there is no count to give — a bare "0/0" would be
    // noise next to an empty prompt.
    if status.query.is_empty() {
        return Retained::into_super(panel);
    }

    // Right, laid out from the edge inwards: target name, then the count.
    let mut right = PANEL_W - PANEL_PAD;

    if let Some(target) = &status.target {
        let t = label(
            mtm,
            &truncate(target, 30),
            sans(PANEL_META_SIZE),
            NSColor::secondaryLabelColor(),
        );
        t.sizeToFit();
        right -= t.frame().size.width;
        t.setFrameOrigin(NSPoint::new(right, centred(t.frame().size.height)));
        panel.addSubview(&t);
        right -= 12.0;
    }

    let count = format!("{}/{}", status.position, status.total);
    let c = label(
        mtm,
        &count,
        mono(PANEL_META_SIZE, 0.0),
        NSColor::tertiaryLabelColor(),
    );
    c.sizeToFit();
    right -= c.frame().size.width;
    c.setFrameOrigin(NSPoint::new(right, centred(c.frame().size.height)));
    panel.addSubview(&c);

    Retained::into_super(panel)
}

/// A rounded panel on the HUD material AppKit uses for its own floating
/// overlays, so it picks up the system blur, vibrancy and appearance for free.
fn hud(mtm: MainThreadMarker, frame: NSRect) -> Retained<NSVisualEffectView> {
    let panel = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
    panel.setMaterial(NSVisualEffectMaterial::HUDWindow);
    panel.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    panel.setState(NSVisualEffectState::Active);
    panel.setWantsLayer(true);
    if let Some(layer) = panel.layer() {
        layer.setCornerRadius(PANEL_RADIUS);
        layer.setMasksToBounds(true);
    }
    panel
}

/// The key banner: one column per [`cheatsheet::Section`], keys on the left in
/// monospace, what they do beside them, and the footnote along the bottom.
///
/// Fields are built first and measured, then placed, so each column is exactly
/// as wide as its longest row rather than a guessed fixed width.
fn make_help_banner(mtm: MainThreadMarker, screen: NSRect) -> Retained<NSView> {
    struct Column {
        title: Retained<NSTextField>,
        rows: Vec<(Retained<NSTextField>, Retained<NSTextField>)>,
        key_w: f64,
        width: f64,
    }

    let measured = |f: Retained<NSTextField>| {
        f.sizeToFit();
        f
    };
    let columns: Vec<Column> = cheatsheet::SECTIONS
        .iter()
        .map(|s| {
            let title = measured(label(
                mtm,
                s.title,
                NSFont::systemFontOfSize_weight(HELP_SIZE, 0.3),
                NSColor::controlAccentColor(),
            ));
            let rows: Vec<_> = s
                .rows
                .iter()
                .map(|(keys, action)| {
                    (
                        measured(label(
                            mtm,
                            keys,
                            mono(HELP_SIZE, 0.23),
                            NSColor::labelColor(),
                        )),
                        measured(label(
                            mtm,
                            action,
                            sans(HELP_SIZE),
                            NSColor::secondaryLabelColor(),
                        )),
                    )
                })
                .collect();
            let key_w = rows
                .iter()
                .map(|(k, _)| k.frame().size.width)
                .fold(0.0, f64::max);
            let act_w = rows
                .iter()
                .map(|(_, a)| a.frame().size.width)
                .fold(0.0, f64::max);
            let width = (key_w + HELP_KEY_GAP + act_w).max(title.frame().size.width);
            Column {
                title,
                rows,
                key_w,
                width,
            }
        })
        .collect();

    let foot = measured(label(
        mtm,
        cheatsheet::FOOTNOTE,
        sans(HELP_FOOT_SIZE),
        NSColor::tertiaryLabelColor(),
    ));

    let max_rows = columns.iter().map(|c| c.rows.len()).max().unwrap_or(0);
    let cols_w = columns.iter().map(|c| c.width).sum::<f64>()
        + HELP_COL_GAP * columns.len().saturating_sub(1) as f64;
    let w = cols_w.max(foot.frame().size.width) + HELP_PAD * 2.0;
    let h = HELP_PAD * 2.0 + HELP_TITLE_H + max_rows as f64 * HELP_ROW_H + HELP_FOOT_H;

    let x = screen.origin.x + ((screen.size.width - w) / 2.0).max(0.0);
    let y = screen.origin.y + screen.size.height - HELP_TOP_INSET - h;
    let panel = hud(mtm, NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)));

    // AppKit y grows upward, so rows are placed down from the top edge.
    let in_row =
        |f: &NSTextField, top: f64, row_h: f64| top - row_h + (row_h - f.frame().size.height) / 2.0;
    let mut left = HELP_PAD;
    for col in &columns {
        let top = h - HELP_PAD;
        col.title
            .setFrameOrigin(NSPoint::new(left, in_row(&col.title, top, HELP_TITLE_H)));
        panel.addSubview(&col.title);
        for (i, (keys, action)) in col.rows.iter().enumerate() {
            let row_top = top - HELP_TITLE_H - i as f64 * HELP_ROW_H;
            keys.setFrameOrigin(NSPoint::new(left, in_row(keys, row_top, HELP_ROW_H)));
            action.setFrameOrigin(NSPoint::new(
                left + col.key_w + HELP_KEY_GAP,
                in_row(action, row_top, HELP_ROW_H),
            ));
            panel.addSubview(keys);
            panel.addSubview(action);
        }
        left += col.width + HELP_COL_GAP;
    }
    foot.setFrameOrigin(NSPoint::new(
        HELP_PAD,
        in_row(&foot, HELP_PAD + HELP_FOOT_H, HELP_FOOT_H),
    ));
    panel.addSubview(&foot);

    Retained::into_super(panel)
}

fn mono(size: f64, weight: f64) -> Retained<NSFont> {
    NSFont::monospacedSystemFontOfSize_weight(size, weight)
}

fn sans(size: f64) -> Retained<NSFont> {
    NSFont::systemFontOfSize(size)
}

/// A non-interactive text label with no background of its own.
fn label(
    mtm: MainThreadMarker,
    text: &str,
    font: Retained<NSFont>,
    color: Retained<NSColor>,
) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    field.setFont(Some(&font));
    field.setTextColor(Some(&color));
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
    fn dispatch_async_f(queue: *mut c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
}

fn dispatch_get_main_queue() -> *mut c_void {
    unsafe { &_dispatch_main_q as *const _ as *mut c_void }
}

/// Paint `labels` plus the status panel — and, with `help`, the key banner —
/// and bring the overlay up. Safe to call from any thread.
pub fn show(labels: Vec<HintLabel>, status: Option<Status>, help: bool) {
    on_main(move |mtm| {
        OVERLAY.with(|cell| {
            let mut slot = cell.borrow_mut();
            let overlay = slot.get_or_insert_with(|| Overlay::new(mtm));
            overlay.set_contents(mtm, &labels, status.as_ref(), help);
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
