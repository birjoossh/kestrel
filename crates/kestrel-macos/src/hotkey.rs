//! Task 3: global activation hotkey and key capture via `CGEventTap`.
//!
//! Installs a session-level event tap on the run loop. In AMBIENT the tap is a
//! pure pass-through — every keystroke reaches the focused app untouched, which
//! is the PRD's ambient-default promise (§7.1). Only after the activation key
//! (⌥Space) do we swallow keys, and only until the hint resolves or is
//! dismissed.
//!
//! The tap needs Accessibility trust, and is silently starved while another
//! process holds Secure Input Mode (§11.2) — both checked before we install.

use std::ffi::c_void;
use std::sync::Mutex;

use core_foundation_sys::base::{CFRelease, CFTypeRef};
use core_foundation_sys::runloop::{
    kCFRunLoopCommonModes, CFRunLoopAddSource, CFRunLoopGetCurrent, CFRunLoopRun,
    CFRunLoopSourceRef,
};

use crate::ax;
use crate::controller::{Action, Controller, Target};
use crate::dispatch;
use crate::permissions;

// --- CoreGraphics event-tap FFI -------------------------------------------

type CGEventRef = *mut c_void;
type CGEventTapProxy = *mut c_void;
type CFMachPortRef = *mut c_void;
type CGEventType = u32;
type CGEventTapCallBack = extern "C" fn(
    proxy: CGEventTapProxy,
    etype: CGEventType,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef;

const K_CG_SESSION_EVENT_TAP: u32 = 1;
const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
const K_CG_EVENT_TAP_OPTION_DEFAULT: u32 = 0;

const K_CG_EVENT_KEY_DOWN: u32 = 10;
const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;

const K_CG_KEYBOARD_EVENT_KEYCODE: u32 = 9;

const FLAG_ALT: u64 = 0x0008_0000;
const FLAG_CMD: u64 = 0x0010_0000;
const FLAG_CTRL: u64 = 0x0004_0000;

// Virtual key codes we care about by identity rather than character.
const VK_SPACE: i64 = 49;
const VK_ESCAPE: i64 = 53;
const VK_RETURN: i64 = 36;
const VK_DELETE: i64 = 51;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: CGEventTapCallBack,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventTapIsEnabled(tap: CFMachPortRef) -> bool;
    fn CGEventGetIntegerValueField(event: CGEventRef, field: u32) -> i64;
    fn CGEventGetFlags(event: CGEventRef) -> u64;
    fn CGEventKeyboardGetUnicodeString(
        event: CGEventRef,
        max_len: usize,
        actual_len: *mut usize,
        buf: *mut u16,
    );
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFMachPortCreateRunLoopSource(
        allocator: *const c_void,
        port: CFMachPortRef,
        order: isize,
    ) -> CFRunLoopSourceRef;
}

// --- session state --------------------------------------------------------

/// What the tap is currently doing with keystrokes.
enum Phase {
    /// Pass everything through; watch only for the activation chord.
    Ambient,
    /// Activation accepted, enumeration running on a worker thread. Keys are
    /// swallowed so nothing leaks into the app during the gap.
    Arming,
    /// Hint session live: swallow keys and feed them to the controller.
    Hint(Box<Controller>),
    /// Panic-suspended: pass everything through, ignore the activation chord.
    Suspended,
}

struct State {
    phase: Phase,
    tap: usize, // CFMachPortRef as an integer so State stays Send
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Character for a key-down event, honouring the user's keyboard layout.
unsafe fn event_char(event: CGEventRef) -> Option<char> {
    let mut buf = [0u16; 4];
    let mut len: usize = 0;
    CGEventKeyboardGetUnicodeString(event, buf.len(), &mut len, buf.as_mut_ptr());
    if len == 0 {
        return None;
    }
    String::from_utf16_lossy(&buf[..len]).chars().next()
}

/// Enumerate on a worker thread, then hand the session back to the tap.
///
/// This MUST NOT run inside the tap callback: the OS disables an event tap
/// whose callback overruns (~1 s), and while it is disabled every keystroke
/// leaks through to the focused app. Enumerating a browser blew that budget.
/// The callback now only flips to `Arming` (which swallows) and returns; this
/// thread installs the real session when the walk finishes.
fn spawn_hint_build() {
    std::thread::spawn(|| {
        let walk = match ax::walk_visible() {
            Ok(w) => w,
            Err(e) => {
                eprintln!("kestrel: could not read the screen: {e}");
                reset_to_ambient();
                return;
            }
        };

        let total = walk.elements.len();
        let targets: Vec<Target> = walk
            .elements
            .iter()
            .filter(|e| is_hintable(&e.role))
            .filter(|e| matches!(e.frame, Some((_, _, w, h)) if w >= 1.0 && h >= 1.0))
            .map(|e| Target {
                name: e.name.as_deref().and_then(clean_label),
                frame: e.frame,
            })
            .collect();

        if targets.is_empty() {
            eprintln!("kestrel: nothing hintable on screen ({total} elements walked).");
            reset_to_ambient();
            return;
        }

        let app = walk.app_name.unwrap_or_else(|| format!("pid {}", walk.pid));
        let controller = Controller::enter(targets);

        println!(
            "\n── HINT: {app} ── {} targets ({total} elements, {} ms) ──",
            controller.labels().len(),
            walk.elapsed_ms
        );
        print_labels(&controller);
        println!("  type a label · / search · Esc dismiss");

        if let Ok(mut g) = STATE.lock() {
            if let Some(s) = g.as_mut() {
                // Only take over if we are still arming — a panic key or Esc
                // during the walk wins.
                if matches!(s.phase, Phase::Arming) {
                    s.phase = Phase::Hint(Box::new(controller));
                }
            }
        }
    });
}

fn reset_to_ambient() {
    if let Ok(mut g) = STATE.lock() {
        if let Some(s) = g.as_mut() {
            if matches!(s.phase, Phase::Arming) {
                s.phase = Phase::Ambient;
            }
        }
    }
}

/// How many labels to dump before telling the user to search instead. A full
/// dump of 200 targets scrolls the useful part off screen.
const MAX_LISTED: usize = 32;

fn print_labels(controller: &Controller) {
    let labels = controller.labels();
    let shown = labels.len().min(MAX_LISTED);
    for (i, label) in labels.iter().take(shown).enumerate() {
        print!("  {:<22}", truncate(label, 20));
        if (i + 1).is_multiple_of(4) {
            println!();
        }
    }
    if !shown.is_multiple_of(4) {
        println!();
    }
    if labels.len() > shown {
        println!("  … and {} more — use / to search", labels.len() - shown);
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}…")
}

/// Longest label we will accept, in words. Beyond this an AX "name" is help
/// prose, not a name.
const MAX_LABEL_WORDS: usize = 6;

/// Turn a raw AX name into something a user would type, or `None` if it is not
/// a name at all.
///
/// AX descriptions are sometimes whole sentences ("this button also has an
/// action to zoom the window"). Those are actively harmful as labels: they add
/// dozens of incidental substrings, so `/wi` matched that sentence's "window"
/// ahead of the actual Window menu and clicked the wrong control. Rejecting
/// them lets the element fall back to a synthetic code, which is honest.
fn clean_label(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");

    // Keep the part before a comma/semicolon/colon — "Extensions (⇧⌘X) - 3
    // available" style names carry their identity up front.
    let head = match collapsed.find([',', ';', ':']) {
        Some(i) if i >= 2 => &collapsed[..i],
        _ => &collapsed[..],
    };
    let head = head.trim();

    if head.is_empty() || head.split_whitespace().count() > MAX_LABEL_WORDS {
        return None;
    }
    Some(head.to_string())
}

/// Roles worth putting a hint on. Deliberately narrower than the probe's
/// `ACTIONABLE_ROLES`: containers are navigable but hinting every table row is
/// noise for a first pass.
fn is_hintable(role: &str) -> bool {
    matches!(
        role,
        "AXButton"
            | "AXLink"
            | "AXCheckBox"
            | "AXRadioButton"
            | "AXTextField"
            | "AXTextArea"
            | "AXPopUpButton"
            | "AXComboBox"
            | "AXMenuButton"
            | "AXTabButton"
            | "AXDisclosureTriangle"
            | "AXSegmentedControl"
            | "AXToolbarButton"
            | "AXSlider"
            | "AXMenuBarItem"
    )
}

/// Carry out what the controller decided. Returns true if the hint session is
/// over.
/// Carry out what the controller decided. Returns true if the hint session is
/// over.
///
/// Anything with side effects is moved off the tap callback: posting three
/// synthetic events synchronously inside it overran the OS's callback budget,
/// which got the tap disabled — the "first action worked, second was never
/// received" failure.
fn apply(action: Action) -> bool {
    match action {
        Action::Nothing | Action::Redraw => false,
        Action::Dismiss => {
            println!("\n  (dismissed)");
            true
        }
        Action::Activate { label, frame } => {
            std::thread::spawn(move || match frame {
                Some(f) => {
                    if let Err(e) = dispatch::click_frame(f) {
                        eprintln!("\n  click failed: {e}");
                    } else {
                        println!("\n  -> clicked \"{label}\"  (⌥Space for more)");
                    }
                }
                None => println!("\n  -> \"{label}\" has no screen rectangle; nothing clicked"),
            });
            true
        }
    }
}

/// Keep the tap alive.
///
/// macOS disables an event tap whose callback overruns, and (depending on the
/// cause) we are not always handed a `TapDisabled` event to react to. Without
/// this the tap goes permanently deaf after one slow callback and the app just
/// stops responding to ⌥Space. Polling `CGEventTapIsEnabled` is the standard
/// remedy.
fn spawn_tap_watchdog(tap_addr: usize) {
    std::thread::spawn(move || {
        let tap = tap_addr as CFMachPortRef;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let enabled = unsafe { CGEventTapIsEnabled(tap) };
            if !enabled {
                unsafe { CGEventTapEnable(tap, true) };
                eprintln!("kestrel: event tap had been disabled by the OS — re-armed.");
            }
        }
    });
}

extern "C" fn tap_callback(
    _proxy: CGEventTapProxy,
    etype: CGEventType,
    event: CGEventRef,
    _user_info: *mut c_void,
) -> CGEventRef {
    // The OS disables a tap that is too slow, or when the user takes over.
    // Re-arm it rather than silently going deaf.
    if etype == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT
        || etype == K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT
    {
        if let Ok(guard) = STATE.lock() {
            if let Some(state) = guard.as_ref() {
                unsafe { CGEventTapEnable(state.tap as CFMachPortRef, true) };
            }
        }
        return event;
    }

    if etype != K_CG_EVENT_KEY_DOWN {
        return event;
    }

    let keycode = unsafe { CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) };
    let flags = unsafe { CGEventGetFlags(event) };
    let alt = flags & FLAG_ALT != 0;
    let cmd = flags & FLAG_CMD != 0;
    let ctrl = flags & FLAG_CTRL != 0;

    let Ok(mut guard) = STATE.lock() else {
        return event;
    };
    let Some(state) = guard.as_mut() else {
        return event;
    };

    // Panic key (⌥Z): toggle full suspension from any phase. Always swallowed.
    if alt && !cmd && !ctrl && unsafe { event_char(event) } == Some('z') {
        state.phase = match state.phase {
            Phase::Suspended => {
                println!("kestrel: resumed.");
                Phase::Ambient
            }
            _ => {
                println!("kestrel: SUSPENDED (⌥Z to resume).");
                Phase::Suspended
            }
        };
        return std::ptr::null_mut();
    }

    match &mut state.phase {
        Phase::Suspended => event,

        Phase::Ambient => {
            // Activation chord: ⌥Space. Everything else passes through untouched.
            if alt && !cmd && !ctrl && keycode == VK_SPACE {
                state.phase = Phase::Arming;
                drop(guard);
                spawn_hint_build(); // never enumerate on this thread
                return std::ptr::null_mut();
            }
            event
        }

        // Enumeration in flight. Swallow so nothing leaks into the app, but let
        // Esc abort.
        Phase::Arming => {
            if keycode == VK_ESCAPE {
                state.phase = Phase::Ambient;
                println!("  (cancelled)");
            }
            std::ptr::null_mut()
        }

        Phase::Hint(controller) => {
            // Command chords are never ours — let the app have them and bail out
            // of the hint rather than eating a ⌘S.
            if cmd || ctrl {
                state.phase = Phase::Ambient;
                return event;
            }

            // ⌥Space again: re-enumerate rather than typing a space.
            if alt && keycode == VK_SPACE {
                state.phase = Phase::Arming;
                drop(guard);
                spawn_hint_build();
                return std::ptr::null_mut();
            }

            let action = match keycode {
                VK_ESCAPE => controller.on_escape(),
                VK_RETURN => controller.on_enter(),
                VK_DELETE => controller.on_backspace(),
                _ => match unsafe { event_char(event) } {
                    Some(c) => controller.on_char(c),
                    None => Action::Nothing,
                },
            };

            // Echo what the user has typed — without this the session is blind,
            // because the keys are (correctly) never reaching any app.
            if matches!(action, Action::Redraw) {
                let line = controller.status_line();
                print!("\r\x1b[2K  {line}");
                let _ = std::io::Write::flush(&mut std::io::stdout());
            }

            if apply(action) {
                state.phase = Phase::Ambient;
            }
            std::ptr::null_mut() // swallow: we are in a mode
        }
    }
}

/// Install the tap and run the loop. Never returns under normal use.
pub fn run() -> Result<(), String> {
    if !permissions::require_accessibility() {
        return Err("Accessibility permission is required for the event tap".into());
    }
    if permissions::secure_input_enabled() {
        eprintln!(
            "warning: Secure Input Mode is active — macOS will starve the event tap \
             until the app holding it releases it (often a password field).\n"
        );
    }

    let mask: u64 = 1 << K_CG_EVENT_KEY_DOWN;
    let tap = unsafe {
        CGEventTapCreate(
            K_CG_SESSION_EVENT_TAP,
            K_CG_HEAD_INSERT_EVENT_TAP,
            K_CG_EVENT_TAP_OPTION_DEFAULT,
            mask,
            tap_callback,
            std::ptr::null_mut(),
        )
    };
    if tap.is_null() {
        return Err(
            "CGEventTapCreate returned null — Accessibility (and on some systems \
             Input Monitoring) must be granted to this binary"
                .into(),
        );
    }

    *STATE.lock().unwrap() = Some(State { phase: Phase::Ambient, tap: tap as usize });

    unsafe {
        let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
        if source.is_null() {
            CFRelease(tap as CFTypeRef);
            return Err("CFMachPortCreateRunLoopSource returned null".into());
        }
        CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
        CGEventTapEnable(tap, true);
        CFRelease(source as CFTypeRef);
    }

    spawn_tap_watchdog(tap as usize);

    println!("kestrel-macos — listening.");
    println!("  ⌥Space  activate hints on the focused window");
    println!("  ⌥Z      panic: suspend / resume");
    println!("  ^C      quit");
    println!("\nAmbient: nothing is captured until you press ⌥Space.");

    unsafe { CFRunLoopRun() };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_prose_is_rejected_as_a_label() {
        // The string that made `/wi` click the zoom button instead of the
        // Window menu: its incidental "window" outranked the real target.
        assert_eq!(
            clean_label("this button also has an action to zoom the window"),
            None
        );
    }

    #[test]
    fn ordinary_names_survive() {
        assert_eq!(clean_label("Send").as_deref(), Some("Send"));
        assert_eq!(clean_label("  Toggle   Panel  ").as_deref(), Some("Toggle Panel"));
        assert_eq!(clean_label("Window").as_deref(), Some("Window"));
    }

    #[test]
    fn identity_before_a_separator_is_kept() {
        assert_eq!(
            clean_label("Extensions (⇧⌘X) - 3 available, update them").as_deref(),
            Some("Extensions (⇧⌘X) - 3 available")
        );
    }

    #[test]
    fn empty_and_whitespace_are_rejected() {
        assert_eq!(clean_label(""), None);
        assert_eq!(clean_label("   "), None);
    }

    #[test]
    fn truncate_keeps_short_strings_and_ellipsises_long_ones() {
        assert_eq!(truncate("Send", 20), "Send");
        assert_eq!(truncate("Toggle Secondary Side Bar", 10), "Toggle Se…");
    }
}
