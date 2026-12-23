#[cfg(test)]
mod tests;

use std::borrow::Cow;

use memchr::memmem;

const SEPARATOR: &[u8] = b"From ";
const LONGEST_END_OF_BLANK_LINE: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MboxPart<'a> {
    pub messages: Vec<&'a [u8]>,
    pub read: usize,
    pub is_inside_large_message: bool,
}

pub fn is_mbox(start: &[u8]) -> bool {
    is_separator(start, 0)
}

pub fn split(part: &[u8], is_last: bool, is_inside_large_message: bool) -> MboxPart<'_> {
    let starts = separators_of(part, is_inside_large_message);
    let mut messages: Vec<_> = starts.windows(2).map(|pair| message_of(&part[pair[0]..pair[1]])).collect();
    match starts.last() {
        Some(&start) if is_last => {
            messages.push(message_of(&part[start..]));
            MboxPart { messages, read: part.len(), is_inside_large_message: false }
        }
        None if is_last => MboxPart { messages, read: part.len(), is_inside_large_message: false },
        Some(0) | None => MboxPart { messages, read: before_last_line(part), is_inside_large_message: true },
        Some(&start) => MboxPart { messages, read: start, is_inside_large_message: false },
    }
}

fn before_last_line(part: &[u8]) -> usize {
    let line_start = memchr::memrchr(b'\n', part).map_or(0, |end| end + 1);
    if line_start > part.len() / 2 { line_start - LONGEST_END_OF_BLANK_LINE.min(line_start) } else { part.len() }
}

pub fn unquoted(message: &[u8]) -> Cow<'_, [u8]> {
    let mut quotes = memmem::find_iter(message, b">From ").filter(|at| is_quote(message, *at)).peekable();
    if quotes.peek().is_none() {
        return Cow::Borrowed(message);
    }

    let mut text = Vec::with_capacity(message.len());
    let mut copied = 0;
    for at in quotes {
        text.extend_from_slice(&message[copied..at]);
        copied = at + 1;
    }

    text.extend_from_slice(&message[copied..]);
    Cow::Owned(text)
}

fn is_quote(message: &[u8], at: usize) -> bool {
    let before = &message[..at];
    let line_start = before.iter().rposition(|byte| *byte != b'>').map_or(0, |position| position + 1);
    line_start == 0 || message[line_start - 1] == b'\n'
}

fn separators_of(part: &[u8], is_inside_large_message: bool) -> Vec<usize> {
    let after_blank_lines = memmem::find_iter(part, SEPARATOR).filter(|at| {
        let before = &part[..*at];
        match at {
            0 => !is_inside_large_message,
            _ => before.ends_with(b"\n\n") || before.ends_with(b"\n\r\n"),
        }
    });
    after_blank_lines.filter(|at| is_separator(part, *at)).collect()
}

fn is_separator(part: &[u8], at: usize) -> bool {
    let line = &part[at..];
    let Some(end) = memchr::memchr(b'\n', line) else {
        return false;
    };
    line.starts_with(SEPARATOR) && line[..end].windows(5).any(is_time_of_day)
}

fn is_time_of_day(text: &[u8]) -> bool {
    matches!(text, [a, b, b':', c, d] if [a, b, c, d].iter().all(|byte| byte.is_ascii_digit()))
}

fn message_of(with_separator: &[u8]) -> &[u8] {
    let line_end = memchr::memchr(b'\n', with_separator).map_or(with_separator.len(), |end| end + 1);
    let message = &with_separator[line_end..];
    let blank_line = [&b"\n\r\n"[..], b"\n\n"].into_iter().find(|end| message.ends_with(end));
    match blank_line {
        Some(end) => &message[..message.len() + 1 - end.len()],
        None => message,
    }
}
