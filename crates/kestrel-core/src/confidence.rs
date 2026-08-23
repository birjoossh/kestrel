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
