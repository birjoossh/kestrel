//! Task 5: the HINT-mode input loop, wired to `kestrel-core`.
//!
//! This is deliberately free of any macOS API: it takes an element list + a
//! stream of keystrokes and produces `Action`s for the caller to carry out
//! (repaint the overlay, post a click, tear down). That keeps the interesting
//! logic unit-testable without a Mac — the AppKit run loop (task 3) and the
//! overlay (task 4) just feed it and act on what it returns.
//!
//! Exercised by the unit tests below; the non-test call sites land with tasks
//! 3–4, so the public surface is `dead_code`-allowed until then.
#![allow(dead_code)]

use kestrel_core::engine::HintSession;
use kestrel_core::label::ElementSources;
use kestrel_core::mode::{Event as ModeEvent, Mode, ModeMachine};
use kestrel_core::search::SearchState;

/// A hintable on-screen element: its resolved name and where to click.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub name: Option<String>,
    pub frame: Option<(f64, f64, f64, f64)>,
    /// Whether the name is already painted on screen by the app itself — a
    /// button that reads "Send" versus an icon-only button whose name exists
    /// only in the accessibility tree. Drives whether the overlay needs to
    /// draw a badge at all (PRD §6.4: the visible label *is* the label).
    pub name_is_visible: bool,
    /// Window-server number of the window this target sits in (0 if unknown).
    /// Lets the background pass replace one window's targets and keep the rest.
    pub window: u32,
}

/// What the user has typed and what it currently points at.
#[derive(Debug, Clone, PartialEq)]
pub struct Status<'a> {
    /// True after `/`: the query is a substring search rather than a label.
    pub searching: bool,
    /// True after `;`: a search whose commit moves the pointer, no click.
    pub pointing: bool,
    pub query: &'a str,
    /// 1-based position among the matches, or 0 when there are none.
    pub position: usize,
    pub total: usize,
    /// The label `Enter` would commit.
    pub target: Option<&'a str>,
}

/// One hint as the overlay should draw it.
#[derive(Debug, Clone, PartialEq)]
pub struct Hint<'a> {
    pub text: &'a str,
    pub frame: Option<(f64, f64, f64, f64)>,
    /// False once the query has ruled this target out; draw it dimmed.
    pub matching: bool,
    /// The app does not show this name itself, so the overlay must. False for
    /// controls the user can already read — painting those just covers up the
    /// interface with what it already says.
    pub needs_badge: bool,
    /// The match `Enter` would commit right now. Worth drawing even when the
    /// element is self-labelling, so the user can see where the click will land.
    pub is_current: bool,
}

/// What the caller should do after feeding a keystroke.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Nothing changed.
    Nothing,
    /// Visible state changed (filter text, search position); repaint the overlay.
    Redraw,
    /// Commit to a target: move HINT → AMBIENT and click this frame (if known).
    Activate {
        label: String,
        frame: Option<(f64, f64, f64, f64)>,
    },
    /// Commit to a target without clicking: move the pointer to its centre
    /// and leave HINT mode, so the user can hover, scroll or click themselves.
    PointAt {
        label: String,
        frame: Option<(f64, f64, f64, f64)>,
    },
    /// Leave HINT mode with no action (Esc on an empty buffer, or timeout).
    Dismiss,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum InputMode {
    /// Typing a label directly.
    Label,
    /// After `/`: building a search query.
    Search,
}

pub struct Controller {
    fsm: ModeMachine,
    session: HintSession,
    labels: Vec<String>,
    targets: Vec<Target>,
    input_mode: InputMode,
    buffer: String,
    search: Option<SearchState>,
    /// Set by `;`: this search commits by moving the pointer, not clicking.
    pointing: bool,
}

/// Like `/`, but `⏎` moves the pointer to the match instead of clicking.
pub const POINT_PREFIX: char = ';';

impl Controller {
    /// Build a controller for the given targets and immediately enter HINT mode.
    pub fn enter(targets: Vec<Target>) -> Self {
        let sources: Vec<ElementSources> = targets
            .iter()
            .map(|t| ElementSources {
                accessible_name: t.name.clone(),
                visible_text: None,
                ocr_text: None,
            })
            .collect();
        let session = HintSession::build(sources);
        let labels = session.labels.iter().map(|l| l.text.clone()).collect();

        let mut fsm = ModeMachine::new();
        let _ = fsm.dispatch(ModeEvent::EnterHint);

        Controller {
            fsm,
            session,
            labels,
            targets,
            input_mode: InputMode::Label,
            buffer: String::new(),
            search: None,
            pointing: false,
        }
    }

    /// Swap in the deeper target set from the background pass (PRD §11.7
    /// phase 2). Returns whether the swap happened.
    ///
    /// Refused while anything is typed. Synthetic codes are assigned
    /// positionally, so a longer element list renames them — re-labelling under
    /// a half-typed label would leave the same remaining keystrokes pointing at
    /// a different element, and land the click somewhere the user never chose.
    /// A bare `/` commits the user to nothing, so that still swaps.
    pub fn retarget(&mut self, targets: Vec<Target>) -> bool {
        if !self.buffer.is_empty() {
            return false;
        }
        let sources: Vec<ElementSources> = targets
            .iter()
            .map(|t| ElementSources {
                accessible_name: t.name.clone(),
                visible_text: None,
                ocr_text: None,
            })
            .collect();
        self.session = HintSession::build(sources);
        self.labels = self.session.labels.iter().map(|l| l.text.clone()).collect();
        self.targets = targets;
        // An empty query still carries state — the `/` prompt's match count —
        // so rebuild it against the new index rather than dropping it.
        self.search = match self.input_mode {
            InputMode::Search => Some(self.session.search_ranked("")),
            InputMode::Label => None,
        };
        true
    }

    pub fn mode(&self) -> Mode {
        self.fsm.current()
    }

    pub fn targets(&self) -> &[Target] {
        &self.targets
    }

    pub fn labels(&self) -> &[String] {
        &self.labels
    }

    /// Current search matches as indices into `targets`, for overlay highlighting.
    pub fn search_matches(&self) -> &[usize] {
        self.search
            .as_ref()
            .map(|s| s.matches.as_slice())
            .unwrap_or(&[])
    }

    /// What the overlay should paint: every target's label, where it sits, and
    /// whether it still matches what the user has typed. Non-matching hints are
    /// reported rather than dropped so the caller can dim them in place —
    /// positions that stay put are easier to track than a list that reflows.
    pub fn hints(&self) -> Vec<Hint<'_>> {
        let current = self.current_target();
        self.labels
            .iter()
            .enumerate()
            .map(|(i, label)| Hint {
                text: label.as_str(),
                frame: self.targets.get(i).and_then(|t| t.frame),
                matching: self.is_matching(i),
                needs_badge: !self.targets.get(i).is_some_and(|t| t.name_is_visible),
                is_current: current == Some(i),
            })
            .collect()
    }

    /// Index of the target `Enter` would commit, if any.
    pub fn current_target(&self) -> Option<usize> {
        let s = self.search.as_ref()?;
        s.matches.get(s.current?).copied()
    }

    fn is_matching(&self, idx: usize) -> bool {
        match self.input_mode {
            InputMode::Search => match &self.search {
                // An empty query matches everything; a real one only its hits.
                Some(s) if self.buffer.is_empty() => {
                    let _ = s;
                    true
                }
                Some(s) => s.matches.contains(&idx),
                None => true,
            },
            InputMode::Label if self.buffer.is_empty() => true,
            InputMode::Label => self
                .labels
                .get(idx)
                .is_some_and(|l| l.starts_with(&self.buffer)),
        }
    }

    /// What the on-screen panel shows: the query so far and where it points.
    ///
    /// `None` only in label entry with nothing typed — there is genuinely
    /// nothing to say. The bare `/` prompt *does* show, even with an empty
    /// query: `/` puts the user in a different mode, and a mode you cannot see
    /// is a mode you cannot tell you have left. Hiding it made pressing `/` and
    /// pressing backspace to undo it look identical — as though the `/` were
    /// stuck and undeletable.
    pub fn status(&self) -> Option<Status<'_>> {
        let searching = self.input_mode == InputMode::Search;
        if self.buffer.is_empty() && !searching {
            return None;
        }
        let (position, total, target) = match &self.search {
            Some(s) => (
                s.current.map(|c| c + 1).unwrap_or(0),
                s.matches.len(),
                s.current
                    .and_then(|c| s.matches.get(c))
                    .and_then(|&i| self.labels.get(i))
                    .map(String::as_str),
            ),
            None => {
                // Label entry: the "matches" are the labels still reachable by
                // extending what has been typed.
                let hits: Vec<&String> = self
                    .labels
                    .iter()
                    .filter(|l| l.starts_with(&self.buffer))
                    .collect();
                (
                    if hits.is_empty() { 0 } else { 1 },
                    hits.len(),
                    hits.first().map(|s| s.as_str()),
                )
            }
        };
        Some(Status {
            searching,
            pointing: self.pointing,
            query: &self.buffer,
            position,
            total,
            target,
        })
    }

    /// One-line view of what the user has typed and where it points — the
    /// search status line of PRD §7.4 (`3/12`), used by the terminal echo now
    /// and by the overlay later.
    pub fn status_line(&self) -> String {
        match (&self.input_mode, &self.search) {
            (InputMode::Search, Some(s)) => {
                let total = s.matches.len();
                let pos = s.current.map(|c| c + 1).unwrap_or(0);
                let target = s
                    .current
                    .and_then(|c| s.matches.get(c))
                    .and_then(|&i| self.labels.get(i))
                    .map(String::as_str)
                    .unwrap_or("—");
                format!("{}{}  {pos}/{total}  {target}", self.sigil(), self.buffer)
            }
            (InputMode::Search, None) => format!("{}{}", self.sigil(), self.buffer),
            (InputMode::Label, _) if self.buffer.is_empty() => String::new(),
            (InputMode::Label, _) => {
                let hits: Vec<&str> = self
                    .labels
                    .iter()
                    .filter(|l| l.starts_with(&self.buffer))
                    .map(String::as_str)
                    .take(6)
                    .collect();
                format!("{}  → {}", self.buffer, hits.join("  "))
            }
        }
    }

    fn sigil(&self) -> char {
        if self.pointing {
            POINT_PREFIX
        } else {
            '/'
        }
    }

    fn activate(&mut self, idx: usize) -> Action {
        self.commit(idx, false)
    }

    fn commit(&mut self, idx: usize, point_only: bool) -> Action {
        self.pointing = false;
        let _ = self.fsm.dispatch(ModeEvent::TargetActedOn);
        // Clear the query as the action commits. The caller normally replaces
        // this controller with a freshly enumerated one, but if that walk is
        // slow or fails, a stale query must not sit in the panel describing a
        // search that is already over.
        self.buffer.clear();
        self.search = None;
        self.input_mode = InputMode::Label;
        let label = self.labels.get(idx).cloned().unwrap_or_default();
        let frame = self.targets.get(idx).and_then(|t| t.frame);
        if point_only {
            Action::PointAt { label, frame }
        } else {
            Action::Activate { label, frame }
        }
    }

    fn dismiss(&mut self) -> Action {
        let _ = self.fsm.dispatch(ModeEvent::Escape);
        Action::Dismiss
    }

    /// Feed one key. `key` is the character typed; use [`Controller::escape`],
    /// [`Controller::enter`] etc. for named keys.
    pub fn on_char(&mut self, key: char) -> Action {
        match self.input_mode {
            InputMode::Label if key == '/' => {
                self.input_mode = InputMode::Search;
                self.pointing = false;
                self.buffer.clear();
                self.search = Some(self.session.search_ranked(""));
                Action::Redraw
            }
            // `;`: a search, like `/`, that points rather than clicks. Names
            // are matched case-insensitively here, so `;terminal` finds
            // "Terminal" — label entry would need the exact casing.
            InputMode::Label
                if key == POINT_PREFIX
                    && self.buffer.is_empty()
                    && !self.labels.iter().any(|l| l.starts_with(POINT_PREFIX)) =>
            {
                self.input_mode = InputMode::Search;
                self.pointing = true;
                self.buffer.clear();
                self.search = Some(self.session.search_ranked(""));
                Action::Redraw
            }
            InputMode::Label => {
                self.buffer.push(key);
                // Exact label match commits immediately.
                if let Some(idx) = self.labels.iter().position(|l| *l == self.buffer) {
                    return self.activate(idx);
                }
                // Dead end — no label has this as a prefix. Drop the char.
                let still_possible = self.labels.iter().any(|l| l.starts_with(&self.buffer));
                if !still_possible {
                    self.buffer.pop();
                    return Action::Nothing;
                }
                Action::Redraw
            }
            // Every printable character is query text. Nothing is reserved:
            // `n`, `N` and digits are ordinary letters here, exactly as they
            // are while typing `/...` in vim. Navigation is on Tab instead —
            // see `on_tab`.
            InputMode::Search => {
                self.buffer.push(key);
                self.search = Some(self.session.search_ranked(&self.buffer));
                Action::Redraw
            }
        }
    }

    /// Tab / Shift-Tab: step to the next / previous match while the query is
    /// still being typed.
    ///
    /// Vim can reserve `n`/`N` for this because its search is committed with
    /// Enter first, so the query is no longer live. Ours is incremental — the
    /// query stays editable until you click — so reserving letters would make
    /// them untypeable. Tab is not a text character, so it costs nothing.
    pub fn on_tab(&mut self, backwards: bool) -> Action {
        let Some(state) = self.search.take() else {
            return Action::Nothing;
        };
        let next = if backwards {
            self.session.retreat(&state, 1)
        } else {
            self.session.advance(&state, 1)
        };
        self.search = Some(next);
        Action::Redraw
    }

    /// Backspace.
    pub fn on_backspace(&mut self) -> Action {
        if self.buffer.pop().is_none() && self.input_mode == InputMode::Search {
            // Backspacing out of an empty query returns to label entry.
            self.input_mode = InputMode::Label;
            self.search = None;
            self.pointing = false;
            return Action::Redraw;
        }
        if self.input_mode == InputMode::Search {
            self.search = Some(self.session.search_ranked(&self.buffer));
        }
        Action::Redraw
    }

    /// Return / Enter — commit the current search match, if any.
    /// `point_only` (⇧⏎) moves the pointer there instead of clicking.
    pub fn on_enter(&mut self, point_only: bool) -> Action {
        if let Some(state) = &self.search {
            if let Some(pos) = state.current {
                if let Some(&idx) = state.matches.get(pos) {
                    return self.commit(idx, point_only || self.pointing);
                }
            }
        }
        Action::Nothing
    }

    /// Esc — clear the query first, then dismiss HINT mode.
    pub fn on_escape(&mut self) -> Action {
        if self.input_mode == InputMode::Search && !self.buffer.is_empty() {
            self.buffer.clear();
            self.search = Some(self.session.search_ranked(""));
            return Action::Redraw;
        }
        if self.input_mode == InputMode::Search {
            self.input_mode = InputMode::Label;
            self.search = None;
            self.pointing = false;
            return Action::Redraw;
        }
        if !self.buffer.is_empty() {
            self.buffer.clear();
            return Action::Redraw;
        }
        self.dismiss()
    }

    /// Activation timed out with no input.
    pub fn on_timeout(&mut self) -> Action {
        let _ = self.fsm.dispatch(ModeEvent::Timeout);
        Action::Dismiss
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets() -> Vec<Target> {
        vec![
            // "Send" reads its own name on screen; "Archive" is icon-only, so
            // its name lives only in the AX tree and the overlay must draw it.
            Target {
                name: Some("Send".into()),
                frame: Some((0.0, 0.0, 10.0, 10.0)),
                name_is_visible: true,
                window: 0,
            },
            Target {
                name: Some("Archive".into()),
                frame: Some((20.0, 0.0, 10.0, 10.0)),
                name_is_visible: false,
                window: 0,
            },
            Target {
                name: Some("Edit".into()),
                frame: Some((40.0, 0.0, 10.0, 10.0)),
                name_is_visible: true,
                window: 0,
            },
            Target {
                name: Some("Edit".into()),
                frame: Some((60.0, 0.0, 10.0, 10.0)),
                name_is_visible: true,
                window: 0,
            },
            Target {
                name: None,
                frame: Some((80.0, 0.0, 10.0, 10.0)),
                name_is_visible: false,
                window: 0,
            }, // synthetic code
        ]
    }

    #[test]
    fn enters_hint_mode() {
        let c = Controller::enter(targets());
        assert_eq!(c.mode(), Mode::Hint);
    }

    #[test]
    fn typing_an_exact_label_activates_that_target() {
        let mut c = Controller::enter(targets());
        assert_eq!(c.on_char('S'), Action::Redraw);
        assert_eq!(c.on_char('e'), Action::Redraw);
        assert_eq!(c.on_char('n'), Action::Redraw);
        let action = c.on_char('d');
        assert_eq!(
            action,
            Action::Activate {
                label: "Send".into(),
                frame: Some((0.0, 0.0, 10.0, 10.0))
            }
        );
        assert_eq!(c.mode(), Mode::Ambient);
    }

    #[test]
    fn semicolon_searches_by_name_and_enter_points_instead_of_clicking() {
        let mut c = Controller::enter(targets());
        assert_eq!(c.on_char(';'), Action::Redraw);
        assert!(c.status().is_some_and(|s| s.pointing && s.searching));
        // Lowercase: a search, not exact-case label entry.
        for ch in "send".chars() {
            assert_eq!(c.on_char(ch), Action::Redraw);
        }
        assert!(c.status_line().starts_with(";send"));
        assert_eq!(
            c.on_enter(false),
            Action::PointAt {
                label: "Send".into(),
                frame: Some((0.0, 0.0, 10.0, 10.0))
            }
        );
        assert_eq!(c.mode(), Mode::Ambient);
    }

    #[test]
    fn leaving_a_point_search_forgets_it() {
        let mut c = Controller::enter(targets());
        c.on_char(';');
        assert_eq!(c.on_backspace(), Action::Redraw);
        assert!(c.status().is_none());
        c.on_char(';');
        assert_eq!(c.on_escape(), Action::Redraw);
        assert!(c.status().is_none());
        // A plain `/` search afterwards clicks as usual.
        c.on_char('/');
        for ch in "send".chars() {
            c.on_char(ch);
        }
        assert!(matches!(c.on_enter(false), Action::Activate { .. }));
    }

    #[test]
    fn shift_enter_points_at_the_search_match() {
        let mut c = Controller::enter(targets());
        c.on_char('/');
        for ch in "send".chars() {
            c.on_char(ch);
        }
        assert!(matches!(c.on_enter(true), Action::PointAt { .. }));
    }

    #[test]
    fn dead_end_keystrokes_are_dropped() {
        let mut c = Controller::enter(targets());
        assert_eq!(c.on_char('S'), Action::Redraw);
        assert_eq!(c.on_char('z'), Action::Nothing); // no label "Sz..."
                                                     // buffer is back to "S", so finishing "Send" still works
        c.on_char('e');
        c.on_char('n');
        assert!(matches!(c.on_char('d'), Action::Activate { .. }));
    }

    #[test]
    fn slash_search_then_enter_activates_current_match() {
        let mut c = Controller::enter(targets());
        assert_eq!(c.on_char('/'), Action::Redraw);
        for ch in "edit".chars() {
            c.on_char(ch);
        }
        // matches = targets 2 and 3; current = first = idx 2
        assert_eq!(c.search_matches(), &[2, 3]);
        let action = c.on_enter(false);
        assert_eq!(
            action,
            Action::Activate {
                label: "Edit".into(),
                frame: Some((40.0, 0.0, 10.0, 10.0))
            }
        );
    }

    #[test]
    fn tab_advances_the_search_cursor_and_enter_commits_it() {
        let mut c = Controller::enter(targets());
        c.on_char('/');
        for ch in "edit".chars() {
            c.on_char(ch);
        }
        assert_eq!(c.on_tab(false), Action::Redraw); // advance to second match
        let action = c.on_enter(false);
        assert_eq!(
            action,
            Action::Activate {
                label: "Edit".into(),
                frame: Some((60.0, 0.0, 10.0, 10.0))
            }
        );
    }

    #[test]
    fn shift_tab_steps_backwards_with_wraparound() {
        let mut c = Controller::enter(targets());
        c.on_char('/');
        for ch in "edit".chars() {
            c.on_char(ch);
        }
        // Two matches; stepping back from the first wraps to the last.
        assert_eq!(c.on_tab(true), Action::Redraw);
        let action = c.on_enter(false);
        assert_eq!(
            action,
            Action::Activate {
                label: "Edit".into(),
                frame: Some((60.0, 0.0, 10.0, 10.0))
            }
        );
    }

    #[test]
    fn letters_reserved_by_vim_are_ordinary_query_text() {
        // The bug this replaced: `n` was intercepted for navigation, so no
        // query containing it could ever be typed.
        let mut c = Controller::enter(vec![
            Target {
                name: Some("Send".into()),
                frame: Some((0.0, 0.0, 8.0, 8.0)),
                name_is_visible: true,
                window: 0,
            },
            Target {
                name: Some("New Chat".into()),
                frame: Some((9.0, 0.0, 8.0, 8.0)),
                name_is_visible: true,
                window: 0,
            },
        ]);
        c.on_char('/');
        for ch in "new".chars() {
            c.on_char(ch);
        }
        assert_eq!(c.status_line(), "/new  1/1  New Chat");
    }

    #[test]
    fn digits_are_query_text_not_a_count_prefix() {
        let mut c = Controller::enter(vec![
            Target {
                name: Some("Tab 2".into()),
                frame: Some((0.0, 0.0, 8.0, 8.0)),
                name_is_visible: true,
                window: 0,
            },
            Target {
                name: Some("Other".into()),
                frame: Some((9.0, 0.0, 8.0, 8.0)),
                name_is_visible: true,
                window: 0,
            },
        ]);
        c.on_char('/');
        c.on_char('2');
        assert_eq!(c.search_matches(), &[0]);
    }

    #[test]
    fn the_panel_stays_hidden_until_something_is_typed() {
        let c = Controller::enter(targets());
        assert_eq!(
            c.status(),
            None,
            "label entry with nothing typed says nothing"
        );
    }

    #[test]
    fn backspacing_the_slash_prompt_visibly_leaves_search() {
        // Reported as "if the first character is / you cannot delete it": the
        // state machine was already correct, but entering and leaving search
        // both showed nothing, so neither keystroke looked like it worked.
        let mut c = Controller::enter(targets());
        c.on_char('/');
        assert!(
            c.status().is_some_and(|s| s.searching),
            "the / prompt shows"
        );
        c.on_backspace();
        assert_eq!(c.status(), None, "backspace out of search is visible too");
        // And label entry works again straight away.
        c.on_char('S');
        assert!(c.status().is_some_and(|s| !s.searching && s.query == "S"));
    }

    #[test]
    fn the_panel_reports_the_query_and_where_it_points() {
        let mut c = Controller::enter(targets());
        c.on_char('/');
        let prompt = c.status().expect("the bare / prompt is visible");
        assert!(prompt.searching);
        assert_eq!(prompt.query, "");
        for ch in "edit".chars() {
            c.on_char(ch);
        }
        let s = c.status().expect("a typed query has something to say");
        assert!(s.searching);
        assert_eq!(s.query, "edit");
        assert_eq!((s.position, s.total), (1, 2));
        assert_eq!(s.target, Some("Edit"));
    }

    #[test]
    fn the_panel_clears_once_the_action_is_taken() {
        let mut c = Controller::enter(targets());
        c.on_char('/');
        for ch in "arch".chars() {
            c.on_char(ch);
        }
        assert!(c.status().is_some());
        assert!(matches!(c.on_enter(false), Action::Activate { .. }));
        // The session resets on commit, so the panel has nothing to show.
        assert_eq!(c.status(), None);
    }

    #[test]
    fn label_entry_reports_how_many_labels_are_still_reachable() {
        let mut c = Controller::enter(targets());
        c.on_char('E'); // "Edit", "Edit"
        let s = c.status().expect("typing a label prefix says something");
        assert!(!s.searching);
        assert_eq!(s.query, "E");
        assert_eq!(s.total, 2);
    }

    #[test]
    fn a_self_labelling_target_stays_reachable_without_a_badge() {
        // Not painting over a control the user can already read must not make
        // it un-hintable: it stays in the namespace, `/` still finds it, and it
        // is drawn once it becomes the match Enter would commit — otherwise the
        // user cannot see where the click will land.
        let mut c = Controller::enter(targets());
        assert!(c.labels().contains(&"Send".to_string()));

        c.on_char('/');
        for ch in "Send".chars() {
            c.on_char(ch);
        }
        let status = c.status().unwrap();
        assert_eq!(status.total, 1);
        assert_eq!(status.target, Some("Send"));

        let hint = &c.hints()[0];
        assert!(!hint.needs_badge, "Send reads its own name");
        assert!(hint.is_current, "and is still drawn as the committed match");

        assert_eq!(
            c.on_enter(false),
            Action::Activate {
                label: "Send".into(),
                frame: Some((0.0, 0.0, 10.0, 10.0))
            }
        );
    }

    #[test]
    fn only_elements_the_user_cannot_read_need_a_badge() {
        let c = Controller::enter(targets());
        let hints = c.hints();
        // "Send" and both "Edit"s label themselves on screen; the icon-only
        // "Archive" and the unnamed element do not.
        assert!(!hints[0].needs_badge, "Send reads its own name");
        assert!(hints[1].needs_badge, "Archive is icon-only");
        assert!(!hints[2].needs_badge);
        assert!(!hints[3].needs_badge);
        assert!(
            hints[4].needs_badge,
            "unnamed element gets a synthetic code"
        );
    }

    #[test]
    fn the_committed_match_is_flagged_current() {
        let mut c = Controller::enter(targets());
        c.on_char('/');
        for ch in "arch".chars() {
            c.on_char(ch);
        }
        let hints = c.hints();
        assert!(
            hints[1].is_current,
            "Archive is the match Enter would commit"
        );
        assert_eq!(hints.iter().filter(|h| h.is_current).count(), 1);
    }

    #[test]
    fn no_target_is_current_before_a_search_starts() {
        let c = Controller::enter(targets());
        assert_eq!(c.current_target(), None);
        assert!(c.hints().iter().all(|h| !h.is_current));
    }

    #[test]
    fn search_ranks_prefix_matches_above_incidental_substrings() {
        let mut c = Controller::enter(targets());
        c.on_char('/');
        c.on_char('e');
        // Targets are Send, Archive, Edit, Edit. Both "Edit"s start with 'e'
        // (prefix); "Send" and "Archive" merely contain one (substring), so
        // they rank below — the user typing `e` means the Edits.
        assert_eq!(c.search_matches(), &[2, 3, 0, 1]);
    }

    #[test]
    fn repeated_tab_walks_the_whole_match_list() {
        let mut c = Controller::enter(targets());
        c.on_char('/');
        c.on_char('e');
        assert_eq!(c.search_matches(), &[2, 3, 0, 1]);
        c.on_tab(false);
        c.on_tab(false); // matches[0] -> matches[2], i.e. target 0
        let action = c.on_enter(false);
        assert_eq!(
            action,
            Action::Activate {
                label: "Send".into(),
                frame: Some((0.0, 0.0, 10.0, 10.0))
            }
        );
    }

    #[test]
    fn escape_clears_query_then_dismisses() {
        let mut c = Controller::enter(targets());
        c.on_char('/');
        c.on_char('e');
        assert_eq!(c.on_escape(), Action::Redraw); // clears "e"
        assert_eq!(c.on_escape(), Action::Redraw); // leaves search mode
        assert_eq!(c.on_escape(), Action::Dismiss); // dismiss
        assert_eq!(c.mode(), Mode::Ambient);
    }

    #[test]
    fn timeout_dismisses() {
        let mut c = Controller::enter(targets());
        assert_eq!(c.on_timeout(), Action::Dismiss);
        assert_eq!(c.mode(), Mode::Ambient);
    }

    #[test]
    fn unnamed_element_gets_a_synthetic_code_that_activates() {
        let mut c = Controller::enter(targets());
        let code = c.labels()[4].clone();
        assert!(!code.is_empty());
        let mut action = Action::Nothing;
        for ch in code.chars() {
            action = c.on_char(ch);
        }
        assert_eq!(
            action,
            Action::Activate {
                label: code,
                frame: Some((80.0, 0.0, 10.0, 10.0))
            }
        );
    }
}

#[cfg(test)]
mod retarget_tests {
    use super::*;

    fn shallow() -> Vec<Target> {
        vec![Target {
            name: Some("Compose".into()),
            frame: Some((0.0, 0.0, 10.0, 10.0)),
            name_is_visible: true,
            window: 0,
        }]
    }

    /// What phase 2 finds once it gets past the phase-1 budget: the same
    /// elements plus everything the fast pass never reached.
    fn deep() -> Vec<Target> {
        vec![
            Target {
                name: Some("Compose".into()),
                frame: Some((0.0, 0.0, 10.0, 10.0)),
                name_is_visible: true,
                window: 0,
            },
            Target {
                name: Some("Primary".into()),
                frame: Some((20.0, 0.0, 10.0, 10.0)),
                name_is_visible: true,
                window: 0,
            },
            Target {
                name: Some("Promotions".into()),
                frame: Some((40.0, 0.0, 10.0, 10.0)),
                name_is_visible: true,
                window: 0,
            },
        ]
    }

    #[test]
    fn an_idle_session_takes_the_deeper_index() {
        let mut c = Controller::enter(shallow());
        assert!(c.retarget(deep()));
        assert_eq!(c.labels(), ["Compose", "Primary", "Promotions"]);
    }

    #[test]
    fn a_target_only_phase_two_found_becomes_searchable() {
        // The Gmail failure: "Primary" is plainly on screen but the fast pass
        // never reached it, so `/Primary` reported 0/0.
        let mut c = Controller::enter(shallow());
        c.on_char('/');
        for ch in "Primary".chars() {
            c.on_char(ch);
        }
        assert_eq!(c.status().unwrap().total, 0);

        let mut c = Controller::enter(shallow());
        c.retarget(deep());
        c.on_char('/');
        for ch in "Primary".chars() {
            c.on_char(ch);
        }
        let status = c.status().unwrap();
        assert_eq!(status.total, 1);
        assert_eq!(status.target, Some("Primary"));
    }

    #[test]
    fn a_half_typed_label_blocks_the_swap() {
        // Synthetic codes are assigned positionally, so a deeper index renames
        // them. Swapping under a half-typed label would point the same
        // keystrokes at a different element — a click landing somewhere the
        // user did not choose.
        let mut c = Controller::enter(shallow());
        c.on_char('C');
        assert!(!c.retarget(deep()));
        assert_eq!(c.labels(), ["Compose"]);
    }

    #[test]
    fn a_half_typed_search_query_blocks_the_swap() {
        let mut c = Controller::enter(shallow());
        c.on_char('/');
        c.on_char('C');
        assert!(!c.retarget(deep()));
        assert_eq!(c.labels(), ["Compose"]);
    }

    #[test]
    fn the_bare_search_prompt_still_allows_the_swap() {
        // `/` with nothing typed after it commits the user to nothing.
        let mut c = Controller::enter(shallow());
        c.on_char('/');
        assert!(c.retarget(deep()));
        assert_eq!(c.labels(), ["Compose", "Primary", "Promotions"]);
    }
}
