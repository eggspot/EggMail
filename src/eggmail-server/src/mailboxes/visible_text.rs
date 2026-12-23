#[cfg(test)]
mod tests;

use std::borrow::Cow;

use eggmail_mime::ExtractedContent;

use super::html_text::shown_text_of;
use crate::inbound::message_content::is_invisible;

pub fn visible_text(content: &ExtractedContent<'_>) -> String {
    let shown = content.html_body.as_deref().map(shown_text_of).filter(|text| !text.trim().is_empty());
    let text = shown.map_or_else(|| Cow::Borrowed(content.text_body.as_deref().unwrap_or_default()), Cow::Owned);
    without_invisible(&text)
}

pub fn without_invisible(text: &str) -> String {
    let is_shown = |character: &char| {
        let is_layout = matches!(character, '\n' | '\t');
        is_layout || !(character.is_control() || is_invisible(*character) || carries_hidden_text(*character))
    };
    text.chars().filter(is_shown).collect::<String>().trim().to_owned()
}

fn carries_hidden_text(character: char) -> bool {
    matches!(character, '\u{ad}' | '\u{34f}' | '\u{e0100}'..='\u{e01ef}')
}

pub fn first_chars(text: String, max_chars: usize) -> (String, bool) {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => (text[..end].to_owned(), true),
        None => (text, false),
    }
}
