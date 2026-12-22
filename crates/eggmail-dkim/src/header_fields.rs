use std::ops::Range;

use memchr::memchr;
use memchr::memmem::Finder;

const CRLF: &[u8] = b"\r\n";

#[derive(Debug, Clone)]
pub struct HeaderFields<'a> {
    fields: Vec<HeaderField<'a>>,
    body: &'a [u8],
}

#[derive(Debug, Clone, Copy)]
pub struct HeaderField<'a> {
    raw: &'a [u8],
    name: &'a [u8],
    value_start: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooManyHeaderFields;

impl<'a> HeaderFields<'a> {
    pub fn parse(message: &'a [u8], max_fields: usize) -> Result<Self, TooManyHeaderFields> {
        let line_break = Finder::new(CRLF);
        let mut fields = Vec::with_capacity(32);
        let mut open: Option<Range<usize>> = None;
        let mut pos = 0;
        let mut body = &message[message.len()..];
        while pos < message.len() {
            let found = line_break.find(&message[pos..]);
            let next = found.map_or(message.len(), |length| pos + length + CRLF.len());
            if found == Some(0) {
                body = &message[next..];
                break;
            }

            let is_continuation = matches!(message[pos], b' ' | b'\t');
            match &mut open {
                Some(field) if is_continuation => field.end = next,
                _ => add(&mut fields, message, open.replace(pos..next), max_fields)?,
            }

            pos = next;
        }

        add(&mut fields, message, open, max_fields)?;
        Ok(Self { fields, body })
    }

    pub fn body(&self) -> &'a [u8] {
        self.body
    }

    pub fn fields(&self) -> &[HeaderField<'a>] {
        &self.fields
    }

    pub fn count_of(&self, name: &str) -> usize {
        self.fields.iter().filter(|field| field.is_named(name)).count()
    }

    pub fn select_signed<'s>(
        &'s self,
        names: impl IntoIterator<Item = &'s str>,
        signature_index: Option<usize>,
    ) -> impl Iterator<Item = &'s HeaderField<'a>> {
        let mut is_taken = vec![false; self.fields.len()];
        if let Some(index) = signature_index {
            is_taken[index] = true;
        }

        names.into_iter().filter_map(move |name| {
            let index = (0..self.fields.len()).rev().find(|i| !is_taken[*i] && self.fields[*i].is_named(name))?;
            is_taken[index] = true;
            Some(&self.fields[index])
        })
    }
}

impl<'a> HeaderField<'a> {
    fn new(raw: &'a [u8]) -> Self {
        let colon = memchr(b':', raw);
        let name = &raw[..colon.unwrap_or(0)];
        let name_length = name.iter().rposition(|b| !matches!(b, b' ' | b'\t')).map_or(0, |last| last + 1);
        let name = &name[..name_length];
        let has_valid_name = name.iter().all(u8::is_ascii_graphic);
        Self {
            raw,
            name: if has_valid_name { name } else { &[] },
            value_start: colon.map_or(raw.len(), |colon| colon + 1),
        }
    }

    pub fn raw(&self) -> &'a [u8] {
        self.raw
    }

    pub fn name(&self) -> &'a [u8] {
        self.name
    }

    pub fn value_start(&self) -> usize {
        self.value_start
    }

    pub fn without_line_ending(&self) -> &'a [u8] {
        self.raw.strip_suffix(CRLF).unwrap_or(self.raw)
    }

    pub fn without_line_ending_and(&self, range: &Range<usize>) -> Vec<u8> {
        let field = self.without_line_ending();
        [&field[..range.start], &field[range.end..]].concat()
    }

    pub fn is_named(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name.as_bytes())
    }
}

fn add<'a>(
    fields: &mut Vec<HeaderField<'a>>,
    message: &'a [u8],
    range: Option<Range<usize>>,
    max_fields: usize,
) -> Result<(), TooManyHeaderFields> {
    let Some(range) = range else {
        return Ok(());
    };
    if fields.len() >= max_fields {
        return Err(TooManyHeaderFields);
    }

    fields.push(HeaderField::new(&message[range]));
    Ok(())
}
