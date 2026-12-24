pub(crate) mod body_structure;
pub(crate) mod envelope;
#[cfg(test)]
mod tests;

use std::borrow::Cow;

use time::{OffsetDateTime, UtcOffset};

const NUL_REPLACEMENT: u8 = 0x80;
const MAX_QUOTED_LENGTH: usize = 1000;
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Ok,
    No,
    Bad,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outcome {
    verdict: Verdict,
    code: Option<Cow<'static, str>>,
    text: Cow<'static, str>,
}

impl Outcome {
    fn new(verdict: Verdict, text: impl Into<Cow<'static, str>>) -> Self {
        Self { verdict, code: None, text: text.into() }
    }

    pub(crate) fn ok(text: impl Into<Cow<'static, str>>) -> Self {
        Self::new(Verdict::Ok, text)
    }

    pub(crate) fn no(text: impl Into<Cow<'static, str>>) -> Self {
        Self::new(Verdict::No, text)
    }

    pub(crate) const fn fixed_bad(text: &'static str) -> Self {
        Self { verdict: Verdict::Bad, code: None, text: Cow::Borrowed(text) }
    }

    pub(crate) fn bad(text: impl Into<Cow<'static, str>>) -> Self {
        Self::new(Verdict::Bad, text)
    }

    #[must_use]
    pub(crate) fn with_code(self, code: impl Into<Cow<'static, str>>) -> Self {
        Self { code: Some(code.into()), ..self }
    }

    pub(crate) fn is_bad(&self) -> bool {
        self.verdict == Verdict::Bad
    }

    pub(crate) fn append_to(&self, output: &mut Vec<u8>, tag: &str) {
        let verdict = match self.verdict {
            Verdict::Ok => "OK",
            Verdict::No => "NO",
            Verdict::Bad => "BAD",
        };
        let code = self.code.as_ref().map(|code| format!("[{code}] ")).unwrap_or_default();
        append_line(output, &format!("{tag} {verdict} {code}{}", self.text));
    }
}

pub(crate) fn append_line(output: &mut Vec<u8>, line: &str) {
    output.extend_from_slice(line.as_bytes());
    output.extend_from_slice(b"\r\n");
}

pub(crate) fn append_text(output: &mut Vec<u8>, text: &str) {
    let is_quotable = text.len() <= MAX_QUOTED_LENGTH && text.bytes().all(|byte| matches!(byte, b' '..=b'~'));
    if !is_quotable {
        append_literal(output, text.as_bytes());
        return;
    }

    output.push(b'"');
    for byte in text.bytes() {
        if matches!(byte, b'"' | b'\\') {
            output.push(b'\\');
        }

        output.push(byte);
    }

    output.push(b'"');
}

pub(crate) fn append_optional(output: &mut Vec<u8>, text: Option<&str>) {
    match text {
        Some(text) => append_text(output, text),
        None => output.extend_from_slice(b"NIL"),
    }
}

pub(crate) fn append_literal(output: &mut Vec<u8>, content: &[u8]) {
    append_literal_size(output, content.len());
    output.extend_from_slice(&without_nul(content));
}

pub(crate) fn append_literal_size(output: &mut Vec<u8>, size: usize) {
    output.extend_from_slice(format!("{{{size}}}\r\n").as_bytes());
}

pub(crate) fn without_nul(content: &[u8]) -> Cow<'_, [u8]> {
    if memchr::memchr(0, content).is_none() {
        return Cow::Borrowed(content);
    }

    Cow::Owned(content.iter().map(|byte| if *byte == 0 { NUL_REPLACEMENT } else { *byte }).collect())
}

pub(crate) fn internal_date(at: OffsetDateTime) -> String {
    let at = at.to_offset(UtcOffset::UTC);
    format!(
        "\"{:2}-{}-{:04} {:02}:{:02}:{:02} +0000\"",
        at.day(),
        MONTHS[usize::from(u8::from(at.month())) - 1],
        at.year(),
        at.hour(),
        at.minute(),
        at.second()
    )
}
