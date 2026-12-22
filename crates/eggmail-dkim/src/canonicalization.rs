use std::fmt;
use std::mem::take;

use memchr::memchr2;
use memchr::memmem::Finder;

const CRLF: &[u8] = b"\r\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Canonicalization {
    #[default]
    Simple,
    Relaxed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Crlf,
    None,
}

pub trait CanonicalSink {
    fn write(&mut self, bytes: &[u8]);
}

impl CanonicalSink for Vec<u8> {
    fn write(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

impl Canonicalization {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "simple" => Some(Self::Simple),
            "relaxed" => Some(Self::Relaxed),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Simple => "simple",
            Self::Relaxed => "relaxed",
        }
    }

    pub fn write_header(self, field: &[u8], line_ending: LineEnding, sink: &mut impl CanonicalSink) {
        let field = field.strip_suffix(CRLF).unwrap_or(field);
        match self {
            Self::Simple => sink.write(field),
            Self::Relaxed => write_relaxed_header(field, sink),
        }

        if line_ending == LineEnding::Crlf {
            sink.write(CRLF);
        }
    }

    pub fn write_body(self, body: &[u8], sink: &mut impl CanonicalSink) {
        let line_break = Finder::new(CRLF);
        let mut rest = body;
        let mut held_blank_lines = 0;
        let mut is_empty = true;
        while !rest.is_empty() {
            let found = line_break.find(rest);
            let line = &rest[..found.unwrap_or(rest.len())];
            rest = &rest[found.map_or(rest.len(), |end| end + CRLF.len())..];
            if self.is_blank_line(line) {
                held_blank_lines += 1;
                continue;
            }

            for _ in 0..take(&mut held_blank_lines) {
                sink.write(CRLF);
            }

            match self {
                Self::Simple => sink.write(line),
                Self::Relaxed => {
                    Words { sink: &mut *sink, has_pending_space: false, may_write_space: true }.write(line);
                },
            }

            sink.write(CRLF);
            is_empty = false;
        }

        if is_empty && self == Self::Simple {
            sink.write(CRLF);
        }
    }

    fn is_blank_line(self, line: &[u8]) -> bool {
        match self {
            Self::Simple => line.is_empty(),
            Self::Relaxed => line.iter().all(|b| is_blank(*b)),
        }
    }
}

impl fmt::Display for Canonicalization {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

fn write_relaxed_header(field: &[u8], sink: &mut impl CanonicalSink) {
    let colon = field.iter().position(|b| *b == b':').unwrap_or(field.len());
    let name = &field[..colon];
    let name_length = name.iter().rposition(|b| !is_blank(*b)).map_or(0, |last| last + 1);
    sink.write(&name[..name_length].to_ascii_lowercase());
    sink.write(b":");

    let value = field.get(colon + 1..).unwrap_or_default();
    let mut words = Words { sink, has_pending_space: false, may_write_space: false };
    let mut rest = value;
    while let Some(end) = memchr::memmem::find(rest, CRLF) {
        words.write(&rest[..end]);
        rest = &rest[end + CRLF.len()..];
    }

    words.write(rest);
}

struct Words<'s, S> {
    sink: &'s mut S,
    has_pending_space: bool,
    may_write_space: bool,
}

impl<S: CanonicalSink> Words<'_, S> {
    fn write(&mut self, text: &[u8]) {
        let mut rest = text;
        while !rest.is_empty() {
            let blanks = rest.iter().take_while(|b| is_blank(**b)).count();
            self.has_pending_space |= blanks > 0;
            rest = &rest[blanks..];
            let length = memchr2(b' ', b'\t', rest).unwrap_or(rest.len());
            if length == 0 {
                continue;
            }

            if take(&mut self.has_pending_space) && self.may_write_space {
                self.sink.write(b" ");
            }

            self.may_write_space = true;
            self.sink.write(&rest[..length]);
            rest = &rest[length..];
        }
    }
}

fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t')
}
