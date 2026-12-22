use std::borrow::Cow;

use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};

use crate::anomalies::MimeAnomalies;

const MAX_CHARSET_NAME_LENGTH: usize = 64;
const MAIL_ALIASES: [(&str, &str); 4] =
    [("cp932", "shift_jis"), ("cp936", "gbk"), ("cp949", "euc-kr"), ("cp950", "big5")];
const ASCII_LABELS: [&str; 6] = ["us-ascii", "ascii", "ansi_x3.4-1968", "iso-ir-6", "iso646-us", "us"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charset {
    UsAscii,
    Known(&'static Encoding),
}

impl Charset {
    pub fn is_utf8(self) -> bool {
        self == Self::Known(UTF_8)
    }
}

pub fn find(label: &str) -> Option<Charset> {
    let name = label.split('*').next().unwrap_or_default().trim();
    let well_formed = !name.is_empty()
        && name.len() <= MAX_CHARSET_NAME_LENGTH
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'+'));
    if !well_formed {
        return None;
    }

    if ASCII_LABELS.iter().any(|ascii| ascii.eq_ignore_ascii_case(name)) {
        return Some(Charset::UsAscii);
    }

    let alias = MAIL_ALIASES.iter().find(|(alias, _)| alias.eq_ignore_ascii_case(name));
    let canonical = alias.map_or(name, |(_, canonical)| canonical);
    Encoding::for_label_no_replacement(canonical.as_bytes()).map(Charset::Known)
}

pub fn decode<'a>(bytes: &'a [u8], charset: Option<&str>, anomalies: &mut MimeAnomalies) -> Cow<'a, str> {
    if bytes.is_empty() {
        return Cow::Borrowed("");
    }

    match charset.map(find) {
        Some(Some(Charset::Known(encoding))) => encoding.decode_without_bom_handling(bytes).0,
        Some(None) => {
            *anomalies |= MimeAnomalies::UNKNOWN_CHARSET;
            decode_unlabeled(bytes)
        }
        Some(Some(Charset::UsAscii)) | None => decode_unlabeled(bytes),
    }
}

pub fn decode_unlabeled(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => WINDOWS_1252.decode_without_bom_handling(bytes).0,
    }
}
