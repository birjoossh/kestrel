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

/// How well a label matches a query, best first. Ordering is the point, so the
/// derived `Ord` follows declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchTier {
    /// The whole label is the query.
    Exact,
    /// The label starts with the query — "Edit" for `edi`.
    Prefix,
    /// A word inside the label starts with the query — "Split Editor" for `edi`.
    WordStart,
    /// The query appears somewhere — "Credits" for `edi`.
    Substring,
}

/// Both arguments must already be lowercased.
fn match_tier(label: &str, query: &str) -> Option<MatchTier> {
    if label == query {
        return Some(MatchTier::Exact);
    }
    if label.starts_with(query) {
        return Some(MatchTier::Prefix);
    }
    let at_word_start = label
        .char_indices()
        .filter(|(i, _)| {
            *i == 0
                || label[..*i]
                    .chars()
                    .next_back()
                    .is_some_and(|p| !p.is_alphanumeric())
        })
        .any(|(i, _)| label[i..].starts_with(query));
    if at_word_start {
        return Some(MatchTier::WordStart);
    }
    if label.contains(query) {
        return Some(MatchTier::Substring);
    }
    None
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

    /// Search ordered by how well each label matches, best first.
    ///
    /// [`SearchIndex::search`] is vim-faithful: matches in reading order,
    /// starting from the cursor. That is right for a document and wrong for a
    /// hint namespace, where the labels have no meaningful order and the user
    /// is naming a target rather than walking to it — typing `Edit` there put
    /// "Split Editor Down" ahead of the actual "Edit" menu.
    ///
    /// Ties keep reading order, so the result is deterministic.
    pub fn search_ranked(&self, query: &str) -> SearchState {
        let q = query.trim().to_lowercase();
        let mut scored: Vec<(MatchTier, usize)> = if q.is_empty() {
            Vec::new()
        } else {
            self.items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| match_tier(&item.label.to_lowercase(), &q).map(|t| (t, i)))
                .collect()
        };
        scored.sort_by_key(|&(tier, i)| (tier, i));

        let matches: Vec<usize> = scored.into_iter().map(|(_, i)| i).collect();
        let current = if matches.is_empty() { None } else { Some(0) };

        SearchState {
            query: query.to_string(),
            direction: Direction::Forward,
            matches,
            current,
        }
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

    fn ranked_fixture() -> SearchIndex {
        SearchIndex::new(vec![
            SearchableItem { id: "0".into(), label: "Split Editor Down".into() },
            SearchableItem { id: "1".into(), label: "Credits".into() },
            SearchableItem { id: "2".into(), label: "Edit".into() },
            SearchableItem { id: "3".into(), label: "Editor Layout".into() },
        ])
    }

    #[test]
    fn ranked_search_puts_the_exact_match_first() {
        let idx = ranked_fixture();
        let state = idx.search_ranked("edit");
        // Exact "Edit", then prefix "Editor Layout", then word-start
        // "Split Editor Down", then substring "Credits".
        assert_eq!(state.matches, vec![2, 3, 0, 1]);
        assert_eq!(idx.current_item(&state).unwrap().label, "Edit");
    }

    #[test]
    fn ranked_search_prefers_prefix_then_word_start_then_substring() {
        let idx = ranked_fixture();
        let state = idx.search_ranked("edi");
        assert_eq!(state.matches, vec![2, 3, 0, 1]);
    }

    #[test]
    fn ranked_ties_keep_reading_order() {
        let idx = SearchIndex::new(vec![
            SearchableItem { id: "0".into(), label: "Close".into() },
            SearchableItem { id: "1".into(), label: "Close".into() },
        ]);
        let state = idx.search_ranked("close");
        assert_eq!(state.matches, vec![0, 1]);
    }

    #[test]
    fn ranked_empty_query_yields_no_matches() {
        let idx = ranked_fixture();
        let state = idx.search_ranked("");
        assert!(state.matches.is_empty());
        assert_eq!(state.current, None);
    }

    #[test]
    fn ranked_search_is_case_insensitive() {
        let idx = ranked_fixture();
        assert_eq!(idx.search_ranked("EDIT").matches, idx.search_ranked("edit").matches);
    }

    #[test]
    fn match_tier_classifies_correctly() {
        assert_eq!(match_tier("edit", "edit"), Some(MatchTier::Exact));
        assert_eq!(match_tier("editor layout", "edit"), Some(MatchTier::Prefix));
        assert_eq!(match_tier("split editor down", "edit"), Some(MatchTier::WordStart));
        assert_eq!(match_tier("credits", "edi"), Some(MatchTier::Substring));
        assert_eq!(match_tier("nothing", "edit"), None);
    }

    #[test]
    fn current_item_resolves_through_matches() {
        let idx = fixture();
        let state = idx.search("archive", 0, Direction::Forward);
        assert_eq!(idx.current_item(&state).unwrap().label, "Archive");
    }
}
