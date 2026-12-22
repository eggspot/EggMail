pub const MAX_ADDRESS_LENGTH: usize = 320;
pub const MAX_TEXT_LENGTH: usize = 255;
pub const MAX_SUBJECT_LENGTH: usize = 256;
pub const MAX_ERROR_LENGTH: usize = 1000;
const MAX_NOTE_LENGTH: usize = 64;

pub fn clean_text(text: &str, max_characters: usize) -> Option<String> {
    let kept = text.chars().filter(|character| !is_hidden(*character) && !is_line_separator(*character));
    trimmed(kept.take(max_characters).collect())
}

pub fn clean_subject(subject: &str) -> Option<String> {
    let mut cleaned = String::new();
    let mut length = 0;
    for character in subject.chars() {
        let kept = if matches!(character, '\r' | '\n' | '\t') || is_line_separator(character) {
            if cleaned.is_empty() || cleaned.ends_with(' ') {
                continue;
            }

            ' '
        } else if is_hidden(character) {
            continue;
        } else {
            character
        };
        if length == MAX_SUBJECT_LENGTH {
            break;
        }

        cleaned.push(kept);
        length += 1;
    }

    trimmed(cleaned)
}

pub fn clean_error(error: &str) -> Option<String> {
    let visible = error.chars().map(|character| if character.is_control() { ' ' } else { character });
    trimmed(visible.take(MAX_ERROR_LENGTH).collect())
}

pub fn clean_note(note: &str) -> Option<String> {
    let code: String = note
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '_')
        .take(MAX_NOTE_LENGTH)
        .collect();
    (!code.is_empty()).then_some(code)
}

pub fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

pub fn is_line_separator(character: char) -> bool {
    matches!(character, '\u{2028}' | '\u{2029}')
}

fn is_hidden(character: char) -> bool {
    character.is_control() || is_bidi_control(character)
}

fn trimmed(text: String) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}
