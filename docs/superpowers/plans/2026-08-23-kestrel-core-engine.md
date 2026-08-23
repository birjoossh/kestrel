# Kestrel Core Engine (Milestone 1) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build and fully test the platform-agnostic Rust core engine described in PRD §11.1 — label namespace resolution, `/` search grammar, mode FSM, confidence-gated typing inference, replay buffer, layered config, and App Catalog schema — as a standalone `kestrel-core` crate with a runnable text-mode demo proving the label+search pipeline end to end.

**Architecture:** One Cargo workspace, one library crate (`kestrel-core`) with one module per engine responsibility (`label`, `search`, `mode`, `confidence`, `replay`, `config`, `catalog`, `engine`), each pure/synchronous and independently unit-tested. A `demo` binary exercises `label` + `search` together via stdin, standing in for the OS-integrated HINT-mode UX described in §6.3/§6.6 without requiring real accessibility APIs.

**Tech Stack:** Rust (stable toolchain), `serde` + `toml` for config/catalog parsing, `regex` for window-title matching. No async runtime; no unsafe code.

**Spec:** `kestrel-prd.md` (PRD v0.3) — this plan implements the parts of §6 (Engine) and §11.1 (Architecture: "Core engine (Rust)") that do not require OS accessibility APIs, code signing, or hardware.

## Global Constraints

- Language/toolchain: Rust stable, 2021 edition (per PRD §11.1's Rust-core recommendation).
- Crate layout: workspace root `Cargo.toml` with member `crates/kestrel-core`.
- No `unsafe` code anywhere in this plan's scope.
- All engine logic (`label`, `search`, `mode`, `confidence`, `replay`) is pure/synchronous — no I/O, no wall-clock reads (timestamps are passed in by the caller as `u64` milliseconds, never read internally) — so every function is deterministically testable.
- `config` and `catalog` are the only modules allowed to do parsing (TOML string → struct); neither module reads files itself — callers supply the string. No file I/O in this plan's scope.
- Every task's deliverable must leave `cargo test` (run from the workspace root) green with zero warnings from new code (`cargo build` clean).
- Dependencies allowed in this plan, added only in the task that first needs them: `serde` (features `["derive"]`), `toml`, `regex`. No other external crates without a new ruling.
- **Explicit scope ruling (R-SCOPE-1):** This plan implements only the OS-agnostic core engine. Native platform integration — macOS AX API + `CGEventTap`, Windows UIA + `WH_KEYBOARD_LL`, the browser extension, Layer-2 OCR, GPU overlay rendering, TCC permission flows, code signing/notarization — is **out of scope for this plan** because it requires real device permission grants, physical hardware, and signing credentials that an autonomous coding session cannot obtain. These are tracked in `MILESTONES.md` at the repo root as blocked-on-hardware/human, not attempted here.
- Mode set implemented is exactly Kestrel's own table in PRD §7.1 (`SUSPENDED, AMBIENT, HINT, POINTER, TEXT, INSERT, VISUAL, WINDOW, COMMAND`) — nine modes, one `VISUAL` mode. (The "two normal and two visual modes" language in §7.1's prose describes win-vind's design as inspiration, not Kestrel's own mode table, which lists a single `VISUAL` mode — no ruling needed, this is what the PRD's table itself specifies.)

---

### Task 1: Workspace scaffold + label namespace (§6.4)

**Files:**
- Create: `Cargo.toml` (workspace root)
- Create: `crates/kestrel-core/Cargo.toml`
- Create: `crates/kestrel-core/src/lib.rs`
- Create: `crates/kestrel-core/src/label.rs`

**Interfaces:**
- Produces: `ElementSources { accessible_name: Option<String>, visible_text: Option<String>, ocr_text: Option<String> }`, `LabelSource` enum (`AccessibleName`, `VisibleText`, `OcrText`, `Synthetic`), `Label { text: String, source: LabelSource }`, `resolve_label(sources: &ElementSources, synthetic_code: &str) -> Label`, `SyntheticAlphabet` with `SyntheticAlphabet::home_row_biased() -> Self` and `.generate_codes(count: usize) -> Vec<String>`. Later tasks (2, 8) consume `Label`, `ElementSources`, `SyntheticAlphabet`, `resolve_label`.

- [ ] **Step 1: Create the workspace root `Cargo.toml`**

```toml
[workspace]
resolver = "2"
members = ["crates/kestrel-core"]
```

- [ ] **Step 2: Create `crates/kestrel-core/Cargo.toml`**

```toml
[package]
name = "kestrel-core"
version = "0.1.0"
edition = "2021"

[dependencies]
```

- [ ] **Step 3: Create `crates/kestrel-core/src/lib.rs`**

```rust
pub mod label;
```

- [ ] **Step 4: Write the failing tests in `crates/kestrel-core/src/label.rs`**

```rust
#[derive(Debug, Clone, Default)]
pub struct ElementSources {
    pub accessible_name: Option<String>,
    pub visible_text: Option<String>,
    pub ocr_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LabelSource {
    AccessibleName,
    VisibleText,
    OcrText,
    Synthetic,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    pub text: String,
    pub source: LabelSource,
}

fn non_empty(opt: &Option<String>) -> Option<String> {
    opt.as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn resolve_label(sources: &ElementSources, synthetic_code: &str) -> Label {
    todo!()
}

pub struct SyntheticAlphabet {
    letters: Vec<char>,
}

impl SyntheticAlphabet {
    pub fn home_row_biased() -> Self {
        todo!()
    }

    pub fn generate_codes(&self, count: usize) -> Vec<String> {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accessible_name_wins_when_present() {
        let sources = ElementSources {
            accessible_name: Some("Send".to_string()),
            visible_text: Some("ignored".to_string()),
            ocr_text: Some("ignored".to_string()),
        };
        let label = resolve_label(&sources, "aa");
        assert_eq!(label, Label { text: "Send".to_string(), source: LabelSource::AccessibleName });
    }

    #[test]
    fn whitespace_only_accessible_name_is_treated_as_absent() {
        let sources = ElementSources {
            accessible_name: Some("   ".to_string()),
            visible_text: Some("Terms of Service".to_string()),
            ocr_text: None,
        };
        let label = resolve_label(&sources, "aa");
        assert_eq!(label, Label { text: "Terms of Service".to_string(), source: LabelSource::VisibleText });
    }

    #[test]
    fn falls_back_to_ocr_text() {
        let sources = ElementSources {
            accessible_name: None,
            visible_text: None,
            ocr_text: Some("Submit".to_string()),
        };
        let label = resolve_label(&sources, "aa");
        assert_eq!(label, Label { text: "Submit".to_string(), source: LabelSource::OcrText });
    }

    #[test]
    fn falls_back_to_synthetic_code_when_all_sources_empty() {
        let sources = ElementSources::default();
        let label = resolve_label(&sources, "fj");
        assert_eq!(label, Label { text: "fj".to_string(), source: LabelSource::Synthetic });
    }

    #[test]
    fn home_row_biased_first_nine_codes_are_home_row_letters_in_order() {
        let alphabet = SyntheticAlphabet::home_row_biased();
        let codes = alphabet.generate_codes(9);
        assert_eq!(codes, vec!["f", "j", "d", "k", "s", "l", "a", "g", "h"]);
    }

    #[test]
    fn codes_beyond_alphabet_size_use_fixed_two_char_length() {
        let alphabet = SyntheticAlphabet::home_row_biased();
        let codes = alphabet.generate_codes(25);
        assert_eq!(&codes[0..3], &["ff".to_string(), "fj".to_string(), "fd".to_string()]);
        assert!(codes.iter().all(|c| c.chars().count() == 2));
    }

    #[test]
    fn generated_codes_are_unique_and_prefix_free() {
        let alphabet = SyntheticAlphabet::home_row_biased();
        let codes = alphabet.generate_codes(50);
        let unique: std::collections::HashSet<_> = codes.iter().collect();
        assert_eq!(unique.len(), codes.len());
        let len = codes[0].chars().count();
        assert!(codes.iter().all(|c| c.chars().count() == len));
    }
}
```

- [ ] **Step 5: Run the tests to verify they fail**

Run: `cargo test -p kestrel-core` (from the workspace root)
Expected: compile failure / panic — `todo!()` is unimplemented.

- [ ] **Step 6: Implement `resolve_label` and `SyntheticAlphabet`**

Replace the `todo!()` bodies with:

```rust
pub fn resolve_label(sources: &ElementSources, synthetic_code: &str) -> Label {
    if let Some(name) = non_empty(&sources.accessible_name) {
        return Label { text: name, source: LabelSource::AccessibleName };
    }
    if let Some(text) = non_empty(&sources.visible_text) {
        return Label { text, source: LabelSource::VisibleText };
    }
    if let Some(text) = non_empty(&sources.ocr_text) {
        return Label { text, source: LabelSource::OcrText };
    }
    Label { text: synthetic_code.to_string(), source: LabelSource::Synthetic }
}
```

```rust
impl SyntheticAlphabet {
    pub fn home_row_biased() -> Self {
        let letters = "fjdkslaghertyuwqpnmcvbxz".chars().collect();
        SyntheticAlphabet { letters }
    }

    pub fn generate_codes(&self, count: usize) -> Vec<String> {
        if count == 0 {
            return Vec::new();
        }
        let base = self.letters.len();
        let mut length = 1usize;
        while base.pow(length as u32) < count {
            length += 1;
        }
        let mut codes = Vec::with_capacity(count);
        for i in 0..count {
            let mut n = i;
            let mut chars = vec!['\0'; length];
            for pos in (0..length).rev() {
                chars[pos] = self.letters[n % base];
                n /= base;
            }
            codes.push(chars.into_iter().collect());
        }
        codes
    }
}
```

(`home_row_biased` alphabet: home row `f j d k s l a g h` — 9 letters, ordered index-fingers-first — followed by the remaining 15 letters of the alphabet excluding the visually confusable `i` and `o`, ordered top-row-then-bottom-row: `e r t y u w q p n m c v b x z`. 24 letters total. This is a documented design ruling for PRD §6.4's `[DECIDE]` on the synthetic alphabet: fixed-length codes are used rather than variable-length Huffman-style shortest-first codes, because fixed length is trivially and provably prefix-free — optimal shortest-first variable-length codes are a future enhancement, not required for v1 correctness.)

- [ ] **Step 7: Run the tests to verify they pass**

Run: `cargo test -p kestrel-core`
Expected: all tests in `label::tests` PASS.

- [ ] **Step 8: Commit**

```bash
git add Cargo.toml crates/kestrel-core/Cargo.toml crates/kestrel-core/src/lib.rs crates/kestrel-core/src/label.rs
git commit -m "feat(core): add label namespace resolution and synthetic alphabet"
```

---

### Task 2: `/` search grammar (§6.6)

**Files:**
- Create: `crates/kestrel-core/src/search.rs`
- Modify: `crates/kestrel-core/src/lib.rs` — add `pub mod search;`

**Interfaces:**
- Consumes: nothing from Task 1 (independent data model; `SearchableItem.label` is a plain `String`, not `Label`, to keep this module decoupled — Task 8 bridges `Label` → `SearchableItem`).
- Produces: `SearchableItem { id: String, label: String }`, `Direction` enum (`Forward`, `Backward`), `SearchState { query: String, direction: Direction, matches: Vec<usize>, current: Option<usize> }`, `SearchIndex::new(items: Vec<SearchableItem>) -> Self`, `.search(query: &str, origin: usize, direction: Direction) -> SearchState`, `.advance(state: &SearchState, count: usize) -> SearchState`, `.retreat(state: &SearchState, count: usize) -> SearchState`, `.current_item(state: &SearchState) -> Option<&SearchableItem>`, `.item(idx: usize) -> &SearchableItem`. Task 8 consumes all of these.

- [ ] **Step 1: Add the module to `crates/kestrel-core/src/lib.rs`**

```rust
pub mod label;
pub mod search;
```

- [ ] **Step 2: Write the failing tests in `crates/kestrel-core/src/search.rs`**

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchableItem {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Backward,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchState {
    pub query: String,
    pub direction: Direction,
    pub matches: Vec<usize>,
    pub current: Option<usize>,
}

pub struct SearchIndex {
    items: Vec<SearchableItem>,
}

impl SearchIndex {
    pub fn new(items: Vec<SearchableItem>) -> Self {
        SearchIndex { items }
    }

    pub fn item(&self, idx: usize) -> &SearchableItem {
        &self.items[idx]
    }

    pub fn search(&self, query: &str, origin: usize, direction: Direction) -> SearchState {
        todo!()
    }

    pub fn advance(&self, state: &SearchState, count: usize) -> SearchState {
        todo!()
    }

    pub fn retreat(&self, state: &SearchState, count: usize) -> SearchState {
        todo!()
    }

    pub fn current_item(&self, state: &SearchState) -> Option<&SearchableItem> {
        state.current.and_then(|c| state.matches.get(c)).map(|&idx| &self.items[idx])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> SearchIndex {
        SearchIndex::new(vec![
            SearchableItem { id: "0".into(), label: "Edit".into() },
            SearchableItem { id: "1".into(), label: "Send".into() },
            SearchableItem { id: "2".into(), label: "edit".into() },
            SearchableItem { id: "3".into(), label: "Archive".into() },
            SearchableItem { id: "4".into(), label: "Edit".into() },
        ])
    }

    #[test]
    fn matches_are_case_insensitive_and_in_reading_order() {
        let idx = fixture();
        let state = idx.search("edit", 0, Direction::Forward);
        assert_eq!(state.matches, vec![0, 2, 4]);
    }

    #[test]
    fn forward_search_picks_first_match_at_or_after_origin() {
        let idx = fixture();
        let state = idx.search("edit", 1, Direction::Forward);
        assert_eq!(state.current, Some(1)); // matches[1] == 2, the first match >= origin 1
    }

    #[test]
    fn forward_search_wraps_when_no_match_at_or_after_origin() {
        let idx = fixture();
        let state = idx.search("edit", 5, Direction::Forward);
        // matches = [0, 2, 4]; no match >= origin 5 -> wraps to the first match (matches[0])
        assert_eq!(state.current, Some(0));
    }

    #[test]
    fn backward_search_picks_last_match_at_or_before_origin() {
        let idx = fixture();
        let state = idx.search("edit", 3, Direction::Backward);
        // matches = [0, 2, 4]; last match <= 3 is index 2 (matches[1])
        assert_eq!(state.current, Some(1));
    }

    #[test]
    fn empty_query_yields_no_matches() {
        let idx = fixture();
        let state = idx.search("", 0, Direction::Forward);
        assert!(state.matches.is_empty());
        assert_eq!(state.current, None);
    }

    #[test]
    fn advance_cycles_forward_with_wraparound() {
        let idx = fixture();
        let state = idx.search("edit", 0, Direction::Forward); // current = Some(0)
        let state = idx.advance(&state, 1);
        assert_eq!(state.current, Some(1));
        let state = idx.advance(&state, 1);
        assert_eq!(state.current, Some(2));
        let state = idx.advance(&state, 1); // wraps
        assert_eq!(state.current, Some(0));
    }

    #[test]
    fn advance_honours_count_prefix() {
        let idx = fixture();
        let state = idx.search("edit", 0, Direction::Forward); // current = Some(0)
        let state = idx.advance(&state, 2);
        assert_eq!(state.current, Some(2));
    }

    #[test]
    fn retreat_cycles_backward_with_wraparound() {
        let idx = fixture();
        let state = idx.search("edit", 0, Direction::Forward); // current = Some(0)
        let state = idx.retreat(&state, 1); // wraps to last
        assert_eq!(state.current, Some(2));
    }

    #[test]
    fn current_item_resolves_through_matches() {
        let idx = fixture();
        let state = idx.search("archive", 0, Direction::Forward);
        assert_eq!(idx.current_item(&state).unwrap().label, "Archive");
    }
}
```

- [ ] **Step 3: Run the tests to verify they fail**

Run: `cargo test -p kestrel-core`
Expected: compile/panic failures from `todo!()`.

- [ ] **Step 4: Implement `search`, `advance`, `retreat`**

```rust
    pub fn search(&self, query: &str, origin: usize, direction: Direction) -> SearchState {
        let q = query.to_lowercase();
        let matches: Vec<usize> = if q.is_empty() {
            Vec::new()
        } else {
            self.items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.label.to_lowercase().contains(&q))
                .map(|(i, _)| i)
                .collect()
        };

        let current = if matches.is_empty() {
            None
        } else {
            match direction {
                Direction::Forward => matches.iter().position(|&i| i >= origin).or(Some(0)),
                Direction::Backward => matches
                    .iter()
                    .rposition(|&i| i <= origin)
                    .or(Some(matches.len() - 1)),
            }
        };

        SearchState { query: query.to_string(), direction, matches, current }
    }

    pub fn advance(&self, state: &SearchState, count: usize) -> SearchState {
        self.step(state, count as i64)
    }

    pub fn retreat(&self, state: &SearchState, count: usize) -> SearchState {
        self.step(state, -(count as i64))
    }

    fn step(&self, state: &SearchState, delta: i64) -> SearchState {
        let mut new_state = state.clone();
        if state.matches.is_empty() {
            return new_state;
        }
        let len = state.matches.len() as i64;
        let cur = state.current.unwrap_or(0) as i64;
        let next = ((cur + delta) % len + len) % len;
        new_state.current = Some(next as usize);
        new_state
    }
```

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test -p kestrel-core`
Expected: all tests in `search::tests` PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/kestrel-core/src/lib.rs crates/kestrel-core/src/search.rs
git commit -m "feat(core): add vim-style / search grammar with n/N/count navigation"
```

---

### Task 3: Mode FSM (§7.1)

**Files:**
- Create: `crates/kestrel-core/src/mode.rs`
- Modify: `crates/kestrel-core/src/lib.rs` — add `pub mod mode;`

**Interfaces:**
- Consumes: nothing from prior tasks.
- Produces: `Mode` enum (`Suspended, Ambient, Hint, Pointer, Text, Insert, Visual, Window, Command`), `Event` enum (`PanicKey, PerAppRuleSuspend, FullscreenOrRdpDetected, EnterHint, TargetActedOn, Escape, Timeout, EnterPointer, Click, ExplicitTextMode, EnterInsert, FocusLost, EnterVisual, OperatorApplied, EnterWindow, Complete, EnterCommand, Enter`), `ModeError { from: Mode, event: Event }`, `ModeMachine::new() -> Self`, `.current(&self) -> Mode`, `.dispatch(&mut self, event: Event) -> Result<Mode, ModeError>`. No later task in this plan consumes this module directly, but it is part of the required core-engine surface (§11.1: "mode FSM").

- [ ] **Step 1: Add the module to `crates/kestrel-core/src/lib.rs`**

```rust
pub mod label;
pub mod search;
pub mod mode;
```

- [ ] **Step 2: Write the failing tests in `crates/kestrel-core/src/mode.rs`**

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    Suspended,
    Ambient,
    Hint,
    Pointer,
    Text,
    Insert,
    Visual,
    Window,
    Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    PanicKey,
    PerAppRuleSuspend,
    FullscreenOrRdpDetected,
    EnterHint,
    TargetActedOn,
    Escape,
    Timeout,
    EnterPointer,
    Click,
    ExplicitTextMode,
    EnterInsert,
    FocusLost,
    EnterVisual,
    OperatorApplied,
    EnterWindow,
    Complete,
    EnterCommand,
    Enter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeError {
    pub from: Mode,
    pub event: Event,
}

pub struct ModeMachine {
    current: Mode,
    previous: Mode,
}

impl ModeMachine {
    pub fn new() -> Self {
        todo!()
    }

    pub fn current(&self) -> Mode {
        self.current
    }

    pub fn dispatch(&mut self, event: Event) -> Result<Mode, ModeError> {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_in_ambient() {
        let m = ModeMachine::new();
        assert_eq!(m.current(), Mode::Ambient);
    }

    #[test]
    fn hint_round_trip() {
        let mut m = ModeMachine::new();
        assert_eq!(m.dispatch(Event::EnterHint), Ok(Mode::Hint));
        assert_eq!(m.dispatch(Event::TargetActedOn), Ok(Mode::Ambient));
    }

    #[test]
    fn hint_to_visual_and_back() {
        let mut m = ModeMachine::new();
        m.dispatch(Event::EnterHint).unwrap();
        assert_eq!(m.dispatch(Event::EnterVisual), Ok(Mode::Visual));
        assert_eq!(m.dispatch(Event::Escape), Ok(Mode::Hint));
    }

    #[test]
    fn pointer_round_trip() {
        let mut m = ModeMachine::new();
        assert_eq!(m.dispatch(Event::EnterPointer), Ok(Mode::Pointer));
        assert_eq!(m.dispatch(Event::Click), Ok(Mode::Ambient));
    }

    #[test]
    fn text_insert_round_trip() {
        let mut m = ModeMachine::new();
        assert_eq!(m.dispatch(Event::ExplicitTextMode), Ok(Mode::Text));
        assert_eq!(m.dispatch(Event::EnterInsert), Ok(Mode::Insert));
        assert_eq!(m.dispatch(Event::Escape), Ok(Mode::Text));
        assert_eq!(m.dispatch(Event::FocusLost), Ok(Mode::Ambient));
    }

    #[test]
    fn window_and_command_round_trip() {
        let mut m = ModeMachine::new();
        assert_eq!(m.dispatch(Event::EnterWindow), Ok(Mode::Window));
        assert_eq!(m.dispatch(Event::Complete), Ok(Mode::Ambient));
        assert_eq!(m.dispatch(Event::EnterCommand), Ok(Mode::Command));
        assert_eq!(m.dispatch(Event::Enter), Ok(Mode::Ambient));
    }

    #[test]
    fn panic_key_toggles_suspended_and_restores_previous_mode() {
        let mut m = ModeMachine::new();
        m.dispatch(Event::EnterHint).unwrap();
        assert_eq!(m.dispatch(Event::PanicKey), Ok(Mode::Suspended));
        assert_eq!(m.dispatch(Event::PanicKey), Ok(Mode::Hint));
    }

    #[test]
    fn per_app_rule_suspends_from_any_mode() {
        let mut m = ModeMachine::new();
        m.dispatch(Event::EnterHint).unwrap();
        assert_eq!(m.dispatch(Event::PerAppRuleSuspend), Ok(Mode::Suspended));
    }

    #[test]
    fn invalid_transition_returns_mode_error() {
        let mut m = ModeMachine::new();
        m.dispatch(Event::EnterHint).unwrap();
        m.dispatch(Event::PanicKey).unwrap(); // now Suspended
        let result = m.dispatch(Event::EnterHint);
        assert_eq!(result, Err(ModeError { from: Mode::Suspended, event: Event::EnterHint }));
    }
}
```

- [ ] **Step 3: Run the tests to verify they fail**

Run: `cargo test -p kestrel-core`
Expected: compile/panic failures from `todo!()`.

- [ ] **Step 4: Implement `ModeMachine`**

```rust
impl ModeMachine {
    pub fn new() -> Self {
        ModeMachine { current: Mode::Ambient, previous: Mode::Ambient }
    }

    pub fn current(&self) -> Mode {
        self.current
    }

    pub fn dispatch(&mut self, event: Event) -> Result<Mode, ModeError> {
        use Event::*;
        use Mode::*;

        if event == PanicKey {
            let next = if self.current == Suspended { self.previous } else { Suspended };
            self.transition(next);
            return Ok(next);
        }

        let next = match (self.current, event) {
            (_, PerAppRuleSuspend) | (_, FullscreenOrRdpDetected) => Some(Suspended),

            (Ambient, EnterHint) => Some(Hint),
            (Hint, TargetActedOn) | (Hint, Escape) | (Hint, Timeout) => Some(Ambient),
            (Hint, EnterVisual) => Some(Visual),

            (Ambient, EnterPointer) => Some(Pointer),
            (Pointer, Escape) | (Pointer, Click) | (Pointer, Timeout) => Some(Ambient),

            (Ambient, ExplicitTextMode) => Some(Text),
            (Text, EnterInsert) => Some(Insert),
            (Text, FocusLost) => Some(Ambient),
            (Text, EnterVisual) => Some(Visual),

            (Ambient, EnterInsert) => Some(Insert),
            (Insert, Escape) => Some(Text),
            (Insert, FocusLost) => Some(Ambient),

            (Visual, Escape) | (Visual, OperatorApplied) => Some(self.previous),

            (Ambient, EnterWindow) => Some(Window),
            (Window, Complete) | (Window, Escape) => Some(Ambient),

            (Ambient, EnterCommand) => Some(Command),
            (Command, Enter) | (Command, Escape) => Some(Ambient),

            _ => None,
        };

        match next {
            Some(m) => {
                self.transition(m);
                Ok(m)
            }
            None => Err(ModeError { from: self.current, event }),
        }
    }

    fn transition(&mut self, to: Mode) {
        self.previous = self.current;
        self.current = to;
    }
}
```

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test -p kestrel-core`
Expected: all tests in `mode::tests` PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/kestrel-core/src/lib.rs crates/kestrel-core/src/mode.rs
git commit -m "feat(core): add mode FSM covering all nine PRD modes"
```

---

### Task 4: Confidence-gated inference (§7.2)

**Files:**
- Create: `crates/kestrel-core/src/confidence.rs`
- Modify: `crates/kestrel-core/src/lib.rs` — add `pub mod confidence;`

**Interfaces:**
- Consumes: nothing from prior tasks.
- Produces: `TypingOverride` enum (`ForceTyping, ForceNotTyping`), `TypingSignals { is_editable_role: bool, caret_present: bool, caret_blinking: bool, recent_keys_typing_cadence: bool, learned_prior: f32, catalog_override: Option<TypingOverride> }`, `Confidence` enum (`HighTyping, HighNotTyping, Ambiguous`), `Behavior` enum (`Insert, Ambient, PassThrough`), `classify(signals: &TypingSignals) -> Confidence`, `behavior_for(confidence: Confidence) -> Behavior`.

- [ ] **Step 1: Add the module to `crates/kestrel-core/src/lib.rs`**

```rust
pub mod label;
pub mod search;
pub mod mode;
pub mod confidence;
```

- [ ] **Step 2: Write the failing tests in `crates/kestrel-core/src/confidence.rs`**

```rust
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TypingOverride {
    ForceTyping,
    ForceNotTyping,
}

#[derive(Debug, Clone, Copy)]
pub struct TypingSignals {
    pub is_editable_role: bool,
    pub caret_present: bool,
    pub caret_blinking: bool,
    pub recent_keys_typing_cadence: bool,
    pub learned_prior: f32,
    pub catalog_override: Option<TypingOverride>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Confidence {
    HighTyping,
    HighNotTyping,
    Ambiguous,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Behavior {
    Insert,
    Ambient,
    PassThrough,
}

pub fn classify(signals: &TypingSignals) -> Confidence {
    todo!()
}

pub fn behavior_for(confidence: Confidence) -> Behavior {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> TypingSignals {
        TypingSignals {
            is_editable_role: true,
            caret_present: true,
            caret_blinking: true,
            recent_keys_typing_cadence: true,
            learned_prior: 0.5,
            catalog_override: None,
        }
    }

    #[test]
    fn catalog_override_wins_over_everything() {
        let mut s = base();
        s.is_editable_role = false;
        s.catalog_override = Some(TypingOverride::ForceTyping);
        assert_eq!(classify(&s), Confidence::HighTyping);
    }

    #[test]
    fn non_editable_role_is_high_not_typing() {
        let mut s = base();
        s.is_editable_role = false;
        assert_eq!(classify(&s), Confidence::HighNotTyping);
    }

    #[test]
    fn editable_with_caret_and_cadence_is_high_typing() {
        let s = base();
        assert_eq!(classify(&s), Confidence::HighTyping);
    }

    #[test]
    fn editable_without_caret_is_high_not_typing() {
        let mut s = base();
        s.caret_present = false;
        assert_eq!(classify(&s), Confidence::HighNotTyping);
    }

    #[test]
    fn editable_with_caret_but_weak_signals_falls_back_to_learned_prior_high() {
        let mut s = base();
        s.caret_blinking = false;
        s.recent_keys_typing_cadence = false;
        s.learned_prior = 0.9;
        assert_eq!(classify(&s), Confidence::HighTyping);
    }

    #[test]
    fn editable_with_caret_but_weak_signals_falls_back_to_learned_prior_low() {
        let mut s = base();
        s.caret_blinking = false;
        s.recent_keys_typing_cadence = false;
        s.learned_prior = 0.1;
        assert_eq!(classify(&s), Confidence::HighNotTyping);
    }

    #[test]
    fn editable_with_caret_but_ambiguous_prior_is_ambiguous() {
        let mut s = base();
        s.caret_blinking = false;
        s.recent_keys_typing_cadence = false;
        s.learned_prior = 0.5;
        assert_eq!(classify(&s), Confidence::Ambiguous);
    }

    #[test]
    fn behavior_mapping_never_guesses_destructively() {
        assert_eq!(behavior_for(Confidence::HighTyping), Behavior::Insert);
        assert_eq!(behavior_for(Confidence::HighNotTyping), Behavior::Ambient);
        assert_eq!(behavior_for(Confidence::Ambiguous), Behavior::PassThrough);
    }
}
```

- [ ] **Step 3: Run the tests to verify they fail**

Run: `cargo test -p kestrel-core`
Expected: compile/panic failures from `todo!()`.

- [ ] **Step 4: Implement `classify` and `behavior_for`**

```rust
pub fn classify(signals: &TypingSignals) -> Confidence {
    if let Some(o) = signals.catalog_override {
        return match o {
            TypingOverride::ForceTyping => Confidence::HighTyping,
            TypingOverride::ForceNotTyping => Confidence::HighNotTyping,
        };
    }
    if !signals.is_editable_role {
        return Confidence::HighNotTyping;
    }
    if !signals.caret_present {
        return Confidence::HighNotTyping;
    }
    if signals.caret_blinking && signals.recent_keys_typing_cadence {
        return Confidence::HighTyping;
    }
    if signals.learned_prior >= 0.8 {
        Confidence::HighTyping
    } else if signals.learned_prior <= 0.2 {
        Confidence::HighNotTyping
    } else {
        Confidence::Ambiguous
    }
}

pub fn behavior_for(confidence: Confidence) -> Behavior {
    match confidence {
        Confidence::HighTyping => Behavior::Insert,
        Confidence::HighNotTyping => Behavior::Ambient,
        Confidence::Ambiguous => Behavior::PassThrough,
    }
}
```

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test -p kestrel-core`
Expected: all tests in `confidence::tests` PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/kestrel-core/src/lib.rs crates/kestrel-core/src/confidence.rs
git commit -m "feat(core): add confidence-gated typing inference"
```

---

### Task 5: Replay buffer (§7.3)

**Files:**
- Create: `crates/kestrel-core/src/replay.rs`
- Modify: `crates/kestrel-core/src/lib.rs` — add `pub mod replay;`

**Interfaces:**
- Consumes: nothing from prior tasks.
- Produces: `KeyEvent { key: String, timestamp_ms: u64 }`, `InterpretedAs` enum (`Command, Text`), `RecordedEvent { event: KeyEvent, interpreted_as: InterpretedAs }`, `ReplayBuffer::new(window_ms: u64) -> Self`, `.record(&mut self, event: KeyEvent, interpreted_as: InterpretedAs, now_ms: u64)`, `.events_in_window(&self, now_ms: u64) -> Vec<&RecordedEvent>`, `.undo_and_reinterpret(&mut self, now_ms: u64) -> Option<Vec<RecordedEvent>>`.

- [ ] **Step 1: Add the module to `crates/kestrel-core/src/lib.rs`**

```rust
pub mod label;
pub mod search;
pub mod mode;
pub mod confidence;
pub mod replay;
```

- [ ] **Step 2: Write the failing tests in `crates/kestrel-core/src/replay.rs`**

```rust
use std::collections::VecDeque;

#[derive(Debug, Clone, PartialEq)]
pub struct KeyEvent {
    pub key: String,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InterpretedAs {
    Command,
    Text,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordedEvent {
    pub event: KeyEvent,
    pub interpreted_as: InterpretedAs,
}

pub struct ReplayBuffer {
    window_ms: u64,
    events: VecDeque<RecordedEvent>,
}

impl ReplayBuffer {
    pub fn new(window_ms: u64) -> Self {
        todo!()
    }

    pub fn record(&mut self, event: KeyEvent, interpreted_as: InterpretedAs, now_ms: u64) {
        todo!()
    }

    pub fn events_in_window(&self, now_ms: u64) -> Vec<&RecordedEvent> {
        todo!()
    }

    pub fn undo_and_reinterpret(&mut self, now_ms: u64) -> Option<Vec<RecordedEvent>> {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_lists_events_within_window() {
        let mut buf = ReplayBuffer::new(2000);
        buf.record(KeyEvent { key: "a".into(), timestamp_ms: 1000 }, InterpretedAs::Text, 1000);
        buf.record(KeyEvent { key: "b".into(), timestamp_ms: 1500 }, InterpretedAs::Text, 1500);
        let events = buf.events_in_window(1500);
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn evicts_events_older_than_window() {
        let mut buf = ReplayBuffer::new(2000);
        buf.record(KeyEvent { key: "a".into(), timestamp_ms: 0 }, InterpretedAs::Text, 0);
        buf.record(KeyEvent { key: "b".into(), timestamp_ms: 3000 }, InterpretedAs::Text, 3000);
        // "a" at t=0 is now 3000ms old, outside the 2000ms window as of t=3000
        let events = buf.events_in_window(3000);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event.key, "b");
    }

    #[test]
    fn undo_flips_interpretation_of_events_in_window_and_clears_buffer() {
        let mut buf = ReplayBuffer::new(2000);
        buf.record(KeyEvent { key: ":".into(), timestamp_ms: 100 }, InterpretedAs::Command, 100);
        buf.record(KeyEvent { key: "w".into(), timestamp_ms: 150 }, InterpretedAs::Command, 150);
        let replayed = buf.undo_and_reinterpret(200).expect("expected events to replay");
        assert_eq!(replayed.len(), 2);
        assert!(replayed.iter().all(|r| r.interpreted_as == InterpretedAs::Text));
        assert!(buf.events_in_window(200).is_empty());
    }

    #[test]
    fn undo_on_empty_buffer_returns_none() {
        let mut buf = ReplayBuffer::new(2000);
        assert_eq!(buf.undo_and_reinterpret(1000), None);
    }
}
```

- [ ] **Step 3: Run the tests to verify they fail**

Run: `cargo test -p kestrel-core`
Expected: compile/panic failures from `todo!()`.

- [ ] **Step 4: Implement `ReplayBuffer`**

```rust
impl ReplayBuffer {
    pub fn new(window_ms: u64) -> Self {
        ReplayBuffer { window_ms, events: VecDeque::new() }
    }

    fn evict_stale(&mut self, now_ms: u64) {
        let window_ms = self.window_ms;
        self.events.retain(|r| now_ms.saturating_sub(r.event.timestamp_ms) <= window_ms);
    }

    pub fn record(&mut self, event: KeyEvent, interpreted_as: InterpretedAs, now_ms: u64) {
        self.events.push_back(RecordedEvent { event, interpreted_as });
        self.evict_stale(now_ms);
    }

    pub fn events_in_window(&self, now_ms: u64) -> Vec<&RecordedEvent> {
        let window_ms = self.window_ms;
        self.events
            .iter()
            .filter(|r| now_ms.saturating_sub(r.event.timestamp_ms) <= window_ms)
            .collect()
    }

    pub fn undo_and_reinterpret(&mut self, now_ms: u64) -> Option<Vec<RecordedEvent>> {
        self.evict_stale(now_ms);
        if self.events.is_empty() {
            return None;
        }
        let flipped: Vec<RecordedEvent> = self
            .events
            .drain(..)
            .map(|r| RecordedEvent {
                event: r.event,
                interpreted_as: match r.interpreted_as {
                    InterpretedAs::Command => InterpretedAs::Text,
                    InterpretedAs::Text => InterpretedAs::Command,
                },
            })
            .collect();
        Some(flipped)
    }
}
```

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test -p kestrel-core`
Expected: all tests in `replay::tests` PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/kestrel-core/src/lib.rs crates/kestrel-core/src/replay.rs
git commit -m "feat(core): add replay buffer for mode-error undo"
```

---

### Task 6: Layered config (§10.1, §10.2)

**Files:**
- Modify: `crates/kestrel-core/Cargo.toml` — add `serde`, `toml`, `regex` dependencies
- Create: `crates/kestrel-core/src/config.rs`
- Modify: `crates/kestrel-core/src/lib.rs` — add `pub mod config;`

**Interfaces:**
- Consumes: nothing from prior tasks.
- Produces: `KeymapLayer { bindings: HashMap<String, String> }`, `AppOverride { bundle_id: Option<String>, exe: Option<String>, bindings: HashMap<String, String> }`, `WindowOverride { title_regex: Option<String>, class: Option<String>, bindings: HashMap<String, String> }`, `ModeOverride { mode: String, bindings: HashMap<String, String> }`, `ConfigFile { defaults: KeymapLayer, apps: Vec<AppOverride>, windows: Vec<WindowOverride>, modes: Vec<ModeOverride> }`, `ConfigError { message: String }`, `parse_config(toml_str: &str) -> Result<ConfigFile, ConfigError>`, `ResolveContext { bundle_id: Option<&str>, exe: Option<&str>, window_title: Option<&str>, window_class: Option<&str>, mode: &str }`, `resolve_bindings(builtin_defaults: &KeymapLayer, user_config: &ConfigFile, ctx: &ResolveContext) -> HashMap<String, String>`, `detect_conflicts(config: &ConfigFile) -> Vec<ConfigError>`.

- [ ] **Step 1: Add dependencies to `crates/kestrel-core/Cargo.toml`**

```toml
[dependencies]
serde = { version = "1", features = ["derive"] }
toml = "0.8"
regex = "1"
```

- [ ] **Step 2: Add the module to `crates/kestrel-core/src/lib.rs`**

```rust
pub mod label;
pub mod search;
pub mod mode;
pub mod confidence;
pub mod replay;
pub mod config;
```

- [ ] **Step 3: Write the failing tests in `crates/kestrel-core/src/config.rs`**

```rust
use std::collections::HashMap;

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct KeymapLayer {
    #[serde(default)]
    pub bindings: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct AppOverride {
    #[serde(default)]
    pub bundle_id: Option<String>,
    #[serde(default)]
    pub exe: Option<String>,
    #[serde(default)]
    pub bindings: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct WindowOverride {
    #[serde(default)]
    pub title_regex: Option<String>,
    #[serde(default)]
    pub class: Option<String>,
    #[serde(default)]
    pub bindings: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct ModeOverride {
    pub mode: String,
    #[serde(default)]
    pub bindings: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct ConfigFile {
    #[serde(default)]
    pub defaults: KeymapLayer,
    #[serde(default)]
    pub apps: Vec<AppOverride>,
    #[serde(default)]
    pub windows: Vec<WindowOverride>,
    #[serde(default)]
    pub modes: Vec<ModeOverride>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConfigError {
    pub message: String,
}

pub fn parse_config(toml_str: &str) -> Result<ConfigFile, ConfigError> {
    todo!()
}

pub struct ResolveContext<'a> {
    pub bundle_id: Option<&'a str>,
    pub exe: Option<&'a str>,
    pub window_title: Option<&'a str>,
    pub window_class: Option<&'a str>,
    pub mode: &'a str,
}

fn app_matches(app: &AppOverride, ctx: &ResolveContext) -> bool {
    todo!()
}

fn window_matches(w: &WindowOverride, ctx: &ResolveContext) -> bool {
    todo!()
}

pub fn resolve_bindings(
    builtin_defaults: &KeymapLayer,
    user_config: &ConfigFile,
    ctx: &ResolveContext,
) -> HashMap<String, String> {
    todo!()
}

pub fn detect_conflicts(config: &ConfigFile) -> Vec<ConfigError> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_minimal_config() {
        let toml_str = r#"
            [defaults.bindings]
            f = "click"
        "#;
        let config = parse_config(toml_str).expect("should parse");
        assert_eq!(config.defaults.bindings.get("f"), Some(&"click".to_string()));
    }

    #[test]
    fn invalid_toml_returns_config_error() {
        let result = parse_config("this is not [ valid toml");
        assert!(result.is_err());
    }

    #[test]
    fn layering_precedence_defaults_lt_user_lt_app_lt_window_lt_mode() {
        let builtin = KeymapLayer {
            bindings: HashMap::from([("f".to_string(), "click".to_string())]),
        };
        let toml_str = r#"
            [defaults.bindings]
            f = "leftclick"

            [[apps]]
            bundle_id = "com.example.app"
            [apps.bindings]
            d = "drag"

            [[windows]]
            title_regex = "^Settings"
            [windows.bindings]
            f = "settings-click"

            [[modes]]
            mode = "HINT"
            [modes.bindings]
            n = "next-match"
        "#;
        let user_config = parse_config(toml_str).unwrap();
        let ctx = ResolveContext {
            bundle_id: Some("com.example.app"),
            exe: None,
            window_title: Some("Settings — General"),
            window_class: None,
            mode: "HINT",
        };
        let resolved = resolve_bindings(&builtin, &user_config, &ctx);
        assert_eq!(resolved.get("f"), Some(&"settings-click".to_string())); // window beats defaults
        assert_eq!(resolved.get("d"), Some(&"drag".to_string())); // app override present
        assert_eq!(resolved.get("n"), Some(&"next-match".to_string())); // mode override present
    }

    #[test]
    fn non_matching_app_and_window_overrides_are_not_applied() {
        let builtin = KeymapLayer { bindings: HashMap::new() };
        let toml_str = r#"
            [[apps]]
            bundle_id = "com.other.app"
            [apps.bindings]
            d = "drag"
        "#;
        let user_config = parse_config(toml_str).unwrap();
        let ctx = ResolveContext {
            bundle_id: Some("com.example.app"),
            exe: None,
            window_title: None,
            window_class: None,
            mode: "AMBIENT",
        };
        let resolved = resolve_bindings(&builtin, &user_config, &ctx);
        assert_eq!(resolved.get("d"), None);
    }

    #[test]
    fn detects_conflicting_bindings_for_the_same_app_and_key() {
        let toml_str = r#"
            [[apps]]
            bundle_id = "com.example.app"
            [apps.bindings]
            f = "click"

            [[apps]]
            bundle_id = "com.example.app"
            [apps.bindings]
            f = "doubleclick"
        "#;
        let config = parse_config(toml_str).unwrap();
        let errors = detect_conflicts(&config);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn no_conflict_when_bindings_agree_or_bundle_ids_differ() {
        let toml_str = r#"
            [[apps]]
            bundle_id = "com.example.app"
            [apps.bindings]
            f = "click"

            [[apps]]
            bundle_id = "com.example.app"
            [apps.bindings]
            f = "click"

            [[apps]]
            bundle_id = "com.other.app"
            [apps.bindings]
            f = "doubleclick"
        "#;
        let config = parse_config(toml_str).unwrap();
        let errors = detect_conflicts(&config);
        assert!(errors.is_empty());
    }
}
```

- [ ] **Step 4: Run the tests to verify they fail**

Run: `cargo test -p kestrel-core`
Expected: compile/panic failures from `todo!()`.

- [ ] **Step 5: Implement `parse_config`, `app_matches`, `window_matches`, `resolve_bindings`, `detect_conflicts`**

```rust
pub fn parse_config(toml_str: &str) -> Result<ConfigFile, ConfigError> {
    toml::from_str(toml_str).map_err(|e| ConfigError { message: e.to_string() })
}

fn app_matches(app: &AppOverride, ctx: &ResolveContext) -> bool {
    if let (Some(want), Some(have)) = (&app.bundle_id, ctx.bundle_id) {
        if want == have {
            return true;
        }
    }
    if let (Some(want), Some(have)) = (&app.exe, ctx.exe) {
        if want == have {
            return true;
        }
    }
    false
}

fn window_matches(w: &WindowOverride, ctx: &ResolveContext) -> bool {
    if let (Some(pattern), Some(title)) = (&w.title_regex, ctx.window_title) {
        if let Ok(re) = regex::Regex::new(pattern) {
            if re.is_match(title) {
                return true;
            }
        }
    }
    if let (Some(want), Some(have)) = (&w.class, ctx.window_class) {
        if want == have {
            return true;
        }
    }
    false
}

pub fn resolve_bindings(
    builtin_defaults: &KeymapLayer,
    user_config: &ConfigFile,
    ctx: &ResolveContext,
) -> HashMap<String, String> {
    let mut result = builtin_defaults.bindings.clone();

    for (k, v) in &user_config.defaults.bindings {
        result.insert(k.clone(), v.clone());
    }
    for app in &user_config.apps {
        if app_matches(app, ctx) {
            for (k, v) in &app.bindings {
                result.insert(k.clone(), v.clone());
            }
        }
    }
    for window in &user_config.windows {
        if window_matches(window, ctx) {
            for (k, v) in &window.bindings {
                result.insert(k.clone(), v.clone());
            }
        }
    }
    for mode_override in &user_config.modes {
        if mode_override.mode == ctx.mode {
            for (k, v) in &mode_override.bindings {
                result.insert(k.clone(), v.clone());
            }
        }
    }

    result
}

pub fn detect_conflicts(config: &ConfigFile) -> Vec<ConfigError> {
    let mut errors = Vec::new();
    for i in 0..config.apps.len() {
        for j in (i + 1)..config.apps.len() {
            let a = &config.apps[i];
            let b = &config.apps[j];
            if a.bundle_id.is_some() && a.bundle_id == b.bundle_id {
                for (key, action_a) in &a.bindings {
                    if let Some(action_b) = b.bindings.get(key) {
                        if action_a != action_b {
                            errors.push(ConfigError {
                                message: format!(
                                    "conflicting binding for key '{}' in app '{}': '{}' vs '{}'",
                                    key,
                                    a.bundle_id.as_deref().unwrap_or(""),
                                    action_a,
                                    action_b
                                ),
                            });
                        }
                    }
                }
            }
        }
    }
    errors
}
```

- [ ] **Step 6: Run the tests to verify they pass**

Run: `cargo test -p kestrel-core`
Expected: all tests in `config::tests` PASS.

- [ ] **Step 7: Commit**

```bash
git add crates/kestrel-core/Cargo.toml crates/kestrel-core/src/lib.rs crates/kestrel-core/src/config.rs
git commit -m "feat(core): add layered config parsing and conflict detection"
```

---

### Task 7: App Catalog schema (§10.4)

**Files:**
- Create: `crates/kestrel-core/src/catalog.rs`
- Modify: `crates/kestrel-core/src/lib.rs` — add `pub mod catalog;`

**Interfaces:**
- Consumes: `toml` (already a dependency as of Task 6).
- Produces: `IndexStrategy` enum (`EventDriven, PollOnIdle, EnumerateOnDemand`), `NameOverride { role: String, identifier: String, name: String }`, `RoleRemap { from_role: String, to_role: String }`, `AppCatalogEntry { bundle_id: String, index_strategy: IndexStrategy, known_broken_attributes: Vec<String>, name_overrides: Vec<NameOverride>, role_remaps: Vec<RoleRemap>, chrome_role_hints: Vec<String>, content_role_hints: Vec<String>, click_escalation_unsafe_roles: Vec<String>, default_mode: Option<String>, suppressed: bool }`, `AppCatalog::from_entries(entries: Vec<AppCatalogEntry>) -> Self`, `.lookup(bundle_id: &str) -> Option<&AppCatalogEntry>`, `.name_override_for(bundle_id: &str, role: &str, identifier: &str) -> Option<&str>`, `.is_click_escalation_safe(bundle_id: &str, role: &str) -> bool`, `.resolved_role(bundle_id: &str, role: &str) -> String`, `parse_catalog(toml_str: &str) -> Result<Vec<AppCatalogEntry>, String>`.

- [ ] **Step 1: Add the module to `crates/kestrel-core/src/lib.rs`**

```rust
pub mod label;
pub mod search;
pub mod mode;
pub mod confidence;
pub mod replay;
pub mod config;
pub mod catalog;
```

- [ ] **Step 2: Write the failing tests in `crates/kestrel-core/src/catalog.rs`**

```rust
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexStrategy {
    EventDriven,
    PollOnIdle,
    EnumerateOnDemand,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct NameOverride {
    pub role: String,
    pub identifier: String,
    pub name: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct RoleRemap {
    pub from_role: String,
    pub to_role: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct AppCatalogEntry {
    pub bundle_id: String,
    pub index_strategy: IndexStrategy,
    #[serde(default)]
    pub known_broken_attributes: Vec<String>,
    #[serde(default)]
    pub name_overrides: Vec<NameOverride>,
    #[serde(default)]
    pub role_remaps: Vec<RoleRemap>,
    #[serde(default)]
    pub chrome_role_hints: Vec<String>,
    #[serde(default)]
    pub content_role_hints: Vec<String>,
    #[serde(default)]
    pub click_escalation_unsafe_roles: Vec<String>,
    #[serde(default)]
    pub default_mode: Option<String>,
    #[serde(default)]
    pub suppressed: bool,
}

pub struct AppCatalog {
    entries: HashMap<String, AppCatalogEntry>,
}

impl AppCatalog {
    pub fn from_entries(entries: Vec<AppCatalogEntry>) -> Self {
        todo!()
    }

    pub fn lookup(&self, bundle_id: &str) -> Option<&AppCatalogEntry> {
        self.entries.get(bundle_id)
    }

    pub fn name_override_for(&self, bundle_id: &str, role: &str, identifier: &str) -> Option<&str> {
        todo!()
    }

    pub fn is_click_escalation_safe(&self, bundle_id: &str, role: &str) -> bool {
        todo!()
    }

    pub fn resolved_role(&self, bundle_id: &str, role: &str) -> String {
        todo!()
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
struct CatalogFile {
    #[serde(default)]
    entries: Vec<AppCatalogEntry>,
}

pub fn parse_catalog(toml_str: &str) -> Result<Vec<AppCatalogEntry>, String> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry() -> AppCatalogEntry {
        AppCatalogEntry {
            bundle_id: "com.example.app".to_string(),
            index_strategy: IndexStrategy::EventDriven,
            known_broken_attributes: vec!["AXValue".to_string()],
            name_overrides: vec![NameOverride {
                role: "AXButton".to_string(),
                identifier: "toolbar-1".to_string(),
                name: "Archive".to_string(),
            }],
            role_remaps: vec![RoleRemap {
                from_role: "AXGenericElement".to_string(),
                to_role: "AXButton".to_string(),
            }],
            chrome_role_hints: vec!["AXToolbar".to_string()],
            content_role_hints: vec!["AXWebArea".to_string()],
            click_escalation_unsafe_roles: vec!["AXDragHandle".to_string()],
            default_mode: Some("AMBIENT".to_string()),
            suppressed: false,
        }
    }

    #[test]
    fn lookup_finds_known_app_and_misses_unknown_app() {
        let catalog = AppCatalog::from_entries(vec![sample_entry()]);
        assert!(catalog.lookup("com.example.app").is_some());
        assert!(catalog.lookup("com.unknown.app").is_none());
    }

    #[test]
    fn name_override_matches_role_and_identifier() {
        let catalog = AppCatalog::from_entries(vec![sample_entry()]);
        assert_eq!(
            catalog.name_override_for("com.example.app", "AXButton", "toolbar-1"),
            Some("Archive")
        );
        assert_eq!(
            catalog.name_override_for("com.example.app", "AXButton", "toolbar-2"),
            None
        );
    }

    #[test]
    fn click_escalation_unsafe_for_listed_role_only() {
        let catalog = AppCatalog::from_entries(vec![sample_entry()]);
        assert!(!catalog.is_click_escalation_safe("com.example.app", "AXDragHandle"));
        assert!(catalog.is_click_escalation_safe("com.example.app", "AXButton"));
    }

    #[test]
    fn click_escalation_defaults_to_safe_for_unknown_app() {
        let catalog = AppCatalog::from_entries(vec![]);
        assert!(catalog.is_click_escalation_safe("com.unknown.app", "AXButton"));
    }

    #[test]
    fn resolved_role_applies_remap_or_identity() {
        let catalog = AppCatalog::from_entries(vec![sample_entry()]);
        assert_eq!(
            catalog.resolved_role("com.example.app", "AXGenericElement"),
            "AXButton"
        );
        assert_eq!(catalog.resolved_role("com.example.app", "AXLink"), "AXLink");
    }

    #[test]
    fn parse_catalog_reads_toml_entries() {
        let toml_str = r#"
            [[entries]]
            bundle_id = "com.example.app"
            index_strategy = "event_driven"
        "#;
        let entries = parse_catalog(toml_str).expect("should parse");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].bundle_id, "com.example.app");
        assert_eq!(entries[0].index_strategy, IndexStrategy::EventDriven);
    }
}
```

- [ ] **Step 3: Run the tests to verify they fail**

Run: `cargo test -p kestrel-core`
Expected: compile/panic failures from `todo!()`.

- [ ] **Step 4: Implement `AppCatalog` methods and `parse_catalog`**

```rust
impl AppCatalog {
    pub fn from_entries(entries: Vec<AppCatalogEntry>) -> Self {
        let map = entries.into_iter().map(|e| (e.bundle_id.clone(), e)).collect();
        AppCatalog { entries: map }
    }

    pub fn name_override_for(&self, bundle_id: &str, role: &str, identifier: &str) -> Option<&str> {
        self.lookup(bundle_id)?
            .name_overrides
            .iter()
            .find(|o| o.role == role && o.identifier == identifier)
            .map(|o| o.name.as_str())
    }

    pub fn is_click_escalation_safe(&self, bundle_id: &str, role: &str) -> bool {
        match self.lookup(bundle_id) {
            Some(entry) => !entry.click_escalation_unsafe_roles.iter().any(|r| r == role),
            None => true,
        }
    }

    pub fn resolved_role(&self, bundle_id: &str, role: &str) -> String {
        match self.lookup(bundle_id) {
            Some(entry) => entry
                .role_remaps
                .iter()
                .find(|r| r.from_role == role)
                .map(|r| r.to_role.clone())
                .unwrap_or_else(|| role.to_string()),
            None => role.to_string(),
        }
    }
}

pub fn parse_catalog(toml_str: &str) -> Result<Vec<AppCatalogEntry>, String> {
    let file: CatalogFile = toml::from_str(toml_str).map_err(|e| e.to_string())?;
    Ok(file.entries)
}
```

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test -p kestrel-core`
Expected: all tests in `catalog::tests` PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/kestrel-core/src/lib.rs crates/kestrel-core/src/catalog.rs
git commit -m "feat(core): add App Catalog schema and TOML loader"
```

---

### Task 8: Engine integration + runnable demo (§6.3, §8 W1–W4)

**Files:**
- Create: `crates/kestrel-core/src/engine.rs`
- Modify: `crates/kestrel-core/src/lib.rs` — add `pub mod engine;`
- Create: `crates/kestrel-core/src/bin/demo.rs`
- Create: `README.md` (repo root)

**Interfaces:**
- Consumes: `label::{ElementSources, Label, SyntheticAlphabet, resolve_label}` (Task 1), `search::{SearchableItem, SearchIndex, SearchState, Direction}` (Task 2).
- Produces: `HintSession::build(elements: Vec<ElementSources>) -> Self`, `.search(&self, query: &str, origin: usize, direction: Direction) -> SearchState`, `.advance(&self, state: &SearchState, count: usize) -> SearchState`, `.retreat(&self, state: &SearchState, count: usize) -> SearchState`, `.current_index(&self, state: &SearchState) -> Option<usize>`, and public field `labels: Vec<Label>`.

- [ ] **Step 1: Add the module to `crates/kestrel-core/src/lib.rs`**

```rust
pub mod label;
pub mod search;
pub mod mode;
pub mod confidence;
pub mod replay;
pub mod config;
pub mod catalog;
pub mod engine;
```

- [ ] **Step 2: Write the failing tests in `crates/kestrel-core/src/engine.rs`**

```rust
use crate::label::{resolve_label, ElementSources, Label, SyntheticAlphabet};
use crate::search::{Direction, SearchIndex, SearchState, SearchableItem};

pub struct HintSession {
    index: SearchIndex,
    pub labels: Vec<Label>,
}

impl HintSession {
    pub fn build(elements: Vec<ElementSources>) -> Self {
        todo!()
    }

    pub fn search(&self, query: &str, origin: usize, direction: Direction) -> SearchState {
        self.index.search(query, origin, direction)
    }

    pub fn advance(&self, state: &SearchState, count: usize) -> SearchState {
        self.index.advance(state, count)
    }

    pub fn retreat(&self, state: &SearchState, count: usize) -> SearchState {
        self.index.retreat(state, count)
    }

    pub fn current_index(&self, state: &SearchState) -> Option<usize> {
        self.index.current_item(state).map(|item| item.id.parse().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_elements() -> Vec<ElementSources> {
        vec![
            ElementSources { accessible_name: Some("Send".into()), visible_text: Some("Send".into()), ocr_text: None },
            ElementSources { accessible_name: Some("Archive".into()), visible_text: None, ocr_text: None },
            ElementSources { accessible_name: None, visible_text: None, ocr_text: None },
        ]
    }

    #[test]
    fn build_resolves_labels_by_priority_with_synthetic_fallback() {
        let session = HintSession::build(fixture_elements());
        assert_eq!(session.labels[0].text, "Send");
        assert_eq!(session.labels[1].text, "Archive");
        // Synthetic codes are assigned positionally (element i pairs with codes[i]),
        // even though elements 0 and 1 don't end up using theirs. Codes for 3 elements
        // are ["f", "j", "d"], so the third element's assigned code is "d".
        assert_eq!(session.labels[2].text, "d");
    }

    #[test]
    fn search_and_navigate_end_to_end() {
        let session = HintSession::build(fixture_elements());
        let state = session.search("arch", 0, Direction::Forward);
        assert_eq!(session.current_index(&state), Some(1));
    }

    #[test]
    fn synthetic_alphabet_matches_element_count() {
        let elements: Vec<ElementSources> = (0..3).map(|_| ElementSources::default()).collect();
        let session = HintSession::build(elements);
        let codes: Vec<&str> = session.labels.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(codes, vec!["f", "j", "d"]);
    }
}
```

- [ ] **Step 3: Run the tests to verify they fail**

Run: `cargo test -p kestrel-core`
Expected: compile/panic failures from `todo!()`.

- [ ] **Step 4: Implement `HintSession::build`**

```rust
impl HintSession {
    pub fn build(elements: Vec<ElementSources>) -> Self {
        let alphabet = SyntheticAlphabet::home_row_biased();
        let codes = alphabet.generate_codes(elements.len());
        let labels: Vec<Label> = elements
            .iter()
            .zip(codes.iter())
            .map(|(src, code)| resolve_label(src, code))
            .collect();
        let items: Vec<SearchableItem> = labels
            .iter()
            .enumerate()
            .map(|(i, l)| SearchableItem { id: i.to_string(), label: l.text.clone() })
            .collect();
        HintSession { index: SearchIndex::new(items), labels }
    }
}
```

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test -p kestrel-core`
Expected: all tests in `engine::tests` PASS.

- [ ] **Step 6: Write the runnable demo binary `crates/kestrel-core/src/bin/demo.rs`**

```rust
use kestrel_core::engine::HintSession;
use kestrel_core::label::ElementSources;
use kestrel_core::search::Direction;
use std::io::{self, BufRead, Write};

fn fixture_screen() -> Vec<ElementSources> {
    vec![
        ElementSources { accessible_name: Some("Send".into()), visible_text: Some("Send".into()), ocr_text: None },
        ElementSources { accessible_name: Some("Archive".into()), visible_text: None, ocr_text: None }, // icon-only
        ElementSources { accessible_name: Some("Edit".into()), visible_text: Some("Edit".into()), ocr_text: None },
        ElementSources { accessible_name: Some("Edit".into()), visible_text: Some("Edit".into()), ocr_text: None },
        ElementSources { accessible_name: None, visible_text: None, ocr_text: None }, // unlabelled
    ]
}

fn main() {
    let session = HintSession::build(fixture_screen());

    println!("Kestrel core engine demo — labels on this fixture screen:");
    for (i, label) in session.labels.iter().enumerate() {
        println!("  [{i}] \"{}\" ({:?})", label.text, label.source);
    }
    println!();
    println!("Type a query (as in `/query` in HINT mode), then 'n'/'N'/'<count>n'/'<count>N' to navigate, 'q' to quit.");

    let stdin = io::stdin();
    let mut state = None;

    loop {
        print!("> ");
        io::stdout().flush().unwrap();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).unwrap() == 0 {
            break;
        }
        let input = line.trim();
        if input == "q" {
            break;
        }

        match parse_nav(input) {
            Some((count, forward)) => match &state {
                Some(s) => {
                    state = Some(if forward { session.advance(s, count) } else { session.retreat(s, count) });
                }
                None => {
                    println!("(no active search)");
                    continue;
                }
            },
            None => {
                state = Some(session.search(input, 0, Direction::Forward));
            }
        }

        if let Some(s) = &state {
            let total = s.matches.len();
            let pos = s.current.map(|c| c + 1).unwrap_or(0);
            match session.current_index(s) {
                Some(idx) => println!("{pos}/{total} -> [{idx}] \"{}\"", session.labels[idx].text),
                None => println!("0/0 (no matches)"),
            }
        }
    }
}

/// Parses "n" / "N" / "<count>n" / "<count>N" into (count, is_forward).
/// Returns None for anything else, which the caller treats as a new search query.
fn parse_nav(input: &str) -> Option<(usize, bool)> {
    if input == "n" {
        return Some((1, true));
    }
    if input == "N" {
        return Some((1, false));
    }
    if let Some(prefix) = input.strip_suffix('n') {
        if let Ok(count) = prefix.parse::<usize>() {
            return Some((count, true));
        }
    }
    if let Some(prefix) = input.strip_suffix('N') {
        if let Ok(count) = prefix.parse::<usize>() {
            return Some((count, false));
        }
    }
    None
}
```

- [ ] **Step 7: Run the demo manually to confirm it builds and behaves**

Run: `cargo run -p kestrel-core --bin demo` then type `arch` and press Enter, then type `edit`, then `n`, then `q`.
Expected: `arch` reports `1/1 -> [1] "Archive"`; `edit` reports `1/2 -> [2] "Edit"`; `n` advances to `2/2 -> [3] "Edit"`; `q` exits cleanly.

- [ ] **Step 8: Write `README.md` at the repo root documenting scope**

```markdown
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
```

- [ ] **Step 9: Commit**

```bash
git add crates/kestrel-core/src/lib.rs crates/kestrel-core/src/engine.rs crates/kestrel-core/src/bin/demo.rs README.md
git commit -m "feat(core): wire label+search into HintSession with a runnable demo"
```

---

## Post-plan note for the controller (not a task)

After Task 8's review is clean, update `MILESTONES.md` (repo root, outside this plan's workspace) to mark "Milestone 1 — Core Engine (Rust)" complete, list the 8 tasks and their commit ranges, and record R-SCOPE-1 plus any other rulings made during execution. Native-platform milestones (M0 spikes requiring real devices/TCC permissions, M1's OS-integrated alpha, M2-M4) get explicit "blocked — requires human/hardware" entries rather than being silently omitted, so a future session picking up `MILESTONES.md` knows exactly what was and wasn't attempted and why.
