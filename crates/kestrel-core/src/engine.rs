use crate::label::{resolve_label, ElementSources, Label, SyntheticAlphabet};
use crate::search::{Direction, SearchIndex, SearchState, SearchableItem};

pub struct HintSession {
    index: SearchIndex,
    pub labels: Vec<Label>,
}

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

    pub fn search(&self, query: &str, origin: usize, direction: Direction) -> SearchState {
        self.index.search(query, origin, direction)
    }

    /// Best-match-first search, for naming a target rather than walking to one.
    /// See [`SearchIndex::search_ranked`].
    pub fn search_ranked(&self, query: &str) -> SearchState {
        self.index.search_ranked(query)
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
