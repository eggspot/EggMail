use std::fmt::Write as _;

use crate::anomalies::MimeAnomalies;
use crate::charsets;
use crate::encoded_words;
use crate::field_scanner::{is_token_byte, is_whitespace, read_quoted, skip_cfws, skip_comment};
use crate::limits::MimeLimits;

const MAX_CONTINUATION_INDEX: u16 = 255;
const SECTION_PAYLOAD: usize = 40;
const MAX_PLAIN_VALUE_LENGTH: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MimeParameter {
    pub name: String,
    pub value: String,
    pub charset: Option<String>,
    pub language: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParameterList(Vec<MimeParameter>);

impl ParameterList {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|p| p.name.eq_ignore_ascii_case(name)).map(|p| p.value.as_str())
    }

    pub fn iter(&self) -> std::slice::Iter<'_, MimeParameter> {
        self.0.iter()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn parse(text: &str, start: usize, limits: &MimeLimits, anomalies: &mut MimeAnomalies) -> Self {
        Self(resolve(read_fragments(text, start, limits, anomalies), anomalies))
    }
}

impl<'a> IntoIterator for &'a ParameterList {
    type Item = &'a MimeParameter;
    type IntoIter = std::slice::Iter<'a, MimeParameter>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

struct Fragment {
    name: String,
    section: Option<Section>,
    value: String,
}

#[derive(Clone, Copy)]
struct Section {
    index: u16,
    extended: bool,
}

fn read_fragments(text: &str, start: usize, limits: &MimeLimits, anomalies: &mut MimeAnomalies) -> Vec<Fragment> {
    let bytes = text.as_bytes();
    let mut fragments = Vec::new();
    let mut pos = start;
    loop {
        pos = skip_cfws(text, pos);
        let Some(&byte) = bytes.get(pos) else {
            return fragments;
        };
        if byte == b';' {
            pos += 1;
            continue;
        }

        let name_start = pos;
        let ends_name = |b: &u8| matches!(b, b';' | b'=' | b'(') || is_whitespace(*b);
        pos = bytes[pos..].iter().position(ends_name).map_or(bytes.len(), |n| pos + n);
        let raw_name = &text[name_start..pos];
        pos = skip_cfws(text, pos);
        if bytes.get(pos) != Some(&b'=') {
            continue;
        }

        pos = skip_cfws(text, pos + 1);
        let value = if bytes.get(pos) == Some(&b'"') {
            let (value, end) = read_quoted(text, pos);
            pos = end;
            value.into_owned()
        } else {
            let (value, end) = read_unquoted_value(text, pos);
            pos = end;
            value
        };
        if raw_name.is_empty() {
            continue;
        }

        if fragments.len() >= limits.max_parameters {
            *anomalies |= MimeAnomalies::TOO_MANY_PARAMETERS;
            return fragments;
        }

        fragments.push(make_fragment(raw_name, value));
    }
}

fn read_unquoted_value(text: &str, start: usize) -> (String, usize) {
    let bytes = text.as_bytes();
    let mut value = String::new();
    let mut copied_to = start;
    let mut pos = start;
    while pos < bytes.len() && bytes[pos] != b';' {
        if bytes[pos] == b'(' && pos > start && matches!(bytes[pos - 1], b' ' | b'\t') {
            value.push_str(&text[copied_to..pos]);
            pos = skip_comment(text, pos);
            copied_to = pos;
        } else {
            pos += 1;
        }
    }

    value.push_str(&text[copied_to..pos]);
    (value.trim().to_owned(), pos)
}

fn make_fragment(raw_name: &str, value: String) -> Fragment {
    let (name, section) = split_section(raw_name).unwrap_or((raw_name, None));
    Fragment { name: name.to_lowercase(), section, value }
}

fn split_section(raw_name: &str) -> Option<(&str, Option<Section>)> {
    let (name, marker) = raw_name.split_once('*').filter(|(name, _)| !name.is_empty())?;
    if marker.is_empty() {
        return Some((name, Some(Section { index: 0, extended: true })));
    }

    let (digits, extended) = marker.strip_suffix('*').map_or((marker, false), |digits| (digits, true));
    if digits.is_empty() {
        return Some((name, Some(Section { index: 0, extended: true })));
    }

    let well_formed = digits.len() <= 3 && digits.bytes().all(|b| b.is_ascii_digit());
    let index = digits.parse().ok().filter(|index| well_formed && *index <= MAX_CONTINUATION_INDEX)?;
    Some((name, Some(Section { index, extended })))
}

type SectionValue = (Option<Section>, String);

fn resolve(fragments: Vec<Fragment>, anomalies: &mut MimeAnomalies) -> Vec<MimeParameter> {
    let mut groups: Vec<(String, Vec<SectionValue>)> = Vec::with_capacity(fragments.len());
    for Fragment { name, section, value } in fragments {
        match groups.iter_mut().find(|(existing, _)| *existing == name) {
            Some((_, values)) => values.push((section, value)),
            None => groups.push((name, vec![(section, value)])),
        }
    }

    groups.into_iter().map(|(name, values)| resolve_group(name, values, anomalies)).collect()
}

fn resolve_group(name: String, values: Vec<SectionValue>, anomalies: &mut MimeAnomalies) -> MimeParameter {
    let mut plain = None;
    let mut sections = Vec::new();
    for (section, value) in values {
        match section {
            Some(section) => sections.push((section, value)),
            None => plain = plain.or(Some(value)),
        }
    }

    if !sections.is_empty() {
        return join_sections(name, sections, anomalies);
    }

    let raw = plain.unwrap_or_default();
    let value = encoded_words::decode_noting(&raw, anomalies).into_owned();
    MimeParameter { name, value, charset: None, language: None }
}

fn join_sections(name: String, mut sections: Vec<(Section, String)>, anomalies: &mut MimeAnomalies) -> MimeParameter {
    sections.sort_by_key(|(section, _)| section.index);
    let mut expected = sections[0].0.index;
    if expected != 0 {
        *anomalies |= MimeAnomalies::INVALID_PARAMETER_CONTINUATION;
    }

    let mut bytes = Vec::with_capacity(64);
    let mut charset = None;
    let mut language = None;
    let mut first = true;
    for (section, value) in &sections {
        if section.index != expected {
            *anomalies |= MimeAnomalies::INVALID_PARAMETER_CONTINUATION;
            if section.index < expected {
                continue;
            }

            break;
        }

        expected += 1;
        let mut text = value.as_str();
        if section.extended {
            if first && let Some((label, tag, rest)) = split_charset_and_language(text) {
                charset = Some(label.to_owned()).filter(|label| !label.is_empty());
                language = Some(tag.to_owned()).filter(|tag| !tag.is_empty());
                text = rest;
            }

            percent_decode(text, &mut bytes);
        } else {
            bytes.extend_from_slice(text.as_bytes());
        }

        first = false;
    }

    let value = charsets::decode(&bytes, charset.as_deref(), anomalies).into_owned();
    MimeParameter { name, value, charset: charset.map(|label| label.to_lowercase()), language }
}

fn split_charset_and_language(value: &str) -> Option<(&str, &str, &str)> {
    let (charset, rest) = value.split_once('\'')?;
    let (language, rest) = rest.split_once('\'')?;
    Some((charset, language, rest))
}

fn percent_decode(value: &str, output: &mut Vec<u8>) {
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%')
            .then(|| Some((hex_value(*bytes.get(i + 1)?)?, hex_value(*bytes.get(i + 2)?)?)))
            .flatten();
        if let Some((high, low)) = escaped {
            output.push((high << 4) | low);
            i += 3;
        } else {
            output.push(bytes[i]);
            i += 1;
        }
    }
}

pub(crate) fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

pub fn append_parameter(output: &mut String, name: &str, value: &str) {
    let printable = value.bytes().all(|b| matches!(b, b' '..=b'~'));
    if printable && value.len() <= MAX_PLAIN_VALUE_LENGTH {
        output.push_str("; ");
        output.push_str(name);
        output.push('=');
        if !value.is_empty() && value.bytes().all(is_token_byte) {
            output.push_str(value);
        } else {
            append_quoted(output, value);
        }

        return;
    }

    let sections = percent_encoded_sections(value);
    if let [only] = sections.as_slice() {
        let _ = write!(output, "; {name}*=utf-8''{only}");
        return;
    }

    for (index, section) in sections.iter().enumerate() {
        let prefix = if index == 0 { "utf-8''" } else { "" };
        let _ = write!(output, "; {name}*{index}*={prefix}{section}");
    }
}

fn percent_encoded_sections(value: &str) -> Vec<String> {
    let mut sections = Vec::new();
    let mut current = String::new();
    let mut buffer = [0; 4];
    for c in value.chars() {
        let mut piece = String::with_capacity(12);
        for byte in c.encode_utf8(&mut buffer).bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'~') {
                piece.push(char::from(byte));
            } else {
                let _ = write!(piece, "%{byte:02X}");
            }
        }

        if current.len() + piece.len() > SECTION_PAYLOAD {
            sections.push(std::mem::take(&mut current));
        }

        current.push_str(&piece);
    }

    if !current.is_empty() || sections.is_empty() {
        sections.push(current);
    }

    sections
}

pub(crate) fn append_quoted(output: &mut String, value: &str) {
    output.push('"');
    for c in value.chars() {
        if matches!(c, '"' | '\\') {
            output.push('\\');
        }

        output.push(c);
    }

    output.push('"');
}
