use memchr::{memchr, memchr2};

use crate::reply::Reply;

pub const MAX_LINE_LENGTH: usize = 4096;
pub const MAX_LINES: usize = 200;
pub const MAX_UNFINISHED_LENGTH: usize = 64 * 1024;

const MAX_ENHANCED_CODE_DIGITS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedReply {
    NeedsMore,
    Complete { reply: Reply, consumed: usize },
    Invalid,
}

pub fn parse_reply(buffer: &[u8]) -> ParsedReply {
    let mut lines = Vec::with_capacity(1);
    let mut enhanced_code = None;
    let mut reply_code = None;
    let mut consumed = 0;
    loop {
        let unread = &buffer[consumed..];
        let Some(end) = memchr(b'\n', unread) else {
            let is_too_long = unread.len() > MAX_LINE_LENGTH || buffer.len() > MAX_UNFINISHED_LENGTH;
            return if is_too_long { ParsedReply::Invalid } else { ParsedReply::NeedsMore };
        };
        if end > MAX_LINE_LENGTH || lines.len() == MAX_LINES {
            return ParsedReply::Invalid;
        }

        consumed += end + 1;
        let Some(line) = ReplyLine::parse(&unread[..end]) else {
            return ParsedReply::Invalid;
        };
        if reply_code.is_some_and(|code| code != line.code) {
            return ParsedReply::Invalid;
        }

        reply_code = Some(line.code);
        let (line_enhanced_code, text) = split_enhanced_code(line.text, line.code);
        enhanced_code = enhanced_code.or(line_enhanced_code);
        lines.push(String::from_utf8_lossy(text).into_owned());
        if line.is_last {
            let enhanced_code = enhanced_code.map(|code| String::from_utf8_lossy(code).into_owned());
            return ParsedReply::Complete { reply: Reply::received(line.code, enhanced_code, lines), consumed };
        }
    }
}

struct ReplyLine<'a> {
    code: u16,
    is_last: bool,
    text: &'a [u8],
}

impl<'a> ReplyLine<'a> {
    fn parse(line: &'a [u8]) -> Option<Self> {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if memchr2(b'\r', 0, line).is_some() {
            return None;
        }

        let (digits, rest) = line.split_first_chunk::<3>()?;
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }

        let code = digits.iter().fold(0, |code, digit| code * 10 + u16::from(digit - b'0'));
        if !(200..=599).contains(&code) {
            return None;
        }

        let (is_last, text) = match rest.split_first() {
            None => (true, rest),
            Some((b' ', text)) => (true, text),
            Some((b'-', text)) => (false, text),
            Some(_) => return None,
        };
        Some(Self { code, is_last, text })
    }
}

fn split_enhanced_code(text: &[u8], code: u16) -> (Option<&[u8]>, &[u8]) {
    match enhanced_code_length(text, code) {
        Some(length) => (Some(&text[..length]), text.get(length + 1..).unwrap_or_default()),
        None => (None, text),
    }
}

fn enhanced_code_length(text: &[u8], code: u16) -> Option<usize> {
    let word = text.split(|byte| *byte == b' ').next()?;
    let mut parts = word.split(|byte| *byte == b'.');
    let (class, subject, detail) = (parts.next()?, parts.next()?, parts.next()?);
    let is_number = |part: &[u8]| {
        (1..=MAX_ENHANCED_CODE_DIGITS).contains(&part.len()) && part.iter().all(u8::is_ascii_digit)
    };
    let is_class_of_code = matches!(class, [digit @ (b'2' | b'4' | b'5')] if u16::from(digit - b'0') == code / 100);
    let is_enhanced_code = is_class_of_code && is_number(subject) && is_number(detail) && parts.next().is_none();
    is_enhanced_code.then_some(word.len())
}
