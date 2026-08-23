# PRD — Kestrel: Vim Navigation for the Whole Machine

> **Status:** Draft v0.3 — for review
> **Owner:** Brij
> **Last updated:** 19 Aug 2026
> **Supersedes:** v0.2
>
> **Changes in v0.3:** organising principle restated as vim navigation extended to everything the user can see and do (§1). Unified label namespace — the accessible name *is* the label, synthesised only where absent (§6.4). Sparse reveal: only surface what isn't already visible (§6.5). `/` search with `n`/`N`/counts as the primary designation path (§6.6). **P2 (non-developer professional) dropped from v1** (§4). Muscle-memory engineering removed entirely — stability is now free. Metrics, risks, and phasing follow.
>
> `[DECIDE]` = needs your call. `[ASSUMPTION]` = my placeholder. Open questions in §16.

---

## 1. TL;DR

**Kestrel extends vim navigation to everything the user can see and do on their machine.**

Not a mouse emulator with vim-flavoured keys. One mental model — search, motions, counts, operators — applied uniformly to buttons, links, menus, window chrome, text, and canvases. Every incumbent ships a patchwork of mode-per-surface; this ships one grammar.

The bar is **equal or better than a mouse, on every surface**. The mouse is an all-or-nothing competitor: one surface where we're worse and it stays on the desk, and once it's on the desk it gets used for everything. So:

- **Coverage is the constraint.** Electron apps, VDI/Citrix, Java/Qt legacy, canvases — all must work. A gap is a product failure, not a backlog item.
- **Speed is the objective.** Better on semantic surfaces (most of the day). Equal on coordinate surfaces, and we say so rather than overclaiming.

Four design commitments:

1. **One label namespace.** An element's label *is* its accessible name. We synthesise only where no name exists. Labels are therefore perfectly stable and genuinely memorable — "Send" is always "Send" — with zero engineering spent on stability (§6.4).
2. **Sparse reveal.** The hotkey surfaces only what isn't already on screen: icon-only buttons, unlabelled controls, OCR-derived targets. Elements whose text is already visible get no chip. This makes hidden accessible names into visible affordances without occluding the screen (§6.5).
3. **`/` is the primary designation path**, with `n`, `N`, and counts behaving exactly as in vim (§6.6).
4. **Identify, navigate, act are separate stages** with separate failure modes and separate budgets (§2.1, §11.7).

---

## 2. Problem Statement

### 2.1 Three stages, not one

A mouse points and clicks. Reproducing that on a keyboard is three independent problems:

| Stage | Question | Failure mode | Hard part |
|---|---|---|---|
| **1. Identify** | What here is actionable? | Missing elements → user reaches for the mouse | Coverage; different source of truth per surface |
| **2. Navigate** | Which one? | Slow designation → we lose on time | Keystroke economy; cold-start visual search |
| **3. Act** | What do I do to it? | Wrong action | Cheap expression of left/right, single/double/triple |

They're independent, and incumbents are strong in one and weak in the others. Sequential focus traversal identifies perfectly and navigates in O(n). Grid mode navigates instantly and identifies nothing. Because the stages are collapsed in their architecture, the weakness is unfixable without a rewrite.

### 2.2 Two classes of target

- **Content** — links, form fields, table cells, list items, document elements. Source: DOM or document model. Dense (50–300+/screen), volatile, usually carries visible text.
- **Chrome** — window controls, toolbars, tabs, menus, Dock, tray. Source: OS accessibility tree. Sparse (10–40/screen), stable across sessions, **often icon-only with no visible text**.

This split does real work. It's a 5–10x candidate reduction for one keystroke, it separates DOM-sourced from tree-sourced identification, and — critically for §6.5 — chrome is where reveal earns its keep, because chrome is where the names are hidden.

### 2.3 What's broken today

| Failure | Manifestation | Stage |
|---|---|---|
| Pointer-emulation latency | Mouse Keys ramps a cursor across 4K over seconds | 2 |
| On-demand enumeration | Hunt-and-Peck measured ~2000 ms to enumerate hints in a Visual Studio window; ~600 ms after moving from managed .NET to native COM UIA | 1 |
| Undifferentiated hint dumps | 200 chips occluding the text the user needs to read | 2 |
| Unstable synthetic labels | Assigned by traversal order; one new element reshuffles everything | 2 |
| **Hidden accessible names** | Icon-only buttons *have* names in the tree ("Bold", "Archive") that no tool ever surfaces | 1 |
| Coverage cliffs | Electron exposes no tree by default; elevated Windows processes reject non-elevated input; VDI is an opaque bitmap | 1 |
| Mode ambiguity | Can't reliably distinguish reading from typing | 3 |
| Config trivial or hostile | OS built-ins offer nothing; AHK/Hammerspoon require you to build the product | — |

---

## 3. Competitive Landscape

### 3.1 Element targeting

| Tool | Platform | Strength | Weakness |
|---|---|---|---|
| **Homerow** (successor to Vimac) | macOS | Polished AX hints, fast on native apps | macOS only; unstable synthetic labels; weak on Electron/web; no coordinate fallback |
| **Shortcat** | macOS | Type the element *name* to filter, Return to click | **Closest to our model.** No reveal, no vim grammar, no synthetic fallback, macOS only |
| **Wooshy** | macOS | Menu bar, Dock, status bar coverage | macOS only |
| **Hunt-and-Peck** | Windows | Right idea, UIA hints | Enumeration latency; narrow pattern support; unmaintained |
| **win-vind** | Windows | Most complete modal model; real `autocmd` conditional config; single binary | Windows only; can't drive elevated windows without admin; steep ramp |
| **Vimium / Tridactyl** | Browser only | DOM is a real tree — fast and reliable | Sandbox only; the model everyone wants extended OS-wide |

### 3.2 Pointer emulation

**warpd** (Linux/macOS) is the cleanest modal design in the category: hint, grid (recursive `uijk` quadrants — keys physically laid out as the quadrants they select), normal (`hjkl` + `m`/`,`/`.`). Purely geometric. Documented breakages on macOS secure-input mode and cursor hiding. **keynav/KeyNavish** do recursive bisection. **Mousio, Neru, mouseless** — macOS, varying polish. **OS built-ins** are the baseline being escaped; sequential traversal is O(n) where hints are O(1).

### 3.3 Text modality

**kindaVim** (macOS) delivers real vim normal/visual/operators/text-objects in system text fields, and publicly documents the central difficulty: apps that implement accessibility, apps that don't, apps that claim to and return wrong data, apps with bugs — mitigated by a maintained per-app catalog. **SketchyVim** documents the same: fields must conform to AX text standards or nothing can be done; blacklist the rest.

### 3.4 Adjacent

**Talon Voice**, **Hammerspoon**, **AutoHotkey**, **Karabiner-Elements**, **Keyboard Maestro** — construction kits, not products. Validate demand, supply prior art, require the user to be the designer.

### 3.5 The whitespace

1. **No one surfaces hidden accessible names.** Every tool has the data and throws it away, overwriting real names with synthetic codes.
2. **No one uses the accessible name as the label.** Universal synthetic codes → unstable, unmemorable, and engineering effort spent making them less bad.
3. **No one ships one grammar.** Vim-flavoured keys, yes; a uniform search/motion/count/operator model across all surfaces, no.
4. **No one separates identify/navigate/act.**
5. **No one treats coverage as a hard constraint** — gaps are known issues rather than the thing that decides whether the product works.
6. **No cross-platform product** with one mental model and portable config.

---

## 4. Users

**P1 — The Developer. Sole v1 target.**

Vim/Neovim native. Terminal, editor, browser, chat. Already fluent in `/`, `n`, `N`, counts, operators — which means the entire navigation model requires **zero new learning**, only new application of what they know. Has tried and dropped 2–3 tools in this space over latency or mode errors. Will pay, will evangelise, will contribute to the App Catalog.

*Success = the mouse stays in the drawer for a full working day.*

**P2 (Keyboard-Curious Professional) — dropped from v1.** v0.2 tried to serve an analyst/PM/trader persona alongside P1. A design built on `/`, `n`, `3n`, and operators cannot serve someone who doesn't know vim, and pretending otherwise produces a diluted default keymap and a two-profile onboarding that complicates everything downstream. Dropping P2 resolves v0.2's Q3 and simplifies Q1 (§16).

**P3 (Accessibility) — beneficiary, not a design constraint.** Developers with RSI are squarely in P1 and well served. But P3 is no longer a v1 design target, which changes one thing concretely: **timing-based click escalation (§6.8) is no longer blocked on tremor accessibility.** R10 drops from Medium to Low. The count-prefix alternative stays available as config, not as a shipped profile.

**Jobs:** activate a visible element · reach a non-visible one · place the caret and manipulate text · operate on a surface with no semantic elements · move between windows/workspaces/monitors · make it mine without writing a program.

---

## 5. Principles

1. **Coverage is the constraint; speed is the objective.** Both are gates, neither tradeable.
2. **Equal or better, everywhere.** Better on semantic surfaces. Equal on coordinate surfaces, stated honestly.
3. **One grammar.** If vim has an answer, use vim's answer. Novelty in the keymap is a defect.
4. **Use the app's own vocabulary.** The accessible name is the label. Invent only when the app supplies nothing.
5. **Reveal only what's hidden.** Never occlude information the user can already read.
6. **Separate the stages.** Identify, navigate, act — optimised and failing independently.
7. **Never silently swallow a keystroke.** Below the confidence threshold, pass through and signal passively.
8. **Always reversible.** One escape per mode, one-key undo for mode errors, a panic key.
9. **Degrade visibly.** Semantic → visual → geometric, with the active layer signalled.
10. **Config is data, not code.** Declarative, diffable, portable across OS.
11. **Local by default.** No screen contents, keystrokes, or element text leave the machine.

---

## 6. The Engine

### 6.1 Stage 1 — Identify

```
Layer 1  SEMANTIC   AX / UIA tree + first-party browser extension for DOM
                    → identity, role, NAME, bounds, invocable actions
                    Target: 90% of daily interactions

Layer 2  VISUAL     On-device OCR + contour detection over screen capture
                    → bounds + text, no identity, click by coordinate
                    For: VDI/Citrix/RDP, Java/Qt/legacy, custom-drawn UIs
                    MANDATORY — this is what makes the coverage claim real

Layer 3  GEOMETRIC  Recursive grid + ballistic pointer + magnetism
                    → arbitrary coordinate on any surface
                    For: canvases, maps, design tools, drag paths
```

Layers compose; one overlay can carry Layer-1 and Layer-2 candidates simultaneously, visually distinguished. **The `name` property is now load-bearing** — under §6.4 it isn't metadata, it's the primary key of the entire interaction model. Layer-1 extraction must be complete and correct on names above all other properties.

`[DECIDE]` Layer 2 scope. Recommendation: **OCR + contour detection** for v1 — text-labelled controls are the large majority, at a fraction of a trained detector's cost.

Content/chrome classification (§2.2) happens here and carries through all stages.

### 6.2 The pre-warmed index

Incumbents enumerate on hotkey press — that's the 600–2000 ms. Kestrel maintains a live index:

- Background worker indexes the focused window plus the `[ASSUMPTION]` 3 most recent.
- **Bulk property fetching.** On Windows, UIA `CacheRequest`/`FindAllBuildCache` retrieves all needed properties for all elements in one cross-process call rather than one call per property. On macOS, batched `AXUIElementCopyMultipleAttributeValues`. **Name is always in the cache request.**
- Freshness via **accessibility event subscription** (structure-changed, property-changed, focus-changed) with incremental diffs — never re-walking.
- Triggered by focus change, navigation-complete, and idle — all off the interaction path.
- **Adaptive depth**: shallow-and-wide first (visible viewport, interactive roles), deepening in background. Overlay renders from a partial index.
- **DOM settle detection** for lazy-loaded pages — re-index on mutation quiescence.

`[ASSUMPTION]` Some apps emit accessibility events poorly or not at all. Per-app strategy in the App Catalog (§10.4) selects event-driven, poll-on-idle, or enumerate-on-demand. Worst case equals current-generation behaviour — the floor, not the ceiling.

### 6.3 Stage 2 — Navigate: overview

```
⌥Space          reveal — surface labels for elements whose names are hidden
/text           search the label namespace (visible + revealed + synthetic)
  Enter         jump to first match
  n / N         next / previous match
  3n            third match forward
  <esc>         cancel
```

Then an action key (§6.8). That is the whole model.

### 6.4 One label namespace

**An element's label is its accessible name.** We synthesise a code only where no name exists.

```
priority 1   accessible name        "Send", "Archive", "Bold", "Close"
priority 2   visible text content   link text, button caption, cell contents
priority 3   OCR-derived text       Layer 2 surfaces
priority 4   synthetic code         only where 1–3 all fail
```

Consequences, all of which delete work from v0.2:

- **Stability is free and total.** The name comes from the app, not from us. No identity hashing for label persistence, no collision-resolution engineering, no frecency table, no per-user label store. v0.2 spent §6.4 and §6.5 on making synthetic codes less bad; that section is gone. (Element identity is still needed for the App Catalog and per-app rules — just not for labels.)
- **Labels are memorable in the ordinary sense.** "Send" is a word the user already knows. `fj` never was.
- **Duplicates are expected, not exceptional.** Twelve "Edit" links is normal, and vim already answers it: `/edit`, then `n`, `n`, or `3n`. This is why the search grammar isn't decoration — it's what makes a name-based namespace viable at all.

`[DECIDE]` Synthetic label alphabet for priority 4. Home-row-biased letters, prefix-free, excluding visually confusable characters — reasoning from v0.2 §6.4 stands (letters over digits: ~20 symbols covers 400 targets in two keystrokes vs. 100 for digits; letter codes generate prefix-free where variable-length digits need a terminator or timeout; the number row forfeits home position). The scope this applies to is now much smaller.

### 6.5 Sparse reveal

**`⌥Space` reveals only what isn't already visible.**

| Element | Visible text | Revealed? |
|---|---|---|
| Button captioned "Send" | yes | **no** — already readable |
| Link text "Terms of Service" | yes | **no** |
| Icon-only toolbar button, AX name "Archive" | no | **yes** — chip reads `Archive` |
| Unlabelled control with no name | no | **yes** — chip reads synthetic code |
| OCR-derived target inside a Citrix window | maybe | yes, if not confidently readable |

Why this is the right cut:

- **Occlusion is the cold-start killer.** 200 full-word chips is materially worse than 200 two-char codes, and occlusion attacks exactly the visual search the user is performing. Icon-only and unlabelled targets are typically `[ASSUMPTION]` 10–30% of elements, so reveal is sparse and the screen stays readable.
- **It converts hidden data into a visible affordance.** Icon buttons *have* names in the tree that no tool surfaces. Reveal makes them searchable *and* teaches the vocabulary. This is the single most novel behaviour in the product.
- **Reveal is a learning aid that decays.** Once the user knows the archive button is "Archive", they type `/arch` without revealing. Reveal is training wheels that come off naturally, which is the property v0.2 tried and failed to engineer via label memorisation.

**Chrome-first bias.** Chrome is where names hide (§2.2), so reveal is dominated by chrome and stays sparse even on dense content pages.

`[DECIDE]` Should `⌥Space` alone reveal, or should it be reveal-on-dwell (search starts immediately, chips appear after `[ASSUMPTION]` 150 ms if the user hesitates)? Recommendation: **dwell**, consistent with never paying for what you don't need.

### 6.6 `/` search

Deliberately identical to vim, because P1 already has it in their fingers:

| Key | Behaviour |
|---|---|
| `/text` | Incremental filter over the label namespace; matches highlight live |
| `Enter` | Jump to first match |
| `n` / `N` | Next / previous match |
| `3n` | Third match forward — counts work everywhere |
| `?text` | Search backward |
| `Esc` | Cancel, restore prior state |

**Match order is reading order** (DOM order for content, tree order for chrome), not spatial proximity. Proximity is faster on average but unpredictable, and vim users rely on `/` being deterministic. Predictability wins.

**Search origin is the focused element**, or viewport-top when nothing is focused. Not the pointer — the pointer sits wherever it was last left and is a meaningless anchor.

**Matching:** case-insensitive substring by default, with fuzzy as `[DECIDE]` config. Substring is more predictable and predictability is the point; fuzzy is friendlier on long labels.

**`/` is only available from AMBIENT and HINT**, never INSERT — `/` is a real character. The auto-suspend rule already covers vim and terminals (§10.3).

`[DECIDE]` **Direct label entry as a shortcut.** For revealed synthetic codes there's no ambiguity, so bare keystrokes could activate directly and save the `/`. I proposed this; you affirmed the `/` model without ruling on it. My read: keep `/` as the mandated single path in v1 for grammar purity, and measure direct entry in M0 (§15). If it wins materially on familiar screens, add it as opt-in — but not at the cost of two ways to do one thing on day one.

### 6.7 Cold start

Dominant cost on an unfamiliar screen is human visual search, not machine time:

| Stage | Cost | Whose |
|---|---|---|
| Index build (pre-warmed on navigation-complete) | 0 ms on the interaction path | Machine |
| Content/chrome + role filter → candidates | 5–15 ms | Machine |
| Sparse reveal paint (past dwell only) | 25–50 ms | Machine |
| Locate the target | 400–1200 ms | Human — *the mouse pays this too* |
| **Type `/` + known text** | **~350 ms** | Human — **and this is why `/` wins cold** |

The last row is the whole argument. On an unfamiliar screen the user knows the element's *text* — they're reading it right now. `/acc` requires no label lookup, no saccade to a chip, no decode. Compare v0.2's synthetic-code path: locate, saccade to chip, read code, decode, type — 400–800 ms of pure overhead over the mouse.

**Role pre-filter** stays available as a modifier on activation (content-only, chrome-only, links-only, inputs-only) — one keystroke for a 5–10x candidate reduction, which mostly matters for narrowing `n`-cycling on dense pages.

### 6.8 Stage 3 — Act

Dedicated action keys rather than modal overloading:

| Key | Action |
|---|---|
| `f` | Left click (default — the 95% case costs nothing extra) |
| `F` | Right click |
| `gf` | Middle click |
| `mf` | Move pointer only, no click |
| `d` | Anchor drag from this element |
| `v` | Enter visual/selection from this element |

**Single/double/triple click** by repeat-tap timing on the action key, retained per your call. `[ASSUMPTION]` 250 ms window, with **optimistic dispatch**: the first click fires immediately and a second tap within the window escalates where the target supports it, so single clicks never pay the detection tax. Targets that can't escalate safely (destructive actions, drag handles) are flagged in the App Catalog and the window is enforced there.

With P3 out of v1 scope, the accessibility objection to timing-based input no longer blocks this. Count-prefix (`2f`, `3f`) remains available via config for anyone who wants it — and is arguably more consistent with the one-grammar principle, which is worth revisiting post-v1.

**Drag** composes as two independent targeting operations — anchor, re-target through any layer, release. Warpd's model, and correct: cross-window and cross-monitor drag come free.

### 6.9 Coordinate fallback (Layer 3)

**Ballistic motion**, not linear ramping — velocity as a fast-onset function of key-hold duration, so a tap moves 1 px and a 200 ms hold crosses the screen. Fixes the Mouse Keys complaint outright. **Warp then refine** via recursive `uijk` grid. **Boundary flick** — `⇧`+direction jumps to the next detected UI boundary, not a fixed distance. **Magnetism** — snap to element centre near interactive bounds, suppressible, off by default in design tools. **Loupe** — magnifier with sub-grid for pixel-exact placement.

Parity, not superiority, is the honest goal here.

---

## 7. Modality

### 7.1 Modes

win-vind's decomposition is instructive: **two normal and two visual modes** — a GUI group (pointer/window) and an Editor group (caret/text) — because a GUI has two distinct operation targets. Plus **Resident mode**, an explicit off-switch for coexisting with vim itself and with games.

| Mode | Purpose | Entry | Exit |
|---|---|---|---|
| `SUSPENDED` | Fully off, passthrough | Panic key (double-tap), per-app rule, fullscreen/RDP detection | Panic key |
| `AMBIENT` | **Default.** Nothing captured except activation keys | — | — |
| `HINT` | Reveal + search active | `⌥Space` | Target acted on, `Esc`, timeout |
| `POINTER` | Layer-3 control | Leader + `p` | `Esc`, click, timeout |
| `TEXT` | Vim motions on focused field | Auto (§7.2) or explicit | `i`/`a`, focus loss |
| `INSERT` | Passthrough to field | Auto or explicit | `Esc` (or configurable `jk`) |
| `VISUAL` | Selection, text or GUI | `v` | `Esc`, operator applied |
| `WINDOW` | Window/workspace/monitor | Leader + `w` | Complete, `Esc` |
| `COMMAND` | Ex-style palette | `:` | `Enter`, `Esc` |

**`AMBIENT` default:** we capture essentially nothing by default — the opposite of win-vind, where most modes absorb all keyboard input to avoid hotkey conflicts. Absorbing everything is what makes those tools feel like an OS reskin and makes mode errors destructive.

`[DECIDE]` Ambient vs. modal default. **With P2 gone, the P2-driven argument for ambient is gone too** — but ambient's real justification was never P2, it was never-swallow-a-keystroke and coexistence with vim, tmux, and terminals, which stands independently and is arguably *stronger* for a developer audience. Recommendation: **keep ambient default.** This partly resolves v0.2's Q1.

### 7.2 Confidence-gated inference

`P(user is typing)` from focused element role and editability (`AXTextField`/`AXTextArea`, UIA `Text`/`Edit`, `IsPassword`); caret presence and blink; whether recent keystrokes were printable at typing cadence; learned per-app and per-element prior; App Catalog rules.

| Confidence | Behaviour |
|---|---|
| High (typing) | `INSERT`, no capture except escape |
| High (not typing) | `AMBIENT` |
| **Ambiguous** | **Pass through**, show passive indicator. Never guess destructively. |

### 7.3 Replay buffer

A `[ASSUMPTION]` 2 s ring buffer of recent keystrokes lets one key (`⌥Z`, `[DECIDE]`) undo a misapplied interpretation and replay into the correct target — both directions (commands leaked as text, text swallowed as commands). No tool in the category does this; it converts mode errors from trust-destroying to mildly annoying.

### 7.4 Signalling

Reading a badge costs a saccade — more than the operation. Signal peripherally, every channel independently configurable: caret colour/shape (foveal by definition); 2 px screen-edge tint; **layer indicator** (which of L1/L2/L3 is serving, so degraded speed is explained rather than mysterious); **search status line** showing match count and position (`3/12`), mirroring vim; optional audio tick; local IPC broadcast of mode changes so users can drive their own status bars (kindaVim does this via Distributed Notifications and its users clearly value it).

---

## 8. UX Walkthroughs

> Targets, not measurements. Mouse baselines are rough Fitts-law estimates.

**W1 — Click "Send" in Slack.** `⌥Space` `/send` `Enter` `f`. No reveal renders — "Send" is already visible. **~500 ms.** Mouse: ~600–900 ms. *Better, with zero prior knowledge of the app.*

**W2 — Click "Accept" on a first-visit page.** `⌥Space` `/acc` `Enter` `f`. **~450 ms**, no learning, no label lookup. Mouse: ~800–1200 ms including visual search. *Better — and this is the case v0.1 and v0.2 both got wrong.*

**W3 — Archive an email via an icon-only toolbar button.** `⌥Space` → sparse reveal shows `Archive` over the icon → `/arch` `Enter` `f`. **Next time: `/arch` with no reveal.** The affordance taught itself and then got out of the way.

**W4 — The 12th "Edit" link on a page.** `⌥Space` `/edit` — status shows `1/12` — `3n` — `9/12`... or just `n` until the highlight lands. **Duplicates are handled by the grammar, not by an escape hatch.**

**W5 — Select a paragraph and copy.** Search to the paragraph start → `v` → `}` (paragraph motion via AX text API) → `y`. Fallback where the text API is unusable: target start, `v`, target end, `y`.

**W6 — Drag a file to a folder.** `/report.pdf` `Enter` `d` → `/Archive` `Enter` → drop. Cross-window and cross-monitor free.

**W7 — Window to left half of monitor 2.** Leader `w` `2` `h`. **4 keys.**

**W8 — Pixel placement in Figma.** Leader `p` → grid `uijk uijk` → loupe → nudge → `m`. **Slower than a mouse.** Layer indicator shows L3. Stated in the docs rather than overclaimed.

**W9 — Citrix session.** Remote window detected; overlay tints for Layer 2; OCR text feeds the same `/` namespace, so **the grammar is unchanged** — `/submit` works whether the text came from the AX tree or from OCR. With the optional guest agent installed in-session, full Layer-1 capability resumes. The user is told what they've lost and why.

---

## 9. Overlay Design

GPU-composited, click-through, always-on-top, per-monitor DPI aware, correct across macOS Spaces/full-screen and Windows virtual desktops.

**Reveal chips** (sparse, per §6.5): high-contrast with scrim, anchored outside element bounds so nothing legible is covered, auto dark/light, independent font-size and opacity (Hunt-and-Peck users specifically hunt for the font-size option — underspecified everywhere). Chips carrying real names may be longer than codes, so ellipsis at `[ASSUMPTION]` 20 chars with full text on the active match.

**Search feedback:** matching elements highlight with a border tint; the active match gets a stronger treatment; non-matches dim rather than disappear so the correction path stays visible. Status line shows `n/total`.

No fade animation on the hot path — it costs more perceived latency than it adds polish. Colourblind-safe palettes, `prefers-reduced-motion` respected, screen-reader coexistence.

---

## 10. Configuration

### 10.1 Requirements

Single declarative file, human-readable and diffable, **identical on both OSes** with platform-conditional sections. Live reload with conflict detection and a clear error, never silent failure. GUI editor reading and writing the same file — no hidden state, no binary prefs blob. Full remap of every binding including mode-entry keys and the synthetic alphabet. Import shims from Vimium, win-vind, AHK.

`[DECIDE]` TOML vs. Lua vs. hybrid. With P2 gone the argument for hiding the language is weaker. Recommendation: **TOML core + Lua escape hatch** still — declarative for the 95%, programmable where it matters, and diffable in dotfiles either way.

### 10.2 Layering

```
built-in defaults → user global → per-app (bundle id / exe)
  → per-window (title regex, class) → per-mode
```

Two-profile onboarding is **removed** — it existed to serve P2.

### 10.3 Conditional rules

win-vind's `autocmd` model is the right primitive: bind behaviour to events (`AppEnter`, `ModeEnter`, `FocusChange`) matched against app patterns. Entering vim, tmux, or a terminal auto-suspends — **essential, since `/` collides directly with the user's own vim**. Generalise to a small predicate language over `(app, window, element role, mode, monitor)`.

### 10.4 The App Catalog

kindaVim's hard-won lesson: apps that implement accessibility, apps that don't, apps that claim to and return wrong data, apps with outright bugs. No algorithmic fix — it's a **maintained compatibility database**.

Signed, versioned, updated out-of-band from app releases: per-app index strategy, known-broken attributes, **name-quality overrides** (apps whose accessible names are empty, generic, or wrong — now high-severity, since names are the primary key), role remappings, content/chrome hints, click-escalation safety flags, default mode on entry, suppression rules. Users override locally and submit upstream.

**Under a coverage constraint this is the core asset**, not a support artefact. It compounds, it's tedious to replicate, and it's the difference between the mouse being in the drawer and on the desk.

---

## 11. Architecture

### 11.1 Shape

```
┌──────────────────────────────────────────────────────┐
│  Core engine (Rust)                                  │
│  index · classify · name-extract · search · mode FSM │
│  confidence · replay buffer · config · rules         │
└──────────┬──────────────────────────┬────────────────┘
           │                          │
 ┌─────────┴──────────┐   ┌───────────┴────────────────┐
 │ macOS (Swift)      │   │ Windows (C++/WinRT)        │
 │ AX API · CGEventTap│   │ UIA + CacheRequest ·       │
 │ CGEvent post ·     │   │ WH_KEYBOARD_LL · SendInput │
 │ CoreGraphics layer │   │ Direct2D overlay           │
 └─────────┬──────────┘   └───────────┬────────────────┘
           │                          │
    ┌──────┴──────────────────────────┴──────┐
    │ Browser extension (Chromium / Firefox) │
    │ DOM text + bounds via native messaging  │
    └────────────────────────────────────────┘
```

`[DECIDE]` Rust core vs. two native codebases. Rust gives one source of truth for the mode FSM and the search engine — where correctness bugs live — at the cost of FFI complexity. Recommendation: **Rust core**, boundary drawn narrowly at "platform returns a flat element list with names, receives synthetic events."

### 11.2 macOS

- **Permissions:** Accessibility *and* Input Monitoring, both TCC-gated. This is where installs die — invest disproportionately in first-run.
- **Secure Input Mode** blocks event taps when active (password fields; notoriously iTerm2 under some configs). warpd documents this as a live limitation. **Detect and tell the user**; never fail silently.
- **Electron/Chromium — the gate.** Electron keeps accessibility disabled by default for performance and enables it on detecting assistive technology. Third-party tools can force it by setting `AXManualAccessibility` on the application element. **But there are open reports of this returning `kAXErrorAttributeUnsupported` across Electron apps including VS Code**, with the private `AXEnhancedUserInterface` (VoiceOver's) as an alternative that builds the full tree but carries unwanted side effects. Slack, Teams, VS Code, Notion, Discord are all Electron — and they're where a developer spends the day. **Go/no-go gate** (§14, R1).
- Cursor hiding is unreliable in some apps (warpd hit this with iTerm) — design the overlay so a visible system cursor is cosmetic, not confusing.

### 11.3 Windows

- **UIA with aggressive caching.** Microsoft's guidance is explicit: retrieving properties one at a time requires a cross-process call per property, while `CacheRequest` retrieves all desired properties for all desired elements in a single call. Documented caveat: caching benefits are largest for WPF and custom controls with server-side providers, smaller for client-side Win32 providers — per-framework strategies still needed.
- **Elevation / UIPI:** a non-elevated process cannot drive elevated windows. win-vind documents exactly this (Task Manager unreachable without elevation; Task Scheduler as workaround). Recommendation: **UIAccess manifest** — sanctioned, enterprise-deployable, requires signing and install to a protected directory. Under a coverage constraint, not optional.
- **Input capture:** `WH_KEYBOARD_LL` for v1. Games and anti-cheat need the panic key. `[DECIDE]` driver-level interception — recommendation **no**.
- **Overlay:** layered window, `WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW`, Direct2D, per-monitor-v2 DPI.

### 11.4 Browser

The DOM is a better tree than any accessibility bridge — Vimium's reliability is the proof. First-party extension supplies link text, `aria-label`, `title`, and bounds over native messaging, making browser search Layer-1 quality and sub-frame-time. `[DECIDE]` Safari's model is more restrictive; may be AX-only there.

### 11.5 Remote desktop / VDI

In locked-down environments a meaningful share of the day is inside Citrix/RDP/VMware windows where the local tree sees one opaque bitmap. Layer 2 OCR handles it locally and **feeds the same `/` namespace**, so the grammar doesn't change across the boundary — which matters more than it sounds, because a consistent grammar is the whole product thesis. An **optional guest agent** inside the session providing real Layer-1 hints over a virtual channel remains a v2 enterprise differentiator nobody has built.

### 11.6 Privacy & security

No network egress on the hot path. Telemetry off by default, opt-in, aggregate-only. Element text and OCR output never persisted beyond index TTL, never written unencrypted. **Automatic full suspension on password-field or Secure-Input detection**, visibly and auditably — we're a process that reads the screen and taps the keyboard, which is a keylogger's silhouette. Signed and notarised binaries, reproducible builds, security whitepaper before any enterprise conversation.

`[DECIDE]` Open-source the core for auditability? Strong argument given what we ask users to trust — and a developer-only audience makes it more valuable, not less.

### 11.7 Per-layer latency budgets

| | Layer 1 (semantic) | Layer 2 (visual/OCR) | Layer 3 (geometric) |
|---|---|---|---|
| Keystroke → engine | 2 / 5 ms | 2 / 5 ms | 2 / 5 ms |
| Candidate set ready | 5 / 15 ms | 80 / 200 ms | n/a |
| Incremental search per char | 3 / 8 ms | 3 / 8 ms | n/a |
| Reveal paint (dwell only) | 25 / 50 ms | 40 / 80 ms | 20 / 40 ms |
| Match → dispatch | 10 / 25 ms | 10 / 25 ms | n/a |
| **Total (p50 / p95)** | **<45 / <95 ms** | **<130 / <310 ms** | **<25 / <50 ms** |
| Bar vs. mouse | **Better** | **Equal** | **Equal (parity ceiling)** |

Index rebuild on window switch: 150 / 400 ms — **off the interaction path**, which is where incumbents' 600–2000 ms sits.

---

## 12. Non-Goals (v1)

Voice/eye-tracking (Talon's territory). Full vim emulation inside every app's text engine — we target motions and operators over the AX text API and blacklist rather than fight broken implementations. General macro/automation platform — we expose IPC and CLI so AHK/Hammerspoon/Keyboard Maestro can drive us. **Non-developer users (P2).** Mobile. Games.

`[DECIDE]` **Linux.** Audience overlaps heavily with P1 — arguably more so now that P2 is gone — and warpd/keynav prove demand. Still triples the platform matrix. Worth reconsidering.

`[DECIDE]` **Cross-platform in v1.** Coverage constraint argues against: parity on one OS beats 70% on two, and 70% means the mouse never leaves the desk. Recommendation stands from v0.2 — **core cross-platform, ship macOS to full coverage first**.

---

## 13. Metrics

**North star: pointing-device touches per active hour.** Not time-to-target — a fast tool with gaps still loses under a substitution model. Baseline self-reported at install, measured locally after.

**Key diagnostic: *which surfaces* caused the remaining mouse touches.** That's the coverage backlog ranked by real usage, and it should drive the App Catalog roadmap directly.

| Metric | Definition | Target |
|---|---|---|
| Mouse touches / active hour | Pointer-device events | **>90% reduction by week 4** |
| Surface coverage | Interactive elements identified ÷ visible interactive elements, per app | >95% for top-30 apps |
| **Name coverage** | Elements with a usable accessible name ÷ all interactive elements | **>85%** — *the new load-bearing metric; below this the namespace degrades to synthetic codes* |
| Synthetic label rate | Ops resolved by synthetic code rather than name | <15% |
| Layer-1 service rate | Ops served by semantic layer | >85% |
| TTT, Layer 1 | Activation → dispatch, incl. human time | p50 <500 ms (mouse baseline ~700 ms) |
| TTT, Layer 2 | " | p50 <900 ms (parity) |
| Cold-start TTT | First interaction on unfamiliar screen | p50 <700 ms |
| Reveal dependence | Ops requiring reveal before search | **declining week over week** — validates §6.5's training-wheels thesis |
| Search precision | Ops where first match was the intended target | >70% |
| Hint miss rate | Wrong element acted on | <1% |
| Mode error rate | Keystrokes misrouted | <0.1% |
| Recovery rate | Mode errors resolved via replay-undo | >90% |
| Time-to-first-success | Install → first successful click | <90 s |
| D30 retention (P1) | | >60% |

---

## 14. Risks

| # | Risk | Severity | Mitigation |
|---|---|---|---|
| R1 | **Electron accessibility can't be forced reliably** — cuts off Slack/Teams/VS Code/Notion, i.e. the developer's whole day | **Gate** | M0 spike. `AXEnhancedUserInterface`, browser extension, OCR fallback. If unresolvable, thesis needs rework. |
| **R12** | **Accessible names are absent, generic, or wrong at scale** ("Button", "", duplicated across a toolbar) | **Gate** | **New and now the highest-severity design risk** — the entire namespace depends on name quality. M0 must measure name coverage across the top-30 developer apps before committing. Mitigations: visible-text fallback, OCR-of-icon-tooltip, App Catalog name overrides, synthetic fallback. |
| R2 | Per-app long tail unbounded | High | App Catalog as a staffed, first-class asset; community contribution; degrade-don't-fail |
| R3 | Permission onboarding friction (TCC, UIAccess signing) | High | Disproportionate first-run investment; time-to-first-success as headline metric |
| R4 | Pre-warmed index costs battery/CPU | Medium | Idle-throttled, focus-scoped, adaptive depth, hard CPU budget with auto-degradation |
| R5 | Mode errors erode trust | High | Ambient default + confidence gating + replay buffer + panic key |
| **R13** | **`/` collides with the user's own vim, tmux, less, browsers' quick-find** | **High** | Ambient default means we capture nothing until `⌥Space`; auto-suspend rules for terminal/editor apps (§10.3). Must be right on day one for this audience. |
| R6 | OS changes break the accessibility surface | Medium | Abstraction layer, beta-OS CI, App Catalog as hot-patch channel |
| R7 | Enterprise security review blocks deployment | High (enterprise motion) | Local-only architecture, signed builds, whitepaper, possible open-source core |
| R8 | Users can't learn it | **Low** | Vim users already know the grammar; sparse reveal teaches the vocabulary |
| R9 | Small, price-sensitive market vs. free/one-time incumbents | **Raised to High** | Dropping P2 shrinks TAM materially. `[DECIDE]` pricing and whether developer-only is commercially sufficient |
| R10 | Timing-based click escalation | **Lowered to Low** | P3 out of v1 scope; optimistic dispatch removes latency tax; count-prefix available in config |
| R11 | Layer 2 OCR accuracy insufficient for VDI parity | High | M0 spike against real Citrix sessions before committing to the coverage claim |

---

## 15. Phasing

| Phase | Scope | Exit criteria |
|---|---|---|
| **M0 — Spikes (3–4 wks)** | Real enumeration latency, both OSes, 10 apps. Prove pre-warmed index. **Resolve R1, R12, R11.** Measure **name coverage** across top-30 developer apps. Prototype `/` search vs. synthetic-code entry, familiar and unfamiliar screens. | Go/no-go on the namespace thesis, with numbers. **R12 is the one that could kill it.** |
| **M1 — macOS alpha (8–10 wks)** | Layer 1, pre-warmed index, unified namespace, sparse reveal, `/` + `n`/`N`/counts, content/chrome filter, ambient mode, action keys, coordinate fallback, TOML config, browser extension | 20 internal users; name coverage >85%; Layer-1 TTT p50 <500 ms; cold-start TTT <700 ms |
| **M2 — macOS coverage** | **Layer 2 (OCR)**, text modality, confidence model, replay buffer, App Catalog v1 with name overrides, window management, GUI config editor | **>90% mouse-touch reduction** for internal cohort — the real gate |
| **M3 — Windows parity** | UIA cached index, UIAccess elevation, overlay, config portability, Layer 2 | Same config drives both OSes at equivalent coverage |
| **M4 — Enterprise** | Security whitepaper, MDM deployment, policy controls, VDI guest agent | First pilot deployment |

---

## 16. Open Questions

1. **R12 — name quality.** The whole model rests on accessible names being present and meaningful. This is now the single highest-risk assumption and it is cheaply measurable. Do we gate M1 on it?
2. **Direct label entry alongside `/`?** (§6.6) — measure in M0, or rule it out now for grammar purity?
3. **Reveal on activation, or on dwell?** (§6.5)
4. **Substring vs. fuzzy matching?** (§6.6) — predictability vs. friendliness on long labels.
5. **R9 — is developer-only commercially sufficient?** Dropping P2 sharpened the product and shrank the market. Related: pricing model — one-time (Homerow), subscription (kindaVim), free-core + paid enterprise, or open + paid catalog/support?
6. **Linux?** (§12) — the case is stronger now that the audience is developers only.
7. **Cross-platform in v1** — macOS-to-full-coverage first. Do you accept the reversal from v0.1?
8. **R1 (Electron) is a gate.** How much roadmap do we commit before M0 resolves it?
9. **R11 (OCR for VDI).** If Layer 2 can't hit parity in Citrix, does the coverage claim scope down honestly, or does the guest agent move into v1?
10. **Config format** — TOML + Lua hybrid still right with P2 gone? (§10.1)
11. **Open-source the core?** (§11.6)
12. **Window management** — build it (W7) or cede to Rectangle/FancyZones and integrate?
13. **Name.** *Kestrel* is still a placeholder.

---

## Appendix A — Draft keymap

| Key | Context | Action |
|---|---|---|
| `⌥Space` | AMBIENT | Enter HINT; sparse reveal on dwell |
| `⌥Space` `⌥Space` | any | Panic — suspend 10 s |
| `/` `text` | HINT | Search label namespace, incremental |
| `?` `text` | HINT | Search backward |
| `Enter` | HINT (searching) | Jump to first/current match |
| `n` / `N` | HINT | Next / previous match |
| `3n` | HINT | Third match forward (counts work throughout) |
| `c` / `l` / `i` | HINT (before `/`) | Scope: chrome-only / links-only / inputs-only |
| `f` / `F` / `gf` | HINT (on match) | Left / right / middle click |
| `f` `f` | HINT | Double click (250 ms window, optimistic dispatch) |
| `mf` | HINT | Move pointer only |
| `d` | HINT | Anchor drag |
| `v` | HINT | Enter VISUAL |
| `hjkl` / `HJKL` / `uijk` | POINTER | Ballistic move / boundary flick / grid quadrant |
| `m` `,` `.` | POINTER | Left / middle / right click |
| `⌃e` `⌃y` `⌃d` `⌃u` | any | Scroll |
| `Esc` | any | Exit to AMBIENT |
| `⌥Z` | any | Undo mode error + replay |
| `⌥W` | AMBIENT | Enter WINDOW |
| `:` | AMBIENT | Ex-style command palette |

## Appendix B — Glossary

**AX API** — macOS accessibility client API. **UIA** — Windows UI Automation. **Accessible name** — the app-supplied text identifying an element, visible or not. **Label namespace** — the searchable set of names, visible text, OCR text, and synthetic codes. **Sparse reveal** — surfacing labels only for elements whose names aren't already visible. **Content / chrome** — document elements (DOM-sourced) vs. window furniture (tree-sourced). **Layer 1/2/3** — semantic / visual / geometric identification. **Pre-warmed index** — continuously maintained element index. **Replay buffer** — ring buffer enabling mode-error recovery. **App Catalog** — versioned per-app compatibility and name-override database. **Substitution rate** — share of interactions performed without a pointing device.

## Appendix C — References

- Homerow — homerow.app · Vimac — github.com/dexterleng/vimac
- Shortcat, Wooshy, Mousio, Neru — alternativeto.net/software/homerow
- Hunt-and-Peck — github.com/zsims/hunt-and-peck (perf figures: release changelog, native COM vs. managed UIA)
- win-vind — github.com/pit-ray/win-vind · modes: pit-ray.github.io/win-vind/usage/
- warpd — github.com/rvaiya/warpd · man page: warpd.1.md
- kindaVim — kindavim.app · SketchyVim — github.com/FelixKratz/SketchyVim
- Electron accessibility / `AXManualAccessibility` — electronjs.org/docs/latest/tutorial/accessibility · bug: github.com/electron/electron/issues/37465
- UIA caching — learn.microsoft.com/en-us/windows/win32/winauto/uiauto-cachingforclients
- Vimium — github.com/philc/vimium

---

## Change log

| Version | Date | Notes |
|---|---|---|
| v0.1 | 19 Aug 2026 | Initial draft from landscape research |
| v0.2 | 19 Aug 2026 | Equal-or-better under a coverage constraint. Three-stage decomposition. Content/chrome split. Letters over digits. Text-first cold start. Per-layer budgets. Layer 2 mandatory. |
| v0.3 | 19 Aug 2026 | **Vim navigation for the whole machine** as organising principle. Unified label namespace (accessible name = label). Sparse reveal. `/` + `n`/`N`/counts as primary path. P2 dropped; developer-only. Muscle-memory engineering deleted. R12 (name quality) added as the new top risk; R13 (`/` collision) added; R9 raised, R10 lowered. |
