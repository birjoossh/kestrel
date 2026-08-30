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
use core_foundation_sys::string::CFStringRef;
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
/// The Dock and the menu-bar extras are shallow trees; this is plenty and keeps
/// the cost of walking three extra processes small.
const SYSTEM_UI_DEPTH: u32 = 8;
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

/// Read a string-valued entry from a CG window-info dictionary.
unsafe fn dict_string(dict: CFDictionaryRef, key: &str) -> Option<String> {
    let k = CFString::new(key);
    let v = CFDictionaryGetValue(dict, k.as_concrete_TypeRef() as *const c_void);
    if v.is_null() {
        return None;
    }
    Some(CFString::wrap_under_get_rule(v as CFStringRef).to_string())
}

/// System UI that lives in its own processes rather than the focused app: the
/// Dock, and the menu-bar extras on the right (Control Center on Ventura+,
/// SystemUIServer before it). Without these, obvious on-screen targets — every
/// Dock icon, the Wi-Fi and battery menus — are simply absent from the hint
/// namespace.
const SYSTEM_UI_OWNERS: &[&str] = &["Dock", "Control Center", "SystemUIServer"];

/// PIDs of the system-UI processes currently showing something on screen.
unsafe fn system_ui_pids() -> Vec<(String, i32)> {
    let arr_ref =
        CGWindowListCopyWindowInfo(K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY, K_CG_NULL_WINDOW_ID);
    if arr_ref.is_null() {
        return Vec::new();
    }
    let arr = CFArray::<*const c_void>::wrap_under_create_rule(arr_ref);

    let mut found: Vec<(String, i32)> = Vec::new();
    for item in arr.iter() {
        let dict = *item as CFDictionaryRef;
        let Some(owner) = dict_string(dict, "kCGWindowOwnerName") else {
            continue;
        };
        if !SYSTEM_UI_OWNERS.contains(&owner.as_str()) {
            continue;
        }
        let Some(pid) = dict_i32(dict, "kCGWindowOwnerPID") else {
            continue;
        };
        // One process can own several windows; walk it once.
        if !found.iter().any(|(_, p)| *p == pid) {
            found.push((owner, pid));
        }
    }
    found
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
    out.push(AxElement { role, name, name_source, frame, depth });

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
    truncated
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

    // The Dock and the menu-bar extras belong to other processes entirely, so
    // they need their own roots. No window pruning: they sit outside the
    // focused window by definition.
    for (_owner, ui_pid) in system_ui_pids() {
        if ui_pid == pid {
            continue; // already covered by the app walk
        }
        let Some(ui_app) = AxElem::from_create(AXUIElementCreateApplication(ui_pid)) else {
            continue;
        };
        AXUIElementSetMessagingTimeout(ui_app.as_ref(), MESSAGING_TIMEOUT_SECS);
        visit_visible(
            ui_app.as_ref(),
            0,
            &mut elements,
            &mut max_depth,
            deadline,
            None,
            &mut deferred,
            SYSTEM_UI_DEPTH,
        );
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
    let pos = attr_pair(el, kAXPositionAttribute, kAXValueTypeCGPoint);
    let size = attr_pair(el, kAXSizeAttribute, kAXValueTypeCGSize);
    let frame = match (pos, size) {
        (Some((x, y)), Some((w, h))) => Some((x, y, w, h)),
        _ => None,
    };
    out.push(AxElement { role, name, name_source, frame, depth });

    if depth >= MAX_DEPTH {
        return false;
    }
    for child in children(el) {
        if visit_deepen(child.as_ref(), depth + 1, out, max_depth, deadline, tx, still_focused, since_check) {
            return true;
        }
    }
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
