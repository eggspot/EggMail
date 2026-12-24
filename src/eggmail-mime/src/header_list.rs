use std::borrow::Cow;

use memchr::{memchr, memchr_iter};

use crate::anomalies::MimeAnomalies;
use crate::charsets::decode_unlabeled;
use crate::encoded_words;
use crate::header_names::HeaderId;
use crate::limits::MimeLimits;

pub const DEFAULT_MAX_VALUE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct MimeHeader<'a> {
    raw: &'a [u8],
    offset: usize,
    name_length: usize,
    value_start: Option<usize>,
    line_ending_length: usize,
    id: HeaderId,
}

impl<'a> MimeHeader<'a> {
    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn raw(&self) -> &'a [u8] {
        self.raw
    }

    pub fn length_with_line_ending(&self) -> usize {
        self.raw.len() + self.line_ending_length
    }

    pub fn end(&self) -> usize {
        self.offset + self.length_with_line_ending()
    }

    pub fn is_malformed(&self) -> bool {
        self.value_start.is_none()
    }

    pub fn id(&self) -> HeaderId {
        self.id
    }

    pub fn name_bytes(&self) -> &'a [u8] {
        &self.raw[..self.name_length]
    }

    pub fn name(&self) -> Cow<'a, str> {
        String::from_utf8_lossy(self.name_bytes())
    }

    pub fn raw_value(&self) -> &'a [u8] {
        &self.raw[self.value_start.unwrap_or(0)..]
    }

    pub fn name_is(&self, name: &str) -> bool {
        self.name_bytes().eq_ignore_ascii_case(name.as_bytes())
    }

    pub fn unfolded_value_bytes(&self) -> Cow<'a, [u8]> {
        unfold(self.raw_value())
    }

    pub fn value(&self) -> Cow<'a, str> {
        self.value_up_to(DEFAULT_MAX_VALUE_BYTES)
    }

    pub fn value_up_to(&self, max_bytes: usize) -> Cow<'a, str> {
        let raw = self.raw_value();
        match unfold(&raw[..raw.len().min(max_bytes)]) {
            Cow::Borrowed(value) => decode_unlabeled(trim_blanks(value)),
            Cow::Owned(value) => Cow::Owned(decode_unlabeled(trim_blanks(&value)).into_owned()),
        }
    }

    pub fn decoded_value(&self) -> String {
        encoded_words::decode(&self.value()).into_owned()
    }
}

pub fn unfold(raw: &[u8]) -> Cow<'_, [u8]> {
    if memchr(b'\n', raw).is_none() {
        return Cow::Borrowed(raw);
    }

    let mut unfolded = Vec::with_capacity(raw.len());
    for line in raw.split_inclusive(|b| *b == b'\n') {
        let content = line.strip_suffix(b"\n").map_or(line, |rest| rest.strip_suffix(b"\r").unwrap_or(rest));
        unfolded.extend_from_slice(content);
    }

    Cow::Owned(unfolded)
}

pub fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t')
}

pub fn trim_blanks(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|b| !is_blank(*b)).unwrap_or(bytes.len());
    let end = bytes.iter().rposition(|b| !is_blank(*b)).map_or(start, |last| last + 1);
    &bytes[start..end]
}

#[derive(Debug, Clone)]
pub struct HeaderList<'a> {
    data: &'a [u8],
    headers: Vec<MimeHeader<'a>>,
    body_offset: usize,
    has_separator: bool,
    anomalies: MimeAnomalies,
}

impl<'a> HeaderList<'a> {
    pub fn parse(data: &'a [u8]) -> Self {
        Self::parse_with(data, &MimeLimits::default())
    }

    pub fn parse_with(data: &'a [u8], limits: &MimeLimits) -> Self {
        let mut list = Self {
            data,
            headers: Vec::with_capacity(initial_capacity(data, limits)),
            body_offset: data.len(),
            has_separator: false,
            anomalies: MimeAnomalies::NONE,
        };
        let mut pos = 0;
        while pos < data.len() {
            let Some(field) = Field::read(data, pos) else {
                let line = Line::read(data, pos);
                list.note_line(&line, limits);
                list.body_offset = line.next;
                list.has_separator = true;
                break;
            };
            list.check_lines(&field, limits);
            list.add(&field, limits);
            pos = field.next;
        }

        if !list.has_separator {
            list.anomalies |= MimeAnomalies::NO_HEADER_BODY_SEPARATOR;
        }

        list
    }

    fn check_lines(&mut self, field: &Field, limits: &MimeLimits) {
        let mut pos = field.start;
        while pos < field.next {
            let line = Line::read(self.data, pos);
            self.note_line(&line, limits);
            pos = line.next;
        }
    }

    fn note_line(&mut self, line: &Line, limits: &MimeLimits) {
        let content = &self.data[line.start..line.end];
        if line.line_ending_length() == 1 {
            self.anomalies |= MimeAnomalies::BARE_LF;
        }

        if content.len() > limits.max_line_length {
            self.anomalies |= MimeAnomalies::HEADER_LINE_TOO_LONG;
        }

        if memchr::memchr2(0, b'\r', content).is_some() {
            if content.contains(&0) {
                self.anomalies |= MimeAnomalies::NUL_IN_HEADERS;
            }

            if content.contains(&b'\r') {
                self.anomalies |= MimeAnomalies::BARE_CR;
            }
        }

        if !content.is_ascii() {
            self.anomalies |= MimeAnomalies::NON_ASCII_HEADERS;
        }
    }

    fn add(&mut self, field: &Field, limits: &MimeLimits) {
        if self.headers.len() >= limits.max_header_count {
            self.anomalies |= MimeAnomalies::TOO_MANY_HEADERS;
            return;
        }

        if field.start >= limits.max_header_bytes {
            self.anomalies |= MimeAnomalies::HEADER_BLOCK_TOO_LARGE;
            return;
        }

        let first_line = &self.data[field.start..field.first_line_end];
        let name = FieldName::read(first_line);
        self.anomalies |= match &name {
            None => MimeAnomalies::MISSING_COLON,
            Some(name) if name.length != name.colon => MimeAnomalies::SPACE_BEFORE_COLON,
            Some(_) => MimeAnomalies::NONE,
        };
        let name_length = name.as_ref().map_or(0, |name| name.length);
        self.headers.push(MimeHeader {
            raw: &self.data[field.start..field.end],
            offset: field.start,
            name_length,
            value_start: name.map(|name| name.colon + 1),
            line_ending_length: field.next - field.end,
            id: HeaderId::identify(&first_line[..name_length]),
        });
    }

    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    pub fn body(&self) -> &'a [u8] {
        &self.data[self.body_offset..]
    }

    pub fn body_offset(&self) -> usize {
        self.body_offset
    }

    pub fn has_separator(&self) -> bool {
        self.has_separator
    }

    pub fn anomalies(&self) -> MimeAnomalies {
        self.anomalies
    }

    pub fn header_block(&self) -> &'a [u8] {
        &self.data[..self.headers.last().map_or(0, MimeHeader::end)]
    }

    pub fn has_non_ascii_headers(&self) -> bool {
        self.anomalies.has_any(MimeAnomalies::NON_ASCII_HEADERS)
    }

    pub fn has_malformed_headers(&self) -> bool {
        self.anomalies.has_any(MimeAnomalies::MISSING_COLON)
    }

    pub fn iter(&self) -> std::slice::Iter<'_, MimeHeader<'a>> {
        self.headers.iter()
    }

    pub fn len(&self) -> usize {
        self.headers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.headers.is_empty()
    }

    pub fn all(&self, id: HeaderId) -> impl DoubleEndedIterator<Item = &MimeHeader<'a>> {
        self.headers.iter().filter(move |header| id != HeaderId::Unknown && header.id == id)
    }

    pub fn first(&self, id: HeaderId) -> Option<&MimeHeader<'a>> {
        self.all(id).next()
    }

    pub fn first_named(&self, name: &str) -> Option<&MimeHeader<'a>> {
        self.headers.iter().find(|header| header.name_is(name))
    }

    pub fn contains(&self, id: HeaderId) -> bool {
        self.first(id).is_some()
    }

    pub fn first_value(&self, id: HeaderId) -> Option<Cow<'a, str>> {
        self.first(id).map(MimeHeader::value)
    }

    pub fn first_value_named(&self, name: &str) -> Option<Cow<'a, str>> {
        self.first_named(name).map(MimeHeader::value)
    }

    pub fn count_of(&self, id: HeaderId) -> usize {
        self.all(id).count()
    }

    pub fn count_named(&self, name: &str) -> usize {
        self.headers.iter().filter(|header| header.name_is(name)).count()
    }
}

impl<'a> std::ops::Index<usize> for HeaderList<'a> {
    type Output = MimeHeader<'a>;

    fn index(&self, index: usize) -> &Self::Output {
        &self.headers[index]
    }
}

impl<'l, 'a> IntoIterator for &'l HeaderList<'a> {
    type Item = &'l MimeHeader<'a>;
    type IntoIter = std::slice::Iter<'l, MimeHeader<'a>>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

fn initial_capacity(data: &[u8], limits: &MimeLimits) -> usize {
    const MOST_FIELDS_OF_AN_ORDINARY_MESSAGE: usize = 128;
    let lines = memchr_iter(b'\n', &data[..find_body_offset(data)]).count();
    lines.min(limits.max_header_count).min(MOST_FIELDS_OF_AN_ORDINARY_MESSAGE)
}

pub fn find_body_offset(data: &[u8]) -> usize {
    let mut line_start = 0;
    for line_feed in memchr_iter(b'\n', data) {
        if matches!(&data[line_start..line_feed], [] | [b'\r']) {
            return line_feed + 1;
        }

        line_start = line_feed + 1;
    }

    data.len()
}

struct Line {
    start: usize,
    end: usize,
    next: usize,
}

impl Line {
    fn read(data: &[u8], start: usize) -> Self {
        match memchr(b'\n', &data[start..]) {
            None => Self { start, end: data.len(), next: data.len() },
            Some(0) => Self { start, end: start, next: start + 1 },
            Some(length) => {
                let line_feed = start + length;
                let has_carriage_return = data[line_feed - 1] == b'\r';
                Self { start, end: line_feed - usize::from(has_carriage_return), next: line_feed + 1 }
            }
        }
    }

    fn line_ending_length(&self) -> usize {
        self.next - self.end
    }

    fn is_blank(&self) -> bool {
        self.start == self.end && self.line_ending_length() > 0
    }
}

pub(crate) struct Field {
    pub(crate) start: usize,
    pub(crate) first_line_end: usize,
    pub(crate) end: usize,
    pub(crate) next: usize,
}

impl Field {
    pub(crate) fn read(data: &[u8], start: usize) -> Option<Self> {
        let first = Line::read(data, start);
        if first.is_blank() {
            return None;
        }

        let mut last_end = first.end;
        let mut next = first.next;
        while data.get(next).is_some_and(|b| is_blank(*b)) {
            let continuation = Line::read(data, next);
            last_end = continuation.end;
            next = continuation.next;
        }

        Some(Self { start, first_line_end: first.end, end: last_end, next })
    }

    pub(crate) fn name<'a>(&self, data: &'a [u8]) -> Option<&'a [u8]> {
        let line = &data[self.start..self.first_line_end];
        FieldName::read(line).map(|name| &line[..name.length])
    }
}

struct FieldName {
    length: usize,
    colon: usize,
}

impl FieldName {
    fn read(line: &[u8]) -> Option<Self> {
        let colon = memchr(b':', line)?;
        let length = line[..colon].iter().rposition(|b| !is_blank(*b))? + 1;
        line[..length].iter().all(|b| matches!(b, 33..=126)).then_some(Self { length, colon })
    }
}
