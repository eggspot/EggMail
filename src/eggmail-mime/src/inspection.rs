use memchr::{memchr_iter, memrchr};

use crate::header_list::find_body_offset;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MessageInspection {
    pub has_bare_lf: bool,
    pub has_bare_cr: bool,
    pub has_nul: bool,
    pub has_non_ascii_headers: bool,
    pub has_non_ascii_body: bool,
    pub longest_header_line: usize,
    pub longest_body_line: usize,
    pub header_length: usize,
    pub has_header_body_separator: bool,
}

pub fn inspect(message: &[u8]) -> MessageInspection {
    let header_length = find_body_offset(message);
    let (headers, body) = message.split_at(header_length);
    MessageInspection {
        has_bare_lf: contains_bare_lf(message),
        has_bare_cr: contains_bare_cr(message),
        has_nul: message.contains(&0),
        has_non_ascii_headers: !headers.is_ascii(),
        has_non_ascii_body: !body.is_ascii(),
        longest_header_line: longest_line(headers),
        longest_body_line: longest_line(body),
        header_length,
        has_header_body_separator: ends_with_empty_line(headers),
    }
}

fn ends_with_empty_line(headers: &[u8]) -> bool {
    let Some(rest) = headers.strip_suffix(b"\n") else {
        return false;
    };
    let line_start = memrchr(b'\n', rest).map_or(0, |line_feed| line_feed + 1);
    matches!(&rest[line_start..], [] | [b'\r'])
}

fn longest_line(data: &[u8]) -> usize {
    let mut longest = 0;
    let mut start = 0;
    for line_feed in memchr_iter(b'\n', data) {
        let has_carriage_return = line_feed > start && data[line_feed - 1] == b'\r';
        longest = longest.max(line_feed - start - usize::from(has_carriage_return));
        start = line_feed + 1;
    }

    longest.max(data.len() - start)
}

pub fn has_utf8_headers(message: &[u8]) -> bool {
    !message[..find_body_offset(message)].is_ascii()
}

pub fn has_valid_utf8_headers(message: &[u8]) -> bool {
    let headers = &message[..find_body_offset(message)];
    !headers.is_ascii() && std::str::from_utf8(headers).is_ok()
}

pub fn has_eight_bit_body(message: &[u8]) -> bool {
    !message[find_body_offset(message)..].is_ascii()
}

pub fn contains_bare_lf(data: &[u8]) -> bool {
    memchr_iter(b'\n', data).any(|at| at == 0 || data[at - 1] != b'\r')
}

pub fn contains_bare_cr(data: &[u8]) -> bool {
    memchr_iter(b'\r', data).any(|at| data.get(at + 1) != Some(&b'\n'))
}
