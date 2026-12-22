use std::error::Error;
use std::fmt;
use std::ops::Range;

use memchr::memchr;

#[derive(Debug, Clone)]
pub struct TagList<'a> {
    tags: Vec<Tag<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag<'a> {
    pub name: &'a [u8],
    pub value: &'a [u8],
    pub untrimmed_value: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidTagList {
    InvalidName,
    MissingEquals,
    InvalidCharacter,
    DuplicateTag,
    TooManyTags,
}

impl<'a> TagList<'a> {
    pub fn parse(input: &'a [u8], start: usize, max_tags: usize) -> Result<Self, InvalidTagList> {
        let mut tags: Vec<Tag<'a>> = Vec::with_capacity(max_tags.min(16));
        let mut pos = start;
        loop {
            pos = skip_whitespace(input, pos);
            match input.get(pos) {
                None => return Ok(Self { tags }),
                Some(b';') => pos += 1,
                Some(_) => {
                    let (tag, next) = read_tag(input, pos)?;
                    if tags.iter().any(|known| known.name == tag.name) {
                        return Err(InvalidTagList::DuplicateTag);
                    }

                    if tags.len() == max_tags {
                        return Err(InvalidTagList::TooManyTags);
                    }

                    tags.push(tag);
                    pos = next;
                }
            }
        }
    }

    pub fn tags(&self) -> &[Tag<'a>] {
        &self.tags
    }

    pub fn find(&self, name: &str) -> Option<&Tag<'a>> {
        self.tags.iter().find(|tag| tag.name == name.as_bytes())
    }

    pub fn value(&self, name: &str) -> Option<&'a [u8]> {
        self.find(name).map(|tag| tag.value)
    }

    pub fn filled_value(&self, name: &str) -> Option<&'a [u8]> {
        self.value(name).filter(|value| !value.is_empty())
    }
}

fn read_tag(input: &[u8], start: usize) -> Result<(Tag<'_>, usize), InvalidTagList> {
    let name_length =
        input[start..].iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'_').count();
    let name = &input[start..start + name_length];
    if !name.first().is_some_and(u8::is_ascii_alphabetic) {
        return Err(InvalidTagList::InvalidName);
    }

    let equals = skip_whitespace(input, start + name_length);
    if input.get(equals) != Some(&b'=') {
        return Err(InvalidTagList::MissingEquals);
    }

    let value_start = equals + 1;
    let value_end = memchr(b';', &input[value_start..]).map_or(input.len(), |length| value_start + length);
    let untrimmed = &input[value_start..value_end];
    if !untrimmed.iter().all(|b| b.is_ascii_graphic() || is_whitespace(*b)) {
        return Err(InvalidTagList::InvalidCharacter);
    }

    let tag = Tag { name, value: untrimmed.trim_ascii(), untrimmed_value: value_start..value_end };
    Ok((tag, value_end + 1))
}

pub fn is_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

fn skip_whitespace(input: &[u8], pos: usize) -> usize {
    let rest = input.get(pos..).unwrap_or_default();
    pos + rest.iter().take_while(|b| is_whitespace(**b)).count()
}

impl fmt::Display for InvalidTagList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidName => "invalid tag name",
            Self::MissingEquals => "tag is missing '='",
            Self::InvalidCharacter => "invalid character in tag value",
            Self::DuplicateTag => "duplicate tag",
            Self::TooManyTags => "too many tags",
        })
    }
}

impl Error for InvalidTagList {}
