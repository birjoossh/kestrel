# Kestrel — Milestone Tracker

Cross-session status for `kestrel-prd.md` (PRD v0.3). Updated after every completed task so a fresh session can pick up exactly where the last one left off. See `docs/superpowers/plans/` for the implementation plan(s) driving each milestone.

## Milestone 1 — Core Engine (Rust) — IN PROGRESS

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
| Final whole-branch review | in progress | |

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

*Last updated: 2026-08-23, before Task 1 dispatch.*
