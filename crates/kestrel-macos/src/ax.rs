//! Task 2: enumerate the frontmost application's UI element tree via the macOS
//! Accessibility (AX) API, and reduce it to the flat, name-bearing element list
//! that `kestrel-core` expects (`ElementSources`).
//!
//! The AX API is a C API over retained CoreFoundation objects. Everything here
//! is `unsafe` FFI; `AxElem` is an RAII guard so every `AXUIElementRef` we hold
//! is released exactly once.

use std::ffi::c_void;
use std::time::Instant;

use accessibility_sys::{
    kAXChildrenAttribute, kAXDescriptionAttribute, kAXErrorSuccess, kAXFocusedApplicationAttribute,
    kAXHelpAttribute, kAXPositionAttribute, kAXRoleAttribute, kAXSizeAttribute, kAXTitleAttribute,
    kAXValueAttribute, kAXValueTypeCGPoint, kAXValueTypeCGSize, AXError,
    AXUIElementCopyAttributeValue, AXUIElementCopyMultipleAttributeValues,
    AXUIElementCreateApplication, AXUIElementCreateSystemWide, AXUIElementGetPid,
    AXUIElementIsAttributeSettable, AXUIElementRef, AXUIElementSetAttributeValue,
    AXUIElementSetMessagingTimeout, AXValueGetTypeID, AXValueGetValue, AXValueRef,
};
use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation_sys::array::CFArrayRef;
use core_foundation_sys::base::{CFGetTypeID, CFRelease, CFRetain, CFTypeRef};
use core_foundation_sys::dictionary::{CFDictionaryGetValue, CFDictionaryRef};
use core_foundation_sys::number::{
    kCFNumberFloat64Type, kCFNumberSInt32Type, CFNumberGetValue, CFNumberRef,
};

use kestrel_core::label::ElementSources;

// CoreGraphics window-list: the deterministic way to learn which app is
// frontmost, used when the system-wide element has no AXFocusedApplication.
const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
const K_CG_NULL_WINDOW_ID: u32 = 0;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> CFArrayRef;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(display: u32) -> CgRect;
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CgRect {
    origin: CgPoint,
    size: CgSize,
}

/// `(x, y, w, h)`, global display coordinates, top-left origin.
pub type Rect = (f64, f64, f64, f64);

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CgPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CgSize {
    width: f64,
    height: f64,
}

/// One element of the frontmost app, flattened out of the AX tree.
#[derive(Debug, Clone)]
pub struct AxElement {
    pub role: String,
    /// AX-reported name, by kestrel-core's priority: AXTitle > AXDescription >
    /// AXValue(string) > AXHelp. `None` if the element exposes no usable name.
    pub name: Option<String>,
    /// Which attribute the name came from, for diagnostics.
    pub name_source: Option<&'static str>,
    /// Whether the user can actually read this name on screen. Decided from
    /// evidence — text inside the element, or a box big enough to hold it —
    /// never from which attribute supplied it. See [`decide_name_visible`].
    pub name_is_visible: bool,
    pub frame: Option<(f64, f64, f64, f64)>,
    pub depth: u32,
    /// Index of this element's parent in the same `Vec`, if it has one.
    ///
    /// The walk is breadth-first, so an element's subtree is scattered through
    /// the list rather than sitting immediately after it. Structure therefore
    /// has to be recorded, not inferred from position.
    pub parent: Option<usize>,
    /// Carries `AXARIAPosInSet`: one item of a list, tree or tab set. Chromium
    /// exposes the rows of a custom list widget — VS Code's terminal tabs — as
    /// plain `AXGroup`s, and this is the only thing that tells such a row from
    /// the wrapper group around it.
    pub in_set: bool,
    /// Whether the element can take keyboard focus. Only probed on `AXList`,
    /// where it separates an interactive list (rows driven by the keyboard and
    /// clicked) from a plain bulleted `<ul>` on a web page; `false` elsewhere.
    pub focusable: bool,
}

impl AxElement {
    /// The shape `kestrel-core`'s label resolver consumes. AX gives us a
    /// semantic name; visible/OCR text belong to later layers.
    pub fn to_element_sources(&self) -> ElementSources {
        ElementSources {
            accessible_name: self.name.clone(),
            visible_text: None,
            ocr_text: None,
        }
    }
}

/// Result of walking one application's tree.
pub struct Walk {
    pub pid: i32,
    pub app_name: Option<String>,
    pub elements: Vec<AxElement>,
    pub max_depth: u32,
    pub elapsed_ms: u128,
    /// True if `AXChildren` traversal was cut off by the safety caps below.
    pub truncated: bool,
    /// How many subtrees this walk declined to descend into. Nonzero means part
    /// of the tree is unread, so phase 2 has work to do. Carried per-walk rather
    /// than read from a global: two walks can be in flight at once (a
    /// post-click re-enumeration racing a re-activation) and the loser would
    /// otherwise answer for the winner.
    pub deferred: usize,
    /// Elements found under the focused window, before the menu bar was walked
    /// as a second root.
    ///
    /// Worth separating because the totals hide the failure that matters. A
    /// browser whose content tree never materialised still reports a couple of
    /// hundred elements — they are all menu items, from a menu bar that is
    /// walked four deep — and the window itself contributed a dozen. One number
    /// says "the walk found plenty"; these two say "the window is empty".
    pub window_elements: usize,
    /// Result of trying to set `AXManualAccessibility` on the app element — the
    /// technique for coaxing Electron/Chromium into building its content tree
    /// (PRD §11.2). `kAXErrorSuccess`, `kAXErrorAttributeUnsupported` (the R1
    /// failure signature), or another `AXError`.
    pub manual_ax_result: AXError,
    /// Result of the same for `AXEnhancedUserInterface`, the attribute Chromium
    /// documents itself as watching. Reported separately because an app can
    /// refuse one and honour the other.
    pub enhanced_ax_result: AXError,
    /// The window server's number for the window this walk was rooted at, or 0
    /// if it could not be matched to one.
    pub window_number: u32,
    /// That window's rectangle, as AX reports it.
    pub window_frame: Option<Rect>,
    /// Rectangles of windows stacked in front of this one. A window-rooted
    /// element whose click point falls inside any of them is covered: the user
    /// cannot see it, and a click there would land on the window in front.
    /// Applies only to the first `window_elements` elements — the menu bar
    /// sits above every window.
    pub occluders: Vec<Rect>,
}

impl Walk {
    /// Is element `idx` hidden behind another window?
    pub fn is_occluded(&self, idx: usize) -> bool {
        if idx >= self.window_elements {
            return false;
        }
        match self.elements[idx].frame {
            Some(f) => point_covered(centre(f), &self.occluders),
            None => false,
        }
    }
}

/// String value of the private attribute that asks a Chromium/Electron app to
/// build its full accessibility tree.
const AX_MANUAL_ACCESSIBILITY: &str = "AXManualAccessibility";
/// The attribute Chromium actually watches to decide whether to build its
/// content tree. `AXManualAccessibility` exists *because* this one is reserved
/// by VoiceOver — it was added so third-party tools had a switch of their own,
/// not as a replacement. Setting only the manual one leaves an app that honours
/// just the original with no reason to build anything.
const AX_ENHANCED_USER_INTERFACE: &str = "AXEnhancedUserInterface";

const MAX_DEPTH: u32 = 60;
const MAX_ELEMENTS: usize = 40_000;
/// Per-message AX timeout. Keep tight — a slow app should degrade the walk, not
/// stall it. The hard cap is the wall-clock deadline + the worker-thread guard.
const MESSAGING_TIMEOUT_SECS: f32 = 1.0;
/// Soft budget checked between elements during the full walk.
const WALK_DEADLINE_SECS: u64 = 12;
/// Hard cap: if the worker thread hasn't produced a result by this, the AX API
/// is not returning and we abandon it (see `walk_frontmost`).
pub const WALK_HARD_TIMEOUT_SECS: u64 = 20;

/// Phase 1 (visible pass) caps — enough to hint what's on screen, fast enough
/// that a newly-focused app is interactive almost immediately (PRD §11.7).
/// Depth must clear Chromium/Electron content, which nests far deeper than
/// native AppKit: Vivaldi's page controls sit well below depth 16, and the
/// result links on a Google results page reach depth 52. The walk is
/// level-order under a wall-clock deadline, so a generous cap costs nothing on
/// shallow trees — the deadline, not the depth, is what bounds phase 1.
const VISIBLE_DEPTH: u32 = MAX_DEPTH;
const VISIBLE_MAX_ELEMENTS: usize = 2500;
const VISIBLE_DEADLINE_MS: u64 = 1500;
/// The menu bar is walked as a separate root, shallow: enough for the top-level
/// items (File, Edit, …) plus the contents of an open menu, without descending
/// into every closed menu's items.
const MENUBAR_DEPTH: u32 = 4;
/// Margin (px) added around the focused window when deciding if an element is
/// "on screen" — catches elements that overhang the frame slightly.
const VISIBLE_MARGIN: f64 = 4.0;

/// RAII wrapper: exactly one `CFRelease` per held `AXUIElementRef`.
struct AxElem(AXUIElementRef);

impl AxElem {
    /// Take ownership of a +1 reference (a `…Create…` / `…Copy…` result).
    unsafe fn from_create(r: AXUIElementRef) -> Option<Self> {
        if r.is_null() {
            None
        } else {
            Some(AxElem(r))
        }
    }

    /// Retain a borrowed reference (e.g. an item owned by a CFArray) so it can
    /// outlive its owner.
    unsafe fn from_borrowed(r: AXUIElementRef) -> Option<Self> {
        if r.is_null() {
            return None;
        }
        CFRetain(r as CFTypeRef);
        Some(AxElem(r))
    }

    fn as_ref(&self) -> AXUIElementRef {
        self.0
    }
}

impl Drop for AxElem {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0 as CFTypeRef) }
    }
}

/// Copy an attribute as a generic CoreFoundation value (+1, owned).
unsafe fn copy_attr(el: AXUIElementRef, attr: &str) -> Option<CFType> {
    let cf_attr = CFString::new(attr);
    let mut value: CFTypeRef = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(el, cf_attr.as_concrete_TypeRef(), &mut value);
    if err != kAXErrorSuccess || value.is_null() {
        return None;
    }
    Some(CFType::wrap_under_create_rule(value))
}

/// Copy a string-valued attribute, trimmed; `None` if absent, non-string, or
/// empty after trimming.
unsafe fn attr_string(el: AXUIElementRef, attr: &str) -> Option<String> {
    slot_string(&copy_attr(el, attr)?)
}

/// Decode one already-fetched value as a trimmed, non-empty string. A slot
/// holding a number, a boolean, or a batched read's error marker is absent.
fn slot_string(v: &CFType) -> Option<String> {
    let text = v.downcast::<CFString>()?.to_string();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Decode one already-fetched value as an integer. Anything else, including a
/// batched read's error marker, is absent.
fn slot_number(v: &CFType) -> Option<i64> {
    v.downcast::<CFNumber>()?.to_i64()
}

/// Can `el` take keyboard focus? One extra round trip, so callers ask only
/// where the answer decides something.
unsafe fn is_focusable(el: AXUIElementRef) -> bool {
    let attr = CFString::new("AXFocused");
    let mut settable: u8 = 0;
    AXUIElementIsAttributeSettable(el, attr.as_concrete_TypeRef(), &mut settable) == kAXErrorSuccess
        && settable != 0
}

/// Copy a CGPoint/CGSize-valued attribute (wrapped in an `AXValue`).
unsafe fn attr_pair(el: AXUIElementRef, attr: &str, ty: u32) -> Option<(f64, f64)> {
    slot_pair(&copy_attr(el, attr)?, ty)
}

/// Decode one already-fetched value as a CGPoint/CGSize pair.
///
/// A slot that holds anything else — including the `AXValue` of type
/// `kAXValueTypeAXError` that a batched read puts where an attribute failed —
/// reads as absent.
unsafe fn slot_pair(v: &CFType, ty: u32) -> Option<(f64, f64)> {
    if CFGetTypeID(v.as_CFTypeRef()) != AXValueGetTypeID() {
        return None;
    }
    let axv = v.as_CFTypeRef() as AXValueRef;
    match ty {
        t if t == kAXValueTypeCGPoint => {
            let mut p = CgPoint::default();
            if AXValueGetValue(axv, t, &mut p as *mut _ as *mut c_void) {
                Some((p.x, p.y))
            } else {
                None
            }
        }
        t if t == kAXValueTypeCGSize => {
            let mut s = CgSize::default();
            if AXValueGetValue(axv, t, &mut s as *mut _ as *mut c_void) {
                Some((s.width, s.height))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Elements of an array-valued attribute, as owned (retained) refs.
unsafe fn child_refs(el: AXUIElementRef, attr: &str) -> Vec<AxElem> {
    let Some(v) = copy_attr(el, attr) else {
        return Vec::new();
    };
    let Some(arr) = v.downcast::<CFArray<*const c_void>>() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len() as usize);
    for item in arr.iter() {
        let child = *item as AXUIElementRef;
        if let Some(g) = AxElem::from_borrowed(child) {
            out.push(g);
        }
    }
    out
}

/// All children.
unsafe fn children(el: AXUIElementRef) -> Vec<AxElem> {
    child_refs(el, kAXChildrenAttribute)
}

/// Children for the *visible* pass: prefer a viewport subset if the element
/// exposes one (`AXVisibleChildren` / `AXVisibleRows` — table and outline views
/// publish these so assistive tech doesn't walk 10k virtualised rows). Returns
/// `(refs, is_subset)`.
unsafe fn visible_children(el: AXUIElementRef) -> (Vec<AxElem>, bool) {
    for attr in ["AXVisibleRows", "AXVisibleChildren"] {
        let c = child_refs(el, attr);
        if !c.is_empty() {
            return (c, true);
        }
    }
    (child_refs(el, kAXChildrenAttribute), false)
}

/// Every attribute the walk needs from an element, fetched in one round trip.
///
/// Order matters: `read_attrs` decodes the reply positionally.
const BATCH_ATTRS: [&str; 8] = [
    kAXRoleAttribute,
    kAXPositionAttribute,
    kAXSizeAttribute,
    kAXTitleAttribute,
    kAXDescriptionAttribute,
    kAXValueAttribute,
    kAXHelpAttribute,
    AX_POS_IN_SET,
];

/// Position within a set — present on list items, tree items and tabs.
const AX_POS_IN_SET: &str = "AXARIAPosInSet";

/// One element's attributes, already out of CoreFoundation.
///
/// Reading these one at a time cost 3–7 cross-process round trips per element,
/// which is what made a slow-AX app (Mail: ~6,500 µs/element) unwalkable inside
/// the phase-1 budget — finding L-1. `AXUIElementCopyMultipleAttributeValues`
/// fetches all seven in one message; everything below this point is pure, so
/// the decoding rules are testable without a Mac.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawAttrs {
    pub role: Option<String>,
    pub position: Option<(f64, f64)>,
    pub size: Option<(f64, f64)>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub value: Option<String>,
    pub help: Option<String>,
    pub pos_in_set: Option<i64>,
}

impl RawAttrs {
    pub fn role(&self) -> String {
        self.role.clone().unwrap_or_else(|| "<no role>".to_string())
    }

    pub fn frame(&self) -> Option<(f64, f64, f64, f64)> {
        match (self.position, self.size) {
            (Some((x, y)), Some((w, h))) => Some((x, y, w, h)),
            _ => None,
        }
    }

    /// The element's name by kestrel-core's priority, and which attribute gave
    /// it. Mirrors `resolve_name` over pre-fetched values.
    pub fn name(&self) -> (Option<String>, Option<&'static str>) {
        let candidates = [
            (&self.title, "AXTitle"),
            (&self.description, "AXDescription"),
            (&self.value, "AXValue"),
            (&self.help, "AXHelp"),
        ];
        for (raw, source) in candidates {
            if let Some(text) = raw.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                return (Some(text.to_string()), Some(source));
            }
        }
        (None, None)
    }
}

/// Fetch every attribute the walk needs from one element in a single
/// cross-process message (finding L-1).
///
/// `options` is 0 rather than `kAXCopyMultipleAttributeOptionStopOnError`: we
/// want the whole reply even when some attributes are unsupported, which is the
/// normal case — a plain `AXGroup` has no title and no help. Failed slots come
/// back as `AXValue`s of type `kAXValueTypeAXError` and decode to `None`.
///
/// If the batch call fails outright the reader falls back to one-at-a-time
/// reads, so an AX server that rejects it loses speed, not coverage.
unsafe fn read_attrs(el: AXUIElementRef) -> RawAttrs {
    let names: Vec<CFString> = BATCH_ATTRS.iter().map(|a| CFString::new(a)).collect();
    let request = CFArray::from_CFTypes(&names);
    let mut raw: CFArrayRef = std::ptr::null();
    let err =
        AXUIElementCopyMultipleAttributeValues(el, request.as_concrete_TypeRef(), 0, &mut raw);
    if err != kAXErrorSuccess || raw.is_null() {
        return read_attrs_individually(el);
    }
    let values = CFArray::<CFType>::wrap_under_create_rule(raw);
    if values.len() as usize != BATCH_ATTRS.len() {
        // A short reply cannot be matched to attributes positionally.
        return read_attrs_individually(el);
    }
    let slot = |i: isize| values.get(i).map(|v| v.clone());
    RawAttrs {
        role: slot(0).as_ref().and_then(slot_string),
        position: slot(1)
            .as_ref()
            .and_then(|v| slot_pair(v, kAXValueTypeCGPoint)),
        size: slot(2)
            .as_ref()
            .and_then(|v| slot_pair(v, kAXValueTypeCGSize)),
        title: slot(3).as_ref().and_then(slot_string),
        description: slot(4).as_ref().and_then(slot_string),
        value: slot(5).as_ref().and_then(slot_string),
        help: slot(6).as_ref().and_then(slot_string),
        pos_in_set: slot(7).as_ref().and_then(slot_number),
    }
}

/// The pre-L-1 path: one message per attribute. Kept as the fallback.
unsafe fn read_attrs_individually(el: AXUIElementRef) -> RawAttrs {
    RawAttrs {
        role: attr_string(el, kAXRoleAttribute),
        position: attr_pair(el, kAXPositionAttribute, kAXValueTypeCGPoint),
        size: attr_pair(el, kAXSizeAttribute, kAXValueTypeCGSize),
        title: attr_string(el, kAXTitleAttribute),
        description: attr_string(el, kAXDescriptionAttribute),
        value: attr_string(el, kAXValueAttribute),
        help: attr_string(el, kAXHelpAttribute),
        pos_in_set: copy_attr(el, AX_POS_IN_SET).as_ref().and_then(slot_number),
    }
}

/// Read an i32-valued entry from a CG window-info dictionary.
unsafe fn dict_i32(dict: CFDictionaryRef, key: &str) -> Option<i32> {
    let k = CFString::new(key);
    let v = CFDictionaryGetValue(dict, k.as_concrete_TypeRef() as *const c_void);
    if v.is_null() {
        return None;
    }
    let mut out: i32 = 0;
    if CFNumberGetValue(
        v as CFNumberRef,
        kCFNumberSInt32Type,
        &mut out as *mut _ as *mut c_void,
    ) {
        Some(out)
    } else {
        None
    }
}

/// PID of the frontmost normal (layer 0) on-screen window's owner, skipping our
/// own process. Needs no Screen Recording permission (PID and layer are exempt).
unsafe fn frontmost_owner_pid() -> Option<i32> {
    let arr_ref =
        CGWindowListCopyWindowInfo(K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY, K_CG_NULL_WINDOW_ID);
    if arr_ref.is_null() {
        return None;
    }
    let arr = CFArray::<*const c_void>::wrap_under_create_rule(arr_ref);
    let me = std::process::id() as i32;
    for item in arr.iter() {
        let dict = *item as CFDictionaryRef;
        if dict_i32(dict, "kCGWindowLayer").unwrap_or(1) != 0 {
            continue; // menu bar, dock, overlays, …
        }
        match dict_i32(dict, "kCGWindowOwnerPID") {
            Some(pid) if pid != me && pid > 0 => return Some(pid),
            _ => continue,
        }
    }
    None
}

/// One attempt at resolving the frontmost application's AX element: try
/// `AXFocusedApplication` on the system-wide element, then fall back to the CG
/// window list.
unsafe fn frontmost_app_once() -> Option<AxElem> {
    let system_wide = AxElem::from_create(AXUIElementCreateSystemWide())?;

    if let Some(focused_val) = copy_attr(system_wide.as_ref(), kAXFocusedApplicationAttribute) {
        if let Some(app) = AxElem::from_borrowed(focused_val.as_CFTypeRef() as AXUIElementRef) {
            return Some(app);
        }
    }

    let pid = frontmost_owner_pid()?;
    AxElem::from_create(AXUIElementCreateApplication(pid))
}

/// Resolve the frontmost app, retrying briefly — both the focused-app attribute
/// and the on-screen window list can come back empty for a moment right after a
/// focus change (which is exactly when the probe runs).
unsafe fn frontmost_app() -> Result<AxElem, String> {
    for attempt in 0..5 {
        if let Some(app) = frontmost_app_once() {
            return Ok(app);
        }
        if attempt < 4 {
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
    }
    Err(
        "could not resolve a frontmost application: AXFocusedApplication is \
         empty and the CG window list has no layer-0 window (is anything \
         actually focused?)"
            .to_string(),
    )
}

/// Ask a Chromium/Electron app to build its full AX tree.
///
/// Both switches are thrown, because apps do not agree on which one they
/// honour. `AXEnhancedUserInterface` is the original signal — "an assistive
/// client is present" — and is what Chromium documents itself as watching;
/// `AXManualAccessibility` was added later precisely because VoiceOver owns the
/// first one, giving third-party tools a switch they could set without
/// impersonating a screen reader. An app may implement either, both, or (per a
/// long-standing Electron bug) answer `kAXErrorAttributeUnsupported` to the
/// manual one while still responding to the original.
///
/// Returns both results so the caller can report them; either succeeding is
/// enough to expect a tree.
unsafe fn enable_accessibility(app: AXUIElementRef) -> (AXError, AXError) {
    let yes = CFBoolean::true_value();
    let set = |name: &str| {
        let attr = CFString::new(name);
        AXUIElementSetAttributeValue(app, attr.as_concrete_TypeRef(), yes.as_CFTypeRef())
    };
    (
        set(AX_MANUAL_ACCESSIBILITY),
        set(AX_ENHANCED_USER_INTERFACE),
    )
}

/// Run a walk body on a worker thread, abandoning it after `hard_timeout_secs`
/// so a wedged cross-process AX call (which the per-message timeout does not
/// always honour) cannot hang us. All AX objects live and die on that thread;
/// only the plain-data `Walk` crosses back.
fn run_walk_threaded<F>(hard_timeout_secs: u64, body: F) -> Result<Walk, String>
where
    F: FnOnce() -> Result<Walk, String> + Send + 'static,
{
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(body());
    });
    match rx.recv_timeout(std::time::Duration::from_secs(hard_timeout_secs)) {
        Ok(result) => result,
        Err(_) => Err(format!(
            "AX calls did not return within {hard_timeout_secs}s — the target app's \
             accessibility server is not responding. This is itself an R1 data point: \
             note the app and move on."
        )),
    }
}

// ---------------------------------------------------------------------------
// Two-phase enumeration (PRD §11.7): a fast visible-only pass the user can act
// on immediately, then a background thread that keeps deepening the index while
// the same window stays frontmost.
// ---------------------------------------------------------------------------

fn rects_intersect(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
    let (ax, ay, aw, ah) = a;
    let (bx, by, bw, bh) = b;
    ax < bx + bw + VISIBLE_MARGIN
        && ax + aw + VISIBLE_MARGIN > bx
        && ay < by + bh + VISIBLE_MARGIN
        && ay + ah + VISIBLE_MARGIN > by
}

/// The app's focused window element plus its frame. Walking from here instead
/// of the application element keeps a multi-window app (two VS Code windows =
/// every target listed twice) down to what the user is actually looking at.
unsafe fn focused_window(app: AXUIElementRef) -> Option<(AxElem, (f64, f64, f64, f64))> {
    let win_val = copy_attr(app, "AXFocusedWindow")?;
    let win_ref = win_val.as_CFTypeRef() as AXUIElementRef;
    let (x, y) = attr_pair(win_ref, kAXPositionAttribute, kAXValueTypeCGPoint)?;
    let (w, h) = attr_pair(win_ref, kAXSizeAttribute, kAXValueTypeCGSize)?;
    let owned = AxElem::from_borrowed(win_ref)?;
    Some((owned, (x, y, w, h)))
}

/// Cap on how many children of a single node the visible pass will even look at
/// when the node does not expose a viewport subset — a backstop against
/// virtualised lists that report thousands of rows in tree order.
const VISIBLE_CHILD_SCAN_CAP: usize = 400;

/// How a level-order walk is bounded, and what it is allowed to descend into.
pub struct WalkPlan {
    /// Levels below the root to expand.
    depth_cap: u32,
    /// Stop recording past this many elements.
    max_elements: usize,
    /// Prefer `AXVisibleRows`/`AXVisibleChildren` when a container publishes
    /// one. Phase 1 wants the viewport subset (a table reports thousands of
    /// virtualised rows in tree order); phase 2 wants every child.
    prefer_viewport_subset: bool,
    /// Children examined per node when no viewport subset is available.
    child_scan_cap: usize,
    /// Prune subtrees whose rectangle misses this. `None` for the menu bar,
    /// which sits outside every window rectangle by definition.
    window: Option<(f64, f64, f64, f64)>,
}

/// Why a walk stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkStop {
    /// Every node within the plan's bounds was read.
    Complete,
    /// A budget ran out — elements remain unread.
    Truncated,
    /// The caller asked to stop (the user left the window).
    Cancelled,
}

/// Read a tree **breadth-first**, one depth level at a time.
///
/// Depth-first spends a fixed budget on whichever subtree it happens to enter
/// first. On a mail client that is the folder sidebar, and the message list —
/// everything the user is actually looking at — is never reached: the walk runs
/// out of time three levels deep in the first thing it touched. The failure is
/// invisible, because the element count looks healthy.
///
/// Level order makes exhaustion degrade evenly instead. Every element at depth
/// *n* is read before any at depth *n+1*, so a budget that runs out costs the
/// deepest, most specific elements everywhere rather than entire regions of the
/// screen. Shallow elements are also the ones worth hinting: a toolbar button
/// sits far above the span inside the label inside the cell.
///
/// `tick` is called once per element with the running count; returning `false`
/// cancels the walk.
unsafe fn walk_levels(
    root: AXUIElementRef,
    plan: &WalkPlan,
    out: &mut Vec<AxElement>,
    max_depth: &mut u32,
    deferred: &mut usize,
    deadline: Instant,
    tick: &mut dyn FnMut(usize) -> bool,
) -> WalkStop {
    // Record one element and return its index, or `None` if it was pruned.
    unsafe fn record(
        el: AXUIElementRef,
        depth: u32,
        parent: Option<usize>,
        plan: &WalkPlan,
        out: &mut Vec<AxElement>,
        max_depth: &mut u32,
        deferred: &mut usize,
    ) -> Option<usize> {
        let attrs = read_attrs(el);
        let frame = attrs.frame();
        // Anything with a real rectangle outside the window takes its whole
        // subtree off screen with it. Elements with no geometry are kept —
        // containers routinely report none — and bounded by depth instead.
        if let (Some(f), Some(w)) = (frame, plan.window) {
            if !rects_intersect(f, w) {
                *deferred += 1;
                return None;
            }
        }
        if depth > *max_depth {
            *max_depth = depth;
        }
        let (name, name_source) = attrs.name();
        let role = attrs.role();
        let focusable = role == "AXList" && is_focusable(el);
        let idx = out.len();
        out.push(AxElement {
            role,
            name,
            name_source,
            frame,
            depth,
            parent,
            name_is_visible: false,
            in_set: attrs.pos_in_set.is_some(),
            focusable,
        });
        Some(idx)
    }

    let Some(root_guard) = AxElem::from_borrowed(root) else {
        return WalkStop::Complete;
    };
    let Some(root_idx) = record(root, 0, None, plan, out, max_depth, deferred) else {
        return WalkStop::Complete;
    };
    if !tick(out.len()) {
        return WalkStop::Cancelled;
    }

    // (element, its index in `out`) for every node at the level being expanded.
    let mut frontier: Vec<(AxElem, usize)> = vec![(root_guard, root_idx)];

    for depth in 1..=plan.depth_cap {
        if frontier.is_empty() {
            return WalkStop::Complete;
        }
        let mut next: Vec<(AxElem, usize)> = Vec::new();
        for (parent_el, parent_idx) in &frontier {
            if out.len() >= plan.max_elements || Instant::now() >= deadline {
                // Everything still queued, plus this level's remainder, is
                // unread. Phase 2 picks it up.
                *deferred += frontier.len() + next.len();
                return WalkStop::Truncated;
            }

            let (kids, is_subset) = if plan.prefer_viewport_subset {
                visible_children(parent_el.as_ref())
            } else {
                (children(parent_el.as_ref()), false)
            };
            let scan = if is_subset {
                kids.len()
            } else {
                kids.len().min(plan.child_scan_cap)
            };
            if kids.len() > scan {
                *deferred += kids.len() - scan;
            }

            for (seen, child) in kids.iter().take(scan).enumerate() {
                // Checked per child, not just per parent: phase 2 lifts the
                // scan cap, so one container with thousands of children would
                // otherwise run the element budget far past its limit before
                // the next parent got a look.
                if out.len() >= plan.max_elements || Instant::now() >= deadline {
                    *deferred += frontier.len() + next.len() + (scan - seen);
                    return WalkStop::Truncated;
                }
                let Some(idx) = record(
                    child.as_ref(),
                    depth,
                    Some(*parent_idx),
                    plan,
                    out,
                    max_depth,
                    deferred,
                ) else {
                    continue;
                };
                if !tick(out.len()) {
                    return WalkStop::Cancelled;
                }
                if depth < plan.depth_cap {
                    if let Some(g) = AxElem::from_borrowed(child.as_ref()) {
                        next.push((g, idx));
                    }
                }
            }
        }
        frontier = next;
    }

    // Anything still queued sits at the depth cap.
    *deferred += frontier.len();
    if frontier.is_empty() {
        WalkStop::Complete
    } else {
        WalkStop::Truncated
    }
}

/// How far above a list row its list can sit. Chromium puts one wrapper group
/// (`monaco-list-rows`) between VS Code's list and its rows.
const MAX_ROW_TO_LIST: usize = 3;

/// Is `idx` a row of an interactive list — clickable, but exposed only as a
/// generic group?
///
/// Chromium reports the rows of a custom list widget as `AXGroup`, a role that
/// also covers every layout `<div>`, so the role alone can never make one a
/// target. Two pieces of evidence together do: the element is an item of a
/// set (`AXARIAPosInSet`), and the list it belongs to takes keyboard focus. A
/// plain `<ul>` of prose bullets has items but no focus, and stays out.
pub fn is_interactive_list_row(out: &[AxElement], idx: usize) -> bool {
    let e = &out[idx];
    if e.role != "AXGroup" || !e.in_set {
        return false;
    }
    let mut at = e.parent;
    for _ in 0..MAX_ROW_TO_LIST {
        let Some(p) = at else { return false };
        if out[p].role == "AXList" {
            return out[p].focusable;
        }
        at = out[p].parent;
    }
    false
}

/// Name source for a label adopted from a descendant's on-screen text. Kept
/// distinct from `AXValue` so callers can tell an inherited label from an
/// element's own.
pub const STATIC_TEXT_SOURCE: &str = "AXStaticText(descendant)";

/// Settle every element's label and visibility, once the whole tree is read.
///
/// This has to be a second pass now that the walk is breadth-first: an
/// element's descendants are not known until the levels below it are done, so
/// there is no point during the traversal at which a node's subtree is final.
/// Called from both walks so they cannot drift apart.
fn resolve_labels(out: &mut [AxElement]) {
    let kids = child_map(out);
    for idx in 0..out.len() {
        // Nothing has borrowed yet, so a name present here is the element's own.
        let had_own_name = out[idx].name.is_some();
        resolve_label(out, &kids, idx, had_own_name);
    }
}

/// Once an element's subtree is in `out`, settle what its label is and whether
/// the user can see it.
fn resolve_label(out: &mut [AxElement], kids: &ChildMap, my_idx: usize, had_own_name: bool) {
    if !had_own_name {
        // A row or cell usually carries no name of its own — the text the user
        // reads lives in a descendant. Adopt it, so the element counts as
        // self-labelling rather than falling through to a synthetic code and
        // getting a badge printed over legible text.
        if let Some(text) = borrowed_static_text(out, kids, my_idx) {
            out[my_idx].name = Some(text);
            out[my_idx].name_source = Some(STATIC_TEXT_SOURCE);
        }
    }
    let shows_its_name = out[my_idx]
        .name
        .clone()
        .is_some_and(|n| name_is_shown_inside(out, kids, my_idx, &n));
    out[my_idx].name_is_visible = decide_name_visible(&out[my_idx], shows_its_name);
}

/// Roles that draw their own title and have no text children to prove it:
/// a menu item, a tab. Their name is on screen by construction.
const SELF_DRAWN_ROLES: &[&str] = &[
    "AXMenuItem",
    "AXMenuBarItem",
    "AXMenuButton",
    "AXStaticText",
    "AXTab",
    "AXTabButton",
];

/// Rough width of a string in the system UI font, in points. Only needs to be
/// good enough to tell "this box could hold that text" from "not a chance".
fn approx_text_width(s: &str) -> f64 {
    s.chars().count() as f64 * 6.0
}

/// Can the user read this element's name on screen?
///
/// Decided from evidence rather than from which attribute supplied the name.
/// The attribute is not a reliable signal: Electron routes invisible tooltips
/// through `AXTitle` (VS Code's 44px activity-bar icons claim titles like
/// "Search (⇧⌘F)"), while a plain `AXDescription` is often exactly the text
/// printed on a status-bar item. Trusting the attribute got both wrong at once.
fn decide_name_visible(el: &AxElement, shows_its_name: bool) -> bool {
    let Some(name) = el.name.as_deref() else {
        return false;
    };
    // Text inside the element saying the same thing is proof.
    if shows_its_name {
        return true;
    }
    if SELF_DRAWN_ROLES.contains(&el.role.as_str()) {
        return true;
    }
    // With no text inside and no self-drawing role, all that is left is the
    // shape of the box — and shape can only ever *rule out* a printed label,
    // never establish one. Both conditions have to hold.
    match el.frame {
        Some((_, _, w, h)) => fits_a_printed_label(w, h, name),
        None => false,
    }
}

/// A control is about as tall as it is wide when it holds an icon; one that
/// prints a word is much wider than tall.
///
/// Width alone was the whole test, and it reads as "could this box hold that
/// string?" — which is not the same question as "does it show it". VS Code's
/// 48px square "Manage" gear clears a six-character name comfortably, so it was
/// judged self-labelling and drew no badge: an icon the user could neither read
/// nor see was hintable. The icons either side of it escaped only because their
/// names carry a keybinding and were long enough to fail on width by accident.
const MIN_LABEL_ASPECT: f64 = 2.0;

fn fits_a_printed_label(w: f64, h: f64, name: &str) -> bool {
    h > 0.0 && w >= approx_text_width(name) && w >= h * MIN_LABEL_ASPECT
}

/// Do an accessibility name and some on-screen text refer to the same thing?
///
/// Loose enough for the padding apps routinely add ("Toggle Panel (⌘J)" shown
/// as "Toggle Panel"), but the containment must be *substantial*. VS Code's
/// activity-bar icons carry a badge-count glyph inside them, so a bare
/// `contains` let the "4" in a notification badge prove that
/// "Source Control (⌃⇧G) - 4" was written on screen. It is not.
fn same_label(name: &str, text: &str) -> bool {
    let a = name.trim().to_lowercase();
    let b = text.trim().to_lowercase();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if refers_to_same(&a, &b) {
        return true;
    }
    // Apps append the shortcut to the accessible name — "Ports (⇧⌘P)" for a tab
    // that reads "Ports". That suffix is an annotation, not part of what is
    // drawn, so a name that still does not match gets one more try without it.
    // The length ratio below was standing in for this and got it wrong: "Ports"
    // is just under half of "Ports (⇧⌘P)", so a correct match was rejected and
    // the tab took a badge over text it already showed.
    match without_trailing_parenthetical(&a) {
        Some(stripped) => refers_to_same(stripped, &b),
        None => false,
    }
}

/// A trailing `(…)` group, removed — `None` when there isn't one, or when
/// removing it would leave nothing.
fn without_trailing_parenthetical(s: &str) -> Option<&str> {
    let t = s.trim_end();
    if !t.ends_with(')') {
        return None;
    }
    let head = t[..t.rfind('(')?].trim_end();
    (!head.is_empty()).then_some(head)
}

/// The comparison itself, on two already-normalised strings.
fn refers_to_same(a: &str, b: &str) -> bool {
    /// Below this, a fragment is a counter or a punctuation mark, not a label.
    const MIN_FRAGMENT: usize = 4;

    if a == b {
        return true;
    }
    // The two directions are not equivalent. If the on-screen text contains the
    // whole name, the name is on screen — settled, whatever else it says. But
    // if the *name* merely contains the text, that text may be a fragment, so
    // it has to be a substantial one.
    if b.contains(a) {
        return true;
    }
    // Both sides counted in characters. Mixing `chars().count()` with `len()`
    // made any name carrying keybinding glyphs — three bytes each — look half
    // again as long as it reads.
    a.contains(b) && b.chars().count() >= MIN_FRAGMENT && b.chars().count() * 2 >= a.chars().count()
}

/// How far below an element its own label can plausibly live. Beyond this the
/// text belongs to something nested inside, not to this element.
const MAX_DEPTH_BELOW: u32 = 6;
/// Backstop so a huge subtree cannot make the scan quadratic.
const MAX_SUBTREE_SCAN: usize = 96;

/// Every readable static text inside the subtree rooted at `idx`.
///
/// Bounded by *depth*, not element count: Electron stacks several frameless
/// wrapper groups between a row and the text inside it.
/// Child indices for every element, derived from the parent links.
pub type ChildMap = Vec<Vec<usize>>;

/// Invert the parent links once so subtree scans are cheap.
fn child_map(out: &[AxElement]) -> ChildMap {
    let mut kids: ChildMap = vec![Vec::new(); out.len()];
    for (i, e) in out.iter().enumerate() {
        if let Some(p) = e.parent {
            if p < out.len() {
                kids[p].push(i);
            }
        }
    }
    kids
}

fn subtree_texts<'a>(out: &'a [AxElement], kids: &ChildMap, idx: usize) -> Vec<&'a str> {
    let root_depth = out[idx].depth;
    let mut texts = Vec::new();
    let mut scanned = 0usize;
    // Depth-first through the child map. The array is in level order, so
    // "the first text inside this element" has to mean first in the tree —
    // index order would hand a row the text of whichever sibling was laid
    // down first at that depth.
    let mut stack: Vec<usize> = kids[idx].iter().rev().copied().collect();
    while let Some(i) = stack.pop() {
        scanned += 1;
        if scanned > MAX_SUBTREE_SCAN {
            break;
        }
        let e = &out[i];
        // Past this the text belongs to something nested inside, not to this
        // element — and everything below it is deeper still.
        if e.depth > root_depth + MAX_DEPTH_BELOW {
            continue;
        }
        if e.role == "AXStaticText" {
            if let Some(name) = e.name.as_deref() {
                texts.push(name);
            }
        }
        stack.extend(kids[i].iter().rev().copied());
    }
    texts
}

/// Is this string something a person could read and type?
///
/// Icon fonts publish their glyphs as static text — VS Code's file-type icons
/// are single private-use-area codepoints. Those are the *first* text inside an
/// Explorer row, so taking the first text blindly labelled every file with its
/// icon and left the filename badged on top of itself.
fn is_readable_text(s: &str) -> bool {
    s.chars().any(|c| c.is_alphanumeric()) && !s.chars().all(is_private_use)
}

fn is_private_use(c: char) -> bool {
    matches!(c as u32, 0xE000..=0xF8FF | 0xF_0000..=0xF_FFFD | 0x10_0000..=0x10_FFFD)
}

/// The first readable text inside the subtree — the element's label when it
/// claims none of its own.
fn borrowed_static_text(out: &[AxElement], kids: &ChildMap, idx: usize) -> Option<String> {
    subtree_texts(out, kids, idx)
        .into_iter()
        .find(|t| is_readable_text(t))
        .map(str::to_string)
}

/// Does some text inside this element say what its accessibility name says?
/// If so the name is printed on screen, not hidden metadata.
fn name_is_shown_inside(out: &[AxElement], kids: &ChildMap, idx: usize, name: &str) -> bool {
    subtree_texts(out, kids, idx)
        .into_iter()
        .any(|t| is_readable_text(t) && same_label(name, t))
}

unsafe fn walk_visible_inner() -> Result<Walk, String> {
    let app = frontmost_app()?;
    AXUIElementSetMessagingTimeout(app.as_ref(), MESSAGING_TIMEOUT_SECS);

    let mut pid: i32 = 0;
    AXUIElementGetPid(app.as_ref(), &mut pid);
    let app_name = attr_string(app.as_ref(), kAXTitleAttribute);
    // Chromium/Electron only build their content tree once this is set, and it
    // is not instantaneous — without the settle we walk the menu bar and little
    // else (observed on Vivaldi: 12 elements, all menu chrome).
    let (manual_ax_result, enhanced_ax_result) = enable_accessibility(app.as_ref());
    if manual_ax_result == kAXErrorSuccess || enhanced_ax_result == kAXErrorSuccess {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }

    // Walk the focused window, not the whole application: an app with two
    // windows open otherwise reports every target twice.
    let focused = focused_window(app.as_ref());
    let (root, win) = match &focused {
        Some((el, frame)) => (el.as_ref(), Some(*frame)),
        None => (app.as_ref(), None),
    };

    let start = Instant::now();
    let deadline = start + std::time::Duration::from_millis(VISIBLE_DEADLINE_MS);
    let mut elements = Vec::new();
    let mut max_depth = 0u32;
    let mut deferred = 0usize;
    let mut never_cancel = |_n: usize| true;
    let window_plan = WalkPlan {
        depth_cap: VISIBLE_DEPTH,
        max_elements: VISIBLE_MAX_ELEMENTS,
        prefer_viewport_subset: true,
        child_scan_cap: VISIBLE_CHILD_SCAN_CAP,
        window: win,
    };
    let stop = walk_levels(
        root,
        &window_plan,
        &mut elements,
        &mut max_depth,
        &mut deferred,
        deadline,
        &mut never_cancel,
    );
    let truncated = stop == WalkStop::Truncated;

    let window_elements = elements.len();

    // The menu bar hangs off the application, not the window, so rooting the
    // walk at the focused window (to avoid double-listing multi-window apps)
    // dropped File / Edit / Selection / View entirely. Walk it as a second
    // root, shallow, and with no window-frame pruning — it sits outside every
    // window's rectangle by definition.
    if let Some(menubar_val) = copy_attr(app.as_ref(), "AXMenuBar") {
        let menubar = menubar_val.as_CFTypeRef() as AXUIElementRef;
        if !menubar.is_null() {
            let menubar_plan = WalkPlan {
                depth_cap: MENUBAR_DEPTH,
                max_elements: VISIBLE_MAX_ELEMENTS,
                prefer_viewport_subset: true,
                child_scan_cap: VISIBLE_CHILD_SCAN_CAP,
                window: None,
            };
            walk_levels(
                menubar,
                &menubar_plan,
                &mut elements,
                &mut max_depth,
                &mut deferred,
                deadline,
                &mut never_cancel,
            );
        }
    }

    resolve_labels(&mut elements);
    let elapsed_ms = start.elapsed().as_millis();

    if elements.len() <= 1 {
        return Err(format!(
            "focused app (pid {pid}) returned an empty visible tree"
        ));
    }

    Ok(Walk {
        pid,
        app_name,
        elements,
        max_depth,
        elapsed_ms,
        truncated,
        deferred,
        window_elements,
        manual_ax_result,
        enhanced_ax_result,
        window_number: 0,
        window_frame: win,
        occluders: Vec::new(),
    })
}

/// Phase 1: the fast, on-screen-only pass. Bounded to a few seconds.
pub fn walk_visible() -> Result<Walk, String> {
    run_walk_threaded(6, || unsafe { walk_visible_inner() })
}

/// A message from the background deepening thread.
pub enum DeepenMsg {
    /// Running total of elements seen so far.
    Progress(usize),
    /// The full walk finished; carries the complete element set.
    Done(Box<Walk>),
    /// The user left the window; deepening stopped.
    Cancelled,
    Err(String),
}

/// Phase 2: finish the walk the phase-1 budget cut short, on a background
/// thread, reporting progress.
///
/// Scoped to the focused window and its menu bar, and pruned against the window
/// rectangle, exactly as phase 1 is — the difference is the budget, not the
/// discipline. Where phase 1 stops at 1.5 s / 2,500 elements / depth 32, this
/// runs to 12 s / 40,000 / depth 60 and reads every child rather than a
/// viewport subset, so virtualised rows scrolled into view are picked up.
///
/// With `cancel_on_focus_loss` (the real HINT-mode behaviour) it stops early,
/// sending `Cancelled`, as soon as `pid` is no longer the frontmost app — so we
/// never spend effort indexing a window the user left. Measurement runs pass
/// `false`, because reading a terminal necessarily takes focus away from the
/// app being measured.
pub fn spawn_deepen(pid: i32, cancel_on_focus_loss: bool) -> std::sync::mpsc::Receiver<DeepenMsg> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let still_focused =
            move || !cancel_on_focus_loss || unsafe { frontmost_owner_pid() == Some(pid) };
        let result = unsafe { deepen_inner(pid, &tx, &still_focused) };
        let _ = match result {
            Ok(Some(walk)) => tx.send(DeepenMsg::Done(Box::new(walk))),
            Ok(None) => tx.send(DeepenMsg::Cancelled),
            Err(e) => tx.send(DeepenMsg::Err(e)),
        };
    });
    rx
}

unsafe fn deepen_inner(
    pid: i32,
    tx: &std::sync::mpsc::Sender<DeepenMsg>,
    still_focused: &dyn Fn() -> bool,
) -> Result<Option<Walk>, String> {
    let app = AxElem::from_create(AXUIElementCreateApplication(pid))
        .ok_or("AXUIElementCreateApplication returned null")?;
    AXUIElementSetMessagingTimeout(app.as_ref(), MESSAGING_TIMEOUT_SECS);
    let app_name = attr_string(app.as_ref(), kAXTitleAttribute);
    let (manual_ax_result, enhanced_ax_result) = enable_accessibility(app.as_ref());

    let start = Instant::now();
    let deadline = start + std::time::Duration::from_secs(WALK_DEADLINE_SECS);
    let mut elements = Vec::new();
    let mut max_depth = 0u32;
    let mut deferred = 0usize;

    /// How often the background pass reports progress and re-checks that the
    /// user is still in the window it is indexing.
    const FOCUS_CHECK_EVERY: usize = 250;
    let mut since_check = 0usize;
    let mut tick = |n: usize| {
        since_check += 1;
        if since_check < FOCUS_CHECK_EVERY {
            return true;
        }
        since_check = 0;
        let _ = tx.send(DeepenMsg::Progress(n));
        still_focused()
    };

    // Same roots as phase 1: the focused window (so a second window is not
    // listed twice) plus the menu bar, which hangs off the application and sits
    // outside every window rectangle by definition.
    let focused = focused_window(app.as_ref());
    let (root, win) = match &focused {
        Some((el, frame)) => (el.as_ref(), Some(*frame)),
        None => (app.as_ref(), None),
    };
    let window_plan = WalkPlan {
        depth_cap: MAX_DEPTH,
        max_elements: MAX_ELEMENTS,
        // Every child, including the virtualised rows a viewport subset hides —
        // that breadth is the point of the pass. Off-screen ones are still
        // pruned by their own rectangle.
        prefer_viewport_subset: false,
        child_scan_cap: usize::MAX,
        window: win,
    };
    if walk_levels(
        root,
        &window_plan,
        &mut elements,
        &mut max_depth,
        &mut deferred,
        deadline,
        &mut tick,
    ) == WalkStop::Cancelled
    {
        return Ok(None);
    }
    let window_elements = elements.len();
    if let Some(menubar_val) = copy_attr(app.as_ref(), "AXMenuBar") {
        let menubar = menubar_val.as_CFTypeRef() as AXUIElementRef;
        if !menubar.is_null() {
            let menubar_plan = WalkPlan {
                depth_cap: MENUBAR_DEPTH,
                max_elements: MAX_ELEMENTS,
                prefer_viewport_subset: false,
                child_scan_cap: usize::MAX,
                window: None,
            };
            if walk_levels(
                menubar,
                &menubar_plan,
                &mut elements,
                &mut max_depth,
                &mut deferred,
                deadline,
                &mut tick,
            ) == WalkStop::Cancelled
            {
                return Ok(None);
            }
        }
    }
    resolve_labels(&mut elements);
    let elapsed_ms = start.elapsed().as_millis();
    Ok(Some(Walk {
        pid,
        app_name,
        elements,
        max_depth,
        elapsed_ms,
        truncated: Instant::now() >= deadline,
        deferred,
        window_elements,
        manual_ax_result,
        enhanced_ax_result,
        window_number: 0,
        window_frame: win,
        occluders: Vec::new(),
    }))
}

// ---------------------------------------------------------------------------
// Every visible window, not just the focused one.
//
// The window server knows which windows are on screen and in what stacking
// order; the AX API knows what is inside them. Neither knows both. So: take the
// on-screen list from CoreGraphics (front to back), match each window to the
// owning app's `AXWindows` entry by rectangle, walk it, and drop any control
// whose click point is covered by a window stacked in front of its own.
// ---------------------------------------------------------------------------

/// Window-server level of the menu bar. Anything at or above it — the menu
/// bar, status items, our own overlay — is chrome, not a window the user works
/// in, and never covers a window's content.
const MAIN_MENU_LEVEL: i32 = 24;
/// Smaller than this is a helper window (a 1×1 Electron host, a drag proxy),
/// not something with controls on it.
const MIN_WINDOW_SIDE: f64 = 40.0;
/// Background windows walked per activation, front-most first. Each one costs
/// a cross-process walk; past a dozen the extra windows are slivers.
const MAX_OTHER_WINDOWS: usize = 12;
/// AX and the window server round positions independently.
const FRAME_MATCH_TOLERANCE: f64 = 2.0;
/// How long background windows get, on top of the visible pass's own budget,
/// before the activation proceeds without them.
const OTHERS_GRACE_MS: u64 = 1500;

/// A background window to walk, and the rectangles stacked in front of it.
type Covered = (ScreenWindow, Vec<Rect>);

/// One on-screen window, as the window server reports it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenWindow {
    pub pid: i32,
    pub number: u32,
    pub layer: i32,
    pub alpha: f64,
    pub bounds: Rect,
}

impl ScreenWindow {
    /// Does this window hide what is stacked behind it?
    fn occludes(&self) -> bool {
        (0..MAIN_MENU_LEVEL).contains(&self.layer) && self.alpha > 0.0
    }

    /// Is this a transparent host spread over the whole display — the Dock's
    /// layer-20 window, a screen-dimming utility? It draws little or nothing
    /// and passes clicks through, so it neither covers windows nor owns a point.
    fn is_overlay_host(&self, display: Rect) -> bool {
        self.layer > 0 && contains_rect(self.bounds, display)
    }

    /// Is this an ordinary app window worth walking?
    fn is_workspace_window(&self) -> bool {
        let (_, _, w, h) = self.bounds;
        self.layer == 0 && self.alpha > 0.0 && w >= MIN_WINDOW_SIDE && h >= MIN_WINDOW_SIDE
    }
}

fn centre((x, y, w, h): Rect) -> (f64, f64) {
    (x + w / 2.0, y + h / 2.0)
}

fn contains_point((x, y, w, h): Rect, (px, py): (f64, f64)) -> bool {
    px >= x && px < x + w && py >= y && py < y + h
}

fn contains_rect(outer: Rect, (x, y, w, h): Rect) -> bool {
    let (ox, oy, ow, oh) = outer;
    x >= ox && y >= oy && x + w <= ox + ow && y + h <= oy + oh
}

/// Is `p` under any of `rects`?
pub fn point_covered(p: (f64, f64), rects: &[Rect]) -> bool {
    rects.iter().any(|r| contains_point(*r, p))
}

fn same_frame(a: Rect, b: Rect) -> bool {
    (a.0 - b.0).abs() <= FRAME_MATCH_TOLERANCE
        && (a.1 - b.1).abs() <= FRAME_MATCH_TOLERANCE
        && (a.2 - b.2).abs() <= FRAME_MATCH_TOLERANCE
        && (a.3 - b.3).abs() <= FRAME_MATCH_TOLERANCE
}

/// Rectangles of every occluding window stacked in front of `windows[i]`.
fn occluders_of(windows: &[ScreenWindow], i: usize) -> Vec<Rect> {
    windows[..i]
        .iter()
        .filter(|w| w.occludes())
        .map(|w| w.bounds)
        .collect()
}

/// The background windows worth walking, each with what covers it.
///
/// `windows` is front to back. Skips the frontmost app's topmost window — the
/// phase-1 walk already owns it — anything off the display the overlay draws
/// on, and any window a single window in front of it hides completely.
fn background_windows(
    windows: &[ScreenWindow],
    front_pid: Option<i32>,
    display: Rect,
) -> Vec<Covered> {
    let mut skipped_front = false;
    let mut out = Vec::new();
    for (i, w) in windows.iter().enumerate() {
        if !w.is_workspace_window() {
            continue;
        }
        if Some(w.pid) == front_pid && !skipped_front {
            skipped_front = true;
            continue;
        }
        if !rects_intersect(w.bounds, display) {
            continue;
        }
        let occluders = occluders_of(windows, i);
        if occluders.iter().any(|o| contains_rect(*o, w.bounds)) {
            continue;
        }
        out.push((*w, occluders));
        if out.len() >= MAX_OTHER_WINDOWS {
            break;
        }
    }
    out
}

/// Read an f64-valued entry from a CF dictionary.
unsafe fn dict_f64(dict: CFDictionaryRef, key: &str) -> Option<f64> {
    let k = CFString::new(key);
    let v = CFDictionaryGetValue(dict, k.as_concrete_TypeRef() as *const c_void);
    if v.is_null() {
        return None;
    }
    let mut out: f64 = 0.0;
    CFNumberGetValue(
        v as CFNumberRef,
        kCFNumberFloat64Type,
        &mut out as *mut _ as *mut c_void,
    )
    .then_some(out)
}

/// Every on-screen window except our own and full-display overlay hosts,
/// front to back.
///
/// Owner PID, number, layer, alpha and bounds are all readable without Screen
/// Recording permission — only window titles are withheld.
pub fn on_screen_windows() -> Vec<ScreenWindow> {
    unsafe {
        let arr_ref =
            CGWindowListCopyWindowInfo(K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY, K_CG_NULL_WINDOW_ID);
        if arr_ref.is_null() {
            return Vec::new();
        }
        let arr = CFArray::<*const c_void>::wrap_under_create_rule(arr_ref);
        let me = std::process::id() as i32;
        let display = main_display();
        let mut out = Vec::new();
        for item in arr.iter() {
            let dict = *item as CFDictionaryRef;
            let Some(pid) = dict_i32(dict, "kCGWindowOwnerPID").filter(|&p| p > 0 && p != me)
            else {
                continue;
            };
            let k = CFString::new("kCGWindowBounds");
            let b = CFDictionaryGetValue(dict, k.as_concrete_TypeRef() as *const c_void);
            if b.is_null() {
                continue;
            }
            let b = b as CFDictionaryRef;
            let (Some(x), Some(y), Some(w), Some(h)) = (
                dict_f64(b, "X"),
                dict_f64(b, "Y"),
                dict_f64(b, "Width"),
                dict_f64(b, "Height"),
            ) else {
                continue;
            };
            let window = ScreenWindow {
                pid,
                number: dict_i32(dict, "kCGWindowNumber").unwrap_or(0) as u32,
                layer: dict_i32(dict, "kCGWindowLayer").unwrap_or(0),
                alpha: dict_f64(dict, "kCGWindowAlpha").unwrap_or(1.0),
                bounds: (x, y, w, h),
            };
            if !window.is_overlay_host(display) {
                out.push(window);
            }
        }
        out
    }
}

/// The display the overlay draws on, in global coordinates.
fn main_display() -> Rect {
    let r = unsafe { CGDisplayBounds(CGMainDisplayID()) };
    (r.origin.x, r.origin.y, r.size.width, r.size.height)
}

/// The app's `AXWindows` entry occupying `bounds`.
unsafe fn ax_window_at(app: AXUIElementRef, bounds: Rect) -> Option<(AxElem, Rect)> {
    child_refs(app, "AXWindows").into_iter().find_map(|w| {
        let (x, y) = attr_pair(w.as_ref(), kAXPositionAttribute, kAXValueTypeCGPoint)?;
        let (wd, ht) = attr_pair(w.as_ref(), kAXSizeAttribute, kAXValueTypeCGSize)?;
        same_frame((x, y, wd, ht), bounds).then_some((w, (x, y, wd, ht)))
    })
}

/// Walk each of one app's visible background windows. Runs on its own thread:
/// apps answer AX in parallel, but one app answers one request at a time.
unsafe fn walk_app_windows(pid: i32, windows: Vec<Covered>) -> Vec<Walk> {
    let Some(app) = AxElem::from_create(AXUIElementCreateApplication(pid)) else {
        return Vec::new();
    };
    AXUIElementSetMessagingTimeout(app.as_ref(), MESSAGING_TIMEOUT_SECS);
    let app_name = attr_string(app.as_ref(), kAXTitleAttribute);
    let (manual_ax_result, enhanced_ax_result) = enable_accessibility(app.as_ref());
    if manual_ax_result == kAXErrorSuccess || enhanced_ax_result == kAXErrorSuccess {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }

    let start = Instant::now();
    let deadline = start + std::time::Duration::from_millis(VISIBLE_DEADLINE_MS);
    let mut walks = Vec::new();
    for (sw, occluders) in windows {
        let Some((win_el, frame)) = ax_window_at(app.as_ref(), sw.bounds) else {
            continue;
        };
        let plan = WalkPlan {
            depth_cap: VISIBLE_DEPTH,
            max_elements: VISIBLE_MAX_ELEMENTS,
            prefer_viewport_subset: true,
            child_scan_cap: VISIBLE_CHILD_SCAN_CAP,
            window: Some(frame),
        };
        let mut elements = Vec::new();
        let mut max_depth = 0u32;
        let mut deferred = 0usize;
        let stop = walk_levels(
            win_el.as_ref(),
            &plan,
            &mut elements,
            &mut max_depth,
            &mut deferred,
            deadline,
            &mut |_| true,
        );
        resolve_labels(&mut elements);
        walks.push(Walk {
            pid,
            app_name: app_name.clone(),
            window_elements: elements.len(),
            elements,
            max_depth,
            elapsed_ms: start.elapsed().as_millis(),
            truncated: stop == WalkStop::Truncated,
            deferred,
            manual_ax_result,
            enhanced_ax_result,
            window_number: sw.number,
            window_frame: Some(frame),
            occluders,
        });
        if Instant::now() >= deadline {
            break;
        }
    }
    walks
}

/// Everything visible: the focused window in full, plus every other window the
/// user can see.
pub struct ScreenWalk {
    /// The frontmost app's focused window and its menu bar — what phase 2
    /// deepens.
    pub front: Walk,
    /// Every other visible window, front to back.
    pub others: Vec<Walk>,
    pub elapsed_ms: u128,
}

/// Phase 1 across the whole screen.
///
/// The focused window is walked exactly as before; each other app's visible
/// windows are walked in parallel on threads of their own. The front walk is
/// required. Background ones are best-effort: an app that does not answer in
/// time is left out rather than holding the activation up.
pub fn walk_screen() -> Result<ScreenWalk, String> {
    let start = Instant::now();
    let windows = on_screen_windows();
    let front_pid = unsafe { frontmost_owner_pid() };
    let display = main_display();

    // Front-to-back order is per window; the walk is per app.
    let mut per_app: Vec<(i32, Vec<Covered>)> = Vec::new();
    for (w, occ) in background_windows(&windows, front_pid, display) {
        match per_app.iter_mut().find(|(p, _)| *p == w.pid) {
            Some((_, list)) => list.push((w, occ)),
            None => per_app.push((w.pid, vec![(w, occ)])),
        }
    }

    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = per_app.len();
    for (rank, (pid, list)) in per_app.into_iter().enumerate() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send((rank, unsafe { walk_app_windows(pid, list) }));
        });
    }
    drop(tx);

    let mut front = walk_visible()?;
    // Pin the front walk to its window-server entry, and to whatever floats
    // above it (a palette, another app's always-on-top window).
    if let Some(frame) = front.window_frame {
        if let Some(i) = windows
            .iter()
            .position(|w| w.pid == front.pid && same_frame(w.bounds, frame))
        {
            front.window_number = windows[i].number;
            front.occluders = occluders_of(&windows, i);
        }
    }

    let grace = std::time::Duration::from_millis(VISIBLE_DEADLINE_MS + OTHERS_GRACE_MS);
    let mut ranked: Vec<(usize, Vec<Walk>)> = Vec::with_capacity(spawned);
    while ranked.len() < spawned {
        let left = grace.saturating_sub(start.elapsed());
        match rx.recv_timeout(left) {
            Ok(r) => ranked.push(r),
            Err(_) => break,
        }
    }
    ranked.sort_by_key(|(rank, _)| *rank);
    let others = ranked
        .into_iter()
        .flat_map(|(_, walks)| walks)
        // The front walk may have resolved a different window than the one
        // skipped above (AXFocusedWindow and stacking order can disagree).
        .filter(|w| {
            !(w.pid == front.pid
                && matches!((w.window_frame, front.window_frame), (Some(a), Some(b)) if same_frame(a, b)))
        })
        .collect();

    Ok(ScreenWalk {
        front,
        others,
        elapsed_ms: start.elapsed().as_millis(),
    })
}

/// Before clicking at `p`: if the window there belongs to an app that is not
/// frontmost, bring that app forward first.
///
/// Many apps take the first click on an inactive window as "activate me" and
/// drop it, so a hint on a background window would otherwise need two clicks.
/// The point was chosen because nothing covers it, so after activation the
/// same window is still the one on top there. Returns whether it activated.
pub fn activate_owner_at(p: (f64, f64)) -> bool {
    let windows = on_screen_windows();
    let Some(owner) = windows
        .iter()
        .find(|w| w.occludes() && contains_point(w.bounds, p))
        .map(|w| w.pid)
    else {
        return false;
    };
    unsafe {
        if frontmost_owner_pid() == Some(owner) {
            return false;
        }
        let Some(app) = AxElem::from_create(AXUIElementCreateApplication(owner)) else {
            return false;
        };
        let attr = CFString::new("AXFrontmost");
        let yes = CFBoolean::true_value();
        AXUIElementSetAttributeValue(app.as_ref(), attr.as_concrete_TypeRef(), yes.as_CFTypeRef())
            == kAXErrorSuccess
    }
}

/// Human-readable form of an `AXError` from `enable_manual_accessibility`.
pub fn ax_error_str(err: AXError) -> &'static str {
    match err {
        0 => "success",
        -25205 => "kAXErrorAttributeUnsupported (no manual-AX switch — normal for native apps)",
        -25204 => "kAXErrorCannotComplete",
        -25201 => "kAXErrorIllegalArgument",
        -25202 => "kAXErrorInvalidUIElement",
        -25211 => "kAXErrorAPIDisabled",
        _ => "other AXError",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(role: &str, name: Option<&str>, source: Option<&'static str>, depth: u32) -> AxElement {
        kid(role, name, source, depth, None)
    }

    fn kid(
        role: &str,
        name: Option<&str>,
        source: Option<&'static str>,
        depth: u32,
        parent: Option<usize>,
    ) -> AxElement {
        AxElement {
            role: role.to_string(),
            name: name.map(str::to_string),
            name_source: source,
            frame: None,
            depth,
            parent,
            name_is_visible: false,
            in_set: false,
            focusable: false,
        }
    }

    #[test]
    fn a_row_borrows_the_text_printed_inside_it() {
        // An Explorer row shows "replay.rs" but claims no name of its own.
        let out = vec![
            kid("AXRow", None, None, 3, None),
            kid("AXCell", None, None, 4, Some(0)),
            kid(
                "AXStaticText",
                Some("replay.rs"),
                Some("AXValue"),
                5,
                Some(1),
            ),
        ];
        assert_eq!(
            borrowed_static_text(&out, &child_map(&out), 0).as_deref(),
            Some("replay.rs")
        );
    }

    #[test]
    fn text_outside_the_subtree_is_not_borrowed() {
        // The sibling that follows is at the same depth, so it belongs to
        // someone else — taking its text would label the row with its
        // neighbour's name.
        let out = vec![
            kid("AXRow", None, None, 3, None),
            kid("AXStaticText", Some("next row"), Some("AXValue"), 3, None),
        ];
        assert_eq!(borrowed_static_text(&out, &child_map(&out), 0), None);
    }

    #[test]
    fn a_row_borrows_its_own_text_when_the_walk_is_in_level_order() {
        // Breadth-first: every depth-3 element is laid down before any depth-4
        // one, so a row's subtree is scattered through `out` rather than
        // sitting immediately after it. Borrowing by array adjacency reads the
        // *next row's* text here — a file labelled with its neighbour's name.
        let out = vec![
            kid("AXRow", None, None, 3, None),     // 0
            kid("AXRow", None, None, 3, None),     // 1
            kid("AXCell", None, None, 4, Some(0)), // 2
            kid("AXCell", None, None, 4, Some(1)), // 3
            kid(
                "AXStaticText",
                Some("replay.rs"),
                Some("AXValue"),
                5,
                Some(2),
            ), // 4
            kid(
                "AXStaticText",
                Some("engine.rs"),
                Some("AXValue"),
                5,
                Some(3),
            ), // 5
        ];
        let kids = child_map(&out);
        assert_eq!(
            borrowed_static_text(&out, &kids, 0).as_deref(),
            Some("replay.rs")
        );
        assert_eq!(
            borrowed_static_text(&out, &kids, 1).as_deref(),
            Some("engine.rs")
        );
    }

    #[test]
    fn borrowing_takes_the_first_text_in_document_order_not_index_order() {
        // Level order puts a deep text at a lower index than a shallow one, so
        // "first" has to mean first in the tree, not first in the array.
        let out = vec![
            kid("AXRow", None, None, 0, None),      // 0
            kid("AXGroup", None, None, 1, Some(0)), // 1
            kid("AXStaticText", Some("second"), Some("AXValue"), 1, Some(0)), // 2
            kid("AXStaticText", Some("first"), Some("AXValue"), 2, Some(1)), // 3
        ];
        assert_eq!(
            borrowed_static_text(&out, &child_map(&out), 0).as_deref(),
            Some("first")
        );
    }

    #[test]
    fn text_far_below_an_element_is_not_its_label() {
        // MAX_DEPTH_BELOW: past this the text belongs to something nested
        // inside, not to this element.
        let mut out = vec![kid("AXRow", None, None, 0, None)];
        for d in 1..=(MAX_DEPTH_BELOW + 1) {
            out.push(kid("AXGroup", None, None, d, Some(out.len() - 1)));
        }
        let last = out.len() - 1;
        out.push(kid(
            "AXStaticText",
            Some("too deep"),
            Some("AXValue"),
            MAX_DEPTH_BELOW + 2,
            Some(last),
        ));
        assert_eq!(borrowed_static_text(&out, &child_map(&out), 0), None);
    }

    #[test]
    fn an_element_with_no_descendants_borrows_nothing() {
        let out = vec![el("AXButton", None, None, 2)];
        assert_eq!(borrowed_static_text(&out, &child_map(&out), 0), None);
    }

    fn sized(role: &str, name: &str, width: f64) -> AxElement {
        AxElement {
            role: role.to_string(),
            name: Some(name.to_string()),
            name_source: Some("AXTitle"),
            frame: Some((0.0, 0.0, width, 24.0)),
            depth: 1,
            parent: None,
            name_is_visible: false,
            in_set: false,
            focusable: false,
        }
    }

    #[test]
    fn an_icon_button_too_narrow_for_its_tooltip_is_not_self_labelling() {
        // VS Code's activity bar: a 44px icon claiming the title
        // "Search (⇧⌘F)". Electron routes the invisible aria-label through
        // AXTitle, so trusting the attribute left this un-badged and
        // unreachable.
        let el = sized("AXRadioButton", "Search (⇧⌘F)", 44.0);
        assert!(!decide_name_visible(&el, false));
    }

    #[test]
    fn a_button_wide_enough_to_print_its_label_is_self_labelling() {
        let el = sized("AXButton", "Save", 80.0);
        assert!(decide_name_visible(&el, false));
    }

    #[test]
    fn text_inside_the_element_settles_it_regardless_of_size() {
        // An Explorer row is wide, but what proves the name is on screen is the
        // static text inside it saying the same thing.
        let el = sized("AXRow", "ax.rs", 300.0);
        assert!(decide_name_visible(&el, true));
    }

    #[test]
    fn a_menu_item_draws_its_own_title() {
        // No text children to prove it, and the box is not measured against the
        // title, but a menu item always shows its name.
        let el = sized("AXMenuItem", "Save All", 20.0);
        assert!(decide_name_visible(&el, false));
    }

    #[test]
    fn an_unnamed_element_is_never_self_labelling() {
        let mut el = sized("AXButton", "x", 200.0);
        el.name = None;
        assert!(!decide_name_visible(&el, false));
    }

    fn boxed(role: &str, name: &str, w: f64, h: f64) -> AxElement {
        AxElement {
            role: role.to_string(),
            name: Some(name.to_string()),
            name_source: Some("AXTitle"),
            frame: Some((0.0, 0.0, w, h)),
            depth: 1,
            parent: None,
            name_is_visible: false,
            in_set: false,
            focusable: false,
        }
    }

    #[test]
    fn a_square_icon_button_is_not_self_labelling_however_short_its_name() {
        // VS Code's "Manage" gear: a 48px square whose name is six characters,
        // so a width-only test ("could that box hold the word?") says yes and
        // leaves the icon with no badge and no way to see it exists. Its
        // neighbours escaped only because their names carry a keybinding and
        // are long enough to fail the width test by accident.
        assert!(!decide_name_visible(
            &boxed("AXButton", "Manage", 48.0, 48.0),
            false
        ));
    }

    #[test]
    fn a_wide_flat_button_still_reads_as_printing_its_label() {
        // The other shape: much wider than tall is a control with a word in it.
        assert!(decide_name_visible(
            &boxed("AXButton", "Save", 80.0, 24.0),
            false
        ));
    }

    #[test]
    fn a_keybinding_suffix_does_not_break_the_match_with_on_screen_text() {
        // "Problems (⇧⌘M)" is drawn as "Problems". The containment rule is
        // right; comparing a char count against a byte length is not — the
        // glyphs are three bytes each, so the name looked half again as long
        // as it is and the evidence was discarded.
        assert!(same_label("Problems (⇧⌘M)", "Problems"));
        assert!(same_label("Output (⇧⌘U)", "Output"));
        assert!(same_label("Ports (⇧⌘P)", "Ports"));
    }

    #[test]
    fn icon_font_glyphs_are_not_readable_text() {
        // VS Code publishes file-type icons as static text in the private use
        // area. Taking the first text inside a row grabbed the icon, not the
        // filename.
        assert!(!is_readable_text("\u{ea7b}"));
        assert!(!is_readable_text(""));
        assert!(is_readable_text("ax.rs"));
        assert!(is_readable_text("Ln 9, Col 1"));
    }

    #[test]
    fn a_description_matching_the_visible_text_counts_as_the_same_label() {
        assert!(same_label("UTF-8", "UTF-8"));
        assert!(same_label("Send", "  send  "));
        // Apps pad one side or the other constantly.
        assert!(same_label("Send", "Send Message"));
        assert!(same_label("Toggle Panel (⌘J)", "Toggle Panel"));
    }

    #[test]
    fn an_icon_only_description_does_not_match_unrelated_text() {
        assert!(!same_label("Archive", "Inbox"));
        assert!(!same_label("", "anything"));
        assert!(!same_label("anything", ""));
    }

    #[test]
    fn a_notification_count_inside_an_icon_does_not_prove_its_name_is_shown() {
        // VS Code's activity bar draws a badge count inside the icon. A bare
        // `contains` let that "4" stand in for the whole label, leaving the
        // icon un-badged and unreachable.
        assert!(!same_label("Source Control (⌃⇧G) - 4", "4"));
        assert!(!same_label("Extensions (⇧⌘X) - 1 required", "1"));
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;

    fn win(pid: i32, number: u32, layer: i32, bounds: Rect) -> ScreenWindow {
        ScreenWindow {
            pid,
            number,
            layer,
            alpha: 1.0,
            bounds,
        }
    }

    const DISPLAY: Rect = (0.0, 0.0, 1440.0, 900.0);

    #[test]
    fn the_front_apps_top_window_is_left_to_the_focused_walk() {
        let ws = [
            win(1, 10, 0, (0.0, 0.0, 800.0, 600.0)),
            win(2, 20, 0, (600.0, 0.0, 800.0, 600.0)),
        ];
        let bg = background_windows(&ws, Some(1), DISPLAY);
        assert_eq!(bg.len(), 1);
        assert_eq!(bg[0].0.number, 20);
        assert_eq!(bg[0].1, vec![(0.0, 0.0, 800.0, 600.0)]);
    }

    #[test]
    fn a_second_window_of_the_front_app_is_still_walked() {
        let ws = [
            win(1, 10, 0, (0.0, 0.0, 700.0, 600.0)),
            win(1, 11, 0, (720.0, 0.0, 700.0, 600.0)),
        ];
        let bg = background_windows(&ws, Some(1), DISPLAY);
        assert_eq!(
            bg.iter().map(|(w, _)| w.number).collect::<Vec<_>>(),
            vec![11]
        );
    }

    #[test]
    fn a_window_completely_behind_another_is_not_walked() {
        let ws = [
            win(1, 10, 0, (0.0, 0.0, 1000.0, 800.0)),
            win(2, 20, 0, (100.0, 100.0, 300.0, 300.0)),
        ];
        assert!(background_windows(&ws, Some(1), DISPLAY).is_empty());
    }

    #[test]
    fn chrome_and_slivers_are_not_walked() {
        let ws = [
            win(1, 10, 0, (0.0, 0.0, 400.0, 400.0)),
            win(3, 30, 25, (0.0, 0.0, 1440.0, 24.0)), // menu bar
            win(4, 40, 0, (900.0, 500.0, 1.0, 1.0)),  // helper window
            win(5, 50, 0, (2000.0, 0.0, 800.0, 600.0)), // another display
        ];
        assert!(background_windows(&ws, Some(1), DISPLAY).is_empty());
    }

    #[test]
    fn a_floating_panel_occludes_but_the_menu_bar_does_not() {
        let ws = [
            win(3, 30, 25, (0.0, 0.0, 1440.0, 24.0)),
            win(6, 60, 3, (500.0, 300.0, 200.0, 200.0)),
            win(2, 20, 0, (0.0, 0.0, 1000.0, 800.0)),
        ];
        assert_eq!(occluders_of(&ws, 2), vec![(500.0, 300.0, 200.0, 200.0)]);
    }

    #[test]
    fn the_docks_full_screen_window_is_an_overlay_host_not_a_cover() {
        // The Dock keeps an invisible layer-20 window over the whole display.
        // Counted as an occluder it hid every window, so no hints appeared.
        let dock = win(7, 70, 20, DISPLAY);
        assert!(dock.is_overlay_host(DISPLAY));
        assert!(!win(1, 10, 0, DISPLAY).is_overlay_host(DISPLAY)); // a full-screen app
        assert!(!win(6, 60, 3, (500.0, 300.0, 200.0, 200.0)).is_overlay_host(DISPLAY));
    }

    #[test]
    fn only_window_elements_can_be_occluded() {
        let at = |role: &str| AxElement {
            role: role.into(),
            name: Some("x".into()),
            name_source: None,
            name_is_visible: false,
            frame: Some((10.0, 0.0, 30.0, 20.0)),
            depth: 0,
            parent: None,
            in_set: false,
            focusable: false,
        };
        let (button, menu) = (at("AXButton"), at("AXMenuBarItem"));
        let walk = Walk {
            pid: 1,
            app_name: None,
            elements: vec![button, menu],
            max_depth: 1,
            elapsed_ms: 0,
            truncated: false,
            deferred: 0,
            window_elements: 1,
            manual_ax_result: 0,
            enhanced_ax_result: 0,
            window_number: 0,
            window_frame: None,
            occluders: vec![(0.0, 0.0, 100.0, 100.0)],
        };
        assert!(walk.is_occluded(0));
        assert!(!walk.is_occluded(1));
    }

    #[test]
    fn frames_match_within_rounding() {
        assert!(same_frame(
            (0.0, 25.0, 800.0, 600.0),
            (1.0, 24.0, 800.0, 601.0)
        ));
        assert!(!same_frame(
            (0.0, 25.0, 800.0, 600.0),
            (0.0, 25.0, 820.0, 600.0)
        ));
    }

    fn attrs() -> RawAttrs {
        RawAttrs::default()
    }

    fn node(role: &str, name: Option<&str>, depth: u32, parent: Option<usize>) -> AxElement {
        AxElement {
            role: role.into(),
            name: name.map(str::to_string),
            name_source: None,
            name_is_visible: false,
            frame: None,
            depth,
            parent,
            in_set: false,
            focusable: false,
        }
    }

    /// VS Code's terminal tabs, as Chromium reports them: a focusable list,
    /// a frameless wrapper, then the rows.
    fn terminal_tabs(list_focusable: bool) -> Vec<AxElement> {
        let mut list = node("AXList", Some("Terminal tabs"), 0, None);
        list.focusable = list_focusable;
        let wrapper = node("AXGroup", None, 1, Some(0));
        let mut row = node("AXGroup", Some("Terminal 1 45"), 2, Some(1));
        row.in_set = true;
        vec![list, wrapper, row]
    }

    #[test]
    fn a_row_of_a_focusable_list_is_interactive() {
        let tree = terminal_tabs(true);
        assert!(is_interactive_list_row(&tree, 2));
        assert!(
            !is_interactive_list_row(&tree, 1),
            "the wrapper is not a row"
        );
    }

    #[test]
    fn an_item_of_a_plain_bulleted_list_is_not() {
        assert!(!is_interactive_list_row(&terminal_tabs(false), 2));
    }

    #[test]
    fn a_set_item_with_no_list_above_it_is_not() {
        let mut lone = node("AXGroup", Some("x"), 0, None);
        lone.in_set = true;
        assert!(!is_interactive_list_row(&[lone], 0));
    }

    #[test]
    fn name_follows_the_title_description_value_help_priority() {
        let a = RawAttrs {
            title: Some("Send".into()),
            description: Some("Send the message".into()),
            value: Some("value".into()),
            help: Some("help".into()),
            ..attrs()
        };
        assert_eq!(a.name(), (Some("Send".to_string()), Some("AXTitle")));
    }

    #[test]
    fn name_falls_through_to_each_lower_attribute_in_turn() {
        let a = RawAttrs {
            description: Some("Archive".into()),
            ..attrs()
        };
        assert_eq!(
            a.name(),
            (Some("Archive".to_string()), Some("AXDescription"))
        );

        let a = RawAttrs {
            value: Some("replay.rs".into()),
            ..attrs()
        };
        assert_eq!(a.name(), (Some("replay.rs".to_string()), Some("AXValue")));

        let a = RawAttrs {
            help: Some("Reload this page".into()),
            ..attrs()
        };
        assert_eq!(
            a.name(),
            (Some("Reload this page".to_string()), Some("AXHelp"))
        );
    }

    #[test]
    fn a_whitespace_only_attribute_is_treated_as_absent() {
        // The one-attribute-at-a-time path trimmed inside `attr_string`, so a
        // padded-but-empty AXTitle fell through. Batching must not regress that.
        let a = RawAttrs {
            title: Some("   ".into()),
            description: Some("Archive".into()),
            ..attrs()
        };
        assert_eq!(
            a.name(),
            (Some("Archive".to_string()), Some("AXDescription"))
        );
    }

    #[test]
    fn a_name_keeps_its_meaning_but_loses_surrounding_whitespace() {
        let a = RawAttrs {
            title: Some("  Send  ".into()),
            ..attrs()
        };
        assert_eq!(a.name(), (Some("Send".to_string()), Some("AXTitle")));
    }

    #[test]
    fn an_element_with_no_usable_attribute_has_no_name() {
        let a = RawAttrs {
            title: Some(" ".into()),
            value: Some("".into()),
            ..attrs()
        };
        assert_eq!(a.name(), (None, None));
    }

    #[test]
    fn position_and_size_combine_into_a_frame() {
        let a = RawAttrs {
            position: Some((10.0, 20.0)),
            size: Some((100.0, 30.0)),
            ..attrs()
        };
        assert_eq!(a.frame(), Some((10.0, 20.0, 100.0, 30.0)));
    }

    #[test]
    fn a_half_reported_geometry_yields_no_frame() {
        // Containers routinely publish one and not the other; a frame built
        // from half the truth would prune the wrong subtrees.
        let a = RawAttrs {
            position: Some((10.0, 20.0)),
            ..attrs()
        };
        assert_eq!(a.frame(), None);
        let a = RawAttrs {
            size: Some((100.0, 30.0)),
            ..attrs()
        };
        assert_eq!(a.frame(), None);
    }

    #[test]
    fn a_missing_role_reads_as_no_role() {
        assert_eq!(attrs().role(), "<no role>");
        let a = RawAttrs {
            role: Some("AXButton".into()),
            ..attrs()
        };
        assert_eq!(a.role(), "AXButton");
    }
}
