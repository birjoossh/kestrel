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

/// Roles a user actually targets — the population R12 cares about. A `Group`
/// with no name is noise; a `Button` with no name is a coverage failure.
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
    "AXSegmentedControl",
    "AXToolbarButton",
    "AXCell",
    "AXRow",
];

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
        println!("  {:<26} {:>5}", format!("… {} more roles", rows.len() - limit), rest);
    }
}

pub fn run(delay_secs: u64) {
    if !permissions::require_accessibility() {
        std::process::exit(1);
    }

    focus_countdown(delay_secs);

    let walk = match ax::walk_frontmost() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("\nR1 verdict: FAIL — {e}");
            std::process::exit(1);
        }
    };

    let target = walk
        .app_name
        .clone()
        .unwrap_or_else(|| format!("pid {}", walk.pid));

    println!("kestrel-macos probe — R1/R12 measurement\n");
    println!("target:            {target}  (pid {})", walk.pid);
    println!(
        "walk:              {} elements, depth <= {}, {} ms{}",
        walk.elements.len(),
        walk.max_depth,
        walk.elapsed_ms,
        if walk.truncated { " (TRUNCATED at safety cap)" } else { "" }
    );

    let all: &[AxElement] = &walk.elements;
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

    // A name with no on-screen rectangle can't carry a hint. This is the number
    // that actually bounds HINT-mode coverage.
    let hintable = actionable
        .iter()
        .filter(|e| e.name.is_some())
        .filter(|e| matches!(e.frame, Some((_, _, w, h)) if w >= 1.0 && h >= 1.0))
        .count();
    println!(
        "  named + has frame:   {hintable:>6} / {:<6}  {:.1}%  (hintable)",
        actionable.len(),
        pct(hintable, actionable.len())
    );
    let deepest_actionable = actionable.iter().map(|e| e.depth).max().unwrap_or(0);
    println!("  deepest actionable element at tree depth {deepest_actionable}");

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
        &histogram(all.iter().filter(|e| e.name.is_none()).map(|e| e.role.as_str())),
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

    let coverage = pct(named_actionable, actionable.len());
    println!("\nR1 verdict: PASS — AX bridge returned a {}-element tree.", all.len());
    println!(
        "R12 verdict: {} — actionable-name coverage {:.1}% (PRD gate: >= 85%).",
        if coverage >= 85.0 { "PASS" } else { "BELOW GATE" },
        coverage
    );
}
