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
    let arg = std::env::args().nth(1);
    match arg.as_deref() {
        Some("probe") => probe::run(),
        Some("-h") | Some("--help") => help(),
        None => banner(),
        Some(other) => {
            eprintln!("kestrel-macos: unknown command {other:?}\n");
            help();
            std::process::exit(2);
        }
    }
}

#[cfg(target_os = "macos")]
fn help() {
    println!(
        "kestrel-macos {}\n\n\
         USAGE:\n  \
         kestrel-macos            print status\n  \
         kestrel-macos probe      enumerate the frontmost app's UI and report\n  \
         \
         name coverage (R12) + whether the AX bridge is live (R1)\n\n\
         `probe` needs Accessibility permission. On first run macOS prompts;\n\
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
