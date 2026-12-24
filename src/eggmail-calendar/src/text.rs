pub fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            ';' => escaped.push_str("\\;"),
            ',' => escaped.push_str("\\,"),
            '\r' if characters.peek() == Some(&'\n') => {}
            '\r' | '\n' => escaped.push_str("\\n"),
            character if character.is_control() && character != '\t' => {}
            character => escaped.push(character),
        }
    }

    escaped
}

pub fn unescape(text: &str) -> String {
    if !text.contains('\\') {
        return text.to_owned();
    }

    let mut read = String::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            read.push(character);
            continue;
        }

        match characters.next() {
            Some('n' | 'N') => read.push('\n'),
            Some(escaped) => read.push(escaped),
            None => read.push('\\'),
        }
    }

    read
}

pub fn split(text: &str, separator: char) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut is_escaped = false;
    for character in text.chars() {
        if character == separator && !is_escaped {
            parts.push(String::new());
            continue;
        }

        is_escaped = character == '\\' && !is_escaped;
        if let Some(part) = parts.last_mut() {
            part.push(character);
        }
    }

    parts.iter().map(|part| unescape(part)).collect()
}
