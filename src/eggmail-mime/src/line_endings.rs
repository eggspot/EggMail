use std::borrow::Cow;

use memchr::memchr2;

use crate::inspection::{contains_bare_cr, contains_bare_lf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BareCr {
    #[default]
    ConvertToCrlf,
    Remove,
    Keep,
}

pub fn needs_normalization(data: &[u8], bare_cr: BareCr) -> bool {
    contains_bare_lf(data) || (bare_cr != BareCr::Keep && contains_bare_cr(data))
}

pub fn to_crlf(data: &[u8], bare_cr: BareCr) -> Cow<'_, [u8]> {
    if !needs_normalization(data, bare_cr) {
        return Cow::Borrowed(data);
    }

    let mut output = Vec::with_capacity(data.len() + data.len() / 16 + 16);
    let mut rest = data;
    while let Some(at) = memchr2(b'\r', b'\n', rest) {
        output.extend_from_slice(&rest[..at]);
        let is_crlf = rest[at..].starts_with(b"\r\n");
        output.extend_from_slice(match (rest[at], bare_cr) {
            _ if is_crlf => b"\r\n",
            (b'\n', _) | (_, BareCr::ConvertToCrlf) => b"\r\n",
            (_, BareCr::Remove) => b"",
            (_, BareCr::Keep) => b"\r",
        });
        rest = &rest[at + if is_crlf { 2 } else { 1 }..];
    }

    output.extend_from_slice(rest);
    Cow::Owned(output)
}
