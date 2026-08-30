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
    kAXValueAttribute, kAXValueTypeCGPoint, kAXValueTypeCGSize, AXError, AXUIElementCopyAttributeValue,
    AXUIElementCreateApplication, AXUIElementCreateSystemWide, AXUIElementGetPid, AXUIElementRef,
    AXUIElementSetAttributeValue, AXUIElementSetMessagingTimeout, AXValueGetTypeID, AXValueGetValue,
    AXValueRef,
};
use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::string::CFString;
use core_foundation_sys::array::CFArrayRef;
use core_foundation_sys::base::{CFGetTypeID, CFRelease, CFRetain, CFTypeRef};
use core_foundation_sys::dictionary::{CFDictionaryGetValue, CFDictionaryRef};
use core_foundation_sys::number::{kCFNumberSInt32Type, CFNumberGetValue, CFNumberRef};

use kestrel_core::label::ElementSources;

// CoreGraphics window-list: the deterministic way to learn which app is
// frontmost, used when the system-wide element has no AXFocusedApplication.
const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
const K_CG_NULL_WINDOW_ID: u32 = 0;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> CFArrayRef;
}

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
    /// Result of trying to set `AXManualAccessibility` on the app element — the
    /// technique for coaxing Electron/Chromium into building its content tree
    /// (PRD §11.2). `kAXErrorSuccess`, `kAXErrorAttributeUnsupported` (the R1
    /// failure signature), or another `AXError`.
    pub manual_ax_result: AXError,
}

/// String value of the private attribute that asks a Chromium/Electron app to
/// build its full accessibility tree.
const AX_MANUAL_ACCESSIBILITY: &str = "AXManualAccessibility";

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
/// native AppKit: Vivaldi's page controls sit well below depth 16.
const VISIBLE_DEPTH: u32 = 32;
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
    let v = copy_attr(el, attr)?;
    let s = v.downcast::<CFString>()?;
    let text = s.to_string();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Copy a CGPoint/CGSize-valued attribute (wrapped in an `AXValue`).
unsafe fn attr_pair(el: AXUIElementRef, attr: &str, ty: u32) -> Option<(f64, f64)> {
    let v = copy_attr(el, attr)?;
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

unsafe fn resolve_name(el: AXUIElementRef) -> (Option<String>, Option<&'static str>) {
    if let Some(s) = attr_string(el, kAXTitleAttribute) {
        return (Some(s), Some("AXTitle"));
    }
    if let Some(s) = attr_string(el, kAXDescriptionAttribute) {
        return (Some(s), Some("AXDescription"));
    }
    if let Some(s) = attr_string(el, kAXValueAttribute) {
        return (Some(s), Some("AXValue"));
    }
    if let Some(s) = attr_string(el, kAXHelpAttribute) {
        return (Some(s), Some("AXHelp"));
    }
    (None, None)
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
    let arr_ref = CGWindowListCopyWindowInfo(
        K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY,
        K_CG_NULL_WINDOW_ID,
    );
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
    Err("could not resolve a frontmost application: AXFocusedApplication is \
         empty and the CG window list has no layer-0 window (is anything \
         actually focused?)"
        .to_string())
}

/// Ask a Chromium/Electron app to build its full AX tree. Returns the `AXError`
/// so the caller can report `kAXErrorAttributeUnsupported` — the R1 failure
/// signature for apps like VS Code.
unsafe fn enable_manual_accessibility(app: AXUIElementRef) -> AXError {
    let attr = CFString::new(AX_MANUAL_ACCESSIBILITY);
    let yes = CFBoolean::true_value();
    AXUIElementSetAttributeValue(
        app,
        attr.as_concrete_TypeRef(),
        yes.as_CFTypeRef(),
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

/// Visible-pass recursion. Only records elements that are actually on screen
/// (frame intersects the focused window); anything off-screen, past the depth
/// cap, or beyond the per-node scan cap is counted in `deferred` for phase 2.
#[allow(clippy::too_many_arguments)]
unsafe fn visit_visible(
    el: AXUIElementRef,
    depth: u32,
    out: &mut Vec<AxElement>,
    max_depth: &mut u32,
    deadline: Instant,
    win: Option<(f64, f64, f64, f64)>,
    deferred: &mut usize,
    depth_cap: u32,
) -> bool {
    if out.len() >= VISIBLE_MAX_ELEMENTS || Instant::now() >= deadline {
        *deferred += 1;
        return true;
    }

    let role = attr_string(el, kAXRoleAttribute).unwrap_or_else(|| "<no role>".to_string());
    let pos = attr_pair(el, kAXPositionAttribute, kAXValueTypeCGPoint);
    let size = attr_pair(el, kAXSizeAttribute, kAXValueTypeCGSize);
    let frame = match (pos, size) {
        (Some((x, y)), Some((w, h))) => Some((x, y, w, h)),
        _ => None,
    };

    // Prune anything with a real rectangle that's outside the window — its whole
    // subtree is off-screen. Elements with no geometry are kept (containers
    // often report none) and pruned by depth instead.
    if let (Some(f), Some(w)) = (frame, win) {
        if !rects_intersect(f, w) {
            *deferred += 1;
            return false;
        }
    }

    if depth > *max_depth {
        *max_depth = depth;
    }
    let (name, name_source) = resolve_name(el);
    let had_own_name = name.is_some();
    let my_idx = out.len();
    out.push(AxElement { role, name, name_source, frame, depth, name_is_visible: false });

    if depth >= depth_cap {
        *deferred += 1;
        return false;
    }

    let (kids, is_subset) = visible_children(el);
    let scan = if is_subset {
        kids.len()
    } else {
        kids.len().min(VISIBLE_CHILD_SCAN_CAP)
    };
    if kids.len() > scan {
        *deferred += kids.len() - scan;
    }

    let mut truncated = false;
    for child in kids.iter().take(scan) {
        if visit_visible(
            child.as_ref(),
            depth + 1,
            out,
            max_depth,
            deadline,
            win,
            deferred,
            depth_cap,
        ) {
            truncated = true;
        }
    }

    resolve_label(out, my_idx, had_own_name);
    truncated
}

/// Name source for a label adopted from a descendant's on-screen text. Kept
/// distinct from `AXValue` so callers can tell an inherited label from an
/// element's own.
pub const STATIC_TEXT_SOURCE: &str = "AXStaticText(descendant)";

/// Once an element's subtree is in `out`, settle what its label is and whether
/// the user can see it. Called from both walks so they cannot drift apart.
fn resolve_label(out: &mut [AxElement], my_idx: usize, had_own_name: bool) {
    if !had_own_name {
        // A row or cell usually carries no name of its own — the text the user
        // reads lives in a descendant. Adopt it, so the element counts as
        // self-labelling rather than falling through to a synthetic code and
        // getting a badge printed over legible text.
        if let Some(text) = borrowed_static_text(out, my_idx) {
            out[my_idx].name = Some(text);
            out[my_idx].name_source = Some(STATIC_TEXT_SOURCE);
        }
    }
    let shows_its_name = out[my_idx]
        .name
        .clone()
        .is_some_and(|n| name_is_shown_inside(out, my_idx, &n));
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
    // Otherwise the name is only on screen if the element is big enough to
    // print it. An icon button is far too narrow for its own tooltip.
    match el.frame {
        Some((_, _, w, _)) => w >= approx_text_width(name),
        None => false,
    }
}

/// Do an accessibility name and some on-screen text refer to the same thing?
///
/// Loose enough for the padding apps routinely add ("Toggle Panel (⌘J)" shown
/// as "Toggle Panel"), but the containment must be *substantial*. VS Code's
/// activity-bar icons carry a badge-count glyph inside them, so a bare
/// `contains` let the "4" in a notification badge prove that
/// "Source Control (⌃⇧G) - 4" was written on screen. It is not.
fn same_label(name: &str, text: &str) -> bool {
    /// Below this, a fragment is a counter or a punctuation mark, not a label.
    const MIN_FRAGMENT: usize = 4;

    let a = name.trim().to_lowercase();
    let b = text.trim().to_lowercase();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    // The two directions are not equivalent. If the on-screen text contains the
    // whole name, the name is on screen — settled, whatever else it says. But
    // if the *name* merely contains the text, that text may be a fragment, so
    // it has to be a substantial one.
    if b.contains(a.as_str()) {
        return true;
    }
    a.contains(b.as_str()) && b.chars().count() >= MIN_FRAGMENT && b.len() * 2 >= a.len()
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
fn subtree_texts(out: &[AxElement], idx: usize) -> impl Iterator<Item = &str> {
    let parent_depth = out[idx].depth;
    out.iter()
        .skip(idx + 1)
        .take(MAX_SUBTREE_SCAN)
        .take_while(move |e| e.depth > parent_depth)
        .filter(move |e| e.depth <= parent_depth + MAX_DEPTH_BELOW)
        .filter(|e| e.role == "AXStaticText")
        .filter_map(|e| e.name.as_deref())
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
fn borrowed_static_text(out: &[AxElement], idx: usize) -> Option<String> {
    subtree_texts(out, idx)
        .find(|t| is_readable_text(t))
        .map(str::to_string)
}

/// Does some text inside this element say what its accessibility name says?
/// If so the name is printed on screen, not hidden metadata.
fn name_is_shown_inside(out: &[AxElement], idx: usize, name: &str) -> bool {
    subtree_texts(out, idx).any(|t| is_readable_text(t) && same_label(name, t))
}

/// How many subtrees the visible pass chose not to descend into.
pub static LAST_VISIBLE_DEFERRED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

unsafe fn walk_visible_inner() -> Result<Walk, String> {
    let app = frontmost_app()?;
    AXUIElementSetMessagingTimeout(app.as_ref(), MESSAGING_TIMEOUT_SECS);

    let mut pid: i32 = 0;
    AXUIElementGetPid(app.as_ref(), &mut pid);
    let app_name = attr_string(app.as_ref(), kAXTitleAttribute);
    // Chromium/Electron only build their content tree once this is set, and it
    // is not instantaneous — without the settle we walk the menu bar and little
    // else (observed on Vivaldi: 12 elements, all menu chrome).
    let manual_ax_result = enable_manual_accessibility(app.as_ref());
    if manual_ax_result == kAXErrorSuccess {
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
    let truncated = visit_visible(
        root,
        0,
        &mut elements,
        &mut max_depth,
        deadline,
        win,
        &mut deferred,
        VISIBLE_DEPTH,
    );

    // The menu bar hangs off the application, not the window, so rooting the
    // walk at the focused window (to avoid double-listing multi-window apps)
    // dropped File / Edit / Selection / View entirely. Walk it as a second
    // root, shallow, and with no window-frame pruning — it sits outside every
    // window's rectangle by definition.
    if let Some(menubar_val) = copy_attr(app.as_ref(), "AXMenuBar") {
        let menubar = menubar_val.as_CFTypeRef() as AXUIElementRef;
        if !menubar.is_null() {
            visit_visible(
                menubar,
                0,
                &mut elements,
                &mut max_depth,
                deadline,
                None,
                &mut deferred,
                MENUBAR_DEPTH,
            );
        }
    }

    let elapsed_ms = start.elapsed().as_millis();
    LAST_VISIBLE_DEFERRED.store(deferred, std::sync::atomic::Ordering::Relaxed);

    if elements.len() <= 1 {
        return Err(format!("focused app (pid {pid}) returned an empty visible tree"));
    }

    Ok(Walk { pid, app_name, elements, max_depth, elapsed_ms, truncated, manual_ax_result })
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

/// Phase 2: keep walking `pid`'s full tree on a background thread, reporting
/// progress.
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
        let result = unsafe {
            deepen_inner(pid, &tx, &still_focused)
        };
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
    let manual_ax_result = enable_manual_accessibility(app.as_ref());

    let start = Instant::now();
    let deadline = start + std::time::Duration::from_secs(WALK_DEADLINE_SECS);
    let mut elements = Vec::new();
    let mut max_depth = 0u32;
    let cancelled = visit_deepen(
        app.as_ref(),
        0,
        &mut elements,
        &mut max_depth,
        deadline,
        tx,
        still_focused,
        &mut 0usize,
    );
    if cancelled {
        return Ok(None);
    }
    let elapsed_ms = start.elapsed().as_millis();
    Ok(Some(Walk {
        pid,
        app_name,
        elements,
        max_depth,
        elapsed_ms,
        truncated: Instant::now() >= deadline,
        manual_ax_result,
    }))
}

/// Full-depth recursion for phase 2, checking focus every `FOCUS_CHECK_EVERY`
/// elements and streaming progress. Returns `true` if it stopped because the
/// user left the window.
#[allow(clippy::too_many_arguments)]
unsafe fn visit_deepen(
    el: AXUIElementRef,
    depth: u32,
    out: &mut Vec<AxElement>,
    max_depth: &mut u32,
    deadline: Instant,
    tx: &std::sync::mpsc::Sender<DeepenMsg>,
    still_focused: &dyn Fn() -> bool,
    since_check: &mut usize,
) -> bool {
    const FOCUS_CHECK_EVERY: usize = 250;

    if out.len() >= MAX_ELEMENTS || Instant::now() >= deadline {
        return false; // truncated, not cancelled
    }
    *since_check += 1;
    if *since_check >= FOCUS_CHECK_EVERY {
        *since_check = 0;
        let _ = tx.send(DeepenMsg::Progress(out.len()));
        if !still_focused() {
            return true;
        }
    }
    if depth > *max_depth {
        *max_depth = depth;
    }

    let role = attr_string(el, kAXRoleAttribute).unwrap_or_else(|| "<no role>".to_string());
    let (name, name_source) = resolve_name(el);
    let had_own_name = name.is_some();
    let my_idx = out.len();
    let pos = attr_pair(el, kAXPositionAttribute, kAXValueTypeCGPoint);
    let size = attr_pair(el, kAXSizeAttribute, kAXValueTypeCGSize);
    let frame = match (pos, size) {
        (Some((x, y)), Some((w, h))) => Some((x, y, w, h)),
        _ => None,
    };
    out.push(AxElement { role, name, name_source, frame, depth, name_is_visible: false });

    if depth >= MAX_DEPTH {
        resolve_label(out, my_idx, had_own_name);
        return false;
    }
    for child in children(el) {
        if visit_deepen(child.as_ref(), depth + 1, out, max_depth, deadline, tx, still_focused, since_check) {
            return true;
        }
    }
    resolve_label(out, my_idx, had_own_name);
    false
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
        AxElement {
            role: role.to_string(),
            name: name.map(str::to_string),
            name_source: source,
            frame: None,
            depth,
            name_is_visible: false,
        }
    }

    #[test]
    fn a_row_borrows_the_text_printed_inside_it() {
        // An Explorer row shows "replay.rs" but claims no name of its own.
        let out = vec![
            el("AXRow", None, None, 3),
            el("AXCell", None, None, 4),
            el("AXStaticText", Some("replay.rs"), Some("AXValue"), 5),
        ];
        assert_eq!(borrowed_static_text(&out, 0).as_deref(), Some("replay.rs"));
    }

    #[test]
    fn text_outside_the_subtree_is_not_borrowed() {
        // The sibling that follows is at the same depth, so it belongs to
        // someone else — taking its text would label the row with its
        // neighbour's name.
        let out = vec![
            el("AXRow", None, None, 3),
            el("AXStaticText", Some("next row"), Some("AXValue"), 3),
        ];
        assert_eq!(borrowed_static_text(&out, 0), None);
    }

    #[test]
    fn an_element_with_no_descendants_borrows_nothing() {
        let out = vec![el("AXButton", None, None, 2)];
        assert_eq!(borrowed_static_text(&out, 0), None);
    }

    fn sized(role: &str, name: &str, width: f64) -> AxElement {
        AxElement {
            role: role.to_string(),
            name: Some(name.to_string()),
            name_source: Some("AXTitle"),
            frame: Some((0.0, 0.0, width, 24.0)),
            depth: 1,
            name_is_visible: false,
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
