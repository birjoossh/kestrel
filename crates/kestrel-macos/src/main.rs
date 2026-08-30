//! `kestrel-macos` — the macOS integration binary (Milestone 1.5).
//!
//! Implemented so far:
//!   - task 2: AX element enumeration of the frontmost app (`ax` module)
//!   - task 7: Accessibility-trust check + Secure Input Mode detection
//!     (`permissions` module)
//!   - task 8: `probe` subcommand producing the R1/R12 measurements
//!
//! Not yet implemented (Milestone 1.5, tasks 3–6): global activation hotkey,
//! hint overlay window, input loop wired to `kestrel-core`, synthetic click
//! dispatch. See `MILESTONES.md` § "Milestone 1.5".

#[cfg(target_os = "macos")]
mod ax;
#[cfg(target_os = "macos")]
mod controller;
#[cfg(target_os = "macos")]
mod dispatch;
#[cfg(target_os = "macos")]
mod hotkey;
#[cfg(target_os = "macos")]
mod permissions;
#[cfg(target_os = "macos")]
mod probe;

fn main() {
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("kestrel-macos is a macOS-only binary; nothing to do on this platform.");
        std::process::exit(0);
    }

    #[cfg(target_os = "macos")]
    macos_main();
}

#[cfg(target_os = "macos")]
fn macos_main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("probe") => {
            let delay = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(3);
            probe::run(delay);
        }
        Some("run") => {
            if let Err(e) = hotkey::run() {
                eprintln!("kestrel-macos: {e}");
                std::process::exit(1);
            }
        }
        Some("click") => cmd_click(&args[1..]),
        Some("-h") | Some("--help") => help(),
        None => banner(),
        Some(other) => {
            eprintln!("kestrel-macos: unknown command {other:?}\n");
            help();
            std::process::exit(2);
        }
    }
}

/// `kestrel-macos click <x> <y>` — post a synthetic left-click at a screen
/// point. A manual harness for task 6 until the overlay (task 4) drives it.
#[cfg(target_os = "macos")]
fn cmd_click(rest: &[String]) {
    let (x, y) = match (rest.first().and_then(|s| s.parse().ok()), rest.get(1).and_then(|s| s.parse().ok())) {
        (Some(x), Some(y)) => (x, y),
        _ => {
            eprintln!("usage: kestrel-macos click <x> <y>");
            std::process::exit(2);
        }
    };
    if !permissions::require_accessibility() {
        std::process::exit(1);
    }
    match dispatch::click_at(x, y) {
        Ok(()) => println!("posted left-click at ({x}, {y})"),
        Err(e) => {
            eprintln!("click failed: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(target_os = "macos")]
fn help() {
    println!(
        "kestrel-macos {}\n\n\
         USAGE:\n  \
         kestrel-macos               print status\n  \
         kestrel-macos run           listen for the ⌥Space hint hotkey (^C quits)\n  \
         kestrel-macos probe [secs]  after an [secs]-second countdown (default 3,\n                             \
         time to focus the target app), enumerate the\n                             \
         frontmost app and report name coverage (R12) +\n                             \
         whether the AX bridge is live (R1)\n  \
         kestrel-macos click <x> <y> post a synthetic left-click at a screen point\n\n\
         All commands need Accessibility permission. On first run macOS prompts;\n\
         grant it in System Settings > Privacy & Security > Accessibility, then\n\
         re-run.",
        env!("CARGO_PKG_VERSION")
    );
}

#[cfg(target_os = "macos")]
fn banner() {
    use kestrel_core::mode::ModeMachine;

    let fsm = ModeMachine::new();
    println!("kestrel-macos {} — scaffold", env!("CARGO_PKG_VERSION"));
    println!("core engine linked; starting mode: {:?}", fsm.current());
    println!();
    println!("Run `kestrel-macos probe` for the R1/R12 measurement.");
    println!("Run `kestrel-macos --help` for usage.");
    println!();
    println!("Not yet implemented (Milestone 1.5, tasks 3–6):");
    println!("  3. global activation hotkey (⌥Space) + panic key");
    println!("  4. hint overlay window");
    println!("  5. input loop wired to kestrel-core");
    println!("  6. synthetic click dispatch");
}
