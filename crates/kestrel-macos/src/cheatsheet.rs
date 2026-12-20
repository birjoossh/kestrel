//! The key banner, shown while the search query is `?h`: Kestrel's own keys, plus the
//! macOS keys that cover what Kestrel does not — moving the pointer, a right
//! click, jumping to either end of a document.
//!
//! Plain data, kept apart from the overlay so the drawing code stays generic
//! and the list can be checked without AppKit.

/// One column of the banner.
pub struct Section {
    pub title: &'static str,
    /// `(keys, what they do)`, in reading order.
    pub rows: &'static [(&'static str, &'static str)],
}

/// Shown under the columns. Both points are easy to trip over: Mouse Keys is
/// off by default, and an OS chord typed during hints ends the session.
pub const FOOTNOTE: &str = "Mouse Keys: System Settings › Accessibility › Pointer Control.  \
                            ⌘ and ⌃ chords end hints and go to the app.";

pub const SECTIONS: &[Section] = &[
    Section {
        title: "Kestrel",
        rows: &[
            ("a–z", "type a label to click"),
            ("/", "search by name"),
            ("/?h", "this card"),
            ("Tab  ⇧Tab", "next / previous match"),
            (";", "search · ⏎ moves pointer"),
            ("⏎", "click the match"),
            ("⇧⏎", "move pointer to the match"),
            ("⌫", "delete · leave search"),
            ("Esc", "clear · dismiss"),
            ("⌥Space", "hints off"),
            ("⌥Z", "suspend / resume"),
        ],
    },
    Section {
        title: "Pointer — Mouse Keys",
        rows: &[
            ("⌥ ×5", "Mouse Keys on / off"),
            ("8  K  U  O", "move ↑ ↓ ← →"),
            ("7  9  J  L", "move diagonally"),
            ("I", "left click"),
            ("⌃I", "right click"),
            ("M  then  .", "press, drag, release"),
        ],
    },
    Section {
        title: "Jump",
        rows: &[
            ("⌘↑  ⌘↓", "top / bottom of document"),
            ("fn←  fn→", "scroll to start / end"),
            ("fn↑  fn↓", "page up / down"),
            ("⌘←  ⌘→", "start / end of line"),
            ("⌥←  ⌥→", "previous / next word"),
        ],
    },
    Section {
        title: "Focus",
        rows: &[
            ("⌘Tab", "switch app"),
            ("⌘`", "next window"),
            ("⌃F2", "menu bar"),
            ("⌃F3", "Dock"),
            ("⌃F7", "Tab reaches every control"),
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_has_keys_and_an_action() {
        for s in SECTIONS {
            assert!(!s.title.is_empty());
            assert!(!s.rows.is_empty(), "{} is empty", s.title);
            for (keys, action) in s.rows {
                assert!(!keys.trim().is_empty() && !action.trim().is_empty());
            }
        }
    }

    #[test]
    fn the_requested_os_actions_are_covered() {
        let actions: Vec<&str> = SECTIONS
            .iter()
            .flat_map(|s| s.rows.iter().map(|(_, a)| *a))
            .collect();
        for wanted in ["left click", "right click", "top / bottom of document"] {
            assert!(actions.contains(&wanted), "missing {wanted}");
        }
        assert!(actions.iter().any(|a| a.starts_with("move")));
    }
}
