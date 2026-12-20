//! Task 3: global activation hotkey and key capture via `CGEventTap`.
//!
//! # Architecture
//!
//! The event-tap callback runs on the main thread *inside the OS's event
//! pipeline*, with a hard deadline: until it returns, the keystroke is frozen
//! in flight. Earlier revisions did real work there — took a mutex shared with
//! four other threads, mutated a state machine, printed to the terminal — and
//! every failure mode that produced was invisible:
//!
//!   * callback too slow      -> OS disables the tap, keys leak through
//!   * panic while holding it -> mutex poisoned, silent permanent pass-through
//!   * blocked on lock/stdout -> run loop wedges, tap "enabled" but deaf
//!
//! So the rule here is: **the callback decides swallow-or-pass and nothing
//! else.** It reads one atomic, pus    hes the event onto a channel, and returns.
//! It never locks, never prints, never calls the AX API — so it cannot overrun,
//! deadlock, or poison anything.
//!
//! Everything else happens on a single owning thread that processes messages
//! serially. It holds all state by value (no mutex, therefore no contention and
//! nothing to poison), runs the FSM, owns stdout, and spawns enumeration and
//! clicks as detached work that reports back through the same channel.
//!
//! ```text
//!   tap callback ──push──▶ [channel] ──▶ owner thread ──spawn──▶ walk / click
//!   (main thread)                        • all state              (report back
//!    reads ONE atomic ─▶ swallow/pass    • FSM + display           via channel)
//! ```

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;

use core_foundation_sys::base::{CFRelease, CFTypeRef};
use core_foundation_sys::runloop::{
    kCFRunLoopCommonModes, CFRunLoopAddSource, CFRunLoopGetCurrent, CFRunLoopSourceRef,
};

use crate::ax::{self, DeepenMsg, ScreenWalk, Walk};
use crate::controller::{Action, Controller, Target};
use crate::dispatch;
use crate::overlay::{self, HintLabel, Style};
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

const FLAG_SHIFT: u64 = 0x0002_0000;
const FLAG_ALT: u64 = 0x0008_0000;
const FLAG_CMD: u64 = 0x0010_0000;
const FLAG_CTRL: u64 = 0x0004_0000;

const VK_TAB: i64 = 48;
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

// --- the one thing the callback reads --------------------------------------

/// Pass keys through; swallow only the activation and panic chords.
const CAP_AMBIENT: u8 = 0;
/// A hint session owns the keyboard: swallow everything except ⌘/⌃ chords.
const CAP_CAPTURING: u8 = 1;
/// Panic-suspended: pass everything through except the panic chord itself.
const CAP_SUSPENDED: u8 = 2;

static CAPTURE: AtomicU8 = AtomicU8::new(CAP_AMBIENT);
static TX: OnceLock<Sender<Msg>> = OnceLock::new();
/// Bumped every time a new controller is installed. A background deepening
/// carries the generation it was started for; if the user has clicked,
/// re-activated, or stood down since, the numbers differ and its result is
/// dropped instead of retargeting a session it does not describe.
static WALK_GEN: AtomicU64 = AtomicU64::new(0);
/// The tap's own port, so the callback can re-arm it. It cannot be passed as
/// `user_info` because it does not exist until `CGEventTapCreate` returns.
static TAP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A keystroke, reduced to plain data by the callback.
#[derive(Debug, Clone, Copy)]
struct Key {
    keycode: i64,
    ch: Option<char>,
    alt: bool,
    cmd: bool,
    ctrl: bool,
    shift: bool,
}

impl Key {
    fn is_activation(&self) -> bool {
        self.alt && !self.cmd && !self.ctrl && self.keycode == VK_SPACE
    }
    fn is_panic(&self) -> bool {
        self.alt && !self.cmd && !self.ctrl && self.ch == Some('z')
    }
}

/// Everything the owner thread reacts to.
enum Msg {
    Key(Key),
    /// An enumeration finished (or failed).
    Walked(Box<Result<ScreenWalk, String>>),
    /// The background pass finished the tree the fast pass could not (PRD
    /// §11.7 phase 2). Carries the generation it was started for, so a walk
    /// that outlived its session is discarded rather than applied.
    Deepened(u64, Box<Walk>),
}

// --- the callback: swallow-or-pass, nothing else ---------------------------

extern "C" fn tap_callback(
    _proxy: CGEventTapProxy,
    etype: CGEventType,
    event: CGEventRef,
    _user_info: *mut c_void,
) -> CGEventRef {
    // The OS hands us this when it has switched the tap off. Re-arm in place;
    // it is a single cheap call.
    if etype == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT || etype == K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT
    {
        let tap = TAP.load(Ordering::Relaxed);
        if tap != 0 {
            unsafe { CGEventTapEnable(tap as CFMachPortRef, true) };
        }
        return event;
    }
    if etype != K_CG_EVENT_KEY_DOWN {
        return event;
    }

    let flags = unsafe { CGEventGetFlags(event) };
    let key = Key {
        keycode: unsafe { CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) },
        ch: unsafe { event_char(event) },
        alt: flags & FLAG_ALT != 0,
        cmd: flags & FLAG_CMD != 0,
        ctrl: flags & FLAG_CTRL != 0,
        shift: flags & FLAG_SHIFT != 0,
    };

    // Decide first, from one atomic read — never from state we might block on.
    let swallow = match CAPTURE.load(Ordering::Relaxed) {
        CAP_SUSPENDED => key.is_panic(),
        // ⌘/⌃ chords are never ours: the app gets them, and the owner thread
        // will see the same key and leave the hint rather than eat a ⌘S.
        CAP_CAPTURING => !(key.cmd || key.ctrl),
        _ => key.is_activation() || key.is_panic(),
    };

    // Report it. A full or closed channel must never block the OS's pipeline,
    // so this is deliberately best-effort.
    if let Some(tx) = TX.get() {
        let _ = tx.send(Msg::Key(key));
    }

    if swallow {
        std::ptr::null_mut()
    } else {
        event
    }
}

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

// --- the owner thread: all state lives here --------------------------------

enum Session {
    Ambient,
    /// Enumeration in flight. Keys typed meanwhile are buffered, not lost.
    Arming {
        pending: Vec<Key>,
    },
    Hint(Box<Controller>),
    Suspended,
}

/// Restores pass-through if the owner thread ever dies. Without this a panic
/// would leave `CAPTURE` stuck at `CAP_CAPTURING` and the keyboard swallowed.
struct ReleaseKeyboardOnDrop;

impl Drop for ReleaseKeyboardOnDrop {
    fn drop(&mut self) {
        CAPTURE.store(CAP_AMBIENT, Ordering::Relaxed);
        eprintln!("\nkestrel: input thread stopped — keyboard released.");
    }
}

/// `KESTREL_DEBUG=1` traces every key the owner thread sees, with the state it
/// saw it in. Three rounds of "it stopped responding" could not be told apart
/// from "the hotkey never arrived" without this.
fn debug_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("KESTREL_DEBUG").is_ok_and(|v| v != "0"))
}

fn state_name(s: &Session) -> &'static str {
    match s {
        Session::Ambient => "AMBIENT",
        Session::Arming { .. } => "ARMING",
        Session::Hint(_) => "HINT",
        Session::Suspended => "SUSPENDED",
    }
}

fn spawn_owner(rx: std::sync::mpsc::Receiver<Msg>, tx: Sender<Msg>) {
    std::thread::spawn(move || {
        let _guard = ReleaseKeyboardOnDrop;
        let mut session = Session::Ambient;

        while let Ok(msg) = rx.recv() {
            session = match msg {
                Msg::Key(key) => {
                    if debug_enabled() {
                        eprintln!(
                            "[kestrel] {} key code={} ch={:?} alt={} cmd={} ctrl={}{}",
                            state_name(&session),
                            key.keycode,
                            key.ch,
                            key.alt,
                            key.cmd,
                            key.ctrl,
                            if key.is_activation() {
                                "  <ACTIVATION>"
                            } else {
                                ""
                            }
                        );
                    }
                    on_key(session, key, &tx)
                }
                Msg::Walked(result) => {
                    if debug_enabled() {
                        eprintln!(
                            "[kestrel] {} walked -> {}",
                            state_name(&session),
                            match result.as_ref() {
                                Ok(w) => format!(
                                    "{} elements + {} background windows",
                                    w.front.elements.len(),
                                    w.others.len()
                                ),
                                Err(e) => format!("error: {e}"),
                            }
                        );
                    }
                    on_walked(session, *result, &tx)
                }
                Msg::Deepened(generation, walk) => {
                    if debug_enabled() {
                        eprintln!(
                            "[kestrel] {} deepened -> {} elements (gen {generation})",
                            state_name(&session),
                            walk.elements.len()
                        );
                    }
                    on_deepened(session, generation, *walk)
                }
            };
        }
        eprintln!("\nkestrel: input channel closed.");
    });
}

/// Typed after `/`, this search query brings up the key banner.
const HELP_QUERY: &str = "?h";

/// Push the controller's current hints to the on-screen overlay.
///
/// Only elements the user cannot already read get a badge. A button that says
/// "Send" needs no label saying "Send" — painting one would cover the interface
/// with what it already tells you (PRD §6.4). Self-labelling controls stay fully
/// searchable; they are simply not drawn, except for the current match, which is
/// highlighted so the user can see where the click will land.
fn paint(controller: &Controller) {
    // Once a query is narrowing things down, ruled-out badges are removed
    // rather than dimmed. Dimming kept their positions stable, which helps the
    // eye — but forty faded chips still cover the interface, and the whole
    // point of typing is to be looking at fewer things.
    let filtering = controller.status().is_some_and(|s| !s.query.is_empty());
    let labels: Vec<HintLabel> = controller
        .hints()
        .into_iter()
        .filter(|h| h.needs_badge || h.is_current)
        .filter(|h| h.matching || h.is_current || !filtering)
        .filter_map(|h| {
            h.frame.map(|f| HintLabel {
                text: h.text.to_string(),
                frame: f,
                style: if h.is_current {
                    Style::Current
                } else {
                    Style::Normal
                },
            })
        })
        .collect();
    // The key banner is on request only: search for `?h`.
    let help = controller
        .status()
        .is_some_and(|s| s.searching && s.query == HELP_QUERY);
    let status = controller.status().map(|s| overlay::Status {
        searching: s.searching,
        pointing: s.pointing,
        query: s.query.to_string(),
        position: s.position,
        total: s.total,
        target: s.target.map(str::to_string),
    });
    overlay::show(labels, status, help);
}

/// How long to let the interface react to a click before re-reading its tree.
/// Too short and we index the old state; too long and the refresh feels slow.
const POST_CLICK_SETTLE_MS: u64 = 350;
/// How long a background app gets to come forward before the click lands.
const ACTIVATE_SETTLE_MS: u64 = 150;

/// Say, unmistakably, that the keyboard is the app's again. Without this the
/// end of a hint session is invisible and the next thing you type silently
/// lands in whatever app is focused.
fn announce_ambient() {
    println!("  [AMBIENT — ⌥Space for hints]");
}

fn on_key(session: Session, key: Key, tx: &Sender<Msg>) -> Session {
    // Panic chord is handled the same way from every state.
    if key.is_panic() {
        return match session {
            Session::Suspended => {
                CAPTURE.store(CAP_AMBIENT, Ordering::Relaxed);
                println!("\nkestrel: resumed.");
                Session::Ambient
            }
            _ => {
                CAPTURE.store(CAP_SUSPENDED, Ordering::Relaxed);
                overlay::hide();
                println!("\nkestrel: SUSPENDED (⌥Z to resume).");
                Session::Suspended
            }
        };
    }

    match session {
        Session::Suspended => Session::Suspended,

        Session::Ambient => {
            if key.is_activation() {
                begin_arming(tx)
            } else {
                Session::Ambient
            }
        }

        Session::Arming { mut pending } => {
            if key.keycode == VK_ESCAPE {
                return leave_hints("  (cancelled)");
            }
            if key.is_activation() {
                // ⌥Space toggles: pressed again, it stands down.
                return leave_hints("  (cancelled)");
            }
            pending.push(key);
            Session::Arming { pending }
        }

        Session::Hint(mut controller) => {
            // The app is getting this chord; step out of the way.
            if key.cmd || key.ctrl {
                return leave_hints("");
            }
            if key.is_activation() {
                return leave_hints("");
            }
            match feed(&mut controller, key, tx) {
                Some(next) => next,
                None => Session::Hint(controller),
            }
        }
    }
}

/// Stand down: release the keyboard, take the overlay away, say so.
fn leave_hints(note: &str) -> Session {
    CAPTURE.store(CAP_AMBIENT, Ordering::Relaxed);
    overlay::hide();
    if note.is_empty() {
        println!();
    } else {
        println!("{note}");
    }
    announce_ambient();
    Session::Ambient
}

/// Apply one key to a live hint session. Returns `Some` if the session ended.
fn feed(controller: &mut Controller, key: Key, tx: &Sender<Msg>) -> Option<Session> {
    let action = match key.keycode {
        VK_ESCAPE => controller.on_escape(),
        VK_RETURN => controller.on_enter(key.shift),
        VK_DELETE => controller.on_backspace(),
        VK_TAB => controller.on_tab(key.shift),
        _ => match key.ch {
            Some(c) => controller.on_char(c),
            None => Action::Nothing,
        },
    };

    match action {
        Action::Nothing => None,
        Action::Redraw => {
            paint(controller);
            print!("\r\x1b[2K  {}", controller.status_line());
            let _ = std::io::Write::flush(&mut std::io::stdout());
            None
        }
        Action::Dismiss => Some(leave_hints("\n  (dismissed)")),
        Action::PointAt { label, frame } => {
            let Some((x, y, w, h)) = frame else {
                println!("\n  -> \"{label}\" has no screen rectangle; pointer not moved");
                return Some(leave_hints(""));
            };
            // Hints go off so the pointer is the user's again: hover, scroll,
            // or click with the mouse or Mouse Keys.
            let session = leave_hints(&format!("\n  -> pointer at {label}"));
            if let Err(e) = dispatch::move_to(x + w / 2.0, y + h / 2.0) {
                eprintln!("  pointer move failed: {e}");
            }
            Some(session)
        }
        Action::Activate { label, frame } => {
            let Some(f) = frame else {
                println!("\n  -> \"{label}\" has no screen rectangle; nothing clicked");
                return Some(leave_hints(""));
            };

            // Stay in hints. The hotkey is a toggle, so a click is one action
            // in a session rather than the end of it — but the click will have
            // changed the interface, so re-enumerate before painting again.
            println!("\n  -> clicked {label}");
            overlay::hide();
            let tx = tx.clone();
            std::thread::spawn(move || {
                // A hint can sit on a background window. Bring its app
                // forward first, or the click is spent activating it.
                let (x, y, w, h) = f;
                if ax::activate_owner_at((x + w / 2.0, y + h / 2.0)) {
                    std::thread::sleep(std::time::Duration::from_millis(ACTIVATE_SETTLE_MS));
                }
                if let Err(e) = dispatch::click_frame(f) {
                    eprintln!("  click failed: {e}");
                }
                // Let the app react before we read the tree back.
                std::thread::sleep(std::time::Duration::from_millis(POST_CLICK_SETTLE_MS));
                let _ = tx.send(Msg::Walked(Box::new(ax::walk_screen())));
            });
            Some(Session::Arming {
                pending: Vec::new(),
            })
        }
    }
}

/// Take the keyboard and kick off enumeration on a detached thread.
fn begin_arming(tx: &Sender<Msg>) -> Session {
    CAPTURE.store(CAP_CAPTURING, Ordering::Relaxed);
    let tx = tx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(Msg::Walked(Box::new(ax::walk_screen())));
    });
    Session::Arming {
        pending: Vec::new(),
    }
}

/// Reduce a walk to the elements worth putting a hint on.
///
/// A control covered by a window in front of its own is dropped: the user
/// cannot see it, and clicking its point would hit the window on top.
fn targets_from(walk: &Walk) -> Vec<Target> {
    walk.elements
        .iter()
        .enumerate()
        .filter(|(i, e)| is_hintable(&e.role) || ax::is_interactive_list_row(&walk.elements, *i))
        .filter(|(_, e)| matches!(e.frame, Some((_, _, w, h)) if w >= 1.0 && h >= 1.0))
        .filter(|(i, _)| !walk.is_occluded(*i))
        .map(|(_, e)| {
            let name = e
                .name
                .as_deref()
                .and_then(|n| label_for(n, e.name_is_visible));
            Target {
                // A target whose name was rejected falls back to a synthetic
                // code, and a code nobody can see cannot be typed — so it is
                // only "visible" if the name it would be found by survived.
                name_is_visible: e.name_is_visible && name.is_some(),
                name,
                frame: e.frame,
                window: walk.window_number,
            }
        })
        .collect()
}

/// Targets for the whole screen: the focused window first, so it gets the
/// shortest synthetic codes, then each background window front to back.
fn screen_targets(screen: &ScreenWalk) -> Vec<Target> {
    std::iter::once(&screen.front)
        .chain(&screen.others)
        .flat_map(targets_from)
        .collect()
}

/// Kick off phase 2 — the background pass that finishes the tree the 1.5 s
/// visible pass had to abandon (PRD §11.7).
///
/// Only worth starting when phase 1 might not have seen everything. A small
/// native window is walked completely in one pass; re-walking it would spend a
/// second of cross-process traffic to arrive at the same list.
///
/// Two ways phase 1 can fall short, and they are not the same:
///
///   * it ran out of budget — `truncated`, or `deferred` subtrees it skipped;
///   * the tree it read was not finished being *built*.
///
/// The second is why a successful `AXManualAccessibility` forces a deepening on
/// its own. That attribute asks a Chromium or Electron app to construct its
/// content tree, and the construction is asynchronous — so phase 1 can walk a
/// complete, untruncated, nothing-deferred tree that is complete only in the
/// sense that the content does not exist yet. Gating on the budget alone
/// assumed "phase 1 saw everything" implies "there is nothing more to see",
/// which is false for exactly the apps that need phase 2 most.
///
/// `spawn_deepen(pid, true)` self-cancels the moment the user leaves the
/// window, so nothing is spent indexing a window they walked away from.
fn start_deepening(walk: &Walk, generation: u64, tx: &Sender<Msg>) {
    let tree_may_still_be_building = walk.manual_ax_result == 0; // kAXErrorSuccess
    if !walk.truncated && walk.deferred == 0 && !tree_may_still_be_building {
        return;
    }
    let pid = walk.pid;
    let window_number = walk.window_number;
    let occluders = walk.occluders.clone();
    let tx = tx.clone();
    std::thread::spawn(move || {
        let rx = ax::spawn_deepen(pid, true);
        for msg in rx {
            match msg {
                DeepenMsg::Done(mut walk) => {
                    // The deeper walk covers the same window; give it the same
                    // identity so it replaces only that window's targets.
                    walk.window_number = window_number;
                    walk.occluders = occluders;
                    let _ = tx.send(Msg::Deepened(generation, walk));
                    return;
                }
                DeepenMsg::Cancelled => return,
                DeepenMsg::Err(e) => {
                    if debug_enabled() {
                        eprintln!("[kestrel] deepen failed: {e}");
                    }
                    return;
                }
                DeepenMsg::Progress(_) => {}
            }
        }
    });
}

/// Phase 2 landed. Swap the deeper index in behind the user, if the session it
/// was started for is still the one on screen and they are not mid-keystroke.
fn on_deepened(session: Session, generation: u64, walk: Walk) -> Session {
    let Session::Hint(mut controller) = session else {
        return session;
    };
    if generation != WALK_GEN.load(Ordering::SeqCst) {
        return Session::Hint(controller);
    }
    let front = walk.window_number;
    let deeper = targets_from(&walk);
    let before = controller
        .targets()
        .iter()
        .filter(|t| t.window == front)
        .count();
    if deeper.len() <= before {
        // Phase 2 read the whole tree and found no more than phase 1 did. For a
        // browser that means the content tree genuinely is not there — not that
        // the fast pass was too fast. Silence here read as "deepening never
        // ran", which sent an earlier investigation after the wrong layer.
        println!(
            "\n  (deepened: {} elements, window {} — no new targets)",
            walk.elements.len(),
            walk.window_elements
        );
        reprint_prompt(&controller);
        return Session::Hint(controller);
    }
    // Phase 2 only re-read the focused window. Keep every other window's
    // targets, after the focused window's, as phase 1 ordered them.
    let mut targets = deeper;
    targets.extend(
        controller
            .targets()
            .iter()
            .filter(|t| t.window != front)
            .cloned(),
    );
    if !controller.retarget(targets) {
        return Session::Hint(controller);
    }
    paint(&controller);
    println!(
        "\n  (deepened: {} targets, {} elements)",
        controller.labels().len(),
        walk.elements.len()
    );
    reprint_prompt(&controller);
    Session::Hint(controller)
}

/// Put the live query back under the deepening note, so a background arrival
/// does not leave the user's half-typed line scrolled away.
fn reprint_prompt(controller: &Controller) {
    let line = controller.status_line();
    if !line.is_empty() {
        print!("  {line}");
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
}

fn on_walked(session: Session, result: Result<ScreenWalk, String>, tx: &Sender<Msg>) -> Session {
    // A cancel or panic-suspend may have overtaken the walk.
    let Session::Arming { pending } = session else {
        return session;
    };

    let screen = match result {
        Ok(w) => w,
        Err(e) => return leave_hints(&format!("\nkestrel: could not read the screen: {e}")),
    };
    let walk = &screen.front;

    let total = walk.elements.len()
        + screen
            .others
            .iter()
            .map(|w| w.elements.len())
            .sum::<usize>();
    let targets = screen_targets(&screen);

    if targets.is_empty() {
        CAPTURE.store(CAP_AMBIENT, Ordering::Relaxed);
        println!("\nkestrel: nothing hintable on screen ({total} elements walked).");
        announce_ambient();
        return Session::Ambient;
    }

    let app = walk
        .app_name
        .clone()
        .unwrap_or_else(|| format!("pid {}", walk.pid));
    let mut controller = Controller::enter(targets);
    let generation = WALK_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    start_deepening(walk, generation, tx);

    let mut apps: Vec<&str> = Vec::new();
    for w in &screen.others {
        let name = w.app_name.as_deref().unwrap_or("?");
        if !apps.contains(&name) {
            apps.push(name);
        }
    }
    let also = if screen.others.is_empty() {
        String::new()
    } else {
        format!(" + {} windows ({})", screen.others.len(), apps.join(", "))
    };
    println!(
        "\n── HINT: {app}{also} ── {} targets ({total} elements, {} ms) ──",
        controller.labels().len(),
        screen.elapsed_ms
    );
    // A browser whose content tree never materialised still reports a healthy
    // total, because the menu bar alone is a couple of hundred items. Say what
    // the *window* gave us, and what the app said when asked to build its tree,
    // so an empty content tree is legible instead of looking like a slow walk.
    println!(
        "  window {} · menu bar {} · deferred {} · manual-AX: {} · enhanced-AX: {}",
        walk.window_elements,
        total - walk.window_elements,
        walk.deferred,
        ax::ax_error_str(walk.manual_ax_result),
        ax::ax_error_str(walk.enhanced_ax_result)
    );
    paint(&controller);
    print_labels(&controller);
    println!("  type a label · / search · Tab/⇧Tab next/prev · ⏎ click");
    println!("  hints stay up after a click — ⌥Space or Esc to stand down");

    // Replay anything typed while we were enumerating.
    for key in pending {
        if let Some(next) = feed(&mut controller, key, tx) {
            return next;
        }
    }
    Session::Hint(Box::new(controller))
}

// --- presentation ----------------------------------------------------------

/// Roles worth putting a hint on.
///
/// Rows and cells are included: the visible pass has already pruned everything
/// off-screen, so what survives is the handful of list items actually in view
/// (a file in the Explorer, an extension in the list) — which the user clicks
/// constantly. Excluding them left obvious on-screen targets un-hintable.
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
            | "AXTab"
            | "AXDisclosureTriangle"
            | "AXSegmentedControl"
            | "AXToolbarButton"
            | "AXSlider"
            | "AXIncrementor"
            | "AXStepper"
            | "AXScrollBar"
            | "AXMenuBarItem"
            | "AXMenuItem"
            | "AXRow"
            | "AXCell"
            | "AXOutlineRow"
    )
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

/// The searchable label for an element, given whether its name is printed on
/// screen.
///
/// [`clean_label`]'s word cap and separator cut are aimed at *hidden* names —
/// help prose the user never sees. Applied to text the user is reading, they
/// discard the very words being searched for: a browser tab titled "The Netflix
/// Simian Army. Keeping our cloud safe, secure…" was cut to eight words and
/// rejected, and "Distributed Systems 6.1: Consensus" lost "Consensus" at the
/// colon. Worse, the element still counted as self-labelling, so it drew no
/// badge either — no way to reach it at all. Visible text is a name by
/// definition, so it is kept whole.
fn label_for(raw: &str, on_screen: bool) -> Option<String> {
    if !on_screen {
        return clean_label(raw);
    }
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

// --- setup -----------------------------------------------------------------

/// Re-arm the tap if the OS switches it off without telling us. Cheap, and the
/// only remaining way the tap can go quiet now that the callback cannot block.
fn spawn_tap_watchdog(tap_addr: usize) {
    std::thread::spawn(move || {
        let tap = tap_addr as CFMachPortRef;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if !unsafe { CGEventTapIsEnabled(tap) } {
                unsafe { CGEventTapEnable(tap, true) };
                eprintln!("kestrel: event tap had been disabled by the OS — re-armed.");
            }
        }
    });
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

    let (tx, rx) = channel();
    TX.set(tx.clone())
        .map_err(|_| "input channel already initialised")?;
    spawn_owner(rx, tx);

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

    TAP.store(tap as usize, Ordering::Relaxed);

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
    println!("  ⌥Space  toggle hints on the focused window");
    println!("  ⌥Z      panic: suspend / resume");
    println!("  ^C      quit");
    println!("\nAmbient: nothing is captured until you press ⌥Space.");

    // Hand the main thread to AppKit. Its run loop is the same one the tap's
    // source was just added to, so this serves both the keyboard tap and the
    // overlay's drawing.
    overlay::run_app_loop();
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
        assert_eq!(
            clean_label("  Toggle   Panel  ").as_deref(),
            Some("Toggle Panel")
        );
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
    fn on_screen_text_is_kept_whole() {
        assert_eq!(
            label_for(
                "The Netflix Simian Army. Keeping our cloud safe, secure, and highly available",
                true
            )
            .as_deref(),
            Some("The Netflix Simian Army. Keeping our cloud safe, secure, and highly available")
        );
        assert_eq!(
            label_for("Distributed Systems 6.1:  Consensus - YouTube", true).as_deref(),
            Some("Distributed Systems 6.1: Consensus - YouTube")
        );
        assert_eq!(label_for("   ", true), None);
    }

    #[test]
    fn hidden_names_are_still_filtered() {
        assert_eq!(
            label_for("this button also has an action to zoom the window", false),
            None
        );
        assert_eq!(
            label_for("Extensions (⇧⌘X) - 3 available, update them", false).as_deref(),
            Some("Extensions (⇧⌘X) - 3 available")
        );
    }

    fn walk_of(elements: Vec<ax::AxElement>) -> Walk {
        Walk {
            pid: 0,
            app_name: None,
            elements,
            max_depth: 0,
            elapsed_ms: 0,
            truncated: false,
            deferred: 0,
            window_elements: 0,
            manual_ax_result: 0,
            enhanced_ax_result: 0,
            window_number: 0,
            window_frame: None,
            occluders: Vec::new(),
        }
    }

    fn element(role: &str, name: &str, visible: bool) -> ax::AxElement {
        ax::AxElement {
            role: role.into(),
            name: Some(name.into()),
            name_source: None,
            name_is_visible: visible,
            frame: Some((0.0, 0.0, 200.0, 24.0)),
            depth: 1,
            parent: None,
            in_set: false,
            focusable: false,
        }
    }

    #[test]
    fn a_long_visible_tab_title_is_searchable() {
        let title = "The Netflix Simian Army. Keeping our cloud safe, secure, and highly available";
        let targets = targets_from(&walk_of(vec![element("AXRadioButton", title, true)]));
        assert_eq!(targets[0].name.as_deref(), Some(title));
        assert!(targets[0].name_is_visible);
    }

    #[test]
    fn a_rejected_name_gets_a_badge_rather_than_vanishing() {
        let targets = targets_from(&walk_of(vec![element(
            "AXButton",
            "this button also has an action to zoom the window",
            false,
        )]));
        assert_eq!(targets[0].name, None);
        assert!(
            !targets[0].name_is_visible,
            "a synthetic code must be drawn"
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

    fn key(keycode: i64, ch: Option<char>, alt: bool) -> Key {
        Key {
            keycode,
            ch,
            alt,
            cmd: false,
            ctrl: false,
            shift: false,
        }
    }

    #[test]
    fn activation_chord_is_option_space_only() {
        assert!(key(VK_SPACE, Some(' '), true).is_activation());
        assert!(!key(VK_SPACE, Some(' '), false).is_activation());
        assert!(!key(VK_ESCAPE, None, true).is_activation());
        let cmd_space = Key {
            keycode: VK_SPACE,
            ch: None,
            alt: true,
            cmd: true,
            ctrl: false,
            shift: false,
        };
        assert!(!cmd_space.is_activation(), "⌘⌥Space belongs to the app");
    }

    #[test]
    fn panic_chord_is_option_z() {
        assert!(key(6, Some('z'), true).is_panic());
        assert!(!key(6, Some('z'), false).is_panic());
    }
}
