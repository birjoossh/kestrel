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
