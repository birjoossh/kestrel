//! Task 6: synthetic input dispatch — post a real mouse click at a screen point
//! via `CGEventPost`, so a resolved hint can act on its target.
//!
//! Posting events into other apps requires Accessibility trust; callers must go
//! through `permissions::require_accessibility()` first.

use std::ffi::c_void;

use core_foundation_sys::base::{CFRelease, CFTypeRef};

#[repr(C)]
struct CgEventOpaque {
    _private: [u8; 0],
}
type CGEventRef = *mut CgEventOpaque;
type CGEventSourceRef = *mut c_void;

// CGEventType
const K_CG_EVENT_MOUSE_MOVED: u32 = 5;
const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
// CGMouseButton
const K_CG_MOUSE_BUTTON_LEFT: u32 = 0;
// CGEventTapLocation
const K_CG_HID_EVENT_TAP: u32 = 0;

#[repr(C)]
#[derive(Clone, Copy)]
struct CgPoint {
    x: f64,
    y: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventCreateMouseEvent(
        source: CGEventSourceRef,
        mouse_type: u32,
        mouse_cursor_position: CgPoint,
        mouse_button: u32,
    ) -> CGEventRef;
    fn CGEventPost(tap: u32, event: CGEventRef);
}

/// A guard so every created `CGEventRef` is released exactly once.
struct Event(CGEventRef);

impl Event {
    fn new(mouse_type: u32, at: CgPoint) -> Option<Self> {
        let e = unsafe {
            CGEventCreateMouseEvent(std::ptr::null_mut(), mouse_type, at, K_CG_MOUSE_BUTTON_LEFT)
        };
        if e.is_null() {
            None
        } else {
            Some(Event(e))
        }
    }

    fn post(&self) {
        unsafe { CGEventPost(K_CG_HID_EVENT_TAP, self.0) }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0 as CFTypeRef) }
    }
}

/// Move the pointer to `(x, y)` in global (top-left origin) screen coordinates.
#[allow(dead_code)] // used once the overlay (task 4) drives dispatch
pub fn move_to(x: f64, y: f64) -> Result<(), String> {
    let p = CgPoint { x, y };
    let e = Event::new(K_CG_EVENT_MOUSE_MOVED, p).ok_or("CGEventCreateMouseEvent returned null")?;
    e.post();
    Ok(())
}

/// Left-click at `(x, y)` in global screen coordinates: move, mouse-down,
/// mouse-up, all at the same point.
pub fn click_at(x: f64, y: f64) -> Result<(), String> {
    let p = CgPoint { x, y };
    for ty in [
        K_CG_EVENT_MOUSE_MOVED,
        K_CG_EVENT_LEFT_MOUSE_DOWN,
        K_CG_EVENT_LEFT_MOUSE_UP,
    ] {
        let e = Event::new(ty, p).ok_or("CGEventCreateMouseEvent returned null")?;
        e.post();
    }
    Ok(())
}

/// Click the centre of an `AxElement`-style frame `(x, y, w, h)`.
#[allow(dead_code)] // used once the overlay (task 4) drives dispatch
pub fn click_frame(frame: (f64, f64, f64, f64)) -> Result<(), String> {
    let (x, y, w, h) = frame;
    click_at(x + w / 2.0, y + h / 2.0)
}
