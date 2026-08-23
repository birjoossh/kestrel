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
