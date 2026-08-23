# Kestrel

Vim navigation for the whole machine. See `kestrel-prd.md` for the full product spec.

## What's built

`crates/kestrel-core` is the platform-agnostic core engine (PRD §11.1): label
namespace resolution (§6.4), `/` search grammar (§6.6), the mode FSM (§7.1),
confidence-gated typing inference (§7.2), the replay buffer (§7.3), layered
config (§10.1-10.2), and the App Catalog schema (§10.4). Run `cargo test` to
exercise the full suite, or `cargo run -p kestrel-core --bin demo` for a
text-mode walkthrough of the label + search pipeline (stands in for the real
HINT-mode overlay UX).

## What's not built (and why)

Native platform integration is out of scope for an autonomous coding session:

- **macOS** (AX API, `CGEventTap`, CoreGraphics overlay) — requires
  Accessibility + Input Monitoring TCC permission grants, which need a human
  clicking through a system dialog.
- **Windows** (UIA + `CacheRequest`, `WH_KEYBOARD_LL`, Direct2D overlay,
  UIAccess elevation) — requires a Windows machine and code-signing
  credentials for the UIAccess manifest.
- **Browser extension** — requires publishing/loading into a real browser
  profile.
- **Layer 2 OCR** — requires on-device OCR model integration and real
  screen captures to validate against (the PRD's own M0 spike, §15).
- Code signing, notarization, and any enterprise/security whitepaper work
  (§11.6, §14 R7) — requires real credentials and a security review process.

See `MILESTONES.md` for the running status of every PRD phase.
