use std::borrow::Cow;

const MAX_COMMENT_DEPTH: usize = 32;

pub fn is_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

pub fn is_token_byte(byte: u8) -> bool {
    byte > b' '
        && byte != 127
        && !matches!(
            byte,
            b'(' | b')'
                | b'<'
                | b'>'
                | b'@'
                | b','
                | b';'
                | b':'
                | b'\\'
                | b'"'
                | b'/'
                | b'['
                | b']'
                | b'?'
                | b'='
        )
}

pub fn is_token(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(is_token_byte)
}

pub fn skip_cfws(text: &str, mut pos: usize) -> usize {
    let bytes = text.as_bytes();
    while let Some(&byte) = bytes.get(pos) {
        if is_whitespace(byte) {
            pos += 1;
        } else if byte == b'(' {
            pos = skip_comment(text, pos);
        } else {
            break;
        }
    }

    pos
}

pub fn skip_comment(text: &str, mut pos: usize) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    while let Some(&byte) = bytes.get(pos) {
        pos += 1;
        match byte {
            b'\\' if pos < bytes.len() => pos += 1,
            b'(' => {
                depth += 1;
                if depth > MAX_COMMENT_DEPTH {
                    return bytes.len();
                }
            }
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return pos;
                }
            }
            _ => {}
        }
    }

    pos
}

pub fn skip_quoted(text: &str, opening_quote: usize) -> usize {
    let bytes = text.as_bytes();
    let mut pos = opening_quote + 1;
    while pos < bytes.len() && bytes[pos] != b'"' {
        pos += if bytes[pos] == b'\\' { 2 } else { 1 };
    }

    (pos + 1).min(bytes.len())
}

pub fn read_token(text: &str, start: usize) -> (&str, usize) {
    let end = text.as_bytes()[start..].iter().position(|b| !is_token_byte(*b)).map_or(text.len(), |n| start + n);
    (&text[start..end], end)
}

pub fn read_quoted(text: &str, opening_quote: usize) -> (Cow<'_, str>, usize) {
    let end = skip_quoted(text, opening_quote);
    (unescape(quoted_content(text, opening_quote, end)), end)
}

pub fn quoted_content(text: &str, opening_quote: usize, end: usize) -> &str {
    let content = &text[opening_quote + 1..end.max(opening_quote + 1)];
    if closes_quote(content) { &content[..content.len() - 1] } else { content }
}

fn closes_quote(content: &str) -> bool {
    let mut escaped = false;
    let mut last_is_quote = false;
    for byte in content.bytes() {
        last_is_quote = byte == b'"' && !escaped;
        escaped = byte == b'\\' && !escaped;
    }

    last_is_quote
}

pub fn unescape(text: &str) -> Cow<'_, str> {
    if !text.contains('\\') {
        return Cow::Borrowed(text);
    }

    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => result.push(chars.next().unwrap_or('\\')),
            _ => result.push(c),
        }
    }

    Cow::Owned(result)
}
