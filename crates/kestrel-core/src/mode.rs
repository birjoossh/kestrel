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

impl Default for ModeMachine {
    fn default() -> Self {
        Self::new()
    }
}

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

            // Return to whatever normal mode preceded VISUAL. `previous` can be
            // Suspended if a panic-key toggle happened while in VISUAL, and Esc
            // must never drop the user into SUSPENDED, so fall back to Ambient.
            (Visual, Escape) | (Visual, OperatorApplied) => Some(match self.previous {
                Suspended => Ambient,
                other => other,
            }),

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
        if to != self.current {
            self.previous = self.current;
        }
        self.current = to;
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

    #[test]
    fn double_suspend_does_not_clobber_previous_mode() {
        let mut m = ModeMachine::new();
        m.dispatch(Event::EnterHint).unwrap(); // now Hint
        assert_eq!(m.dispatch(Event::PerAppRuleSuspend), Ok(Mode::Suspended)); // previous = Hint
        assert_eq!(m.dispatch(Event::PerAppRuleSuspend), Ok(Mode::Suspended)); // self-transition, previous unchanged
        assert_eq!(m.dispatch(Event::PanicKey), Ok(Mode::Hint)); // restore previous
    }

    #[test]
    fn escape_from_visual_never_lands_in_suspended_after_a_panic_toggle() {
        let mut m = ModeMachine::new();
        m.dispatch(Event::EnterHint).unwrap();
        m.dispatch(Event::EnterVisual).unwrap(); // Visual, previous = Hint
        m.dispatch(Event::PanicKey).unwrap(); // Suspended, previous = Visual
        m.dispatch(Event::PanicKey).unwrap(); // back to Visual, previous = Suspended
        // Esc must not restore `previous` verbatim here — that would be Suspended.
        assert_eq!(m.dispatch(Event::Escape), Ok(Mode::Ambient));
    }

    #[test]
    fn text_to_visual_and_back() {
        let mut m = ModeMachine::new();
        assert_eq!(m.dispatch(Event::ExplicitTextMode), Ok(Mode::Text));
        assert_eq!(m.dispatch(Event::EnterVisual), Ok(Mode::Visual));
        assert_eq!(m.dispatch(Event::Escape), Ok(Mode::Text));
    }

    #[test]
    fn command_escape_returns_to_ambient() {
        let mut m = ModeMachine::new();
        assert_eq!(m.dispatch(Event::EnterCommand), Ok(Mode::Command));
        assert_eq!(m.dispatch(Event::Escape), Ok(Mode::Ambient));
    }

    #[test]
    fn window_escape_returns_to_ambient() {
        let mut m = ModeMachine::new();
        assert_eq!(m.dispatch(Event::EnterWindow), Ok(Mode::Window));
        assert_eq!(m.dispatch(Event::Escape), Ok(Mode::Ambient));
    }
}
