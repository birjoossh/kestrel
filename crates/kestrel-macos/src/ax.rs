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
/// Soft budget checked between elements during the walk.
const WALK_DEADLINE_SECS: u64 = 12;
/// Hard cap: if the worker thread hasn't produced a result by this, the AX API
/// is not returning and we abandon it (see `walk_frontmost`).
pub const WALK_HARD_TIMEOUT_SECS: u64 = 20;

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

/// Children as owned (retained) refs.
unsafe fn children(el: AXUIElementRef) -> Vec<AxElem> {
    let Some(v) = copy_attr(el, kAXChildrenAttribute) else {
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

unsafe fn visit(
    el: AXUIElementRef,
    depth: u32,
    out: &mut Vec<AxElement>,
    max_depth: &mut u32,
    deadline: Instant,
) -> bool {
    if out.len() >= MAX_ELEMENTS || Instant::now() >= deadline {
        return true; // truncated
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

    out.push(AxElement {
        role,
        name,
        name_source,
        frame,
        depth,
    });

    if depth >= MAX_DEPTH {
        return true; // truncated
    }

    let mut truncated = false;
    for child in children(el) {
        if visit(child.as_ref(), depth + 1, out, max_depth, deadline) {
            truncated = true;
        }
    }
    truncated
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

unsafe fn walk_frontmost_inner() -> Result<Walk, String> {
    let app = frontmost_app()?;

    // Bound every individual AX message.
    AXUIElementSetMessagingTimeout(app.as_ref(), MESSAGING_TIMEOUT_SECS);

    let mut pid: i32 = 0;
    AXUIElementGetPid(app.as_ref(), &mut pid);
    let app_name = attr_string(app.as_ref(), kAXTitleAttribute);

    // Try to unlock the Electron content tree, then give it a beat to build.
    let manual_ax_result = enable_manual_accessibility(app.as_ref());
    if manual_ax_result == kAXErrorSuccess {
        std::thread::sleep(std::time::Duration::from_millis(300));
    }

    let start = Instant::now();
    let deadline = start + std::time::Duration::from_secs(WALK_DEADLINE_SECS);
    let mut elements = Vec::new();
    let mut max_depth = 0u32;
    let truncated = visit(app.as_ref(), 0, &mut elements, &mut max_depth, deadline);
    let elapsed_ms = start.elapsed().as_millis();

    if elements.len() <= 1 {
        return Err(format!(
            "focused app (pid {pid}) returned an empty tree — AX bridge is not \
             serving this process (the R1 Electron failure mode)"
        ));
    }

    Ok(Walk {
        pid,
        app_name,
        elements,
        max_depth,
        elapsed_ms,
        truncated,
        manual_ax_result,
    })
}

/// Walk the frontmost application's AX tree.
///
/// The walk runs on a worker thread so a wedged cross-process AX call (which the
/// per-message timeout does not always honour) cannot hang the probe: after
/// `WALK_HARD_TIMEOUT_SECS` we abandon the thread and return an error. All AX
/// objects are created and dropped on that thread; only the plain-data `Walk`
/// crosses back.
pub fn walk_frontmost() -> Result<Walk, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = unsafe { walk_frontmost_inner() };
        let _ = tx.send(result);
    });

    match rx.recv_timeout(std::time::Duration::from_secs(WALK_HARD_TIMEOUT_SECS)) {
        Ok(result) => result,
        Err(_) => Err(format!(
            "AX calls did not return within {WALK_HARD_TIMEOUT_SECS}s — the target app's \
             accessibility server is not responding. This is itself an R1 data point: \
             note the app and move on."
        )),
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
