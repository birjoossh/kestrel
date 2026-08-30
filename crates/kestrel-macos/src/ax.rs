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
    kAXValueAttribute, kAXValueTypeCGPoint, kAXValueTypeCGSize, AXUIElementCopyAttributeValue,
    AXUIElementCreateSystemWide, AXUIElementGetPid, AXUIElementRef, AXUIElementSetMessagingTimeout,
    AXValueGetTypeID, AXValueGetValue, AXValueRef,
};
use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::string::CFString;
use core_foundation_sys::base::{CFGetTypeID, CFRelease, CFRetain, CFTypeRef};

use kestrel_core::label::ElementSources;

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
}

const MAX_DEPTH: u32 = 60;
const MAX_ELEMENTS: usize = 40_000;
const MESSAGING_TIMEOUT_SECS: f32 = 2.0;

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

unsafe fn visit(el: AXUIElementRef, depth: u32, out: &mut Vec<AxElement>, max_depth: &mut u32) -> bool {
    if out.len() >= MAX_ELEMENTS {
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
        if visit(child.as_ref(), depth + 1, out, max_depth) {
            truncated = true;
        }
    }
    truncated
}

/// Walk the frontmost application's AX tree. Returns `Err` with a human-readable
/// reason if the system-wide element has no focused application, or the focused
/// application exposes no tree at all (the R1 failure mode for AX-disabled
/// Electron apps).
pub fn walk_frontmost() -> Result<Walk, String> {
    unsafe {
        let system_wide = AxElem::from_create(AXUIElementCreateSystemWide())
            .ok_or("AXUIElementCreateSystemWide returned null")?;

        let focused_val = copy_attr(system_wide.as_ref(), kAXFocusedApplicationAttribute)
            .ok_or("no AXFocusedApplication on the system-wide element (nothing focused?)")?;
        let app = AxElem::from_borrowed(focused_val.as_CFTypeRef() as AXUIElementRef)
            .ok_or("AXFocusedApplication was null")?;
        drop(focused_val);

        // Don't hang on an unresponsive app.
        AXUIElementSetMessagingTimeout(app.as_ref(), MESSAGING_TIMEOUT_SECS);

        let mut pid: i32 = 0;
        AXUIElementGetPid(app.as_ref(), &mut pid);
        let app_name = attr_string(app.as_ref(), kAXTitleAttribute);

        let start = Instant::now();
        let mut elements = Vec::new();
        let mut max_depth = 0u32;
        let truncated = visit(app.as_ref(), 0, &mut elements, &mut max_depth);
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
        })
    }
}
