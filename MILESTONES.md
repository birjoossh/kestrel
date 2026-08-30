# Kestrel — Milestone Tracker

Cross-session status for `kestrel-prd.md` (PRD v0.3). Updated after every completed task so a fresh session can pick up exactly where the last one left off. See `docs/superpowers/plans/` for the implementation plan(s) driving each milestone.

## Milestone 1 — Core Engine (Rust) — COMPLETE

Plan: `docs/superpowers/plans/2026-08-23-kestrel-core-engine.md`
Scope: the platform-agnostic parts of PRD §11.1 ("Core engine (Rust)") — label namespace (§6.4), `/` search grammar (§6.6), mode FSM (§7.1), confidence-gated inference (§7.2), replay buffer (§7.3), layered config (§10.1-10.2), App Catalog schema (§10.4), and an engine+demo tying label+search together (§6.3, §8 W1-W4).

**Ruling R-SCOPE-1:** native platform integration (macOS AX/CGEventTap, Windows UIA/WH_KEYBOARD_LL, browser extension, Layer-2 OCR, GPU overlay, TCC permission flows, code signing/notarization) is out of scope for autonomous execution — it requires physical hardware, device permission grants, and signing credentials. See "Blocked" section below.

| Task | Status | Commits |
|---|---|---|
| 1. Workspace scaffold + label namespace | done | 281a737..67988fa |
| 2. `/` search grammar | done | 60a11d9..bcaf974 |
| 3. Mode FSM | done (1 fix round) | 82b1d31..a373544 |
| 4. Confidence-gated inference | done | 91f2baf..6154d03 |
| 5. Replay buffer | done | b794828..14c0e0f |
| 6. Layered config | done | efd17c5..52fb08b |
| 7. App Catalog schema | done | f714c06..da96e15 |
| 8. Engine integration + demo | done | fba10e9..71d9998 |
| Final whole-branch review | done | d78ee8b |

**Milestone 1 delivered on branch `worktree-kestrel-core-engine`** (base `1d4035a`). `crates/kestrel-core`: 9 modules, 57 tests passing, `cargo build`/`cargo clippy --all-targets` clean. Run `cargo run -p kestrel-core --bin demo` for the label+search walkthrough.

Final review outcome: no correctness blockers. Fixed one latent mode-FSM edge case — a panic-key toggle while in VISUAL could let a subsequent `Esc` restore into `SUSPENDED` (commit `d78ee8b`, with regression test). Non-blocking observations recorded for the next session:

- **R-OBS-1:** the mode FSM overloads a single `previous` slot for both VISUAL's return target and the panic-key restore target. The `d78ee8b` fix guards the worst outcome; a cleaner design tracks the two separately.
- **R-OBS-2:** error types are inconsistent across modules (`config` uses `ConfigError`, `catalog::parse_catalog` returns `String`, `mode` uses `ModeError`). Unify before the surface grows.
- **R-OBS-3:** `config::window_matches` recompiles each `title_regex` on every call and silently ignores an invalid pattern. Pre-compile at parse time and surface a `ConfigError` for bad regex.
- **R-OBS-4:** no `rustfmt.toml` and no CI. The codebase is written in a deliberately compact style that `cargo fmt` would rewrite wholesale; lock the intended style in a `rustfmt.toml` and add a `fmt --check` + `clippy` + `test` CI gate.
- **R-OBS-5:** `ReplayBuffer` has no capacity bound — only time-window eviction. Fine for a 2 s keystroke window in practice; add a hard cap if the window ever becomes configurable.

## Milestone 0 — Spikes (PRD §15 M0) — BLOCKED (requires hardware/human)

Real enumeration-latency measurement, Electron accessibility probe (R1), name-coverage measurement across top-30 developer apps (R12), OCR/VDI parity test against real Citrix sessions (R11). All require real devices, real installed apps, and in R1's case a human granting macOS Accessibility/Input Monitoring TCC permissions. Not attempted.

## Milestone 2 — macOS alpha (PRD §15 M1) — BLOCKED (requires hardware/human)

Layer 1 AX integration, pre-warmed index, overlay rendering, browser extension, TOML config wired to real keybindings, 20 internal users. Requires a Mac with Accessibility/Input Monitoring permissions granted by a human, real app testing, and user recruitment. Not attempted.

## Milestone 3 — macOS coverage (PRD §15 M2) — BLOCKED (requires hardware/human)

Layer 2 OCR, App Catalog v1, window management, GUI config editor, >90% mouse-touch reduction gate on a real user cohort. Not attempted.

## Milestone 4 — Windows parity (PRD §15 M3) — BLOCKED (requires hardware)

UIA cached index, UIAccess elevation (requires code signing + install to a protected directory), Direct2D overlay. Requires a Windows machine and signing credentials. Not attempted.

## Milestone 5 — Enterprise (PRD §15 M4) — BLOCKED (requires business process)

Security whitepaper, MDM deployment, policy controls, VDI guest agent, first pilot deployment. Requires a security review process and an enterprise pilot customer. Not attempted.

---

*Last updated: 2026-08-30 — Milestone 1 complete, final whole-branch review done.*
