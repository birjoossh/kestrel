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

## Milestone 1.5 — macOS integration bring-up (`crates/kestrel-macos`) — NEXT

Plan: no standalone plan doc — tasks tracked in the table below.
Scope: the smallest real macOS app that closes the loop — global hotkey → enumerate the frontmost app's UI via the AX API → hint overlay → typed label / `/` search routed through `kestrel-core` → synthetic click. This is the vehicle for the PRD §15 M0 spikes (R1 Electron probe, R12 name coverage) and the foundation for the M1 alpha.

**Ruling R-SCOPE-2 (amends R-SCOPE-1):** *writing* the macOS integration code is in scope for autonomous work. *Running and verifying* it is not — it requires a human to grant Accessibility + Input Monitoring TCC permissions and to exercise it against real installed apps. Tasks below are split accordingly.

Impl language: Rust-only. AX + CoreFoundation via `accessibility-sys` 0.2 + `core-foundation` 0.10 (raw FFI, RAII-wrapped). No Swift helper needed so far.

**Ruling R-SCOPE-3 (CEO, 2026-08-30):** Kestrel hints the focused application only — its window content plus its own menu bar. System UI that lives in other processes (the Dock, the right-hand menu-bar extras in `Control Center` / `SystemUIServer`) is deliberately **out of scope**: macOS already provides keyboard navigation for it (`⌃F3` Dock, `⌃F8` menu extras), so hinting it would duplicate a working path and add three extra process walks to every activation. Implemented in `da100aa`, reverted immediately after review.

| Task | Status | Notes |
|---|---|---|
| 1. Scaffold `crates/kestrel-macos` bin crate; add workspace member; depend on `kestrel-core` | done | builds/runs/clippy-clean on macOS; non-macOS build degrades to a stub `main` |
| 2. AX enumeration — walk the frontmost app's element tree, emit `Vec<ElementSources>` + screen bounds per element | done | `src/ax.rs`: RAII `AxElem` guard, per-message timeout, worker-thread hard timeout, name priority AXTitle > AXDescription > AXValue > AXHelp mirroring `kestrel-core::label` |
| 2b. Two-phase enumeration (PRD §11.7) | done | `walk_visible()` — fast on-screen-only pass (depth 16, frame-pruned against the focused window, ~1.5 s cap) the user acts on immediately; `spawn_deepen(pid)` — background thread that finishes the full tree, streams `Progress`, and **self-cancels the moment `pid` stops being frontmost** so we never index a window the user left |
| 3. Global activation hotkey (⌥Space, **toggle**) + panic key via `CGEventTap` | done | `src/hotkey.rs`: session event tap on a `CFRunLoop`, `kestrel-macos run`. Ambient = pure pass-through; ⌥Space toggles hints on/off and swallows only while HINT is live; a click keeps the session open and re-enumerates after a 350 ms settle, so several actions run per activation; ⌥Z panic toggles SUSPENDED; ⌘/^ chords always released back to the app. Re-arms on `TapDisabledByTimeout`. Known limitation: enumeration runs in the callback (22–95 ms measured) — moves off-thread with task 4 |
| 4. Hint overlay — borderless non-activating `NSWindow`, draw labels at element bounds | done — needs visual QA | `src/overlay.rs` via `objc2`/`objc2-app-kit`: transparent borderless window at level 25, `ignoresMouseEvents`, joins all Spaces; badges only for elements the user cannot already read — an icon-only control (name from `AXDescription`/`AXHelp`) or an unnamed one (synthetic code). Self-labelling controls (`AXTitle`/`AXValue`) stay fully searchable but are not painted over, per PRD §6.4: the visible label *is* the label. The current search match is always drawn, highlighted, so the user can see where the click will land. Non-matching hints dim in place so positions stay stable. A bottom-centre **status panel** shows the live query (mode sigil · query on the left, `position⁄total` · target on the right), built on AppKit's HUD material with semantic colours throughout, so it follows the user's appearance and accent settings. Badges are small system-chrome chips (`windowBackgroundColor` + `separatorColor` hairline); only the committed match takes `controlAccentColor`, the system-wide convention for "selected". **Implicit labels:** an element whose text is already on screen gets no badge; it stays searchable, it is just not painted over. Visibility is decided from *evidence* — readable text inside the element that says the same thing, a role that draws its own title, or a box wide enough to print the name — never from which AX attribute supplied it. Attribute-based inference got both directions wrong at once: Electron routes invisible tooltips through `AXTitle` (VS Code's 44px activity-bar icons), while `AXDescription` is often exactly the text on a status-bar item. Cross-thread `show`/`hide` marshal to the main queue via `dispatch_async_f`; the window never leaves the main thread and lives in a thread-local, so there is no lock. `run` now hands the main thread to `NSApplication` (Accessory policy — no Dock icon), which drives the same run loop the event tap uses. 3 coordinate-flip tests |
| 5. Input loop — typed label / `/` query routed through `kestrel-core` `HintSession` + `ModeMachine` | done | `src/controller.rs`: `Controller` takes `Target`s + keystrokes → `Action` (Redraw / Activate{label,frame} / Dismiss). Label entry, `/` search, Tab/⇧Tab match navigation, Esc/backspace layering, timeout. No macOS APIs, so it is unit-testable off-device |
| 6. Action dispatch — synthetic click via `CGEventPost` at the chosen element's point | done | `src/dispatch.rs`: `click_at` / `click_frame` via raw CoreGraphics FFI, RAII `Event` guard. `kestrel-macos click <x> <y>` manual harness. Landing-a-click verification is task 9 |
| 7. Permission bootstrap + Secure Input Mode detection + clear "not granted / suspended" messaging (PRD §11.2, §11.6) | done | `src/permissions.rs`: `AXIsProcessTrustedWithOptions` (prompts), `IsSecureEventInputEnabled` via Carbon; `probe` gates on it and exits 1 with guidance — verified on-device |
| 8. R1/R12 instrumentation — `probe` subcommand dumping element count, name coverage %, role histograms | done | `src/probe.rs`: overall + actionable-role coverage, "named + has frame" (hintable) count, name-source histogram, unnamed-role breakdown, R1/R12 verdicts vs the 85% gate |
| 9. **Human bring-up:** `cargo run -p kestrel-macos probe`, grant Accessibility, run against the top-30 dev apps, report failures | blocked — requires human + real apps | gate: R12 actionable-name coverage ≥85%; R1 = does VS Code/Slack return a tree at all. Permission gate confirmed working (exits 1, prints instructions) |

Exit: a human can hotkey-activate, see hints over a native app, type a label, and land a click — plus R1/R12 measurements captured for the M0 go/no-go. **All eight build tasks are done; what remains is task 9, the human bring-up.**

**Progress 2026-08-30:** tasks 1, 2, 5, 6, 7, 8 done and merged to `main` (8 commits). Everything builds, clippy-clean, 57 core + 9 controller tests pass. Probe run on-device by the CEO — permission granted, `AXFocusedApplication`-missing bug found and fixed with a CoreGraphics window-list fallback, and `AXManualAccessibility` enable added.

**First real R1/R12 data — VS Code (Electron), this machine:**
- Without `AXManualAccessibility`: 539 elements, depth 8 — menu bar only (would have read as a false R1 pass; the new heuristic now flags it "WEAK").
- With `AXManualAccessibility` (returns `success`): **2173 elements, depth 37.**
- **R1: PASS** — the Electron content tree *is* reachable once the private attribute is set. The PRD's headline risk (§14 R1) survives, at least for VS Code.
- **R12: PASS** — 98.5% name coverage over on-screen actionable elements (262/266). Name sources well spread (AXTitle 444 / AXDescription 407 / AXValue 350).

**Second data point — Mail.app (native AppKit):**
- First attempt: 1865 elements, depth 10, **hit the 12s walk cap** — ~6,500 µs/element vs VS Code's ~100 µs/element. Mail's AX server is ~60× slower per cross-process call.
- After two-phase + off-screen pruning + `AXVisibleRows`: **288 elements in 95 ms**, `AXRow` down from 2318 → 41, and the pass now reaches real controls (39 buttons, 11 text fields, menu bar). **R12: PASS at 86.2%** (50/58 on-screen actionable).
- **Root cause, finding L-2:** Mail publishes its whole message list (~2300 `AXRow`) as children in tree order. A naive walk spends its entire budget on virtualised, off-screen rows. Two mitigations shipped: prune by frame-vs-window intersection *before* recording, and prefer `AXVisibleRows`/`AXVisibleChildren` when a container exposes them. **This generalises** — any table/outline-heavy native app (Finder, Xcode, Numbers) would have hit it.
- **M0 latency finding L-1:** naive one-attribute-at-a-time enumeration is unusable for slow-AX apps. Two mitigations: (a) **two-phase enumeration — DONE** (task 2b): a newly-focused window is interactive in ~20 ms for VS Code / ≤1.5 s worst case, with the full index built in the background. (b) still worth doing: batch per-element reads with `AXUIElementCopyMultipleAttributeValues` (the AX equivalent of Windows `CacheRequest`, PRD §11.3) to speed the background pass ~5–8×.
- R12 as first measured (13%) was a metric artifact — `AXRow`/`AXCell` (460 of 494 "actionable") counted as unnamed controls. Fixed: container roles are now reported separately, not gated. Re-probe pending.

**Probe hardening done this session:** worker-thread walk with a 20s hard timeout + 12s soft wall-clock deadline (a wedged AX call can no longer hang the probe); 5× retry on frontmost-app resolution; `AXRow`/`AXCell`/`AXList` moved out of the R12 gate population; per-element µs reported; `AXManualAccessibility` wording no longer says "Electron" for native apps.

Remaining autonomous-buildable work: **L-1 batching** (above), **task 3** (hotkey — needs a `CFRunLoop`), **task 4** (overlay `NSWindow` — needs `objc2` + visual QA).

**R1/R12 scoreboard so far** (phase-1 / on-screen-actionable coverage):

| App | Kind | Phase 1 | R1 | R12 |
|---|---|---|---|---|
| VS Code | Electron | 150 elem, 22 ms | PASS (needs `AXManualAccessibility`) | PASS 97.6% (phase 2) |
| Mail | native AppKit | 288 elem, 95 ms | PASS | PASS 86.2% |

**Next human step:** probe Slack, Chrome, Xcode, Finder, a JetBrains IDE, Terminal. Each: focus the app, `./target/debug/kestrel-macos probe`, paste the `walk:` / `AXManualAccessibility:` / `--- verdicts ---` lines. Flag any `*** TRUNCATED ***` (latency) or `R1 verdict: WEAK` (tree not exposed). Note: probe's background deepening no longer cancels on focus loss (you have to look at the terminal to read it); the real HINT flow passes `cancel_on_focus_loss: true`.

## Milestone 0 — Spikes (PRD §15 M0) — BLOCKED (requires hardware/human)

Real enumeration-latency measurement, Electron accessibility probe (R1), name-coverage measurement across top-30 developer apps (R12), OCR/VDI parity test against real Citrix sessions (R11). All require real devices, real installed apps, and in R1's case a human granting macOS Accessibility/Input Monitoring TCC permissions. Not attempted.

## Milestone 2 — macOS alpha (PRD §15 M1) — BLOCKED (requires hardware/human)

Builds on Milestone 1.5. Layer 1 AX integration hardened, pre-warmed index, sparse reveal, content/chrome filter, action keys, coordinate fallback, browser extension, TOML config wired to real keybindings, 20 internal users. Requires a Mac with Accessibility/Input Monitoring permissions granted by a human, real app testing, and user recruitment. Not attempted.

## Milestone 3 — macOS coverage (PRD §15 M2) — BLOCKED (requires hardware/human)

Layer 2 OCR, App Catalog v1, window management, GUI config editor, >90% mouse-touch reduction gate on a real user cohort. Not attempted.

## Milestone 4 — Windows parity (PRD §15 M3) — BLOCKED (requires hardware)

UIA cached index, UIAccess elevation (requires code signing + install to a protected directory), Direct2D overlay. Requires a Windows machine and signing credentials. Not attempted.

## Milestone 5 — Enterprise (PRD §15 M4) — BLOCKED (requires business process)

Security whitepaper, MDM deployment, policy controls, VDI guest agent, first pilot deployment. Requires a security review process and an enterprise pilot customer. Not attempted.

---

*Last updated: 2026-08-30 — Milestone 1 complete; Milestone 1.5 (`kestrel-macos` bring-up) added as NEXT, with ruling R-SCOPE-2 splitting code-writing (in scope) from device verification (human-gated).*
