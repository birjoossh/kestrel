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
