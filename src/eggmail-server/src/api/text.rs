#[cfg(test)]
mod tests;

pub fn has_unsafe_character(text: &str) -> bool {
    text.chars().any(is_unsafe)
}

pub fn is_longer_than(text: &str, max_chars: usize) -> bool {
    text.chars().nth(max_chars).is_some()
}

pub fn is_blank(text: Option<&str>) -> bool {
    text.is_none_or(|text| text.trim().is_empty())
}

pub fn is_name(text: &str, max_chars: usize) -> bool {
    !text.is_empty() && !is_longer_than(text, max_chars) && !has_unsafe_character(text)
}

fn is_unsafe(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}
