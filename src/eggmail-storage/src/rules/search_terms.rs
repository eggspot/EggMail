use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization as _;
use unicode_normalization::char::is_combining_mark;
use uuid::Uuid;

pub const MAX_TERM_LENGTH: usize = 64;
pub const MAX_INDEXED_CHARACTERS: usize = 64 * 1024;
pub const MAX_QUERY_TERMS: usize = 16;

pub fn mailbox_term(mailbox_id: Uuid) -> String {
    format!("mbx{}", mailbox_id.simple())
}

pub fn of<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut terms = DistinctTerms::default();
    let mut budget = MAX_INDEXED_CHARACTERS;
    for text in texts {
        let mut term = String::new();
        for character in text.chars().take(budget).nfkd() {
            add_character(character, &mut term, &mut terms);
        }

        terms.add(&mut term);
        budget = budget.saturating_sub(text.chars().count());
        if budget == 0 {
            break;
        }
    }

    terms.in_order
}

pub fn document(mailbox_id: Uuid, terms: &[String]) -> String {
    let mut document = mailbox_term(mailbox_id);
    for term in terms {
        document.push(' ');
        document.push_str(term);
    }

    document
}

pub fn of_query(text: &str) -> Vec<String> {
    let mut terms = of([text]);
    terms.truncate(MAX_QUERY_TERMS);
    terms
}

#[derive(Default)]
struct DistinctTerms {
    seen: HashSet<String>,
    in_order: Vec<String>,
}

impl DistinctTerms {
    fn add(&mut self, term: &mut String) {
        if !term.is_empty() {
            let finished = std::mem::take(term);
            if self.seen.insert(finished.clone()) {
                self.in_order.push(finished);
            }
        }
    }
}

fn add_character(character: char, term: &mut String, terms: &mut DistinctTerms) {
    if is_combining_mark(character) || is_ignorable(character) {
        return;
    }

    if !character.is_alphanumeric() {
        terms.add(term);
        return;
    }

    if is_written_without_spaces(character) {
        terms.add(term);
        terms.add(&mut character.to_string());
        return;
    }

    for lower in character.to_lowercase().filter(|lower| !is_combining_mark(*lower)) {
        let mut buffer = [0; 4];
        let folded = fold(lower).unwrap_or_else(|| lower.encode_utf8(&mut buffer));
        if term.chars().count() + folded.chars().count() <= MAX_TERM_LENGTH {
            term.push_str(folded);
        }
    }
}

fn fold(character: char) -> Option<&'static str> {
    match character {
        'đ' | 'ð' => Some("d"),
        'ø' => Some("o"),
        'ł' => Some("l"),
        'ß' => Some("ss"),
        'æ' => Some("ae"),
        'œ' => Some("oe"),
        'ı' => Some("i"),
        _ => None,
    }
}

fn is_ignorable(character: char) -> bool {
    matches!(
        character,
        '\u{00ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}' | '\u{feff}'
    )
}

fn is_written_without_spaces(character: char) -> bool {
    matches!(
        character,
        '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{20000}'..='\u{323af}'
    )
}
