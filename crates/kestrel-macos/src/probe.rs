//! Task 8: the `probe` subcommand — enumerate the frontmost app and print the
//! numbers the PRD §15 M0 go/no-go turns on:
//!   - R12: what fraction of elements carry a usable accessible name, overall
//!     and among actionable roles (the number that "could kill it")
//!   - R1: did the AX bridge return a real tree at all (the Electron gate)
//!
//! Run it once per app while that app is frontmost, across the top-30 dev apps.

use std::collections::BTreeMap;
use std::io::Write;
use std::time::Duration;

use crate::ax::{self, AxElement};
use crate::permissions;
use kestrel_core::engine::HintSession;

/// Countdown before the walk, so you can click into the app you want measured
/// after launching from a terminal. `probe 0` skips it.
fn focus_countdown(secs: u64) {
    if secs == 0 {
        return;
    }
    eprint!("focus the target app now: ");
    for n in (1..=secs).rev() {
        eprint!("{n}… ");
        let _ = std::io::stderr().flush();
        std::thread::sleep(Duration::from_secs(1));
    }
    eprintln!("go");
}

/// Roles a user actually targets by name — the population R12 gates on. A
/// `Button` with no name is a real coverage failure. Deliberately excludes
/// container roles (`AXRow`, `AXCell`, `AXGroup`): those are navigable but their
/// label is composed from descendants, so counting them as unnamed controls
/// distorts the number for list-heavy apps (Mail, Finder).
const ACTIONABLE_ROLES: &[&str] = &[
    "AXButton",
    "AXLink",
    "AXMenuItem",
    "AXMenuBarItem",
    "AXCheckBox",
    "AXRadioButton",
    "AXTextField",
    "AXTextArea",
    "AXPopUpButton",
    "AXComboBox",
    "AXTabButton",
    "AXTab",
    "AXMenuButton",
    "AXDisclosureTriangle",
    "AXSlider",
    "AXIncrementor",
    "AXStepper",
    "AXScrollBar",
    "AXSegmentedControl",
    "AXToolbarButton",
];

/// Container roles reported separately — navigable, but labelled compositionally.
const CONTAINER_ROLES: &[&str] = &["AXRow", "AXCell", "AXOutline", "AXList", "AXTable"];

fn is_actionable(role: &str) -> bool {
    ACTIONABLE_ROLES.contains(&role)
}

fn pct(n: usize, d: usize) -> f64 {
    if d == 0 {
        0.0
    } else {
        100.0 * n as f64 / d as f64
    }
}

fn histogram<'a, I: Iterator<Item = &'a str>>(roles: I) -> Vec<(String, usize)> {
    let mut map: BTreeMap<String, usize> = BTreeMap::new();
    for r in roles {
        *map.entry(r.to_string()).or_insert(0) += 1;
    }
    let mut v: Vec<_> = map.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

fn print_hist(title: &str, rows: &[(String, usize)], limit: usize) {
    if rows.is_empty() {
        return;
    }
    println!("\n{title}");
    for (role, count) in rows.iter().take(limit) {
        println!("  {role:<26} {count:>5}");
    }
    if rows.len() > limit {
        let rest: usize = rows.iter().skip(limit).map(|(_, c)| c).sum();
        println!(
            "  {:<26} {:>5}",
            format!("… {} more roles", rows.len() - limit),
            rest
        );
    }
}

/// `probe dump` — one line per on-screen hintable element: what it is, what we
/// think its name is, where that name came from, and whether it would get a
/// badge. Guessing from screenshots does not scale; this is the ground truth.
///
/// With `deep`, print the phase-2 tree instead — what hints end up with once
/// deepening lands, which is the one to read when a target exists but phase 1
/// never reached it. `pid` reads that app's focused window rather than the
/// frontmost one, so the terminal running this need not give up focus.
pub fn dump(delay_secs: u64, deep: bool, pid: Option<i32>) {
    if !permissions::require_accessibility() {
        std::process::exit(1);
    }
    let mut walk = match pid {
        Some(pid) => None.ok_or(pid),
        None => {
            focus_countdown(delay_secs);
            match ax::walk_visible() {
                Ok(w) => Ok(w),
                Err(e) => {
                    eprintln!("could not read the screen: {e}");
                    std::process::exit(1);
                }
            }
        }
    };
    if deep || pid.is_some() {
        let target = match &walk {
            Ok(w) => w.pid,
            Err(pid) => *pid,
        };
        let rx = ax::spawn_deepen(target, false);
        let wait = Duration::from_secs(ax::WALK_HARD_TIMEOUT_SECS + 2);
        loop {
            match rx.recv_timeout(wait) {
                Ok(ax::DeepenMsg::Progress(_)) => {}
                Ok(ax::DeepenMsg::Done(full)) => {
                    walk = Ok(*full);
                    break;
                }
                Ok(ax::DeepenMsg::Cancelled) => {
                    eprintln!("deepening cancelled; showing the visible pass");
                    break;
                }
                Ok(ax::DeepenMsg::Err(e)) => {
                    eprintln!("deepening failed ({e}); showing the visible pass");
                    break;
                }
                Err(_) => {
                    eprintln!("deepening timed out; showing the visible pass");
                    break;
                }
            }
        }
    }
    let Ok(walk) = walk else {
        eprintln!(
            "nothing to show: pid {target} could not be walked",
            target = pid.unwrap_or(0)
        );
        std::process::exit(1);
    };

    println!(
        "{:<4} {:<22} {:<8} {:<26} {:<9} SOURCE",
        "DEP", "ROLE", "BADGE?", "NAME", "FRAME"
    );
    for (i, e) in walk.elements.iter().enumerate() {
        let on_screen = matches!(e.frame, Some((_, _, w, h)) if w >= 1.0 && h >= 1.0);
        if !on_screen {
            continue;
        }
        let (x, y, _, _) = e.frame.unwrap();
        // A group hinted as a list row is marked, since its role alone says
        // it would not be.
        let role = if ax::is_interactive_list_row(&walk.elements, i) {
            format!("{} (row)", e.role)
        } else {
            e.role.clone()
        };
        println!(
            "{:<4} {:<22} {:<8} {:<26} {:<9} {}",
            e.depth,
            role,
            if e.name_is_visible { "-" } else { "BADGE" },
            e.name
                .as_deref()
                .map(|n| truncate_dbg(n, 24))
                .unwrap_or_else(|| "<none>".into()),
            format!("{},{}", x as i64, y as i64),
            e.name_source.unwrap_or("<none>")
        );
    }
}

fn truncate_dbg(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max).collect()
}

pub fn run(delay_secs: u64) {
    if !permissions::require_accessibility() {
        std::process::exit(1);
    }

    focus_countdown(delay_secs);

    // Phase 1: fast, on-screen-only. This is what a real HINT activation would
    // paint immediately on a newly-focused window.
    let visible = match ax::walk_visible() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("\nR1 verdict: FAIL — {e}");
            std::process::exit(1);
        }
    };
    let pid = visible.pid;
    let deferred = visible.deferred;
    report(&visible, "PHASE 1 — visible pass (interact now)", false);
    println!("\n  {deferred} subtree(s) deferred to the background deepening pass.\n");

    if deferred == 0 && !visible.truncated {
        println!("(nothing left to deepen — the visible pass covered the whole tree)");
        return;
    }

    // Phase 2: keep indexing in the background. Measurement mode does NOT cancel
    // on focus loss — reading this output necessarily takes focus off the app.
    println!("--- background deepening ---");
    let rx = ax::spawn_deepen(pid, false);
    let wait = Duration::from_secs(ax::WALK_HARD_TIMEOUT_SECS + 2);
    loop {
        match rx.recv_timeout(wait) {
            Ok(ax::DeepenMsg::Progress(n)) => {
                print!("\r  indexed {n} elements…   ");
                let _ = std::io::stdout().flush();
            }
            Ok(ax::DeepenMsg::Done(full)) => {
                println!("\r  deepening done.               ");
                report(&full, "PHASE 2 — full index", true);
                return;
            }
            Ok(ax::DeepenMsg::Cancelled) => {
                println!("\r  deepening stopped — you left the window. Phase-1 numbers stand.");
                return;
            }
            Ok(ax::DeepenMsg::Err(e)) => {
                println!("\r  deepening failed: {e}");
                return;
            }
            Err(_) => {
                println!("\r  deepening timed out — AX server too slow. Phase-1 numbers stand.");
                return;
            }
        }
    }
}

/// Print the full R1/R12 report for one `Walk`.
fn report(walk: &ax::Walk, phase: &str, _is_final: bool) {
    let target = walk
        .app_name
        .clone()
        .unwrap_or_else(|| format!("pid {}", walk.pid));

    let all: &[AxElement] = &walk.elements;
    let per_el_us = if all.is_empty() {
        0
    } else {
        (walk.elapsed_ms * 1000) as usize / all.len()
    };

    println!("=== {phase} ===");
    println!("target:            {target}  (pid {})", walk.pid);
    println!(
        "walk:              {} elements, depth <= {}, {} ms ({} us/element){}",
        all.len(),
        walk.max_depth,
        walk.elapsed_ms,
        per_el_us,
        if walk.truncated {
            "  *** TRUNCATED at a safety cap — more elements exist ***"
        } else {
            ""
        }
    );
    println!(
        "AXManualAccessibility:   {}",
        ax::ax_error_str(walk.manual_ax_result)
    );
    println!(
        "AXEnhancedUserInterface: {}",
        ax::ax_error_str(walk.enhanced_ax_result)
    );
    println!(
        "window elements: {} (rest is menu bar)",
        walk.window_elements
    );

    let named_all = all.iter().filter(|e| e.name.is_some()).count();

    let actionable: Vec<&AxElement> = all.iter().filter(|e| is_actionable(&e.role)).collect();
    let named_actionable = actionable.iter().filter(|e| e.name.is_some()).count();

    println!("\nR12 — accessible-name coverage");
    println!(
        "  all elements:        {named_all:>6} / {:<6}  {:.1}%",
        all.len(),
        pct(named_all, all.len())
    );
    println!(
        "  actionable roles:    {named_actionable:>6} / {:<6}  {:.1}%",
        actionable.len(),
        pct(named_actionable, actionable.len())
    );

    // The population HINT mode actually targets: actionable AND on-screen right
    // now (has a real rectangle). Closed menu items are actionable but have no
    // frame until their menu opens, so they drop out here — as they should.
    let visible: Vec<&&AxElement> = actionable
        .iter()
        .filter(|e| matches!(e.frame, Some((_, _, w, h)) if w >= 1.0 && h >= 1.0))
        .collect();
    let named_visible = visible.iter().filter(|e| e.name.is_some()).count();
    println!(
        "  on-screen actionable:{named_visible:>6} / {:<6}  {:.1}%  <- the HINT-mode number",
        visible.len(),
        pct(named_visible, visible.len())
    );
    let deepest_actionable = actionable.iter().map(|e| e.depth).max().unwrap_or(0);
    println!("  deepest actionable element at tree depth {deepest_actionable}");

    // Container roles: reported, not gated. High unnamed counts here just mean
    // the app uses tables/outlines whose labels live on child text elements —
    // a task-2 enhancement (compose name from descendant AXStaticText), not an
    // R12 failure.
    let containers: Vec<&AxElement> = all
        .iter()
        .filter(|e| CONTAINER_ROLES.contains(&e.role.as_str()))
        .collect();
    if !containers.is_empty() {
        let named_containers = containers.iter().filter(|e| e.name.is_some()).count();
        println!(
            "  containers (rows/cells/lists): {named_containers} / {} named — not gated",
            containers.len()
        );
    }

    // How many on-screen actionable elements would get a badge painted over
    // them — the clutter number. Self-labelling controls should dominate.
    let badged = visible.iter().filter(|e| !e.name_is_visible).count();
    println!(
        "  would be badged:     {badged:>6} / {:<6}  {:.1}%  (rest are self-labelling)",
        visible.len(),
        pct(badged, visible.len())
    );

    // Where the names come from — a tree that only names via AXValue behaves
    // very differently from one with real AXTitles.
    let src_hist = histogram(all.iter().filter_map(|e| e.name_source));
    print_hist("name source (named elements):", &src_hist, 8);

    print_hist(
        "actionable roles present:",
        &histogram(actionable.iter().map(|e| e.role.as_str())),
        15,
    );
    print_hist(
        "UNNAMED actionable elements by role:",
        &histogram(
            actionable
                .iter()
                .filter(|e| e.name.is_none())
                .map(|e| e.role.as_str()),
        ),
        15,
    );
    print_hist(
        "top unnamed roles (all elements):",
        &histogram(
            all.iter()
                .filter(|e| e.name.is_none())
                .map(|e| e.role.as_str()),
        ),
        12,
    );

    // Feed the real names through kestrel-core exactly as HINT mode will, so the
    // probe also exercises the label + synthetic-code pipeline on live data.
    let sources: Vec<_> = actionable.iter().map(|e| e.to_element_sources()).collect();
    let session = HintSession::build(sources);
    let synthetic = session
        .labels
        .iter()
        .filter(|l| matches!(l.source, kestrel_core::label::LabelSource::Synthetic))
        .count();
    println!(
        "\nkestrel-core: {} actionable elements -> {} real labels, {} synthetic fallback codes",
        session.labels.len(),
        session.labels.len() - synthetic,
        synthetic
    );

    // A tree that is almost entirely menu items, or is very shallow, means we
    // got the (macOS-native) menu bar but not the app's content — the real R1
    // failure for Electron apps, which looks like a "pass" on raw element count.
    let menu_roles = all
        .iter()
        .filter(|e| {
            matches!(
                e.role.as_str(),
                "AXMenuItem" | "AXMenuBarItem" | "AXMenu" | "AXMenuBar"
            )
        })
        .count();
    let menu_fraction = pct(menu_roles, all.len());
    let menu_dominated = menu_fraction >= 70.0 || walk.max_depth < 5;

    // Gate on the on-screen population; fall back to all-actionable if nothing
    // had a frame (some apps don't report geometry).
    let (coverage, coverage_basis) = if visible.is_empty() {
        (
            pct(named_actionable, actionable.len()),
            "all actionable, no geometry reported",
        )
    } else {
        (pct(named_visible, visible.len()), "on-screen actionable")
    };

    println!("\n--- verdicts ---");
    if menu_dominated {
        println!(
            "R1 verdict: WEAK — {} elements but {:.0}% are menu chrome and depth is {}. \
             Likely the menu bar only; the app's content tree is not exposed.",
            all.len(),
            menu_fraction,
            walk.max_depth
        );
        if walk.manual_ax_result != 0 && walk.enhanced_ax_result != 0 {
            println!(
                "            Both accessibility switches were rejected (manual: {}, \
                 enhanced: {}), which is the known Electron/Chromium signature \
                 (PRD §14 R1).",
                ax::ax_error_str(walk.manual_ax_result),
                ax::ax_error_str(walk.enhanced_ax_result)
            );
        } else {
            println!(
                "            AXManualAccessibility was accepted — content may appear on a \
                 re-run once the tree finishes building, or this app is simply frontmost \
                 with only a menu (e.g. Finder on the desktop)."
            );
        }
    } else {
        println!(
            "R1 verdict: PASS — AX bridge returned a {}-element content tree.",
            all.len()
        );
    }
    let small_sample = !visible.is_empty() && visible.len() < 40;
    println!(
        "R12 verdict: {} — name coverage {:.1}% over {} ({} elem{}, PRD gate: >= 85%){}.",
        if coverage >= 85.0 {
            "PASS"
        } else {
            "BELOW GATE"
        },
        coverage,
        coverage_basis,
        if visible.is_empty() {
            actionable.len()
        } else {
            visible.len()
        },
        if small_sample {
            ", small — noisy"
        } else {
            ""
        },
        if menu_dominated {
            " [not meaningful until R1 passes]"
        } else if small_sample {
            " [phase 2 is authoritative]"
        } else {
            ""
        }
    );
}
