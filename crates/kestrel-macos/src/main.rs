//! `kestrel-macos` — the macOS integration binary (Milestone 1.5).
//!
//! Task 1 (this commit) is the scaffold only: a workspace member that links
//! `kestrel-core` and builds on macOS. The real loop — global hotkey → AX
//! enumeration → hint overlay → synthetic click — lands in tasks 2–8. See
//! `MILESTONES.md` § "Milestone 1.5".

fn main() {
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!(
            "kestrel-macos is a macOS-only binary; nothing to do on this platform."
        );
        std::process::exit(0);
    }

    #[cfg(target_os = "macos")]
    run();
}

#[cfg(target_os = "macos")]
fn run() {
    use kestrel_core::mode::ModeMachine;

    // Proves the kestrel-core dependency compiles and links. The FSM that will
    // drive mode transitions once input capture exists (task 5).
    let fsm = ModeMachine::new();

    println!("kestrel-macos {} — scaffold", env!("CARGO_PKG_VERSION"));
    println!("core engine linked; starting mode: {:?}", fsm.current());
    println!();
    println!("Not yet implemented (Milestone 1.5, tasks 2–8):");
    println!("  2. AX element enumeration of the frontmost app");
    println!("  3. global activation hotkey (⌥Space) + panic key");
    println!("  4. hint overlay window");
    println!("  5. input loop wired to kestrel-core");
    println!("  6. synthetic click dispatch");
    println!("  7. permission bootstrap + Secure Input Mode detection");
    println!("  8. --probe mode for R1/R12 measurements");
}
